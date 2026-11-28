# The Helm: specification

The final design of the Helm, ready to build. It supersedes the round documents. Where this file and a round document disagree, this file wins.

Sources, in the order they were settled:
- [`requirements.md`](requirements.md): the census. Requirement ids (H-…) are cited throughout.
- [`round1-decisions.md`](round1-decisions.md) and [`cleanroom-rationale.md`](cleanroom-rationale.md): round 1 and the clean-room design.
- [`round2-critique.md`](round2-critique.md) and [`round2-decisions.md`](round2-decisions.md): round 2.
- [`feasibility.md`](feasibility.md): the design checked against the code.
- [`round3-decisions.md`](round3-decisions.md): R3-1 to R3-16, which override rounds 1 and 2.

Ids: `R1-n`, `R2-n` and `R3-n` are round decisions. `§n` without a file name is a section of this file.

---

## 1. Purpose and neighbours

- The Helm is the omnibox and the control card in one glass card (requirements §1).
- It is for what is done now. Settings is for what is configured once (H-P1).
- The bar displays; the Helm acts. The Helm shows no battery level, notification count or clock (H-P2).
- Settings and the Helm are never open together. Any door into the Helm puts settings away; opening settings closes the Helm (H-P3, H-N10).
- The search component is shared with the standalone launcher (560 wide) and dmenu. Rows, grammar and ranking are the same everywhere (H-P4).
- The notification centre is a page of the Helm. Popups are a separate surface (H-P5).
- One pointer door per page, plus its typed prefix. No two buttons open the same page (H-P6).

## 2. Surface, fit and sizing

### 2.1 Surface

- A layer-shell overlay on the focused output, pinned to it while open (H-S1, H-S3).
- Exclusive keyboard while open (H-S2).
- A click on the backdrop closes. It is a hit test, never a claiming gesture (H-S1, H-N8).
- Parked at startup and never unmapped, except the three instant hides of §7.4 (H-S6, R3-13).
- One glass layer. Dark tint 0.50, light tint 0.30 (requirements §3.1).
- Card: 800 wide, clamped to the output minus 32. Radius 18 (H-S5, R1-1).

### 2.2 The fixed stage

The card has **one height per output**. It does not change between the search page and any page, or while typing (R1-2, R2-5). It is fitted once per output size and never re-fitted while open (H-F3).

The fit measures the chrome around the list. No constant in the code stands for it (R3-2).

Inputs:
- `usable` = the surface height the compositor gives the Helm. On an output with the bar it is the output height minus the bar's exclusive zone, measured at **61** logical px (`crates/ui/src/shell/fit.rs`).
- `avail` = `usable − 24`. 24 is the fit's existing `CARD_BOTTOM_MARGIN`.
- `chrome` = the card's height with the results list at 0, measured.

Rule:
1. `cap` = 280 if `usable ≥ 950`, else 232 (R2-15).
2. `list = min(cap, avail − 16 − chrome)` with full pads.
3. If `list < 120`, switch to compact pads (§2.4), measure `chrome` again, and set `list = clamp(80, avail − 16 − chrome, cap)` (R2-5, R2-15).
4. `card = chrome + list`.
5. `top = min(max(16, min(⌊usable / 4⌋, ⌊0.4 × (usable − card)⌋)), max(0, avail − card))` (R2-15, H-S4).

16 is the fit's `CARD_SIDE_MARGIN`. It keeps a tight card off the top edge, and the last term keeps 24 above the bar.

### 2.3 Chrome, design values

The fit measures these at run time. They are listed so the table below can be checked.

| Part | Full | Compact |
|---|---|---|
| card padding, top and bottom | 12 + 12 | 8 + 8 |
| field | 40 | 40 |
| field to stage | 12 | 8 |
| stage to tiles | 12 | 8 |
| tiles, 2 rows | 112 (52 + 8 + 52) | 112 |
| band: levels and actions | 96 (8 + 40 + 8 + 40) | 96 |
| foot | 32 (8 + 24) | none |
| **chrome** | **328** | **280** |

- Narrow card (under 720 wide): the actions take two 32 px lines. The band is 120 and full chrome is 352.
- The Now-playing line (40 + 8) is taken from the list, never added to the card (§3.3).
- In compact, while the query is not empty, the band collapses and its 96 px go to the list (§3.8).

### 2.4 Per output

| Output | Usable | Avail | List | Card | Top | Card to bar |
|---|---|---|---|---|---|---|
| 2560 × 1440, scale 1 | 1379 | 1355 | 280 | 608 | 308 | 463 |
| 1920 × 1080, scale 1 | 1019 | 995 | 280 | 608 | 164 | 247 |
| 2880 × 1800 at scale 2 (1440 × 900 logical) | 839 | 815 | 232 | 560 | 111 | 168 |
| 600 × 900 window (narrow) | 839 | 815 | 232 | 584 | 102 | 153 |
| 1200 × 480 | 419 | 395 | 99 compact (195 while typing) | 379 | 16 | 24 |

- 1200 × 480: full pads would leave a list of 51, so the card goes compact.
- The shortest output the Helm must work on is about 450 (H-F1). There `list` clamps at 80, the card is 360 and `top` is 5.
- All sizes are logical px. Scale 2 needs no conversion (H-F4).

Compact (H-F2, R2-5):
- Pads trim to 8.
- The foot and the Now-playing line are hidden.
- At rest every control is on screen: the deck owns the stage.
- While typing, the results own it: the band collapses.

Narrow, under 720 (R2-15, R3-9):
- Each tile's chevron cell is 28 instead of 34.
- The tile status ellipsizes to its allocation.
- The actions take two lines. Nothing becomes an icon.
- Sliders give way first, to a 44 px floor (H-F1).
- Status lines drop "Off · " when it would cut the time ("From 22:00").

Compact and narrow are set as widget properties, not CSS classes, because a class reaches `measure` a frame late (`fit.rs`).

## 3. Anatomy at rest

From top to bottom: field, results list, Now-playing line (only when latched), tiles 3 × 2, band (levels, then actions), foot.

The search field is the one primary. Everything else is secondary in size, weight or tone, never in colour (requirements §3.2).

### 3.1 Field

- Height 40 (`--row-height`), fill `--fill-1`, radius 10.
- Query: **18/400**, `--type-title` at `--w-regular` (R3-1, R2-1). Placeholder "Search apps, windows and settings" at `--fg-faint`.
- Focus ring: 1.5 px accent while focus is in the field.
- Ghost prefix: on a page opened by pointer or from outside, with an empty field, the placeholder shows the page's prefix (`:power`) in mono at `--fg-faint` (R2-13).
- There is no result counter or other end text in the field (R2-21).

### 3.2 Results list

