# Settings

Settings is a surface of its own (`crates/settings/src/window.rs`): a glass card
the height of the screen, a sidebar beside the chosen pane. It opens from
the Helm, which puts itself away first: the gear in the flight deck, `:set`
or a pane's prefix and Enter in the omnibox (a bare `:` lists every
prefix), a settings row the launcher found, Arrange displays on the Helm's
displays page, and the Night Light tile's chevron, which lands on the
night's warmth. Esc clears settings' search, then closes it; the Helm's key
closes it too. It wears the Helm's layer namespace, so it has the Helm's
glass, and the Glass pane changes the material of the card it sits on.

The Helm is for what is done now (a switch, a slider, a device, a shot);
settings is for what is configured once. Settings was deck page 10 of the
Helm until 2026-09: ten tab chips over a 420 px scroller, between the
ribbon and the deck.

The sidebar has search over every pane's rows (below), then the panes in two
groups, `crates/settings/src/`:

| pane | edits | sections of `~/.config/posture/settings.json` |
|---|---|---|
| **Settings** | | |
| Appearance | `output * bg` on the compositor; whether the theme takes its colours from it; how much the shell animates; when day and night are; the night light and its warmth | `wallpaper`, `look`, `daylight`, `night_light` |
| Glass | the liquid-glass material | `~/.config/posture/glass.json` |
| Idle & Lock | the idle manager's timers; the night window; walk-away lock; face unlock; what sudo and pkexec may ask for | `idle`, `elevate` |
| Bar | clock format, segments, OSD placement; pins and previews: size, corner | `bar`, `pins` |
| Input | keyboard layouts, layout switch, Caps Lock, key repeat; touchpad and mouse; key steps, volume boost; the connected devices | `input`, `keys` |
| Alerts | popup linger, corner and depth; quiet hours; quiet by context; what a screenshot becomes | `alerts`, `capture` |
| Launcher | which kinds of result a search lists; ranking by use, and forgetting it | `launcher` |
| Displays | where the outputs stand, and each one's mode, scale, rotation and adaptive sync; the profiles; the extra screen and what shows on it | `displays` (the profiles), `extra_screens` |
| **This machine** | | |
| System | nothing: it shows the machine's facts, and on a host deployed with nx which nixos-config commit it runs against origin/main; there it runs `nx apply` or `nx` on a press | none |
| Quality | nothing: the problem reports and crashes, to open, copy the path of or delete (docs/QUALITY.md) | none; `$XDG_STATE_HOME/posture/reports` |

One section has no pane: `devices`, the names a person gives devices with
Rename wherever a device is listed (network adapters, audio outputs and
inputs, displays, input devices). Keys say what kind of device and follow
the device, not its port: `net:<permanent MAC>`, `audio:<node.name>`,
`display:<make|model|serial>`, `input:<sway identifier>`
(`services/devices.rs`). Bluetooth names are BlueZ's own alias instead.
Like the wallpaper it has no system layer and is not in
`crates/model/data/settings-defaults.json`.

