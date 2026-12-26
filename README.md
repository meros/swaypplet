<h1 align="center">Posture</h1>

<p align="center">
  <b>A whole desktop shell in one Rust program, made of glass.</b><br>
  Bar, launcher, control panel, notifications, lock screen, switcher and settings,<br>
  on one design system that follows the sun.<br>
  Made as a pair with the Poise compositor. Runs on any sway-compatible one.
</p>

<p align="center">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-3a7d6e"></a>
  <img alt="Rust and GTK 4" src="https://img.shields.io/badge/Rust-GTK%204-b7410e">
  <a href="https://github.com/meros/poise"><img alt="Pairs with Poise" src="https://img.shields.io/badge/pairs%20with-Poise-5b5fc7"></a>
  <img alt="Works with sway and SwayFX" src="https://img.shields.io/badge/works%20with-sway%20%C2%B7%20SwayFX-4a5568">
</p>

<p align="center">
  <a href="#posture-and-poise">Posture and Poise</a> ·
  <a href="#a-tour">Tour</a> ·
  <a href="#why-one-program">Why one program</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="docs/README.md">Docs</a>
</p>

<p align="center">
  <img src="docs/screenshots/hero.webp" alt="The network page over two terminals, wiping from dark mode to light mode and back" width="100%">
</p>

A tiling Wayland desktop usually ends up as six small tools wired together: a bar, a launcher, a notification daemon, a locker, a night-light daemon and an output-profile daemon. Six configs, six looks, and six slightly different ideas of what dark mode means.

Posture is one Rust and GTK 4 program that replaces all six. Every surface reads one settings store, one set of colour, contrast and motion rules, and one liquid-glass material drawn by the compositor. When the theme changes, everything changes together.

- **Liquid glass, drawn by the compositor.** Refraction through a bevelled slab, frost, dispersion and a Fresnel rim, using the same material on every card.
- **Dark and light, by the sun.** Automatic mode waits until nobody is looking, then fades the whole shell and your apps together over one motion token.
- **Nothing to glue together.** One binary, one settings file, defaults from Nix, and `posture settings set` to change any setting from a script or key binding.
- **Paired with Poise, compatible with sway.** Posture and Poise are built together, and because Posture speaks sway's IPC, it also runs on SwayFX and plain sway.

## Posture and Poise