- Two-line rows, name over subtitle, 48 px (R2-20). See §5.3 for every row kind.
- At rest: up to 6 frequent and recent apps, then all apps (requirements §5.1).
- The list is the only part that scrolls on the search page. It vexpands from a minimum of 80.

### 3.3 Now-playing line

- One row, 40 high, 8 above the tiles, taken from the list's height.
- A body (art 28, title over "artist · player", ›) that opens Now playing, and one 40 × 40 Play/Pause button. No Prev or Next: the bar has them (R2-11, H-P2).
- **Latched per open** (R3-10). It shows if and only if a player is Playing when the Helm opens. It stays for the whole open, even after its own Pause, and then shows Play.
- It reads `MprisService::snapshot()` on open. While open it subscribes to `connect_change` for the title and the glyph only.
- Hidden in compact.
- ↑ from the top tile row lands on it, then on the field.

### 3.4 Tiles

Six split tiles in a 3 × 2 grid, equal widths, gap 8, 52 high (R1-4, R1-5, owner Q3). Tile component unchanged: name 13/600 (`--type-body` at `--w-strong`), status 11 (`--type-caption`) at `--fg-muted` (R3-1).

| Position | Tile | Body | Chevron | Status source |
|---|---|---|---|---|
| 1, 1 | **Wi-Fi** | toggles the Wi-Fi radio | › Wi-Fi & network | network watch, gated on "Helm shown" (R3-11) |
| 1, 2 | **Bluetooth** | toggles the adapter | › Bluetooth | `BluetoothService`, always live (R3-11) |
| 1, 3 | **Night Light** | enables Night Light | ↗ settings at Night warmth | ambient gamma state |
| 2, 1 | **No Sleep** | toggles; on means until turned off | ⌄ durations fold | inhibitor state, follows other processes |
| 2, 2 | **No Lock** | toggles; on means until turned off | ⌄ durations fold | inhibitor state, follows other processes |
| 2, 3 | **Quiet** | toggles Quiet (formerly DND) | › Notifications | notification store, quiet hours, context quiet |

- The body toggles; the chevron opens. Never the other way round (requirements §6.1).
- Enter and Space both toggle a body (R2-12).
- Five states: off, on, working, failed, unavailable (R1-19). See §9.2.
- The status line says why it is on (§9.1).
- The focus ring draws on all four sides of each half (requirements §6.1).
- An open chevron shows `--fill-3`, an instant swap. It never shows an outline (R2-6).
- Wi-Fi tile while the Helm is hidden: no watch runs. For the 300 ms entrance it shows the last open's state (R3-11).

### 3.5 Levels

One row of two levels, 40 high, `--fill-1`, radius 10 each, gap 8 (R1-6).

| Level | Leading | Slider | Value | Trailing |
|---|---|---|---|---|
| Volume | speaker glyph button = mute | 0–100, or 0–150 with boost; warning fill above 100 | tabular "50 %" at label 12 muted | › Sound |
| Brightness | sun glyph, inert, `--fg-faint` | 1–100 | tabular "12 %" | › Displays |

- 8 px between the value and its chevron (R2-16).
- Sliders take only ← and →. ↑ and ↓ always move focus (R3-4).
- They stay in step with the page sliders and the OSD. A slider the pointer holds is never moved by an update (requirements §7).
- No backlight: the brightness slider and value give way to "No backlight" at label 12 muted; › still opens Displays.

### 3.6 Actions

One line, 40 high, **no fill strip** (R2-3). Quiet verbs: glyph 16 at `--fg-muted` plus label 12. Hover is the state overlay.

Left: **Screenshot**, **Pick colour**, **Record**, **Clipboard ›**. Right: **Settings ↗**, **Lock**, **Power ›**.

- The three shots stay separate actions (owner, round 2).
- Lock acts at once and hides instantly (§7.4).
- Suspend, Log out, Restart and Shut down live on the Power page (R1-7, owner Q1).
- Under 720: two lines, the left group then the right group (R2-15).

### 3.7 Foot

- 24 high, 8 above. Label 12 at `--fg-muted`; keycaps mono 11 on `--fill-2`.
- At rest: two hints, `:` pages and `Ctrl ↓` controls (R2-2).
- When focus or selection leaves the default, the hints follow it: up to four, from a fixed pool of caps that only change label (§11).
- Its left side carries one quiet status line when there is one: "Opened from the bar", "Live results aren't answering…", the Undo countdown (§7.2).
- Hidden in compact. In compact, "backend down" becomes a quiet row at the top of the list.

### 3.8 Fold over the band

- No Sleep and No Lock open a durations fold: "No Sleep · Keep the laptop awake for" with chips 30 min · 1 hour · 2 hours · 4 hours · Until turned off (requirements §6.1).
- The band and the fold are **one two-page `GtkStack`** of fixed height 96. The fold slides over on open (`OverDown`) and back on close (`UnderUp`), at `expand` (R3-4).
- Nothing above it moves. No fill fades: a GTK slide is translate and clip.
- The fold's anchor chevron shows `--fill-3` while open.
- The fold closes on Esc, on a choice, on unmap, and before the band collapses for typing in compact.

## 4. Pages

A page **takes the whole stage**: the results and the deck hide until Esc (owner Q4). The field stays above it. A page has a header (40: Back with its key, title 18/600, one header control at most) and a body that scrolls from a small minimum.

Every page has empty, loading, unavailable and error states, handles long names and many items, updates live while visible, and polls nothing at rest (requirements §8, §10).

### 4.1 Doors and defaults

There are three doors (R2-13):
- **Typed**: a prefix in the field.
- **Pointer**: a chevron, a level chevron, an action, the Now-playing body.
- **Outside**: the bar's warning glyph, the quiet summary card, settings search, the standalone launcher.

Every page has a **default control** and an `acts_on_enter` flag (R3-5). Radios and session enders never act on Enter. When the flag is false, Enter moves into the page, the same as ↓.

Default focus by door (R2-6):
- **Typed door**: the field keeps focus, the caret and the ring. The default gets the selection fill (`--fill-2`, one frame). ↵ acts on it if `acts_on_enter`, else moves in. ↓ or Tab move real focus to it.
- **Pointer or outside door**: real focus goes to the default, with `focus-visible` off. The ring appears after the first key. The field shows the ghost prefix.

### 4.2 The pages

**Wi-Fi & network**
- Doors: Wi-Fi tile ›; `:wifi :net :vpn :ovpn :openvpn :wg :wireguard`.
- Header: the Wi-Fi switch only (R2-17).
- Default: the **first network row**. `acts_on_enter` is true only when that row's verb is Join. If the first row is the connected network, Enter moves in. If there are no network rows, focus stays in the field. The Wi-Fi switch is never the default.
- Body, in order:
  - Airplane mode switch row ("Wi-Fi and Bluetooth off").
  - Current connection card: the stage line while joining with Cancel; Disconnect; Details ⌄; Metered and Power saving switches.
  - Networks: in use, then saved, then new by signal. 8 rows, then "Show all N ⌄". Scan with spinner. The inline password fold with peek and Join keeps what was typed after "Wrong password".
  - VPN switches; Tailscale and Exit node when present; Saved networks ⌄; Adapters and advanced ⌄.