The Displays pane (`displays_pane.rs`) is the one that does not apply
live: a layout can turn the only screen dark. Its arithmetic is pure and
tested (`arrange.rs`): a dragged output lands flush against the nearest
edge of another, snaps its free edge to theirs, never overlaps and never
leaves one stranded, and the layout goes back against 0,0. The canvas
(`canvas.rs`) shows each output as a live picture of its screen (the
pins' GPU capture, of a whole output, only while on screen); a
carried tile follows the hand, the canvas zooms out to give it room on
every side, a dashed slot shows where it lands, and it glides there on
release. Apply sends the
draft through `services::displays::configure` (tested, then applied); a
layout that took is on trial for 15 s (`keep.rs`): Keep, or the layout from
before is sent back, and it is sent back at once when the page goes away
(settings closed, another pane), so disabling the output settings is on
from here reverts too. A hand layout is no profile; "Save as profile"
stores the layout on screen. The Helm's displays page applies a profile
that fits and lists what is connected; ordering, deleting and saving
profiles, and turning outputs on and off, are this pane's; deleting one asks
first (`ui::arm`). Both pages carry the same extra-screen rows
(`widgets::display::extra_screen_list`): a virtual output sent to a TV or a
VNC viewer, with Start and Stop. In the pane they head one "Extra screens"
group, above the six switches for what shows on it ("Bar on extra screens"
and the rest), and both lists drop their glyphs so they read in the pane's
label and control columns. A control that the Helm gets for the Displays
page goes in this pane too. Displays' Reset puts the system's profiles back
and turns the six switches off; it asks first, since saved profiles go.

The System pane (`crates/settings-system`) has no settings. It shows the
host, system, kernel, uptime, disks and memory. A machine deployed with nx
(`posture_host::Host`: NixOS, the `nx` command, and `nx-apply.service` or a
clone in `~/nixos`) also gets the build, what is new and the two actions;
any other has neither those groups nor their search entries and prefixes,
and runs no git for them. The same check hides the Bar pane's System update
row and every pane's "Copy as Nix", and a machine without `fyr.service` has
no Fyr row. The keys stay in the settings file either way. With nx it reads
what `nx status` prints, directly: the `configurationRevision` in each
generation's `sw/bin/nixos-version`, a staged generation as
`/nix/var/nix/profiles/system` differing from `/run/current-system`,
origin/main by `git ls-remote` (the local ref when the network does not
answer), and the posture each commit ships from its `flake.lock`; the
running posture is `POSTURE_REV`, which the flake sets at build time
(`system_info.rs`, pure and tested). It reads when shown, every 30 s while
it stays on screen and on Refresh, and holds no timer when hidden. Apply
now and Update run `nx apply` and `nx` in a transient user unit
(`systemd-run --user` as `posture-nx`, `posture_host::nx`), because
the switch restarts the panel; the log goes to
`$XDG_RUNTIME_DIR/posture/nx.log`, which a restarted panel reads back for
the result. Both are off while the screen is
locked or a switch runs.

`crates/model/data/settings-defaults.json` is every section at the binary's defaults,
generated from the structs by a test (`cargo test -- --ignored
write_settings_defaults`); `the_shipped_defaults_file_matches_the_structs`
fails when it is stale. The nixos repo's `cross-repo-guard.nix` checks
`theme/settings.nix` against it at eval, so a misspelled key there fails
`nx-check` rather than being dropped at runtime. A key that still reaches
the system layer is logged as an error and ignored; one in the user file is
a warning.

Every settings pane applies live and saves afterwards (800 ms after the last
edit). Every settings pane, Displays included, has one Reset at the head of
its footer, which puts the system default back and removes its sections from
the user file, and then an "Undo reset" beside it that puts back exactly the
sections the reset changed (`form::ResetButtons`). The undo stands until
anything in the settings changes again; a reset offers its way back rather
than asking first. Glass keeps its own Undo, over its whole tuning history.
The footer's status line says "System default: …" (what the default is) or
"Custom — saved to …" on every pane.

### Where text stands

Every pane sets its text on the same lines (`form.rs`, `15-settings.css`):

| line | from the group's edge | what stands on it |
|---|---|---|
| text line | `--space-4` | every word: the pane's title, group names, hints, row names, subtitles, notes, the footer; and buttons that stand at the left |
| fill line | `--space-2` | what fills the width: a canvas, a grid, a wide field; and the right end of every control |
| rail line | the 160 px gutter after the text line | every rail and text field, in an indented row too |
| value line | `--space-4`, from the right | every value that is text: a rail's number, a row's words |

| role | type and tone | made by |
|---|---|---|
| group name | overline, muted | `section_box`, `group_title` |
| hint, note that explains | caption, faint | `section_box`, `note(_, Faint)` |
| row name | body | the row helpers |
| subtitle, note that states | caption, muted | `subtitle`, `note(_, Muted)` |
| words as a value | body, muted | `words_label` |
| number beside a rail | caption, muted, mono | `value_label` |

A pane sets no inset of its own. Words put straight into a group come from
`form::note`, and anything else that starts where words do goes through
`form::text_line`. `words_start_on_one_line_and_values_end_on_one` measures
the lines.

A group says what it is for in a visible line under its name. A row keeps
its long hint in a tooltip and, where its name does not say enough, a few
plain words under the name (`form::subtitle`: "Screen off on battery", "A
shorter wait on battery"). Rows with a rail keep one gutter for the name and
its subtitle (`form::rail_label`), so every rail starts at one x. The words
are for anyone: no tool names (libinput, PipeWire), "the Helm" for the
Helm, and percentages written as 100%.

A row that means something only while a switch above it is on (the quiet
hours' From and Until, the quiet-by-context triggers, the night timers, the
night warmth) is indented one step under the switch and insensitive as a
whole while the switch is off (`form::dependent`, `form::set_live`).

A row the user file changes from the system's has its name in the accent,
with a tooltip saying so; a right-click on it writes the system's value back
for that row alone. The rows know their keys from the search index (each
`Entry` names the dotted keys it edits, `.keys(&["idle.lock_after_s"])`; a
test checks each is a setting), and the comparison is the effective value
against `Settings::default()`'s, so a file that repeats the system's value
marks nothing. Glass and Displays carry no keys.

## Two layers, one shape

```
binary defaults  <  /etc/posture/settings.json  <  ~/.config/posture/settings.json
(schema.rs)         (Nix: theme/settings.nix)        (the pane)
```

A section present in the user file replaces the system's section whole. A
section absent means "the system default", so the user file records what
was changed and a fresh account has no file. `store::system()` reads the
system file once per process; `Settings::load()` reads the user file;
`Settings::idle()` and its siblings resolve the section in force.
`schema.rs` holds the types and what can be done to a `Settings` in memory;
`store.rs` holds the files, the layers and the panel's live copy. A pane
edits through `store::edit::<Section>` and `store::reset::<Section>`, so
"back at the default means no override" is written once. The default there
is the system's: where it differs from the binary's, choosing the binary's
value is an override.

A choice is never dropped by accident. The file is replaced whole, through a
rename. A user file that is there and cannot be read or parsed is not the
same as none: the panel keeps what it has, `posture settings set` and
`reset` refuse, and a save first moves the file to
`settings.json.unreadable`.

The wallpaper's system default is not in either file: it is the sway
config's own `bg` line, read back over IPC (`wallpaper::system_default`).

Glass keeps its own file because it is an override of a *material* Nix
ships, with a Nix export; see `glass.rs`.

## The CLI

`posture settings` edits the same user file from a keybind or a script.
Every reader follows the file on its own, so nothing is signalled.

```
posture settings                       the settings in force, as JSON
posture settings get idle.lock_after_s
posture settings set bar.osd_in_bar true
posture settings set wallpaper.path ~/Pictures/wallpapers/pluto-4k.jpg
posture settings reset [section]
posture settings nix idle              the section as theme/settings.nix holds it
posture settings apply                 re-apply the saved wallpaper
```

`set` takes the section from what is in force, so a first `set` on a fresh
account does not zero the other fields. A wrong key or a wrong type is an
error and nothing changes. `apply` is what sway.nix runs from `exec_always`,
so a `swaymsg reload` no longer loses the pick. "Copy as Nix" on the Idle
and Bar tabs is `nix <section>` into the clipboard.

## How an edit reaches its reader

- **Bar** rows are read in this process. `store::update` publishes through
  `store::observe`, so the clock (`bar/clock.rs`), the board (`bar/mod.rs`)
  and the OSD route (`app.rs`) follow at once. The panel also stats the
  file once a second (`store::watch`), so a CLI or hand edit lands in the
  live copy without a restart.
- **Look**: the wallpaper is one `output * bg` command over sway IPC;
  motion is read per animation (`anim::duration`), in every process that
  animates, which is why `lock::run` and `bar::run` call `store::init` too.
- **Apps follow** (`look.apps_follow`, on by default): the panel publishes
  the inputs on screen to the GNOME settings the desktop portal serves
  (`crates/ui/src/theme/apps.rs`): the mode as `color-scheme`, the accent as the
  nearest GNOME `accent-color` (by hue, tint included; slate when grey),
  contrast as `high-contrast`, motion off as `enable-animations` false and
  `reduced-motion` true, and `gtk-theme` between `adw-gtk3` and
  `adw-gtk3-dark` (or `Adwaita` and `Adwaita-dark`) for GTK3. It publishes
  from `theme::changed`, so a sun switch that waits for nobody to be looking
  moves the apps in the same step, at startup, and on every settings
  change. A worker thread reads each key and writes only what differs,
  through GSettings, or `dconf write` when the schemas are missing. Off, the
  keys stay as they were. Home-manager's `dconf.settings` writes the same
  keys on every activation, so the nixos side must not set them.
- **Tint** (`look.tint`, off | accents | full) is a token input
  (docs/design-system.md §2.2). The one part of it that is not a setting,
  the wallpaper's hue, is sampled by the panel alone
  (`crates/ui/src/theme/wallpaper.rs`) into
  `$XDG_CACHE_HOME/posture/wallpaper-source`; every process reads that
  one line in `theme::inputs`, and the long-lived ones follow it on
  `theme::watch`'s tick. A bare file read, so the lock screen's startup
  never pays for a 100 ms JPEG decode. The watching process also puts the
  tokens on sway's `client.*` window borders (`crates/ui/src/theme/sway.rs`), so they
  follow the mode and the tint.
- **Display profiles** (`displays`: `profiles`, a list; each has a `name`
  and `outputs`, each output a `match` of `name`, `make`, `model`,
  `serial` as globs, and optionally `enabled`, `mode` `[w, h, mHz]`,
  `position` `[x, y]`, `scale`, `transform` in sway's spelling, and
  `adaptive_sync`; and optionally `extra_screen`, the extra screen's
  `mode`, `position`, `scale` and `transform` under that profile, with no
  `match`) are read in this process by `services::displays`, which
  replaces kanshi over `zwlr_output_manager_v1`. A profile matches when its
  outputs claim every connected output, each a different one; the most
  specific match wins (an exact serial over make and model over a
  connector), the earlier of equals; the profile on screen stays while it
  still matches. It matches again only when the set of connected outputs
  changes, when the profiles change, and after `swaymsg reload`. Every
  configuration is tested before it is applied; one the compositor refuses
  leaves the outputs as they were and posts a notification. An output no
  profile names and the compositor left at scale 1 gets a scale from its
  density (about 110 px per logical inch, in quarter steps). The extra
  screen is never matched, so a cast that starts or stops leaves the
  profile alone; the Displays tab arranges it like a screen (no Enabled,
  no adaptive sync), "Save as profile" keeps its layout when one is on
  (and keeps the profile's old one when none is), the layout goes with the
  profile when it is shown, and a new cast makes its extra screen there
  (`displays::extra_layout`). The section is
  replaced whole by the user's copy, so the first "Save current layout"
  copies the Nix profiles into the user file, and later Nix edits do not
  reach that account until Reset. From the command line,
  `posture settings set displays.profiles '<json list>'`.
- **Night light** (`night_light`: `enabled`, `schedule` sun | always,
  `night_k` 1700–6500) is read in this process by `services::gamma`, which
  holds the compositor's gamma tables over `zwlr_gamma_control_v1` in place
  of gammastep. `store::observe` retargets it: a change ramps over a second.
  With `schedule: sun` ("At night") it asks `theme::sun::daylight_now`
  once a minute, the same day and night the automatic mode uses, and warms
  linearly in mired from +3° (day, 6500 K, no control held at all) to −6°
  (the end of civil twilight, `night_k`).
- **Day and night** (`daylight`: `fixed_times`, `day_from_h`/`_m`,
  `night_from_h`/`_m`, `latitude`, `longitude`,
  `sunrise_offset_m`, `sunset_offset_m`) is when the automatic mode and the
  night light switch. `theme::sun::daylight_now` turns it into one number,
  a sun elevation in degrees, so both keep their bands: the sun's own at
  the `latitude`/`longitude` picked on the group's map (computed in UTC;
  the time zone only formats the clock times the group shows; `null`
  until a place is picked, and then the mode stays dark and the night
  light off),
  taken that many minutes earlier or later while it rises or sets, or, with
  `fixed_times`, an elevation drawn from the clock that is exactly +3° at
  the day's start and −3° at the night's, moving 9° per half hour. The mode
  switches on the minute; the night light fades over the half hour around
  it. The Look pane's group shows the day's resulting switch times
  (`theme::sun::switches_today`). The panel's Night Light tile and the display
  section's warmth slider edit this section too.
- **Extra screens** (`extra_screens`: `bar`, `workspace_names`, `osd`,
  `key_sheet`, `pins`, `notifications`, all default off) say what of the
  shell shows on an extra screen, a virtual output made for a TV or a VNC
  viewer (`services::cast`); the Displays pane's "Extra screens" group.
  The rules are `shell::extra`'s. A surface built per output (the bar, the
  workspace names, the OSD card, the key sheet) is not built on an extra
  screen while its switch is off; `PerMonitor` reconciles on every
  settings change and every monitor change, so a switch flipped while an
  extra screen runs adds or drops it at once. A surface placed on the
  focused output (pins, notification popups) goes, while its switch is off
  and the focus is on an extra screen, to the screen it last used, else the
  built-in panel, else the first screen; nothing is held back. A session of
  only virtual outputs has no extra screen. `alerts.on_extra_screens`, the
  first of these switches, is moved here when a file is read
  (`schema::migrate`). In the nested harness every output is headless;
  `POSTURE_SCREENS=HEADLESS-1,HEADLESS-2` counts those as screens, so a
  further one is an extra screen.
- **Alerts**: a popup reads linger, corner and depth as it is created and
  keeps them (`notifications/stack.rs`), and whether it may land on an
  extra screen from `extra_screens.notifications` (below); quiet hours is a 30 s tick plus an
  observer (`services/notifications/quiet.rs`), edge-triggered so a manual DND
  toggle inside the window stands. Quiet by context (`context_quiet`, the
  master switch, over `quiet_when_sharing`, `quiet_when_mirrored`,
  `quiet_when_fullscreen` and `quiet_in_calls`) is re-read on every
  `store::observe` by `services/notifications/context.rs`; turning a switch
  off mid-stretch ends the stretch and posts its count. The signals push:
  the sway snapshot (fullscreen on the focused output, overlapping outputs
  or wl-mirror), the PipeWire graph through `pw-dump --monitor`
  (`services/capture.rs`: a portal screen-cast stream, a running camera)
  and the sound server's recorders. Capture is read at the moment of the
  shot (`screenshot/deliver.rs`, `screenshot/mod.rs`).
- **Launcher** is read on every query (`launcher::sources`), so a switch
  applies to the next key typed. The ranking history is not a setting: it
  lives in `$XDG_STATE_HOME/posture/launcher-frecency.json`, and Forget
  history deletes it (docs/LAUNCHER.md).
- **Keys** are read per press by the OSD; the panel's volume rail takes
  the ceiling when it refreshes.
- **Input** (`input`: `layouts` as xkb codes, `se`, `us(dvorak)`;
  `layout_switch` and `caps` as xkb options, `grp:win_space_toggle`,
  `caps:escape`; `repeat_delay_ms`, `repeat_rate`; `touchpad_*` and
  `mouse_*` for tap, natural scrolling, speed −1 to 1, `accel_profile`
  adaptive | flat, dwt, `click_method` button_areas | clickfinger | none,
  `scroll_method` two_finger | edge | on_button_down | none) goes to sway
  as `input type:keyboard|touchpad|pointer …` commands
  (`services::input`), in the panel process. Every field is optional, and
  one left `null` is never sent, so the sway config's own `input` blocks
  stay in force for it: the section holds what was changed and nothing
  else. A store observer sends only the knobs that changed (each xkb
  command compiles a keymap); a knob that goes back to `null` costs a
  `swaymsg reload`, the one way to get the config's value back. A thread
  on the IPC socket re-applies the whole section after a device is added
  and after a reload. `layout_switch` and `caps` share sway's one
  `xkb_options` line, so either one set replaces a config `xkb_options`
  line whole. The tab shows the value the devices report (`get_inputs`,
  read when the panel opens) for a row that has no override; the layout
  picker lists xkeyboard-config's `rules/evdev.lst` (`settings/xkb.rs`;
  the package build names the file in `POSTURE_XKB_RULES`).