Posture and **[Poise](https://github.com/meros/poise)** are built as a pair: Poise places the windows and draws the glass, and Posture is everything you touch around them. Poise is a sway-compatible Wayland tiling compositor in Rust that reads a sway config and speaks sway's IPC. It is early: it has run on one laptop with Intel graphics and NixOS, and no support is promised. Posture talks to the compositor over sway's IPC and standard Wayland protocols, so it also runs on any other sway-compatible window manager.

| Compositor | What you get |
|---|---|
| [Poise](https://github.com/meros/poise) (recommended) | Full shell with compositor-drawn liquid glass and transitions. Early, tested on one laptop. |
| SwayFX with patches | Full shell with liquid glass and transitions, via SwayFX and scenefx patches that are not published yet. |
| Plain sway or another sway-compatible WM | The shell runs. Cards are drawn without the glass, and the workspace transitions and the lock's cross-fade are left out. |

## A tour

### The bar

<p align="center"><img src="docs/screenshots/bar.webp" alt="The right end of the bar in dark and light mode" width="560"></p>

The bar stays quiet until something needs you. On the left are the start button and your workspaces, which can be named. Hover a workspace to see a live picture of it. The right end is a single track with the clock and status marks that appear only when they matter: app tray icons, media, battery, chat messages, backup, a waiting system update and the light/dark/auto switch.

### The control panel is the launcher

Super+Space opens a single search pill floating over a softly veiled desktop, with nothing else on screen until you type. As you type, one ranked list appears underneath with apps, open windows, commands, settings and pages, learning what you launch most. Settings that are a switch or a choice, such as "no sleep" or "night light", change right in the list without opening anything. Prefixes turn the same pill into a calculator, a drop-down command line or a shortcut to the shell's pages, and Tab switches the results to a wide deck of live windows. The pages cover network (`:wifi`), audio (`:audio`), Bluetooth (`:bt`), displays (`:disp`), clipboard history (`:clip`), notifications (`:notif`), power (`:power`) and now playing (`:media`).

<p align="center"><img src="docs/screenshots/panel.webp" alt="Typing dark shows the mode, accent and contrast controls in place, half in dark mode and half in light mode" width="100%"></p>

| Type | Get |
|---|---|
| Plain words | One ranked list of apps, open windows, commands, settings and pages; switches and choices change in place |
| `=` | Calculator with units and currencies; Enter copies the result |
| `>` | Drops a command line from the top of the screen; Enter runs the command, Ctrl+Enter runs it and streams the output there |
| `:` | Opens a page by name, or lists every page when typed on its own |
| Tab | Turns the results into a wide deck of live windows; Enter flies the chosen one to its real place on the screen |

<table>
  <tr>
    <td width="33%"><img src="docs/screenshots/audio.webp" alt="Audio: outputs, per-app volume and inputs"></td>
    <td width="33%"><img src="docs/screenshots/bluetooth.webp" alt="Bluetooth: pairing in place"></td>
    <td width="34%"><img src="docs/screenshots/calc.webp" alt="The calculator"><br><br><img src="docs/screenshots/power.webp" alt="Power: battery, draw, health and profile"></td>
  </tr>
</table>

- **Network**: Wi-Fi with signal, security and band, saved networks, VPNs, Tailscale with an exit node, and airplane mode.
- **Audio**: the output picker, Bluetooth headset profiles, per-app volume, the microphone and a level test.
- **Bluetooth**: connect, forget and pair in place, with the pairing code shown on the card.
- **Power**: charge, draw, battery health, the charge limit and the power profile.

### Super+Tab and the key sheet

<p align="center"><img src="docs/screenshots/switcher.webp" alt="The Super+Tab switcher with live workspace pictures" width="100%"></p>

Super+Tab (`posture jump`) lays out every workspace as a live picture and grows the one you pick to full size. You can also pin a workspace (`posture pin`) as a small live view in the corner of another. No guessing which workspace holds the terminal you left running.

Hold Super to pull up a sheet of every active key binding. It is generated from the sway config that is loaded right now, so it never drifts out of date.

<p align="center"><img src="docs/screenshots/keybinds.webp" alt="The key binding sheet" width="100%"></p>

### Notifications that know when to wait

<table>
  <tr>
    <td width="58%"><img src="docs/screenshots/notifications.webp" alt="Grouped notifications, one of them urgent"></td>
    <td>
      Notifications group by app and wait in a notification centre until you want them. Quiet hours hold them at night, and Posture holds them on its own while you share your screen, mirror an output or run something full screen. When you are back, one card tells you what arrived.<br><br>
      Volume and brightness keys raise a small on-screen card, and Caps Lock briefly confirms what it did.<br><br>
      <img src="docs/screenshots/osd.webp" alt="The Caps Lock card above the bar">
    </td>
  </tr>
</table>

### Lock screen, face unlock and polkit

<p align="center"><img src="docs/screenshots/lock.webp" alt="The lock screen, half in dark mode and half in light mode" width="100%"></p>

The lock screen leaves your wallpaper untouched, setting the clock directly on it over a soft shade that darkens only what sits behind it. Password, fingerprint and face unlock run at the same time, and whichever finishes first unlocks the session. The lock cross-fades in from the desktop and out again when you return. At login, the greeter uses the same card.

<table>
  <tr>
    <td width="40%"><img src="docs/screenshots/lock-face.webp" alt="Face unlock looking for you"></td>
    <td><img src="docs/screenshots/polkit.webp" alt="The polkit authentication card"><br><br>The polkit agent asks for administrator rights on the same authentication card, with the fingerprint reader as an alternative to the password.</td>
  </tr>
</table>

### Screenshots and recording

One selector handles regions, windows, whole screens, a colour picker and screen recording. It opens in screenshot mode, and pressing Tab (or using the switch at the top) turns the same drag into a recording of that region, which you stop with the screenshot key or the red glyph in the bar. Pressing the key while a selector is already open does nothing, so selectors never stack. Before you save or copy, the annotation editor lets you crop, draw arrows, boxes and highlights, and pixelate what should not be shared.

### Settings, inside the shell

<p align="center"><img src="docs/screenshots/glass.webp" alt="The Glass settings tab, half in dark mode and half in light mode" width="100%"></p>

Settings opens in place of the control panel, over whatever you are doing. Its ten tabs (Appearance, Glass, Idle & Lock, Bar, Input, Alerts, Launcher, Displays, System and Quality) are all searchable straight from the launcher. Nix supplies the defaults, and `posture settings get|set` reads or changes any value from a script or a key binding.

- **Glass** tunes the material with presets, clarity, frost and bevel controls, calibrated so one tuning means the same thing in dark and light mode.
- **Displays** arranges your screens on live pictures of them, and names them by what they are.
- **Quality** lists your problem reports and crashes. Super+Alt+Print saves a report with a screenshot and the recent log, and a crash saves one by itself. They stay on your computer and nothing is sent; copy a report's path to have an agent on your machine look at it.

### Displays and extra screens

<p align="center"><img src="docs/screenshots/displays.webp" alt="The Displays settings tab, with a live picture of the screen" width="100%"></p>

In Settings, Displays saves your output layouts as profiles and applies the matching one by itself when its screens connect. You can also add an extra screen that is not a monitor. It can be a virtual output shown on a VNC viewer such as a tablet, or a screen cast to a TV or Nest Hub on the network. Because others may see it, nothing of the shell appears there unless you switch it on.

<sub>Every picture here is made by `dev/readme-shots.sh`, which runs Posture under an offscreen Poise at scale 2 over a generated gradient (the Super+Tab one under SwayFX). Devices, networks and notifications are invented test data.</sub>

## Why one program

Most of what Posture does can be assembled from separate tools. What one program adds is agreement: everything on screen comes from the same numbers at the same moment.

- **One theme, one answer.** The panel resolves the theme (dark or light by the sun, accent, contrast and wallpaper hues) and publishes it once, so the lock screen, polkit agent and compositor glass always agree. Automatic mode waits for lock, idle or ten minutes with nothing open, then fades the shell and your apps together.
- **The look is generated.** Colour scales are computed in OKLCH from a few inputs and emitted as CSS tokens. Components use semantic tokens only, and a lint test enforces it.
- **Contrast is proven.** Every text colour is checked with APCA against a model of the compositor's glass shader over white, grey and black backdrops across every input combination. The same model holds dark and light mode close in how much backdrop colour comes through.
- **Motion has meaning.** Seven durations (state, expand, enter, exit, move, travel and page) each cover one kind of change. One setting and reduced motion scale all of them together.
- **Smoothness is measured.** `dev/frame-bench.sh --gate` times every frame of the panel and notifications in a nested session. `dev/gate.sh` runs it before an install, and a build that drops frames fails.
- **The shell records its own bugs.** A crash leaves a folder with its backtrace and log, and the same crash again is counted instead of repeated. A manual report adds a screenshot. All of it stays on your computer.

The rules behind this are in [docs/design-system.md](docs/design-system.md).

## Get started

### Requirements

- **Compositor**: [Poise](https://github.com/meros/poise) (early, tested on one laptop) or SwayFX with patches (to SwayFX and scenefx, not published yet) for liquid glass, the fill key, workspace transitions and the lock screen's cross-fade. Plain sway or another sway-compatible window manager runs the shell without those effects.
- **Libraries**: GTK 4.14 or newer, gtk4-layer-shell, gtk4-session-lock, PAM, PipeWire with its PulseAudio server, NetworkManager, BlueZ, UPower and logind.
- **Optional**: [elephant](https://github.com/abenz1267/elephant) for more launcher results (commands, clipboard, files, unit conversion), fprintd for fingerprint unlock, an IR camera with a `howdy-verify <user>` helper for face unlock, and `gh`, `jq` and the [Claude Code](https://claude.com/claude-code) CLI for issue reports and auto-fix.

### The lock screen's password

The lock screen checks the password with a PAM service named `posture-lock`, which your system has to define. Without it no password could unlock the screen, so Posture refuses to lock: it says so in a notification when the session starts and at every lock, and `posture lock` ends with exit code 3. On NixOS:

```nix
security.pam.services.posture-lock = { };
```

On other systems, create `/etc/pam.d/posture-lock`. Most have a stack to include: `auth include system-auth` on Arch and Fedora, `@include common-auth` on Debian. Then run `posture lock --check`.

### Build

With Nix:

```sh
nix build github:meros/posture   # the package, in ./result
nix develop                      # in a clone: the toolchain and the libraries
```

The flake also has an overlay, `overlays.default`, that adds `pkgs.posture`.

With Cargo, inside `nix develop` or with the libraries above installed:

```sh
cargo build --release
```

### Run

`posture` with no arguments starts the shell: bar, panel, notifications and OSD. Run it as a systemd user service in a Poise or sway session, and bind keys to the rest:

```
bindsym Mod4+space nop posture toggle
bindsym --no-repeat Mod4+Tab exec posture jump step
bindsym Print exec posture screenshot region
```

| Command | What it does |
|---|---|
| `posture launcher` | open the launcher |
| `posture jump` | the Super+Tab switcher |
| `posture share` | the chooser for screen sharing, run by xdg-desktop-portal-wlr ([docs/SHARING.md](docs/SHARING.md)) |
| `posture screenshot [region\|window\|screen\|pick\|record]` | take a screenshot or a recording |
| `posture pin` | pin the current workspace as a live picture |
| `posture osd …` | volume and brightness keys, with the on-screen display |
| `posture lock` / `idle` / `greet` | the lock screen, the idle manager, the greeter |
| `posture lock --check` | whether a password could unlock the screen here: exit code 0, or 3 and the reason. It locks nothing and needs no display |
| `posture polkit-agent` | the polkit authentication agent |
| `posture settings get\|set …` | read and change settings from a script or a key binding |
| `posture report [region\|window\|screen]` | a screenshot and a description, saved on this computer ([docs/QUALITY.md](docs/QUALITY.md)) |
| `posture cast list` | the Cast devices on the network (TVs, Nest Hubs, speakers), from avahi |
| `posture crash-report` | what systemd runs when the service fails: a crash report, saved on this computer |

## Documentation

| Document | Covers |
|---|---|
| [docs/design-system.md](docs/design-system.md) | How anything on screen is built: tokens, glass, contrast, components |
| [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) | The render harness, the checks and the crate layout |
| [docs/QUALITY.md](docs/QUALITY.md) | Problem reports and crash reports |
| [docs/ROADMAP.md](docs/ROADMAP.md) | What is in progress, what is next, and what was rejected and why |
| [docs/prior-art](docs/prior-art/README.md) | A databank of 332 entries on what desktop shells got right and wrong |

[docs/README.md](docs/README.md) indexes the rest.

## The name

Posture was called swaypplet until December 2026. On first start, it copies your settings over by itself and leaves the old files in place.

## License

[MIT](LICENSE)