- States:
  - Off: "Wi-Fi is off · Turn it on to see networks in range". There is no Turn on button.
  - No Wi-Fi hardware; airplane mode; network service down (its own words, not "Wi-Fi is off"); hard-blocked radio where readable.
  - Captive portal: "This network wants you to sign in" with **Sign in**.
  - "No internet" with the glyph in the warning tone and the words in ink.
- Live: the watch runs while the Helm is shown and feeds only the tile's summary. Row rebuilds and the scan run only while the page is mapped (R3-11, requirements §8.1).

**Bluetooth**
- Doors: Bluetooth tile ›; `:bt :blue`.
- Header: the power switch.
- Default: the **first device row**. `acts_on_enter` is true only when its verb is Connect. Disconnect never acts on Enter.
- Body: Connected (with battery %), My devices, Nearby ("· searching…"). Each row: kind icon, name, status, one primary verb, and ⌄ for an inline fold with Rename and Forget (armed). The `⋯` popover goes (R1-20).
- Pairing: "Does Keyboard K380 show 482 913?" with Pair and Cancel, or "Type … on it, then Enter".
- States:
  - Off: "Turn Bluetooth on to use your devices and find new ones."
  - Unavailable: "Bluetooth is unavailable", with why. No header switch.
  - Nothing found: "Nothing new nearby. Put the device in pairing mode, then look again." with **Look again**.
  - Row error in words with Try again and Dismiss.
- Live: the service is always push-based. Discovery runs only while the page is mapped.

**Displays**
- Doors: brightness level ›; the bar's warning glyph (outside, H-N3); `:disp :screen`.
- Default: the extra screen's first row (Stop when on, the first target when off). `acts_on_enter` false.
- Body:
  - Extra screen: idle (targets with Start), "Looking for TVs…", "No TV found" with Search, "Starting the extra screen… A TV shows it once the first seconds are encoded" with Cancel, "Extra screen on Living Room TV" with Stop. Only one session at a time; other targets are disabled.
  - Profiles that fit, with Apply. An apply that changes nothing is never sent.
  - Connected displays, read-only, with Rename.
  - Night light switch, kept in step with the tile.
  - Arrange displays ↗.
- Live: the TV search runs while the list is shown and is reused for 30 s.

**Sound**
- Doors: volume level ›; `:audio :vol :sound :sink :mic`.
- Default: the output slider. `acts_on_enter` false.
- Body: output volume (0–150 with a 100 mark), Output devices, Bluetooth profile chips, Apps, Input with Test microphone (at most 20 s), Open the full mixer ↗ in the header.
- Unavailable: "The sound server is not answering. Audio settings return when it does."
- Live: pushed updates. A held slider is never moved.

**Clipboard**
- Doors: Clipboard › action; `:clip :cb`.
- Header: Clear history (Undo, §7.2).
- Default: the first entry. `acts_on_enter` true: copy again.
- Body: up to 10 one-line previews (≤ 60 characters), entry over age.
- States: "No clipboard history"; "Clipboard history unavailable".
- Live: a copy made while the page is open appears. A restore keeps the rows (A2).

**Notifications**
- Doors: Quiet tile ›; the quiet summary card (outside, H-N4); `:notif :quiet :dnd` (R3-8).
- Header: Clear all only. It is insensitive when there is nothing to clear (R2-19).
- Default: the Quiet switch row. `acts_on_enter` false: no switch acts on Enter (R3-5), so `:quiet⏎` moves focus onto the row; typing `quiet` (no colon) finds the Quiet action row, which toggles.
- Body: the Quiet switch row first, then the history grouped by sender (newest first, criticals alone, "N earlier" folded, Dismiss group). Every action is a button.
- Undo rows stand in place of what went (§7.2).
- Empty: "No notifications".
- Live: the store pushes. Relative times are computed when the page maps. No timer.

**Power & system**
- Doors: Power › action; `:power :sys`.
- Default: the power-mode row. If there is none (no battery and no daemon), focus stays in the field. `acts_on_enter` false (R3-5).
- Body:
  - Session row: **Suspend**, **Log out**, **Restart**, **Shut down**. Neutral at rest; each but Suspend arms (§7.1). Suspend hides instantly (§7.4).
  - The warning line under them while one is armed: which apps have open windows.
  - Power mode: choices with the daemon; a read-only row without it, "Set by the system's power manager".
  - Battery: "Charges to 80 %, from 75 % · set in the firmware".
  - Users: Switch arms, because it locks this session.
  - Backup: Back up now arms. No hard-coded host name.
- Live: read after the entrance, updated while mapped.

**Now playing**
- Doors: the Now-playing line's body (only while latched); `:media :music`.
- Default: Play/Pause. `acts_on_enter` true.
- Body: player name, art (local files only), title, artist, progress "1:23 / 4:56" when the length is known, Previous, Play/Pause, Next.
- Empty: "Nothing playing".
- Live: the 500 ms progress tick runs only while the page is mapped (R3-10, A4).

**Prefixes**
- Door: a bare `:`. No pointer door; the resting foot teaches it.
- Default: the first row. `acts_on_enter` true: opens it.
- Body: the hint line, then one row per page and per settings pane: name in a 150 px gutter, prefixes in mono. Settings rows end in ↗. Generated from the router's table (H-N14).

### 4.3 Page titles

Plain words, one heading per sheet (R1-17): Wi-Fi & network, Bluetooth, Displays, Sound, Clipboard, Notifications, Power & system, Now playing, Prefixes.

## 5. Search

### 5.1 Grammar

Shared with the launcher (requirements §5.1, H-P4):
- Empty: frequent and recent apps (up to 6, drawn from memory), then all apps.
- Plain text: the result groups of §5.2.
- `=expr`: calculator. A plain query that looks like arithmetic also gets a calculator row. Enter copies.
- `>cmd`: "Run cmd · In zsh", through the compositor.
- `:prefix`: a page switches as it is typed, anchored, case-insensitive (H-N11). Pages match before settings panes.
- A settings prefix opens its pane only on Enter (H-N12). `:quiet` no longer opens Alerts; `:shot` and `:capture` stay with Alerts (R3-8).
- An unknown `:word` searches as text. Typing plain text on a page returns to search (H-N13).

### 5.2 Result order and caps

