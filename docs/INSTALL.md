# Install Posture

For NixOS, with sway or [Poise](https://github.com/meros/poise). Posture is
early: tested on Intel graphics; AMD and NVIDIA are not tested yet. Keep your
old session in the login screen until you trust this one.

## What you need

- NixOS with flakes, on `nixos-unstable`.
- A compositor that speaks sway's IPC: Poise, sway or SwayFX. Not niri,
  Hyprland, GNOME or KDE.
- NetworkManager for the network page, and BlueZ for the Bluetooth page. The
  module turns on neither.

## Install

Add Posture to your flake and turn it on:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.posture.url = "github:meros/posture";

  outputs = { nixpkgs, posture, ... }: {
    nixosConfigurations.my-computer = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        posture.nixosModules.default
        {
          programs.sway.enable = true;      # or Poise's module
          programs.posture.enable = true;
        }
      ];
    };
  };
}
```

Then `sudo nixos-rebuild switch`, log out, and log in to sway again. The bar
is at the bottom of the screen.

The glass is Poise's: Posture asks the compositor for it and sets it up by
itself. On sway and SwayFX the cards are plain and opaque.

Do not give Posture your own nixpkgs with `follows` at first: it is built and
tested with the one in its lock file.

### If you have a sway config of your own

Posture starts with systemd's `graphical-session.target`. Sway's default
config reaches it through a folder that your own `~/.config/sway/config` may
not include. Add this line, if it is not there:

```
include /etc/sway/config.d/*
```

It brings Posture's keys too, see below. Of two lines for the same key, the
last one counts: put the `include` above your own keys to keep them. With
Poise, include `/etc/poise/config.d/*.conf` instead.

Home Manager's sway module starts the target by itself.

Turn off what Posture replaces. Two of a kind get in each other's way:

| You have | Do |
|---|---|
| A `bar { }` block, Waybar | Remove it |
| mako, dunst, swaync | Stop it. Only one program can show notifications |
| swayidle, swaylock from swayidle | Stop it, or turn off Posture's (below) |
| A polkit agent (`polkit-gnome`, `lxqt-policykit`) | Stop it. Only one can ask for the password |
| kanshi | Stop it, if you save display profiles in Posture |

To keep your own instead, turn off a part of Posture:

```nix
systemd.user.services.posture-idle.enable = false;          # dim, lock, suspend
systemd.user.services.posture-polkit-agent.enable = false;  # the password dialog
```

## Keys

`Super` is the key with the logo. `Super+F1` shows every key that works now,
your own too.

| Key | Does |
|---|---|
| `Super+Space`, `Super+D` | Launcher |
| `Super+Tab` | The workspace you came from; keep Super held and tap on to go further back |
| Volume, mute and brightness keys | What they say, also on the lock screen |
| `Print` | Screenshot: drag a region, or Enter for the whole screen |
| `Super+Ctrl+L` | Lock |
| `Super+Shift+E` | Log out, after a question |
| `Super+F1` | All keys; again to put them away |

They are lines in `/etc/sway/config.d/posture.conf`, for sway and SwayFX, and
in `/etc/poise/config.d/posture.conf`. Without NixOS, include
`share/posture/sway/posture.conf` from the package.

## What the module does

| Part | Why |
|---|---|
| `posture.service` | Bar, launcher, panel, notifications |
| `posture-idle.service` | Dims, locks, turns the screen off, suspends on battery. It also locks before every sleep |
| `posture-polkit-agent.service` | The password dialog for an administrator's rights |
| `posture-crash-report.service` | Saves a report of a crash on this computer. Nothing is sent |
| PAM service `posture-lock` | The lock screen's password |
| Fonts | The icons are characters of a Nerd Font |
| PipeWire, UPower, dconf, polkit | Sound, battery, the light and dark mode of apps, rights |
| The screen sharing chooser | [SHARING.md](SHARING.md) |

The services start only in a session with a sway-compatible compositor, so a
GNOME login on the same computer stays as it is.

## Check the lock before you need it

```sh
posture lock --check      # checks if posture-lock PAM service exists
loginctl lock-session     # locks
```

If the lock screen ever fails, switch to a text console with Ctrl+Alt+F3, log
in, and run `loginctl unlock-session` with the number of the session that
`loginctl` lists.

## Settings

Change settings in the shell. They are saved in `~/.config/posture/`. To set
the defaults for everybody on the computer:

```nix
programs.posture.settings = {
  idle.lock_after_s = 600;
  bar.clock_date = true;
};
```

`posture settings` prints every name with its value.

Settings show only what this computer has. On a laptop with a presence sensor
there is a switch "Lock when I walk away". It is off until you turn it on.
A fingerprint reader works on the lock screen when `services.fprintd.enable`
is on and your finger is enrolled (`fprintd-enroll`).

## Update

`nix flake update posture`, then rebuild. The running shell stays the old one
until you log in again, or until:

```sh
systemctl --user restart posture
```

## Go back

Remove `programs.posture.enable`, or choose the generation before in the boot
menu, and log in again. `rm -r ~/.config/posture ~/.local/state/posture`
removes your settings and the saved reports.

## When something is wrong

```sh
systemctl --user status posture posture-idle posture-polkit-agent
journalctl --user -b -t posture -t posture-idle -t posture-polkit-agent
```

- **Nothing starts.** `systemctl --user status graphical-session.target`
  says "inactive": your sway config does not start it, see above.
  `ConditionEnvironment=SWAYSOCK was not met` means the same.
- **Icons are empty boxes.** `fc-list | grep "Nerd Font"` finds nothing: the
  module is not on, or `fonts.fontconfig` is off.

## Without NixOS

Not supported yet: the lock screen from Nix does not work with another
distribution's PAM. To package Posture there, build it with Cargo and run
`dist/install.sh PREFIX`, which installs the user services and the short
commands. The system has to bring a PAM service `posture-lock`, polkit and the
fonts Ubuntu Sans Nerd Font, Ubuntu Sans and JetBrains Mono.

## Not supported

Face unlock needs a camera service that is not published yet. Settings show it
only where that service runs.

The login screen (`posture greet`), fingerprints there, and switching users
exist in the code, but nobody outside the project has read them. The module
does not turn them on.
