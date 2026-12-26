# Developing Posture

How to look at a change, what checks it, and where the code lives. The
names in the code are `posture` in lower case; `PSTR_` starts the harness's
own variables, `POSTURE_` the program's.

## Checks

| When | Command | What it says |
|---|---|---|
| After an edit | `dev/check.sh` | format, clippy and every test |
| With each push | `git push` | format, shell scripts and `Cargo.nix`, in seconds, and nothing for a document (`.githooks/pre-push`, on with `git config core.hooksPath .githooks`) |
| On a pull request | GitHub (`.github/workflows/checks.yml`) | the same, clippy, every test, and the leak soak when a crate changed |
| On `main` | GitHub, on the owner's own runner (`.github/workflows/main.yml`) | the Nix package, and the leak soak against it |
| Before an install or a release, and after a change to how something is drawn | `dev/gate.sh` | the leak soak, hidden buffers, live pictures and frame times. Needs a GPU and a calm computer, about five minutes |

`dev/check.sh` is for you, while you work: nothing waits for it, and GitHub answers for the pull request. `dev/changed.sh` decides what a change can break; a file it does not know counts as code. A push that can change a picture ends with a line that names `dev/gate.sh`: say in the pull request whether you ran it.

## Tools

- `dev/check.sh` is the one command to run after an edit: format, every test (the widget tests in a headless sway of their own) and clippy. It always takes the whole workspace, since cargo compiles only what an edit reaches. `cargo test -p <crate>` is slower: it picks other dependency features and compiles about sixty crates again.
- A new worktree's `target/` starts from the output of a worktree whose `dev/check.sh` passed (`dev/warm.sh`: the check saves it once for each new `main`, and the dev shell loads it). For that to be safe, no code may compile its worktree's path in: read `CARGO_MANIFEST_DIR` with `std::env::var` when the test runs. `crates/posture/tests/layering.rs` checks it.
- `dev/render.sh --mode <surface>` renders one surface in a nested headless sway and saves a PNG. `PSTR_COMPOSITOR=poise` renders under Poise, offscreen. `PSTR_LOOK=live` takes the look of the running session's sway config, `PSTR_BEFORE` opens windows behind the glass, and `PSTR_SCALE=2` renders at HiDPI. `dev/render-all.sh capture DIR` renders every surface in dark and light over two backdrops. All of it draws in software (llvmpipe), except `--mode jump` and `--mode share`, whose live window pictures exist only on the GPU; `PSTR_GPU=1` draws the rest there too.
- `dev/readme-shots.sh` makes every picture in the README, from invented data.
- `dev/frame-bench.sh` measures frame timing. `--gate` fails over the limits, and `dev/gate.sh` runs it.
- `dev/live-bench.sh` plays videos behind a pin and counts what the live pictures show and cost: pictures drawn, copied by the compositor, sent and painted, GPU and CPU time, at rest, at 30 and 60 a second, hidden, and with `--full` ten at once. `--compositor poise` runs it under Poise. `--gate`, which `dev/gate.sh` runs, fails when a picture is lost or work is done for nothing. The design is in [LIVE_PICTURES.md](LIVE_PICTURES.md).
- `nix flake check` builds the package and runs the leak soak against it in the build sandbox. `nix build .#checks.x86_64-linux.soak` runs that one.
- The harness never touches the running session: it starts its own compositor, its own cache and its own D-Bus session.

## Code layout

The code is a Cargo workspace of 44 crates. Nix builds each crate as its own derivation (`nix/package.nix`, from the generated `Cargo.nix`), so a rebuild compiles the crate you changed, the crates that use it and the binary. Everything else comes from the store.

| Layer | Crates | What they hold |
|---|---|---|
| Foundation | `base-core` | no GTK: spawning work, file watches, the observed-state cell, sway IPC, logind, the faced client, user names, naming rules, the logger and the panic hook |
| | `tokens` | the design tokens: colour scales, contrast, motion, the emitted CSS variables |
| | `model` | the settings schema and store, keyboard layouts, the wallpaper's parsing |
| | `base-gtk` | the base that needs a widget: surface opacity, the widget census, frame statistics, the Helm's handoff |
| | `ui` | the theme, layer-shell surfaces, motion, the glass material and the UI components |
| Services | `system` | the small services: power, battery, clipboard, inhibitors, tray, MPRIS, the workspace of a process, the wallpaper, the session actions; every `systemctl` and `systemd-run` |
| | `host` | what only some machines have: `nx` and its nixos-config, the Fyr daemon, the camera service for faces, the presence sensor, the sudo card and backup jobs. `Host::here()` says which this one has, and what draws them asks it first. `POSTURE_HOST=none` (or `nx,fyr`) renders as another machine |
| | `audio`, `devices`, `notifyd`, `displays`, `ambient` | sound; network, input and Bluetooth; the notification daemon; output management; night light and the wallpaper on battery |
| Features | `jump`, `screenshot`, `fp`, `switch-user`, `auth-card`, `lock`, `greet`, `idle`, `polkit`, `notifications`, `widgets` | Super+Tab and the key sheet; screenshots and reports; fingerprints; user switching; the card the lock screen and the greeter share; the lock screen; the greeter; the idle manager; the polkit agent; the popups; the panel's sections |
| Settings | `settings-kit`, `launcher`, `settings-<pane>` (ten), `settings` | the form helpers and the search index; the launcher, which searches it too; one crate per pane; the window that holds them |
| Surfaces | `bar`, `panel`, `osd`, `dmenu`, `share`, `label`, `app`, `posture` | the status bar, the panel, the OSD, the picker, the screen sharing chooser, workspace labels; the panel process; `main.rs` |

A crate depends only on crates in earlier rows, or earlier in its own row. The services other than `ambient` do not use the UI layer, so a change to the theme rebuilds none of them. After a change to a `Cargo.toml` or `Cargo.lock`, `dev/cargo-nix.sh` regenerates `Cargo.nix`; the pre-commit hook does it for you, and the Nix build stops with a message when it is stale.