1. Calculator row.
2. Settings rows the query clearly names (≤ 3).
3. Actions (≤ 4): every tile, duration, shot and session command by name and synonym, with live state as the subtitle ("On · Until 14:30") (H-D1, H-D2). Quiet's synonyms include "dnd", "do not disturb", "quiet", "silence".
4. Page rows (≤ 2): "Wi-Fi & network · Open · :wifi".
5. Running windows (≤ 3): "Go to {title}", "{app} · open on workspace N", thumbnail trailing.
6. App and provider rows (≤ 10).
7. Settings rows the query might mean (≤ 4).

- Frecency reorders matches and never adds a row (requirements §5.2).
- Log out, Restart and Shut down answer only to a whole name (H-D3).

### 5.3 Rows

| Row | Height | Content |
|---|---|---|
| result | 48 | icon or app icon 24 · name 13/400 over subtitle 12 muted · optional place, caption 11 faint, trailing |
| window | 64 | app icon · "Go to {title}" over "{app} · open on workspace N" · thumbnail 80 × 50 trailing (R1-14) |
| calculator | 52 | value 18/600 tabular · expression 12 muted · ↵ Copy |
| armed | 48 | danger fill · "Press Enter again to restart now" · 3 s drain |

- One icon rail: every row's glyph on the same column (requirements §3.2).
- A subtitle is words, never a path. Drop one that starts with `/` or holds `/nix/store` (R1-21).
- The selection moves in one frame (requirements §3.1).
- Hover shows the hover overlay. The pointer moves the selection only after real motion since the last rebuild, so a resting pointer never steals row 0 while typing (R1-15).

### 5.4 Keys and speed

- Focus never leaves the field on the search page. ↑ ↓ move the selection, clamped, scrolling just enough (requirements §5.3).
- Tab on an app row with windows lists them; Tab again goes back. Elsewhere the row shakes, and the foot never hints Tab there (R3-14).
- A first Restart or Shut down keeps the Helm open; any other typed toggle closes it (H-D4).
- A keystroke is one frame of work. The local rows draw on the key's frame; the remote search is asked 40 ms after the last key, on a worker (requirements §5.4).
- The Helm's entry uses `search_delay(0)` if measurement confirms GTK's 150 ms default (R3-15).

### 5.5 No results and backend down

- No results: "Nothing on this computer matches “qwzx”. Try one of these:" then rows Search the web, Run as a command, Look in settings, Search files (R1-18).
- Backend down: "Live results aren't answering. Showing apps, settings and actions." on the foot's left, or as a quiet first row in compact. Needs `Result` plumbed out of `elephant.rs`.

## 6. Keyboard and focus

### 6.1 Principles

- Everything is reachable by keyboard (H-K1).
- **One ring at a time**: 2 px, offset 2. A fill is not a ring (H-K4, R2-6).
- The omnibox keys (↑ ↓ Enter Tab Esc) are captured only while focus is in the field. Elsewhere GTK's own focus movement and activation work (feasibility §1.1, H-K2).
- A printable key while focus is in a page control, not an editable, goes to the field (key capture).

### 6.2 Key table

| Key | Field, search page | Field, page by typed door | Page control | Tiles, levels, actions | Fold |
|---|---|---|---|---|---|
| ↑ ↓ | move selection | ↓ moves into the page | move focus (geometric) | move focus; ↑ from the top row: Now-playing line, then the field | move focus |
| ← → | caret | caret | move focus; a slider changes value | move focus; a slider changes value | choose chip |
| Enter | run selected row; a settings prefix first | act on default if `acts_on_enter`, else move in | activate | toggle body, open chevron | choose and close |
| Space | text | text | activate | toggle body | choose and close |
| Tab | app row with windows: windows | move into the page | next control | next control | next chip |
| Ctrl ↓, F6 | into the tiles (first tile body) | into the page | — | F6 back to the field | — |
| Esc | close | back to search | ladder §6.3 | close | close fold |
| printable | type | type (door becomes Typed) | to the field | to the field | to the field |

- `Ctrl ↓` is the advertised way into the controls; F6 is an alias, because F6 is a brightness key on ThinkPads (R2-12).
- Sliders: ← → change the value; ↑ ↓ always move focus (R3-4).

### 6.3 Esc ladder

One pure function, `escape_step(armed, in_fold, page, door) → Step`, unit-tested.

1. An armed control: disarm. Focus stays.
2. An open fold (the band fold, a password fold, a device fold, Rename): close it and focus its anchor.
3. A page reached by a typed or pointer door: go back to search. Clear the field and focus it.
4. A page reached by an outside door: close the Helm (R2-13). Its Back reads "Close".
5. The search page, wherever focus is: close (H-N7).

### 6.4 Door state

- `enum Door { Typed, Pointer, Outside }`, set at every door.
- The first typed character resets it to `Typed` (R3-12). After an outside door, typing `:wifi` makes Esc go back to search before it closes.
- A door pressed again behaves like Esc: there is no flip back without clearing (requirements §4.3 DEFECT).
- Every open lands on search with an empty field, except an outside door, which lands on its page (H-N6, amended by R2-13).

## 7. Confirm and Undo

### 7.1 Confirm: arm

One mechanism, `ui::arm`, with a **3 s** window everywhere, settings included (R3-7).

- First press: the face asks ("Log out now? · Press again") on the danger fill, with a 2 px drain over 3 s. The question is the button's accessible label.
- Second press within 3 s acts. The window then lapses, the face returns, and nothing happens.
- Armed is said twice: on the face and in one warning line. It is not repeated on the foot (R2-18).
- Esc disarms first (§6.3).
- Typed: "Press Enter again to log out" on the armed row; a second Enter within 3 s acts (H-D3).
- Fix the stale timer: keep the `SourceId` and remove it when `act` runs, so a quick re-arm gets its full 3 s.

Arms: Log out, Restart, Shut down, Switch user, Forget (Wi-Fi and Bluetooth), Back up now, and settings' existing asks. Log out is new on both the face and the typed path. It replaces `power::wire_confirm`, the typed `CONFIRM_FOR`, and Bluetooth Forget's no-timeout cell.

### 7.2 Undo: deferred commit

A reset offers Undo instead of asking (requirements §3.6). Undo is a **deferred commit** (R3-6).

- The rows hide at once. An Undo row stands in their place: check glyph, "Cleared 12 notifications", Undo button (focused), 2 px drain over **8 s**.
- The foot says what happens next: "Closes in 8 s · closing the Helm keeps them cleared".
- The real action runs when the 8 s run out, **or at once when the Helm closes**. Apps are told only on commit.
- Undo restores the rows. Nothing was ever sent.
- The Undo row appears in place in one frame and leaves on `exit`.
- The 8 s timer is a new timer. Its written reason: the user must be able to take back a bulk clear; it lives only while a commit is pending.

