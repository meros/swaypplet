# Posture

Posture is a desktop shell for sway-compatible Wayland compositors that gives you a bar, launcher,
notifications, lock screen and settings in one Rust and GTK 4 program.

[Install](#install) · [Features](#features) · [Limitations](#limitations) · [Roadmap](#roadmap) ·
[Documentation](#documentation)

![Network page over two terminals, wiping between dark and light](docs/screenshots/hero.webp)

When you put together a tiling desktop, you often combine a bar, a launcher, a notification daemon,
a locker, a night light and an output profile tool, each with its own configuration and look.
Posture brings those parts into one program with a single settings store and colour set, so a theme
change reaches all of them at the same time.

Posture is made as a pair with the [Poise](https://github.com/meros/poise) compositor. Poise places
your windows and draws glass behind Posture's cards, and each program works without the other. On
GitHub, [a test on main](nix/pair-test.nix) installs and uses them together in a NixOS virtual
machine, covering login, launcher, lock, password dialog, screen sharing, and log out. Posture is an
early version (0.1.0), and [Limitations](#limitations) lists what is tested and what is not
supported yet.

## Features

### On the desktop

- **Launcher and control panel.** `Super+Space` or `Super+D` opens one search field that lists your
  apps, open windows, commands, settings and pages together. You can change a switch or choice
  setting directly in the list. `=` calculates, `>` runs a command and `:` opens a page for
  network, audio, Bluetooth, displays, clipboard history, notifications, power or media.

![Typing "dark" shows mode, accent and contrast controls in the list, half dark and half light](docs/screenshots/panel.webp)

- **Bar.** The bar shows your workspaces with live previews on hover, along with the app tray,
  media, battery and clock.
- **Notifications.** Notifications are grouped by app and collected in a notification centre, and
  you can set quiet hours. Posture holds notifications while you share or mirror your screen or run
  a full-screen app, then shows one card afterwards to tell you what arrived. Urgent notifications
  always show.
- **Window switcher.** `Super+Tab` goes back through the workspaces you came from, shown as
  pictures; on Poise they are live. You can also pin a workspace as a small live view in a corner
  of the screen.

<img src="docs/screenshots/notifications.webp" alt="Grouped notifications, one urgent" width="480">

### Session and tools

- **Lock screen.** Password and fingerprint unlock work side by side, and the password dialog
  (polkit agent) uses the same card. Before locking, Posture checks that the
  `posture-lock` PAM service exists. If missing, Posture does not lock and says why in a
  notification. It does not test your password or PAM setup.
- **Screenshots and recording.** You can capture a region, a window, a screen or a colour, and you
  can mark up or pixelate an image before you share it. A chooser with live pictures lets you pick
  what to share in a call.
- **Light and dark.** The theme can follow the sun or stay on a fixed choice, and apps that follow
  the desktop colour scheme change too. Posture also includes a night light.
- **Settings.** Settings live inside the shell, are searchable from the launcher and apply at once.
  You can use `posture settings get|set` from scripts. Posture saves display layouts as profiles
  and applies them when your screens connect.
- **Reports stay local.** Problem and crash reports are saved on your computer; nothing is sent.

![Lock screen, half dark and half light](docs/screenshots/lock.webp)

See the tour in [docs/TOUR.md](docs/TOUR.md) for more pictures.

## Compositors

| Compositor | Support |
| --- | --- |
| [Poise](https://github.com/meros/poise) | Everything, with glass and transitions drawn by the compositor. Posture sets the glass up by itself. |
| sway | Tested: the bar, notifications, settings, the launcher, the switcher, the key sheet, screenshots, the lock screen and the password dialog. Not tested yet: sound and brightness keys, and screen sharing. No glass, blur or workspace transitions. Cards are plain and opaque. |
| SwayFX | Not tested. No glass. Cards are plain and opaque. |
| Other compositors with sway's IPC | Support matches sway where the needed Wayland protocols exist, but it is not tested. |

Hyprland, niri, GNOME and KDE are not supported.

## Limitations

- Posture is an early version (0.1.0). Tested on NixOS with Intel graphics, partly in virtual
  machines. AMD and NVIDIA are not tested yet.
- Other distributions are not supported: the lock screen from Nix does not work with their PAM.
- Only compositors with sway's IPC are supported, and glass and transitions need Poise (see
  [Compositors](#compositors)).
- Fingerprint unlock needs `fprintd`. Face unlock needs a camera service that is not published yet.
  The walk-away lock needs a laptop with a presence sensor and is off until turned on. Settings
  show face unlock and the walk-away lock only on a computer that has the part.
- After the screen dims when idle, the brightness comes back at 100%, not at the level before.
- Results for files, web search, commands on `PATH` and unit conversion come from the optional
  program [elephant](https://github.com/abenz1267/elephant).
- Clipboard history holds text only, and it is gone after a restart on purpose: it is never written
  to disk.
- The login screen and switching users are in the code, but not supported yet.
- Posture has no translations, so the interface is in English.
- Posture has no plugins.
- It takes about 1.2 GB in the Nix store, and Nix builds it on your computer; there is no binary
  cache.

## Install

Only NixOS is supported. Posture installs with a NixOS module, on `nixos-unstable` with flakes.

```nix
{
  inputs.posture.url = "github:meros/posture";

  # in the modules of your system:
  #   posture.nixosModules.default
  #   { programs.sway.enable = true; programs.posture.enable = true; }
}
```

Use Poise's module in place of sway's if you want Poise. Then run `sudo nixos-rebuild switch`, log
out and log in again.

The module starts the shell, the idle manager and the password dialog, and sets up the lock
screen's password, sound, battery, fonts and screen sharing. It does not turn on NetworkManager
(network page) or BlueZ (Bluetooth page). `posture lock --check` checks if the
`posture-lock` PAM service exists without locking. It does not test your password or PAM setup.

[docs/INSTALL.md](docs/INSTALL.md) has the full steps, what to turn off in a sway config of your
own, and the way back.

### Keys

The NixOS module installs Posture's keys for sway and Poise; sway's default and Poise's built-in
configs read them.

| Key | What it does |
| --- | --- |
| `Super+Space`, `Super+D` | Launcher and control panel |
| `Super+Tab` | Back through workspaces |
| `Super+F1` | Show every key that works |
| Volume, mute, brightness | Volume and brightness |
| `Print` | Screenshot (drag a region, or `Enter` for the whole screen) |
| `Super+Ctrl+L` | Lock |
| `Super+Shift+E` | Log out, after a question |

If you use your own config, add `include /etc/sway/config.d/*` for sway or
`include /etc/poise/config.d/*.conf` for Poise. Put it above your own keys, since the last binding
counts.

Full table: [docs/INSTALL.md](docs/INSTALL.md#keys).

## Roadmap

- **Now:** Installation and first run on other people's computers.
- **Next:** Things that live in two places moving between them instead of fading. An emoji and
  character picker that types into the focused window.
- **Later:** A version of the look without glass for reduced transparency and power saving.
  Colours exported to terminals and other apps.

You can read the full roadmap in [docs/ROADMAP.md](docs/ROADMAP.md).

## Documentation

| Page | What it answers |
| --- | --- |
| [docs/INSTALL.md](docs/INSTALL.md) | Installing, updating, going back, and what to do when something is wrong |
| [docs/TOUR.md](docs/TOUR.md) | More pictures: audio, Bluetooth, power, settings and more |
| [docs/COMMANDS.md](docs/COMMANDS.md) | What each `posture` command does |
| [docs/SETTINGS.md](docs/SETTINGS.md) | How to change Posture's settings in the shell or from scripts |
| [docs/LAUNCHER.md](docs/LAUNCHER.md) | How to use the launcher and its search prefixes |
| [docs/SHARING.md](docs/SHARING.md) | How to choose what to share in a call |
| [docs/QUALITY.md](docs/QUALITY.md) | How local problem and crash reports work |
| [docs/README.md](docs/README.md) | Where to find all documentation pages |

If you are working on the code, read [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) and
[docs/design-system.md](docs/design-system.md). GitHub checks every pull request.

## Support and licence

Report security problems through "Report a vulnerability" at
[github.com/meros/posture/security](https://github.com/meros/posture/security).

Much of the code is written with AI.

Posture was called swaypplet until December 2026, and it copies old settings over at the first
start.

Posture is available under the MIT licence ([LICENSE](LICENSE)).