- **Wallpaper** is one `output * bg` command over sway IPC.
  `wallpaper::apply_saved` replays it at panel start, and
  `posture settings apply` from the config's `exec_always` replays it on
  reload.
- **Elevate** is read by the polkit agent (`posture polkit-agent`, a
  third process) per request: `polkit/mod.rs` calls `store::current()` on
  every `sudo` or `pkexec`, and `store::watch` keeps its live copy following
  the file. `face` is handed to pam_race as the answer to its `begin`, so
  the camera never opens when it is off; `terminal_card` declines the card
  for a terminal `sudo` (pam_race keeps the prompt); `cue` and
  `typing_abandons_face` are read when the camera reports.
- **Idle** is another process (`posture idle`) with no channel to the
  panel. It stats the user file once a second (`idle/mod.rs`,
  `SETTINGS_POLL`) and, when the mtime moves, reloads and hands the wayland
  thread new timeouts, which destroys its `ext_idle_notification` objects
  and creates them again (`idle/wayland.rs`). Zero on a timer is "never":
  no notification is created. The blank duration and the dim level are read
  at fire time and need no re-arm.
- **The night window** is a second, shorter set of the dim, lock and
  screen-off tiers for a time range (`Idle::resolve`). The same once-a-second
  check resolves it against the local clock, so an edit in the pane and the
  window opening arrive by one path and re-arm by one comparison; a boundary
  is at most `SETTINGS_POLL` late. Suspend is not in the window: it is
  battery-only, and cutting an overnight job short is worse than a late
  suspend. Crossing INTO the window while already idle past its shorter lock
  tier locks at once, which is `ext-idle-notify` being correct — the seat has
  been idle longer than the timeout being armed.