Undo applies to: Clear all, Dismiss group, Clear history.
- Store: `pending: Option<(Vec<u32>, SourceId)>`, filtered out of `all()`.
- Clipboard: the page filters a pending flag; `clear()` runs on commit.

### 7.3 Which is which

| Action | Pattern |
|---|---|
| Log out, Restart, Shut down, Switch user, Forget, Back up now | arm 3 s |
| Clear all, Dismiss group, Clear history | Undo 8 s |
| A single notification's ✕, a clipboard entry, a toggle | acts at once |

### 7.4 Instant hides

Screenshot, Pick colour, Record, Lock and Suspend hide the card in one frame and let one frame reach the compositor first (H-N9, R3-13). They keep today's `set_visible(false)` paths. The black-frame risk of H-S6 on Lock and Suspend is checked with a filmstrip in slice C5.

## 8. Motion

All durations come from the motion tokens through `anim::ms`. Reduced motion makes every span one frame (requirements §3.5).

| What | Token | How |
|---|---|---|
| Open the Helm | `enter` 300 decelerate | fade and 24 px rise on one clock; the compositor fades the glass |
| Close the Helm | `exit` 200 accelerate | fade and 24 px fall; a close during an open reverses from where it is |
| Page forward | `enter` 300 decelerate | stack switches in one frame; content settles from +8 px to 0 |
| Page back | `exit` 200 accelerate | stack switches in one frame; content settles from −8 px to 0 |
| Fold | `expand` 200 standard | band ↔ fold stack, slide over and under |
| Undo row | none, then `exit` | appears in place; leaves on exit |
| Selection, fills, open chevron | none | one frame |
| Tile working | `state` 150 | a tone swap on the disc ring, never opacity |
| Arm and Undo drains | 3 s and 8 s, linear | a 2 px bar that empties once; never repeats |

Rules:
- **Nothing fades a fill.** No crossfade between pages, no opacity on a tile's loading state (R3-3, requirements §3.1).
- The page settle is an allocation transform through `anim::SlideBin`, which needs `slide_to_with(target, motion, curve)`. The stack has `overflow: hidden`, so the 8 px never draws over the field.
- No settle when a page shows as the surface opens (an outside door): the 24 px rise is enough.
- Filmstrip check (`:audio`, stills at t = 0, 100, 200, 300): offsets +8.0, +1.8, +0.4, 0. Esc back at t = 0, 100, 200: −8.0, −5.0, 0. Opacity is 1 in every still.
- Growing a tile into its page in place stays deferred until the frame gate on 4K allows it (R1-24).

## 9. States and voice

### 9.1 Status grammar

A tile's status says why it is on. Off says "Off". Words are plain, with no tool names (requirements §3.6, R3-9).

| Tile | On | Off | Other |
|---|---|---|---|
| Wi-Fi | network name ("Home-5G"); "Not connected"; "Joining Home-5G…" | "Off"; "Off · on Ethernet" when wired | "Airplane mode" |
| Bluetooth | device name ("WH-1000XM6"); "2 devices"; "On" | "Off" | |
| Night Light | "Sun · 3200 K"; "All day · 3200 K" | **"Off"** | |
| No Sleep, No Lock | "Until 14:30"; "Until turned off" | "Off" | |
| Quiet | "Until 07:00"; "Screen shared" | "Off"; **"Off · from 22:00"** with quiet hours | "Screen shared · alerts on" (overridden) |

- Night Light's tile means *enabled*. Off, nothing happens at sunset, so it never reads "on at sunset". On reads its schedule and warmth (R3-9). Fix today's `night_status()`, which prints the schedule while off.
- The status ellipsizes to its allocation. Under 720, "Off · " is dropped when it would cut the time: "From 22:00".
- Working: "Turning on…", "Turning off…".
- Failed: "Couldn't turn on", with a danger glyph, for 2 s, then the tile reverts (requirements §6.1).
- Result rows show the same state as subtitles: "On · Until 14:30".

### 9.2 Tile states

| State | Look | Behaviour |
|---|---|---|
| off | body and chevron `--fill-2`; disc `--fill-3` | body toggles |
| on | disc accent, glyph on-accent | body toggles |
| working | disc ring 2 px accent, an instant swap | a second press is ignored |
| failed | disc ring 1.5 px danger; status with glyph | reverts after 2 s; chevron still opens |
| unavailable | body and chevron `--fill-1`; outlined disc; name muted; status gives the reason | **sensitive and focusable**, so the reason has an accessible name; the body does nothing |

Reasons: "No Wi-Fi hardware", "No adapter", "Not on this screen".

### 9.3 Voice

- "the Helm" in user text. No tool names: not "PipeWire", "elephant", "auto-cpufreq", "NetworkManager".
- Power mode held by the system: "Set by the system's power manager". Charge limit: "Set in the firmware".
- Verbs that arm carry no ellipsis (R2-18).
- A failure says what happened and a way forward: "Not responding. Is it on and in range?" with Try again and Dismiss.

## 10. Accessibility

- Every control has an accessible name and role (H-K5). `ui::button_with(Face::Glyph | Face::Icon)` takes its label from the tooltip; a unit test checks every glyph face.
- A tile's halves are named separately: "Wi-Fi, on, Home-5G" for the body; the chevron by what it opens, "Open Wi-Fi & network", "Choose how long", "Open Night Light settings" (H-K7).
- Unavailable tiles stay focusable (§9.2).
- Armed buttons change their accessible label to the question. The Undo row has the status role.
- No information lives only in a hover or a tooltip (H-K6).
- Colour: accent means on, selected or the one primary. Status colour only for status; a Wi-Fi glyph is coloured only when the signal is weak. Accent text only at 15 bold or larger (requirements §3.2).
- Three text levels only: `--fg`, `--fg-muted`, `--fg-faint`. Caption 11 faint is for optional metadata only (R2-7).
- APCA through the real glass, both modes, at 0.50 and 0.30, over the marble wallpaper, a white document and a black terminal. Required in A9 and C1 (R2-7).
- Reduced motion: one frame (§8).

## 11. Performance gates

The frame gate runs before every push (requirements §10). It fails on any of:
- more than 15 % late frames (later than 25 ms);
- a p95 main-thread cost per frame above 8 ms;
- a first frame later than 400 ms.

Rules:
- The entry has focus at once. Page data is read after the 300 ms entrance.
- The card is not repainted per frame of the open; the compositor does alpha and slide.
- Nothing polls at rest. With the Helm hidden there is no media tick, no network watch and no scan. Any new timer has a written reason (arm 3 s, Undo 8 s).
- The window list is read once per open, after the entrance, and cached `app_id → count` for the Tab hint (R3-14).
- The foot uses a fixed pool of caps and labels and only calls `set_label` on change.
- Every mutation runs off the main thread.

Measure, in B0, before layout work (R2-21), and keep green in every later slice:
- open and close at 1920 × 1080, 2560 × 1440 and scale 2;
- a page switch: `:wifi`, Esc, `:audio`, Esc;
- the theme fade (500 ms) with the full resting card and every page built (eager build stays, R1-16);
- the per-key cost with `search_delay(0)`;
- that no timer fires while the Helm is hidden (a counter or a log line).

## 12. Design-system changes this implies

Code:
- `components/field.css`: `searchentry.ui-entry.large` takes `font-size: var(--type-title); font-weight: var(--w-regular)`. No new token. The standalone launcher grows to 18 too, which H-P4 wants.
- `components/field.css`: a ghost variant (`.ui-entry.ghost`, mono, faint placeholder) behind `ui::entry::set_ghost`.
- `components/tile.css`: `.ui-tile-detail.open` takes `--fill-3`; `loading` becomes a tone swap, not `opacity`; new `failed` and `unavailable` classes. Name and status sizes are unchanged.
- `ui::ARMED` becomes 3 s, with the stale-timer fix.
- `ui::slider::adopt` gets a flag that passes ↑ ↓ on as focus moves.
- `anim::SlideBin` gets `slide_to_with(target, motion, curve)`.

`docs/design-system.md`:
- **§3.4 Type.** Add a text-style row: "field-large: `--type-title` size at `--w-regular` (18/400), the query of the Helm and the launcher." Correct `--type-title-sm`'s use to "a section's name": a tile's name is `--type-body` at `--w-strong` (13/600) and its state `--type-caption` (11).
- **§3.8 Motion.** Add a rule: a page inside a card switches in one frame and settles 8 px on `enter` or `exit`; it never crossfades, because a crossfade fades fills.
- **§3.9 Component tokens.** `--tile-height`: "quick-settings tiles and the Helm's six switches". It no longer covers every control on the deck.
- **§6 Components, Button.** `ui::arm`: "the first press asks; a second press within 3 s acts".
- **§6.2.4 A grid has one height.** Rewrite: the Helm's switches are a 3 × 2 grid at `--tile-height`; the band under them (levels, actions) is a second grid at `--row-height`; controls that share a line share a height. Keep the sentence on the 800 width.

Drift elsewhere:
- `README.md` line 35: "the quick switches (Night Light, No Sleep, No Lock, Do Not Disturb)" becomes the six tiles with Quiet, and the duration picker "folds out over the levels".
- `docs/SETTINGS.md`: "the gear in the flight deck" becomes "Settings ↗ on the Helm's actions line". The Alerts pane's prefixes lose `:quiet`. A manual "DND" in user-facing prose becomes "Quiet".
- `docs/LAUNCHER.md`: the field is 18/400.
- `requirements.md` stays as the census. It is not edited.

## 13. Implementation slices

Every slice is one reviewable PR (R3-16). Common acceptance for every slice:
- `cargo test`, including the design lint and contrast tests;
- `dev/frame-bench.sh --gate` before the push;
- named renders through `dev/render.sh` (`SWAYPPLET_PANEL_QUERY`, `SWPP_KEYS`, `SWAYPPLET_NET_FIXTURE`, `SWPP_THEME=light`);
- `dev/render-all.sh compare BEFORE AFTER` for a slice that should move no pixel.

Order:
1. A1–A9 in any order, A1 first.
2. B0 → B1 → B2 → B3.
3. C1 → C2 → C3 and C4 → C5 → C6 → C7 → C8.
4. D1–D4 in parallel after B2 and B3.

### Phase A: defects, independent of the layout

**A1. Real focus on pages.**
- Goal: the omnibox keys work only while the field has focus (H-K2).
- Scope: move the capture key controller from the window to the entry; `install_key_controller(on_escape)` takes no widget. Add one bubble-phase window controller with `escape_step` (§6.3, with the disarm step) and Ctrl ↓ / F6. Search-entry key capture, or the 15-line forward fallback. On a page, Enter never runs the hidden search row. Slider ↑ ↓ pass-through.
- Files: `crates/launcher/src/lib.rs`, `crates/panel/src/lib.rs`, `crates/ui/src/ui/slider.rs`.
- Accept: `SWPP_KEYS=":wifi -k Tab -k Tab"` moves the ring; the password field submits on Return; Rename commits on Return; Esc in Rename closes Rename only; `--mode launcher` with `SWPP_KEYS="fire -k Down -k Return"` behaves as before; unit tests for `escape_step`.
- Depends on: nothing.

**A2. Clipboard restore keeps the page.**
- Goal: a restore no longer blanks the page; "Unavailable" is visible.
- Scope: skip `set_open(false)` when the section is shown as a page (`Section::is_page()`).
- Files: `crates/widgets/src/clipboard.rs`, `crates/ui/src/ui/expander.rs`.
- Accept: `SWPP_SEED_CLIPBOARD=1 SWAYPPLET_PANEL_QUERY=:clip`, restore an entry, the rows stay.
- Depends on: nothing.

**A3. One confirm.**
- Goal: one 3 s arm everywhere; Log out asks (R3-7).
- Scope: `ui::ARMED` = 3 s and the stale-timer fix; `ui::arm` replaces `power::wire_confirm`; Log out armed on the face and the typed path ("Press Enter again to log out"); Bluetooth Forget through `ui::arm`; the `CONFIRM_FOR` docs and H-D3 test strings.
- Files: `crates/ui/src/ui/button.rs`, `crates/widgets/src/power.rs`, `crates/widgets/src/bluetooth.rs`, `crates/panel/src/lib.rs`.
- Accept: `SWPP_KEYS="'log out' -k Return"` renders the armed row; with `-s 3500 -k Return` the arm has lapsed; settings' asks checked in `swaypplet --preview components.controls`.
- Depends on: nothing.

**A4. Media: no tick while hidden; Nothing playing.**
- Goal: no timer at rest (R3-10, requirements §8.8).
- Scope: the 500 ms progress tick lives between the media root's `map` and `unmap`; the empty state replaces `set_visible(false)`.
- Files: `crates/widgets/src/media.rs`.
- Accept: `SWAYPPLET_PANEL_QUERY=:media` with no player shows "Nothing playing"; no tick after close.
- Depends on: nothing.

**A5. Search correctness.**
- Goal: requirements §5.5 defects and R3-15.
- Scope: no path as a subtitle; measure GTK's search delay and set `search_delay(0)` if it is 150 ms; no-results rows; a quiet backend-down row, with `Result` plumbed out of `elephant.rs`.
- Files: `crates/launcher/src/sources.rs`, `crates/launcher/src/lib.rs`, `crates/launcher/src/elephant.rs`.
- Accept: the `ghostty` render has no `/nix/store`; `SWAYPPLET_PANEL_QUERY=zzzz` shows the ways forward; unit tests in `sources.rs`; the frame gate with an unthrottled local pass.
- Depends on: nothing.