## Adding a setting

1. Add the field to the section struct in `schema.rs`, with a
   `#[serde(default …)]` so an older file still loads, and to the section's
   `Default`. Clamp it in the section's `sanitized` if a bad value is worse
   than ugly.
2. `cargo test -- --ignored write_settings_defaults` to regenerate
   `crates/model/data/settings-defaults.json`.
3. Add the same field, with the same default, to
   `users/modules/theme/settings.nix` in the nixos repo.
4. Add a row to the pane (`*_pane.rs`), using the helpers in `ui.rs` so it
   lines up with the rest.
5. Read it where it matters: through `store::current()` plus
   `store::observe` in the panel process, or through `cfg` in the idle
   loop.

6. Add the row to the pane's `SEARCH` table (see below), with the keys
   it edits (`.keys(&[…])`). `cargo test` fails until you do.

A setting earns a row when it is a matter of taste that a rebuild is too
slow a loop for. What is deliberately not here: the bar's position and
height (the stylesheet is built around bottom, 38 px), anything done now
rather than configured (the Helm's), and anything whose bad value is "gone"
rather than "ugly": no setting
may leave the machine unlocked or asleep unlocked, which is why the lock
switches only ever remove a way in or add a lock.

## Search

Every row is findable, from the launcher and from settings' own search, by
its title, a subtitle and the words people type for it: "dark" finds
Appearance › Appearance › Mode, "blur" Glass › Material › Frost, "screen
timeout" Idle & Lock › Idle timers › Screen off after. Activating a result
opens settings on that pane, centres the row in the pane and lights it for
a moment
(`ui::highlight`: the accent's tint, in and out at the state motion).
The Helm's Wi-Fi, Bluetooth and audio pages are results too
(`search::QUICK`); they open the Helm by their omnibox prefix.

The index is static, one table per pane beside the code that builds it:

```rust
// look_pane.rs
pub(super) const SEARCH: &[Entry] = &[
    //   group          row (gutter label)  subtitle                       keywords
    row("Appearance", "Mode", "Dark, light, or by the sun", &["dark", "dark mode", "theme"]).keys(&["look.mode"]),
    row("Wallpaper",  "",     "The image behind every output", &["background"]), // "" = the whole group
];
```

`search::TABLES` lists the tables by pane name. A new pane adds its `SEARCH`
there and its source to the test's `SOURCES`. The anchor is what the pane
already shows, the group's overline and the row's gutter label, so a pane
carries no ids: `SettingsSection::reveal` finds the `settings-group` whose
overline is the group (compared regardless of case: an overline is written
in capitals) and, inside it, the `settings-row-label` with the title (the
whole page when no group has that name, as on Displays, whose group is
named after the output; the marks never look outside their group). The tests in `search.rs` keep the table
and the pane in step without a display: every entry's group and title is a
string literal in the pane's source, every row label the pane builds
(`switch_row("…"`, `dropdown_row(`, `scale_row(`, `kind_row(`, `time_row(`,
a table's `label: "…"`) has an entry, and each synonym finds its row.

Matching is the launcher's local rule: every query word starts a word of
the entry. Title words weigh most, then keywords, then the pane and group,
then the subtitle; a whole-word match beats a prefix, and a query that is
the title or a keyword phrase gets a bonus. A query whose every word is a
whole word of a title or keyword names the setting, and its rows (at most
three) go above the apps and the page rows ("sudo" lists the sudo row
before the Idle & Lock pane); the rest (at most four) go below the apps. The table
is lowercased on the first query and kept; a closed launcher costs nothing.
The Launcher pane's "Pages and settings" switch turns the rows off.

## Trying it without a rebuild

- `POSTURE_PANEL_QUERY=:idle POSTURE_PANEL_ACTIVATE=900 dev/render.sh
  --mode panel --res 1440x900` opens settings on a pane, as Enter on a
  pane's prefix does; `POSTURE_SETTINGS_QUERY=dark` also types into its
  search, for the hits.
- `dev/render.sh --mode preview:settings.idle` renders one pane (`look`,
  `glass`, `idle`, `bar`, `input`, `alerts`, `launcher`, `displays`,
  `system`, `quality`). `settings.input` sends the saved `input` section to
  the nested compositor and lists its devices;
  `POSTURE_SYSTEM_FIXTURE=behind|staged|in-sync|applying` gives the System
  pane a canned state, and its buttons play a canned log instead of running
  nx; Quality lists `$XDG_STATE_HOME/posture/reports`, which the
  harness starts empty.
- `PSTR_SETTLE=4 POSTURE_PANEL_QUERY=dark dev/render.sh --mode launcher`
  shows the search results; `POSTURE_PANEL_ACTIVATE=1` also presses
  Enter, for the row lit on its pane (a larger number is the delay in
  milliseconds). The light holds 1.2 s and the harness's first shot comes
  a few seconds after it opens the panel, so add
  `POSTURE_HIGHLIGHT_HOLD_MS=10000` to catch it.
  `settings.displays` drives the nested compositor's outputs;
  `POSTURE_PREVIEW_DISPLAYS_APPLY=1` moves one and applies it after two
  seconds (the keep question, then the revert), `=leave` also hides the
  page three seconds later. `POSTURE_DEMO_DISPLAYS_DRAG=1` carries the
  first output's tile past the last through the canvas's own drag steps
  (a headless seat has no pointer), held `POSTURE_DEMO_DRAG_HOLD_MS`
  before the drop; `PSTR_STEPS='shot:/tmp/a.png | nop | shot:/tmp/b.png'`
  shoots it mid-way, e.g. with `--mode panel` and
  `POSTURE_PANEL_QUERY=:displays POSTURE_PANEL_ACTIVATE=900`.
- `POSTURE_SETTINGS_CONFIG=/path/to/defaults.json` points the system
  layer somewhere else, as `POSTURE_GLASS_CONFIG` does for glass.
- `journalctl -t posture-idle -f` shows the re-arm as
  `idle: settings changed — …` followed by `idle: watching N timeouts …`.
  A night-window boundary logs the same line with `night window open` or
  `night window closed` in place of `settings changed`.