**A6. Empty and unavailable states.**
- Goal: every page and tile can say what is missing.
- Scope: Bluetooth unavailable and nothing found; Wi-Fi network service down and hard-blocked radio; Clear all insensitive when empty; tile `unavailable` stays focusable with a reason; `loading` stops fading opacity; brightness exposes "no backlight".
- Files: `crates/widgets/src/{bluetooth,network/mod,notifications,tiles,brightness}.rs`, `crates/ui/data/css/components/tile.css`.
- Accept: fixture renders (`SWAYPPLET_NET_FIXTURE`, a Bluetooth fixture or `BluetoothService::fixture` in the preview).
- Depends on: nothing. It may split per page.

**A7. Routing.**
- Goal: `:quiet` and `:dnd` open Notifications (R3-8).
- Scope: add them to the notifications row of `ROUTES`; drop `:quiet` from the Alerts pane; keep `:shot` and `:capture`.
- Files: `crates/panel/src/lib.rs`, `crates/settings/src/lib.rs`, `crates/launcher/src/route.rs`.
- Accept: `cargo test -p swaypplet-panel -p swaypplet-launcher -p swaypplet-settings`; `resolve(":dnd")` and `resolve(":quiet")` are `Route::Deck("notifications")`; `SWAYPPLET_PANEL_QUERY=:quiet` renders Notifications.
- Depends on: nothing.

**A8. Names and tooltips.**
- Goal: H-K5, H-K7.
- Scope: accessible labels from tooltips in `ui::button_with`; chevron tooltips by what they open.
- Files: `crates/ui/src/ui/button.rs`, `crates/ui/src/ui/tile.rs`.
- Accept: a unit test that every glyph face has a label; `render-all.sh compare` shows no pixel change.
- Depends on: nothing.

**A9. The query at 18/400.**
- Goal: R3-1.
- Scope: `components/field.css`; the §3.4 row in `docs/design-system.md`.
- Accept: design lint; panel and launcher renders, dark and light over a white document; APCA check of the placeholder.
- Depends on: nothing.

### Phase B: foundations

**B0. Measure first.**
- Goal: baseline numbers before any layout change (R2-21).
- Scope: `dev/frame-bench.sh` gets a page-switch step (`:wifi`, Esc, `:audio`, Esc), a theme-fade step, a `--res 2560x1440` run and a hidden-timer check.
- Accept: the numbers are recorded in the PR.
- Depends on: nothing. It lands before B1 and every C slice.

**B1. The fixed stage.**
- Goal: one card height per output, from measured chrome (§2, R3-2).
- Scope: `CardSize { height: Height::Stage(StageRule) }` with `StageRule { list_full: 280, list_short: 232, short_below: 950, list_min: 80, compact_under: 120 }`; avail = usable − 24; the 16 top margin; `top_stage()`; `on_compact` becomes `Fn(StageFit { compact, narrow })`; Helm scrollers vexpand from small minima; `elastic_lists` and `COMPACT_LIST_HEIGHT` go; the launcher keeps `top_offset`.
- Files: `crates/ui/src/shell/fit.rs`, `crates/panel/src/lib.rs`, the page sections' `expand_for_page`.
- Accept: unit tests reproduce the table in §2.4 with a 61 px bar; renders at 2560 × 1440, 1920 × 1080, `SWPP_SCALE=2 --res 2880x1800` and 1200 × 480 show the same card height on search and on `:wifi`, `:notif`, `:media`; no "layout continuously requested"; the frame gate.
- Depends on: B0.

**B2. A page takes the stage; page motion.**
- Goal: owner Q4 and R3-3.
- Scope: the stack becomes [search: results + Now-playing + deck + foot] | pages, under the field; `StackTransitionType::None` plus the `SlideBin` settle; no settle while the surface enters; the `PageDef` registry replaces `ROUTES` and `build_subsheet`, and generates the prefix list; plain page titles.
- Files: `crates/panel/src/lib.rs`, `crates/ui/src/anim.rs`, `crates/ui/src/ui/motion.rs`.
- Accept: a `dev/filmstrip.sh` of `:audio` then Esc shows no fill fade and the offsets of §8; reduced motion is one frame; the B0 page-switch numbers stay in the gate; routing tests pass.
- Depends on: B1.

**B3. Doors, defaults, ghost, Esc.**
- Goal: §4.1 and §6.3–§6.4 (R2-6, R2-13, R3-5, R3-12).
- Scope: `Door`; `show_page(name, door)` replaces `flip()`, and `open_page` and `show_notifications` stop typing text; `PageDef::default` with `acts_on_enter`, including the "only Join or Connect acts" rule; the typed door's selection fill; pointer and outside doors grab focus with `focus-visible` off; `ui::entry::set_ghost`; the ladder reads `door`; the first typed character resets it; Power's fallback to the field.
- Files: `crates/panel/src/lib.rs`, `crates/ui/src/ui/field.rs` (`ui::entry`), `crates/ui/data/css/components/field.css`, `crates/app/src/lib.rs`.
- Accept: `SWAYPPLET_PANEL_QUERY=:power` shows the field ring and the fill on the mode; a new `SWAYPPLET_PANEL_DOOR=outside::disp` shows the ghost and closes on one Esc; `SWPP_KEYS=":wifi -k Return"` does not turn Wi-Fi off (fixture); outside door then `:wifi` then Esc returns to search.
- Depends on: A1, B2.

### Phase C: the resting card

**C1. Ribbon out, levels in.**
- Goal: R1-3, R1-6.
- Scope: delete `build_telemetry_ribbon`; the levels row (mute button, slider, tabular %, › Sound; inert sun, slider, %, › Displays); a mute API on `AudioService`; "No backlight".
- Files: `crates/panel/src/lib.rs`, `crates/widgets/src/audio.rs`, `crates/widgets/src/brightness.rs`.
- Accept: resting renders, dark and light, over three backgrounds; OSD volume keys move the band slider (a `refresh_audio` render); the theme-fade bench; APCA through the glass.
- Depends on: B2.

**C2. The 3 × 2 deck.**
- Goal: R1-4, R1-5, R2-16, R3-9, R3-11.
- Scope: Wi-Fi and Bluetooth split tiles (Bluetooth from the service push; Wi-Fi from a `NetworkSection` summary observer with the watch gated on "Helm shown"); DND becomes Quiet, with synonyms; `tile_split_with(Detail::{Page, Fold, Leave})` for › ⌄ ↗ and their tooltips; Night Light status "Off" when off; status ellipsizes.
- Files: `crates/widgets/src/tiles.rs`, `crates/widgets/src/network/mod.rs`, `crates/ui/src/ui/tile.rs`, `crates/panel/src/lib.rs`.
- Accept: fixture renders show "Home-5G" and "Off · on Ethernet"; a Bluetooth fixture shows a device; `--res 700x900` keeps names whole; Night Light off reads "Off".
- Depends on: B2, A6.

**C3. Five tile states.**
- Goal: R1-19, §9.2.
- Scope: `working`, `failed`, `unavailable` classes and status text; one-frame swaps.
- Files: `crates/widgets/src/tiles.rs`, `crates/ui/data/css/components/tile.css`.
- Accept: `--preview components.tiles` shows all five; contrast tests.
- Depends on: C2.

**C4. Fold over the band.**
- Goal: R3-4.
- Scope: `DurationFold` moves into the band ↔ fold stack (`OverDown`, `UnderUp`, `expand`); the anchor at `--fill-3`; Esc closes; it closes before the band collapses.
- Files: `crates/widgets/src/tiles.rs`, `crates/panel/src/lib.rs`.
- Accept: `SWAYPPLET_PANEL_FOLD=no-sleep`: the tiles do not move, the band is covered, the card height is unchanged.
- Depends on: C1, C2.

**C5. Actions line; enders to Power.**
- Goal: R1-7, R2-3, R2-18, R3-13.
- Scope: the actions line with no fill; Suspend, Log out, Restart and Shut down on Power, armed and neutral at rest; power voice strings; two lines under 720; a filmstrip of Lock and Suspend for the black frame.
- Files: `crates/panel/src/lib.rs`, `crates/widgets/src/power.rs`.
- Accept: a resting render; `:power` shows the enders; `SWPP_KEYS="'restart' -k Return"` shows the armed row; the narrow render shows two lines; the Lock and Suspend filmstrips have no black frame, or the risk is written down.
- Depends on: A3, B3, C1.

**C6. Now-playing line.**
- Goal: R3-10.
- Scope: latched per open from `MprisService::snapshot()`; body opens Now playing; Play/Pause; the list absorbs 48; hidden in compact.
- Files: `crates/panel/src/lib.rs`, `crates/widgets/src/media.rs`.
- Accept: renders with a test player playing, paused after open (the line stays, showing Play), and with nothing playing; no timer at rest.
- Depends on: B1, B2, A4.

**C7. Foot.**
- Goal: R2-2, R3-14.
- Scope: two resting hints; hints per focus and per selection from a pooled caps model; the status line (opened from the bar, backend down, Undo countdown); the Tab hint from a per-open window cache, without a count; hidden in compact.
- Files: `crates/panel/src/lib.rs`, `crates/launcher/src/lib.rs` (`set_on_selection`), `crates/launcher/src/windows.rs`.
- Accept: renders at rest, with an app with windows selected, and with elephant stopped; the theme-fade bench.
- Depends on: B3, C5.

**C8. Compact.**
- Goal: R2-5.
- Scope: the band collapses while the query is non-empty, only on empty ↔ non-empty changes; the foot and the Now-playing line are dropped; compact pads.
- Files: `crates/panel/src/lib.rs`, `crates/ui/data/css/09-helm.css`.
- Accept: 1200 × 480 at rest (everything on screen) and with `SWAYPPLET_PANEL_QUERY=fire` (list 99 → 195, card 379).
- Depends on: B1, C1–C7.

### Phase D: search and page content

**D1. Result rows.**
- Goal: R1-14, R1-15.
- Scope: hover and pointer selection with the stationary-pointer guard; window rows 64 with an 80 × 50 thumbnail trailing.
- Files: `crates/launcher/src/lib.rs`.
- Accept: `--mode launcher` and panel renders; a render with the pointer resting over the list while typing keeps row 0 selected.
- Depends on: A5.

**D2. Bluetooth inline fold.**
- Goal: R1-20.
- Scope: the `⋯` popover becomes a per-row fold with Rename and Forget (armed); first-row default with the Connect-only rule.
- Files: `crates/widgets/src/bluetooth.rs`.
- Accept: a fixture render with the fold open and Forget armed; `:bt⏎` with a connected first row does not disconnect.
- Depends on: A1, A3, B3.

**D3. Wi-Fi page.**
- Goal: R2-17, §4.2.
- Scope: the header holds only the switch; Airplane is the first body row; no Turn on button; captive portal and No internet restyled; first-row default with the Join-only rule.
- Files: `crates/widgets/src/network/mod.rs`, `crates/widgets/src/network/wifi.rs`.
- Accept: fixture renders: on, joining, off, airplane, service down, captive portal, no internet; `:wifi⏎` joins a saved network and never toggles the radio.
- Depends on: A6, B3.

**D4. Notifications and Clipboard Undo.**
- Goal: R2-19, R3-6.
- Scope: the Quiet switch row; Clear all and Dismiss group with deferred Undo; Clipboard Clear history with deferred Undo; commit on hide.
- Files: `crates/widgets/src/notifications.rs`, `crates/notifyd/src/store.rs`, `crates/widgets/src/clipboard.rs`, `crates/system/src/clipboard.rs`.
- Accept: in the nested session with `notify-send`, Clear all shows the Undo row in place; Undo restores and no app saw a close; close before 8 s commits, so the store is empty on the next open; unit tests for the pending filter.
- Depends on: B2.

## 14. Open risks

- **The fit is shared code** with the launcher and other cards, and has a layout-loop history. B1 keeps the launcher on `top_offset` and adds unit tests, but a page whose minimum height exceeds the stage still makes GTK grow the card. Every page body must scroll from a small minimum.
- **The page settle repaints the whole card** for 300 ms on a 4K output. B0 measures it before B2. If it fails the gate, the settle drops to one frame and the stack switch alone stays.
- **The theme fade** restyles every widget, and the resting card gains widgets (six tiles, levels, actions, foot). C1 and C7 must re-run the theme-fade bench.
- **`search_delay(0)`** makes the local pass run on every key. If the per-key cost fails the gate, keep a small delay and say so.
- **Key capture**: `set_key_capture_widget` may forward Esc or the first character differently from the design. The 15-line fallback is ready.
- **Instant hides on Lock and Suspend** may show the black frame of H-S6. C5 checks it; if it shows, the fix is outside this spec.
- **3 s in settings** is tight for reading "Merge and deploy?". The owner accepted it (R3-7). If it proves too short, the timer may restart while the pointer is over the armed button; nothing else changes.
- **Window counts** come from a per-open cache. A window opened while the Helm is up is not counted until the next open; the Tab hint can be stale for that open.
- **Wi-Fi tile on open** shows the last open's state for the 300 ms entrance (R3-11).
- **APCA through the real glass** is not yet measured. Mockups at the true tints predict it but do not prove it (R2-7).
