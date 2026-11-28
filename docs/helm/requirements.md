# The Helm: requirements

The census of 2026-11-28 (main at 209b0e0). It says what the Helm must do, which constraints bind it, and what about today's build is only incidental.

It is written so a designer can work from it alone, with no code and no screenshots. Each requirement has an id (H-…), so the redesign rounds can cite it.

Tags:
- **MUST**: a requirement. Dropping one needs a stated reason.
- **CONSTRAINT**: a rule from the design system, the platform or the quality gates.
- **NOW**: how the current build does it. It is incidental and free to change.
- **DEFECT**: a known bug or gap that a redesign should fix, not keep.

---

## 1. What the Helm is

swaypplet is a desktop shell for the Wayland compositor swayfx. It has a bar along the bottom edge, a lock screen, notification popups, an OSD, a settings window, a screenshot tool and **the Helm**.

The Helm is a single floating glass card that opens on top of everything:
- with **Super+Space**,
- or with the bar's start button,
- or from a few other doors (§4.1).

It is the system's **omnibox and control card in one**:
- You type to launch apps, jump to windows, find any setting, calculate, or run a command.
- Under the search sit the switches and actions of "right now".
- Each device or utility has a page **inside the same card**.

The Helm is the user's starting point for anything they do on the desktop. It is opened many times a day, mostly by keyboard, and usually closed again within seconds.

### 1.1 Purpose and neighbours (MUST)
- **H-P1** "The Helm is for what is done now (a switch, a slider, a device, a shot); settings is for what is configured once." Anything that is configuration belongs in settings, behind one door from the Helm.
- **H-P2** The bar *displays*, the Helm *acts*. The Helm must not repeat what the bar already shows at rest: the battery level, the notification count and the clock are on the bar. The bar has entry points into the Helm, such as the start button and a warning glyph that opens the Displays page.
- **H-P3** Settings is its own window (≈980 px wide, with a sidebar). It is **never open at the same time** as the Helm, so only one of the two holds the keyboard. Any door into the Helm puts settings away; opening settings from the Helm closes the Helm first.
- **H-P4** The search component is **shared** with the standalone launcher (a smaller card, 560 px wide, that grows up to 520 px tall) and with a dmenu replacement. Its rows, grammar and ranking are the same everywhere.
- **H-P5** The notification centre (history) lives **inside the Helm** as one of its pages. The notification popups are a separate surface.
- **H-P6** "One door per thing" (an owner decision): the resting card once had 25 pointer targets, which was too many. Each page should have one obvious pointer door, plus its typed prefix. There should be no two buttons for the same page.

### 1.2 Who uses it
- The owner is a keyboard-first power user. Typing must be enough for nearly everything.
- Plain words are required anyway, "for anyone" (§3.6). There are no tool names in the UI.
- Hardware: a laptop at **scale 2** (2880×1800 physical) and external monitors at scale 1. A cast "extra screen" (a virtual output on a TV) may appear while the Helm is in use.

---

## 2. Surface and platform

- **H-S1** A layer-shell **overlay** surface that covers the whole output it opens on. A transparent backdrop is around a centred **card**. A click or tap on the backdrop dismisses the Helm; a click on the card never does. CONSTRAINT: that dismissal is a hit test, never a gesture that claims events, because a claiming gesture once starved the controls inside the card.
- **H-S2** **Exclusive keyboard** while open: every key goes to the Helm.
- **H-S3** It opens **pinned to the focused output** and stays there while open. Otherwise a new output appearing, such as the cast TV, has moved the open Helm onto the TV.
- **H-S4** The card is centred horizontally. Vertically its top sits at **about a quarter** of the usable height, the "optical sweet spot" at 25–28 % from the top. It is raised further when the card would not fit.
- **H-S5** NOW: 800 px wide (the owner chose "a launcher's width, like Raycast or Spotlight", so the results are read at one glance and the card stands on the screen rather than across it). The width clamps to the screen minus 32. There is no fixed height; the content decides.
  - Rejected by the owner: a strip about 1300 px wide (90 % of the screen), and the earlier 1216 px version. "The card spans the screen … the empty stage is 1250 × 320 px of glass with nothing in it."
- **H-S6** The surface is built and realized hidden at startup ("parked"), and it is never unmapped. CONSTRAINT: mapping or unmapping a glass surface renders a black frame. Hidden means alpha 0, an empty input region and no keyboard.
- **H-S7** It shares its layer namespace with the settings window, so the two wear the same glass material, and settings' Glass pane tunes the card it sits on.

### 2.1 Fit: small, short or scaled outputs (MUST)
- **H-F1** It must work on an output as short as about 450 logical px and as narrow as a phone-sized window. The width clamps to the screen. On a narrow screen **sliders give way first**, down to a 44 px floor.
- **H-F2** When the card is too tall for the output, it goes **compact**:
  - Every list (results and page bodies) shrinks to about 80 px and still scrolls.
  - The padding trims.
  - "Every control keeps its place and its size, the lists just show fewer rows." The deck must stay on screen.
- **H-F3** The fit is measured on the card's own output and measured again on map and on output change. It must not loop.
- **H-F4** It works at scale 1 and 2. All sizes are logical px.

---

## 3. Design-system constraints (CONSTRAINT, enforced by lint and contrast tests)

### 3.1 Material
- **"The glass is the surface; nothing on it is glass."** There is one glass layer per surface. The compositor draws the material (swayfx liquid glass) from the card's shape. Everything inside the card is a **fill** on the glass: groups, tiles, rows, fields and menus. There is no glass on glass and no shadow under glass, because a shadow under glass frosts into a halo.
- There are three fills on glass: `--fill-1` 6 % (sections, fields, groups), `--fill-2` 10 % (controls at rest, selected rows) and `--fill-3` 16 % (tracks, strong fills).
- The card paints a "key" colour that the compositor drops. A pixel near the key colour is dropped, while one a little off is drawn whole. Consequence: **a selected row's background must change in one frame, never fade**, or it ghosts dark. There may be no translucent fades of fills back to the card colour.
- **Popovers are not allowed on the Helm.** A GtkPopover is a separate popup surface outside the glass config, and it "came out broken". Detail folds out **inline**, as a revealer inside the card. (A small `⋯` row menu exists on the Bluetooth page today; treat it as a known exception to avoid.)
- Each mode (dark, light) is a token set plus a material tuning, "never a new shape". Dark glass has a 0.50 tint, light glass 0.30.
- A solid (non-glass) twin for Reduce Transparency is on the roadmap. Design so that it would still read on a solid fill.

### 3.2 Colour and hierarchy
- **Accent means "on", "selected" or "the one primary action".** There is **one primary per surface**: on the Helm, the **search field**. Everything else is secondary "in size, weight or tone, never in colour".
- **Size and weight before colour.** Hierarchy comes from the type scale first.
- There are **three text levels**: `--fg` (names, values), `--fg-muted` (state), `--fg-faint` (metadata). "Nothing in between."
- **Status colour only for status.** Green means healthy, warning means it needs attention, danger means destructive or failed. A Wi-Fi signal glyph is coloured only when the signal is weak. The ribbon's pills are muted, because "colour there would claim a status none of these pills reports".
- **Group with fills and space, not lines.** Dividers only inside lists.
- States are overlays of the content's own colour: hover 7 %, pressed 16 %, selected 10 %.
- Every text colour passes an APCA contrast test **through the glass**, in both modes. Accent-coloured text is allowed only at **15 px bold or larger**. A changed or marked row gets a small accent **dot**, not an accent-coloured name.
- "One marked …" rules: one marked preset, one value rail (values end on one right edge), one focus ring, **one icon rail** in a list (every row's glyph or icon on the same column), **one heading per sheet** (no second heading under the sheet's title).

### 3.3 Type (logical px / weight)
display 36/700 · display-sm 28/700 · title 18/600 · **title-sm 15/600** (a section's name, a tile's name) · **body 13/400** (rows, fields) · **label 12** (state lines, dense buttons, chips) · caption 11 (metadata).

Numbers that change in place use tabular figures. The font is Ubuntu Sans with Nerd Font glyphs; keys, code and prefixes are set in JetBrains Mono.

### 3.4 Space, size, radius
- Space steps: 2 / 4 / 8 / 12 / 16 / 24 / 32. Card padding 12–16; between groups 16; rows padded 8 vertical and 12 horizontal.
- Heights:

  | Thing | Height |
  |---|---|
  | control | 30 |
  | small control | 24 |
  | field | 34 (large field 40) |
  | chip | 26 |
  | menu item | 32 |
  | **row** | **40** |
  | dense row | 32 |
  | **tile** | **52** |
  | slider track | 6 |
  | slider knob | 16 |

- Radii: control 6, tile 10, thin 14, **card 18** (it must match the compositor's glass corner), pill 999.
- **"A grid has one height."** Controls that sit on one line share one height. (The deck's second row was stepped down to row height, 40, "so search and the switches lead". The doc still says every deck control is tile height, so a redesign must settle this.)

### 3.5 Motion (all durations from these tokens; reduced motion supported)

| Token | ms | Curve | Use |
|---|---|---|---|
| state | 150 | standard | hover, press, checked, colour of a control |
| expand | 200 | standard | a fold opening, a page crossfade |
| enter | 300 | decelerate | a surface or content arriving |
| exit | 200 | accelerate | leaving (exits are shorter than entrances) |
| move | 300 | standard | a thing moving within a surface |
| travel | 400 | standard | a whole surface crossing distance |
| page | 500 | standard | theme fade |

- standard = cubic-bezier(0.2,0,0,1), decelerate = (0,0,0,1), accelerate = (0.3,0,1,1).
- The Helm's open is a 300 ms fade with a **24 px rise**; its close is a 200 ms fade with a 24 px fall. The fade and the slide run **on one clock and one curve**. Interrupting an open with a close reverses from where it is.
- The compositor fades the glass with the content (one alpha for the whole surface). Don't design anything that fades the material separately from the content.
- **Reduced motion** collapses every animation to one frame, not to zero; the user can also choose half speed or off.
- **No ambient loops.** No breathing, no idle pulses: "a CSS keyframe loop is per-frame wakeups for hours". Only an *attention* loop is allowed: an armed destructive button may pulse while it waits for its second press.
- **Rejected by the owner:** the Helm growing out of the bar's start button (a bar-to-panel morph). **Allowed and on the roadmap:** expansion *in place* inside the card, such as a tile growing into its page with shared-element motion, and "a bar segment growing into its Helm section" as long as the motion stays inside the card.
- An app launch may zoom out of its result row's icon. This is optional and off by default.

### 3.6 Voice
- Plain words for anyone. Never name tools or mechanisms: no "PipeWire", "elephant", "libinput", "systemd", "the DND tile". User-facing text says **"the Helm"**.
- Switches are named after what the machine does: **No Sleep** and **No Lock**, not Caffeine, Awake or Inhibit.
- A switch's status line says *why* it is on: "Sun · 3500 K", "Until 14:30", "Quiet until 07:00", "Quiet: screen shared". It truncates with … past about 18 characters rather than widening the tile.
- A failure is said in words, with a way forward: "Not responding. Is it on and in range?" with *Try again* or *Dismiss*.
- A destructive action asks first. A reset offers Undo instead of asking.

---

## 4. Opening, closing, navigation

### 4.1 Doors in (MUST)
- **H-N1** The keybinding (Super+Space), a command-line toggle and a signal all toggle the Helm.
- **H-N2** The bar's start button toggles it.
- **H-N3** The bar's extra-screen warning glyph opens the Helm **on the Displays page**.
- **H-N4** The "quiet ended, N notifications held" summary card opens the Helm **on the notification centre**.
- **H-N5** A Helm page found in settings' search, or in the standalone launcher, opens the Helm on that page.
- **H-N6** Every open lands on **search with an empty field and focus in it**. Nothing carries over from the last open: no stale query and no stale page.

### 4.2 Doors out
- **H-N7** Escape on the search page closes. Escape on any other page goes back to search (clearing the field and focusing it).
- **H-N8** A click on the backdrop closes.
- **H-N9** Running anything that leaves closes the Helm (launching an app, jumping to a window, copying a calculation, running a command, a typed toggle, lock, suspend, a screenshot). Screenshots must hide the card **instantly** and let one frame reach the compositor before capturing, so the Helm is not in the shot.
- **H-N10** Opening settings closes the Helm.

### 4.3 Pages (routes)

The card hosts a **search page** (the default) and these pages, each reachable by a typed prefix:

| Page | Prefixes | Pointer door today |
|---|---|---|
| Wi-Fi & network (incl. VPN, Tailscale, wired adapters) | `:wifi :net :vpn :ovpn :openvpn :wg :wireguard` | ribbon Wi-Fi pill |
| Bluetooth | `:bt :blue` | ribbon Bluetooth pill |
| Displays (+ extra screen / cast) | `:disp :screen` | ribbon brightness glyph; bar warning glyph |
| Audio | `:audio :vol :sound :sink :mic` | ribbon volume glyph |
| Clipboard history | `:clip :cb` | deck clipboard button |
| Notifications | `:notif` | the DND switch's chevron; the quiet summary card |
| Power & system (battery, power profile, users, backup) | `:power :sys` | **none** (DEFECT or decision) |
| Media (now playing) | `:media :music` | **none** |
| Prefixes (the list of all prefixes) | a bare `:` | none |

- **H-N11** A page prefix switches the page **as it is typed** (`:wifi` shows Wi-Fi at the `i`; `:wifi home` also does). Matching is case-insensitive and anchored at the start of the text.
- **H-N12** **Settings prefixes** open a settings pane, but **only on Enter**, because doing so closes the Helm. The panes are:
  - Appearance: `:look :appear :wall :bg :paper :motion :theme`
  - Glass: `:glass :material`
  - Idle & Lock: `:idle :lock :timeout :sleep :sudo :elevate :admin`
  - Bar: `:bar :clock :osd :pins`
  - Input: `:input :keyboard :layout :touchpad :mouse :keys`
  - Alerts: `:alerts :quiet :shot :capture`
  - Launcher: `:launch :search`
  - Displays: `:monitor :output :arrange`
  - System: `:nixos :nx :update :host`
  - Quality: `:quality :report :crash :autofix`

  `:set` / `:pref` + Enter opens settings where it was last.
- **H-N13** An unknown `:word` is searched like any text. Typing plain text while a page is showing returns to search.
- **H-N14** The prefix list (bare `:`) is generated from the same tables the router uses, so it cannot go stale. It is scanned by its first column: the page name sits in a fixed gutter with its prefixes beside it, quieter, in mono.
- **H-N15** Every page needs a way back that states its key: today "← Back (Esc)".
- **H-N16** A page that is open is **one surface's content**. Pages live inside the card; they are not new windows or popovers.
- NOW: the pages are a crossfaded stack (200 ms). The card keeps the height of its tallest page. Page bodies scroll between 340 and 420 px. A ribbon or deck button pressed again returns to search *without* clearing the field (DEFECT: two exits behave differently).

---

## 5. The search page (omnibox)

### 5.1 Grammar (MUST, shared with the launcher)
- Empty → recent and frequent apps first (up to 6, drawn instantly from memory), then all apps.
- Plain text → the result groups below.
- `=expr` → calculator (local, no code evaluation). A plain query that looks like arithmetic also gets a calculator row. Enter copies the result.
- `>cmd` → "Run cmd · In zsh". It runs through the compositor, so it outlives the Helm.
- `:prefix` → pages, as in §4.3.

### 5.2 Result kinds, in order (MUST)
1. **Calculator row**: "= 42", "6*7 · Enter copies".
2. **Settings rows the query clearly names** (≤3): the name first and its place second ("Night warmth" with "Look › Night light" as a faint caption at the end).
3. **Actions** (≤4): every deck switch, shot and session command by name, showing its *current state* as the subtitle (§6.3).
4. **Page rows** (≤2): "Wi-Fi Networks · Open · :wifi".
5. **Running windows** (≤3): a live thumbnail (about 112×70) with "Go to {title}" and "{app} · open on {workspace}".
6. **App and provider rows** (≤10): app rows show an icon and no badge. Other providers (clipboard, web search, files, bookmarks, symbols, menus, runner) show a quiet provider badge.
7. **Settings rows the query might mean** (≤4), last.

- "A result says its name first, its place second."
- Ranking: frecency reorders matches and never adds a row (score +1 per launch, half-life 7 days).
- Each launcher provider can be switched on or off in settings (apps, windows, calculator, commands, clipboard, settings, menus, web search, frecency; files, bookmarks and symbols are off by default).

### 5.3 Keys on the search page (MUST)
- **Focus never leaves the field.** The selection is a highlight that moves while typing keeps working.
- **↑/↓** move the selection, clamped (no wrap), scrolling just enough to show it. The selection moves **in one frame**.
- **Enter** runs the selected row. A settings prefix takes Enter first.
- **Tab** on an app row lists that app's open windows. Tab again goes back. Where there is nothing to list, the row **shakes**.
- **Escape** closes.
- A click on a row runs it. NOW: rows have no hover state, and the pointer does not move the selection (DEFECT).

### 5.4 Speed (CONSTRAINT)
- **A keystroke is one frame of work.** Local rows are drawn on the key's frame, and the previous remote answer is narrowed locally. The remote search is asked **40 ms after the last key**, on a worker thread. Stale answers are dropped.
- Nothing on the main thread waits on a socket or a file.

### 5.5 States
- Empty query: frequent and recent apps, then all apps.
- No results: NOW an empty list (DEFECT: needs a "no match" state, ideally with a way forward such as searching the web, running it as a command, or searching settings).
- The search backend is down: NOW silent, only the local rows show (DEFECT: say so quietly).
- A row's list scrolls inside a floor of ≈300 px (≈80 compact). Long names ellipsize.
- DEFECT (seen in renders): some app rows show the raw executable path as their subtitle (`/nix/store/…/bin/ghostty --gtk-single-instance=true`). A subtitle must be words (the app's generic name or comment), never a path.
- DEFECT (seen in renders): compact at 480 px tall leaves about 1.5 result rows while the ribbon and the deck keep their full size, so the primary (search) loses the most.

---

## 6. The switches and actions (the "deck")

### 6.1 Switches (split tiles): MUST
Four switches today, in this order: **Night Light**, **No Sleep**, **No Lock**, **DND**.

Each is a **split tile** with a body, a status line and a chevron:
- **The body toggles; the chevron opens the detail; never the other way round.** (GNOME and Android convention.)
- The status line under the name says *why* it is on (see §3.6).
- The switches share one line at equal widths. A tile is 52 px tall.
- A click is **optimistic**: the tile flips at once and shows a loading tint while the work runs. On failure it reverts after 2 s. NOW there is no error text (DEFECT).
- **Unavailable state** (no hardware, the authority is unreachable): NOW it is insensitive and off with no reason given (DEFECT: Android's three states are on, off and *unavailable, with why*).
- The keyboard focus ring must draw on all four sides of each half.

| Switch | What it does | Status line | Chevron |
|---|---|---|---|
| **Night Light** | warms the screen (gamma) | "Sun · 3500 K" / "All day · 3500 K" | opens **settings** at Night warmth ("how warm is a setting"). This is the only chevron that leaves the Helm. |
| **No Sleep** | lid close and idle no longer suspend | "Until 14:30" / "Until turned off" | folds out **durations** inline: 30 min · 1 hour · 2 hours · 4 hours · Until turned off |
| **No Lock** | no idle lock, no walk-away lock, no dim | same | same durations |
| **DND** | holds popups. It also shows *context quiet* (a shared screen, a mirrored display, a call, full screen) with a one-click override. | "Quiet until 07:00", "Quiet: screen shared", "Screen shared, alerts on", "Quiet from 22:00" | opens the **notification centre** page |

- No Sleep and No Lock follow changes made by other processes (a phone companion can arm them). Neither blocks an explicit lock or suspend.

### 6.2 Actions and session (MUST)
- **Shots:** Screenshot a region, Pick a colour (loupe), Record the screen. "Screenshot a window" exists only by name today. They hide the card instantly (§4.2 H-N9).
- **Clipboard history** (opens its page) and **Settings** (opens the settings window).
- **Session:** Lock, Suspend, Log out, Restart, Shut down. **Restart and Shut down must confirm**: the first press arms (the button turns to its danger fill and may pulse), and a second press within the window acts.
- NOW: the actions are flat 40 px glyph buttons in two quiet groups on one row. Actions sit on the left and session on the right, with Restart and Shut down in the danger tone. The glyph buttons carry tooltips only (DEFECT for accessibility).
- NOW: Log out has **no** confirm (DEFECT). It ends the session and loses unsaved work.
- NOW: there are two confirm windows. The buttons wait 3 s; the shared `arm` component, which shows a question on the face, waits 6 s. Wi-Fi Forget is 3 s, and Bluetooth Forget never times out (DEFECT: one pattern).

### 6.3 Everything on the deck by name (MUST)
- **H-D1** Every switch, duration, shot and session command is a search result by name, with synonyms:
  - Night Light: night shift, warm, blue light, gamma.
  - No Sleep: caffeine, keep awake, awake, inhibit.
  - No Lock: presentation, keep unlocked.
  - DND: dnd, quiet, silence, notifications.
  - Shots: capture, snip, print, colour, picker, eyedropper, loupe, screencast, video.
  - Session: lock screen, sleep, logout, sign out, exit, reboot, shutdown, power off.
- The row's subtitle shows the live state: "On · Until 14:30".
- **H-D2** Typed timed rows: "No Sleep for 1 hour", subtitle "Then off by itself".
- **H-D3** **Log out, Restart and Shut down answer only to a whole name**, never to a prefix ("shu" finds nothing; "shut down" and "power off" do): "a session ender should never be a prefix away and one Enter away". Restart and Shut down need **a second Enter within 3 s**, and the row says "Press Enter again to restart now" while armed.
- **H-D4** A typed toggle closes the Helm. A first Restart or Shut down keeps it open.

---

## 7. The ribbon (top of the card today)

- NOW: four pills sit above search:
  - **volume** (a glyph that opens Audio, plus a slider),
  - **brightness** (a glyph that opens Displays, plus a slider),
  - **Wi-Fi** (opens the Wi-Fi page and starts a scan),
  - **Bluetooth** (opens Bluetooth).
- MUST: **volume and brightness sliders are reachable at rest**, with no page needed. They are the two continuous controls people use most.
- MUST: the ribbon does **not** repeat the bar: no battery, no notification count. It once had both, and a Displays pill as well, and they were removed for "one door per thing".
- MUST: the ribbon's sliders are kept **in step** with the page sliders and with the OSD, so a key-driven volume change moves them. A slider the pointer is holding is never moved by an incoming update.
- NOW: the pills show no state, such as which network or which device (incidental). The volume range goes to 150 % when "boost" is on; brightness goes from 1 to 100 %.
- NOW: brightness has no "no backlight" state; it stays operable on a desktop with no backlight (DEFECT).

---

## 8. The pages (content requirements)

Every page needs **empty**, **loading**, **unavailable** (the service or hardware is missing) and **error** states, and it must handle long names and many items. Pages update live while visible, and **nothing polls at rest** (§10).

### 8.1 Wi-Fi & network
- **Radios:** a Wi-Fi switch, and **Airplane mode** ("Wi-Fi and Bluetooth off").
- **Current connection card**:
  - the SSID or adapter, a stage line while joining ("Preparing…", "Waiting for password…", "Getting an address…", "Checking the connection…"),
  - *Disconnect* (*Cancel* while joining),
  - *Details* (address, IPv6, gateway, DNS, link speed/frequency/security, hardware address, in mono and selectable),
  - **Metered connection** and **Power saving** switches,
  - for a captive portal, "This network wants you to sign in" with *Sign in*,
  - when there is no internet, "No internet" in the warning tone.
- **Networks**:
  - The order is in use, then saved, then new by signal strength. Rows keep their place while the page is open.
  - The first 8 rows show, then "Show all N".
  - A *Scan* control with a spinner ("Looking for networks…", then "No other networks in range").
  - A row shows the SSID, then "WPA2 · 5 GHz · Saved". The signal glyph is coloured only when weak.
  - A click on a saved network joins it; on an open one it joins; on a secured new one it folds out an **inline password field** (with peek) and *Join*.
  - A wrong password reopens the field with "Wrong password" and **keeps what was typed**.
  - Failures are given in words.
- **VPN** switches (WireGuard, OpenVPN…), with the error on the row.
- **Tailscale** switch and **Exit node** picker (only when Tailscale is present).
- **Saved networks** (collapsed): each has a joins-by-itself switch and *Forget*, which asks twice.
- **Adapters and advanced** (collapsed): wired adapters with up/down, *Block* ("Use Wi-Fi instead until this adapter is unplugged"), *Rename*, and a door to the full connection editor.
- States: Wi-Fi off ("Wi-Fi is off · Turn it on to see networks in range"), no Wi-Fi hardware, airplane mode, network manager missing (DEFECT: today it says "Wi-Fi is off"), and hard-blocked radio (DEFECT: not detected).
- DEFECT or gap: hidden SSIDs and enterprise (802.1X) networks can't be joined. Errors for permissions, radios and switches are silent.
- Live updates and the scan run **only while the page is on screen**.

### 8.2 Bluetooth
- A power switch. When off: "Turn Bluetooth on to use your devices and find new ones."
- Groups: **Connected** (shows battery % when known), **My devices** ("Not connected"), and **Nearby** ("Not paired"; the heading says "· searching…" while scanning). **Discovery runs only while the page is on screen.**
- Each row has a device-kind icon, a name (tooltip: the hardware address), a status line, and one primary verb: *Disconnect*, *Connect* or *Pair*.
- Pairing shows a code: "Does Keyboard show 123 456?" with *Pair* and *Cancel*, or "Type 123 456 on it, then Enter". PIN and passkey entry are not supported.
- Failures stay on their row in words, with *Try again* and *Dismiss*.
- *Rename* and *Forget* are secondary, behind a per-row `⋯` today. Forget asks: "Forget X? It will need pairing again."
- States: no adapter or service ("Unavailable", DEFECT: no text on the page), off, nothing found (DEFECT: no text), many devices (scrolls).
- A door to the full Bluetooth manager appears when one is installed.

### 8.3 Audio
- **Output volume** (0–150 % with a 100 % mark; the fill takes the warning colour above 100), with the mute as the row's icon.
- An **Output device** picker (shown only when there is more than one), with kind glyphs (speakers, headphones, headset, HDMI/TV, Bluetooth, USB). A row reads "Built-in · Headphones" or "not plugged in", the default is marked, and *Rename* is offered.
- **Bluetooth profile** chips ("High quality" / "Headset, with mic") when the output is a Bluetooth device with more than one profile.
- **Apps**: a per-app volume and mute (icon, name, slider, %).
- **Input**: volume, mute, a device picker, and **Test microphone** (a live level meter, at most 20 s).
- A door to the full sound mixer when one is installed.
- Unavailable: "The sound server is not answering. Audio settings return when it does."
- A slider being dragged is never moved by an update. Updates are pushed, with no polling.

### 8.4 Displays & extra screen
- "What you do to the displays now." Arranging, profile management and night warmth are in settings.
- A **Night light** switch, kept in step with the deck tile ("Warm from dusk to dawn").
- **Profiles that fit** the connected displays: "On screen" or "Fits these displays" with *Apply*. An apply that changes nothing is never sent, because a mode set blanks the screen. A failure posts a notification.
- **Connected**: read-only rows, each with "connector · make model · 2560×1440 @ 60 Hz · scale 2" and *Rename*.
- **Extra screen** (a virtual output streamed to a TV over Cast, or to a VNC viewer). The states are idle (list TVs plus "VNC viewer", each with *Start*), searching ("Looking for TVs…"), none found ("No TV found" with *Search*), starting ("Starting the extra screen… A TV shows it once the first seconds are encoded"), on ("Extra screen on Living Room TV" with *Stop*), and a problem line in words. Only one session at a time. The TV search runs when the list is shown and is reused for 30 s.
- **Arrange displays…** opens the settings Displays pane.

### 8.5 Clipboard
- Up to 10 recent text entries are shown (the ring holds 50, in memory only, never written to disk). Password-manager secrets are skipped.
- A row is a one-line preview (≤60 characters). A click puts the entry back on the clipboard.
- *Clear history* (DEFECT: it does not ask, and it should offer Undo or ask).
- Empty: "No clipboard history". Unavailable: "Clipboard history unavailable".
- A copy made while the page is open appears live.
- DEFECT: after one restore the page body collapses and stays blank.

### 8.6 Notifications (centre)
- History is **grouped by sender**, newest sender first, with critical notifications standing alone. A group shows the newest entry in full, then "N earlier" folded. A count badge and "Dismiss all from this sender" appear when the group has more than one.
- An entry shows the summary, a relative time (DEFECT: it doesn't tick), a body of up to 3 lines (sanitized markup), a progress bar if the notification has one, **every action as a button** (because "a click is out of reach of the keyboard"), and dismiss ✕.
- A click on the entry focuses the sender's window and closes the Helm.
- *Clear all* is at the end of the header line (DEFECT: it does not ask and it is not disabled when empty).
- Empty: "No notifications". There is one heading per sheet.
- DEFECT: "inline reply" is a button with no field.

### 8.7 Power & system
- **Battery** (only on a machine with one):
  - "74% · On battery — 5h 10m remaining" or "62% · Charging — 48m to full", or "Plugged in" / "Fully charged".
  - A bar, coloured only when low (danger below 20 %) or charging.
  - "7.2 W · Drawing now".
  - "Health 94 % · 168 cycles".
  - "Charges to 80 %, from 75 %", which is read-only ("Set in firmware; changing it needs root").
- **Power profile**: Saver / Balanced / Performance, with the reason when it is held back ("Performance held back: high operating temperature", "Held by …"). Without the daemon it is read-only: "Managed by auto-cpufreq".
- **Users** (only when user switching is set up): avatars, the current user marked, a fingerprint mark. A click switches user, which **locks this session** (DEFECT: no confirm, no warning).
- **Backup**: a status chip (up to date / running / out of date after 48 h / failed / no run recorded), a row per job ("2 h ago, 1.2 GB (a1b2c3)"), repository used and free space, and *Back up now* (DEFECT: it does not ask, and a host name is hard-coded).
- This page has **no pointer door today**.

### 8.8 Media (now playing)
- The player name, art (local files only), title and artist (ellipsized), a progress bar with "1:23 / 4:56" when the length is known, and Previous, Play/Pause (primary while playing) and Next.
- The player chosen is the one playing, else the first with state.
- DEFECT: when no player is running the page is blank (it needs "Nothing playing"). There is no pointer door, and a 500 ms progress timer runs even while the Helm is hidden.

### 8.9 Prefixes
- The hint "Type one of these after the colon to open its page; a settings one opens on Enter. Anything else searches." Then one row per page and per settings pane: the name in a gutter, then its prefixes in mono.
- NOW the rows are not clickable (incidental).

---

## 9. Keyboard and accessibility (MUST)

- **H-K1** Everything is reachable by keyboard. The *deliberate* keyboard path today is: type, use the arrows and Enter on results, `:prefix` for pages, deck actions by name, and Escape to go back or close.
- **H-K2** DEFECT (serious): one key handler on the whole window takes Tab, Enter, ↑/↓ and Escape before any control sees them. As a result, **on every page**:
  - Tab can't move focus.
  - Enter runs the hidden search selection instead of the focused control: the Wi-Fi password field can't be submitted with Enter, and Rename can't be committed.
  - The arrows move the hidden search selection.
  - Escape inside a rename field leaves the page.

  The redesign must define a real focus model: what has focus when a page opens, how Tab and the arrows move through a page, what Enter does there, and how Escape unwinds (field → page → search → closed).
- **H-K3** On the roadmap: geometric arrow-key focus with a defined default per page; left and right between sections once one is open.
- **H-K4** A visible focus ring (2 px, offset 2), and one only.
- **H-K5** DEFECT: there are no accessible names or roles anywhere. Glyph-only buttons rely on tooltips, and the glyphs are private-use font characters. Every control needs a name.
- **H-K6** Hover-only information is rejected. Tooltips may repeat information, but never be its only home.
- **H-K7** The chevron tooltips are wrong ("DND settings" opens notifications; "No Sleep settings" opens durations).

---

## 10. Performance and quality gates (CONSTRAINT)

- **Frame gate**, run before every push, on opening and closing the Helm. It fails on any of:
  - more than 15 % late frames (later than 25 ms),
  - a p95 main-thread cost per frame above 8 ms,
  - a first frame later than 400 ms.

  Recent numbers: 4.9 % late, 0.8 ms p95.
- **Open path:** the entry has focus at once. Page data is read *after* the 300 ms entrance, never during it, because the reads cost 2–11 ms.
- The card is **not repainted per frame** of the fade; the compositor does the alpha and the slide. Anything that animates layout inside the card on open costs real frames, and that is the largest open cost on a 4K screen.
- **Nothing polls at rest.**
  - Sections read when shown.
  - Scans (Wi-Fi, Bluetooth, TVs) and live window thumbnails run only while their page or rows are on screen.
  - Any new timer needs a written reason.
  - No per-minute clocks or weather: "a surface opened twice a day" is not paid for with permanent ticks.
- **The theme fade** (dark ↔ light, 500 ms) restyles every widget per step. The Helm with its result list open is the named worst case, so the number of widgets is a cost.
- Every mutation runs off the main thread.
- The panel process uses about 50 MB.

---

## 11. Rejected ideas (binding unless the owner reopens them)

- The 2026-04 "Dispatch Board": a 960×720 modal with 11 icon lanes, a quick-info strip ticking at 1 Hz, and breathing lanes.
- The bar-to-Helm morph.
- A strip-wide Helm of 1216–1300 px.
- Settings inside the Helm as a page with 10 tab chips. It became its own window.
- Weather, calendar and agenda; sparklines and ring buffers; ambient loops; hover-only information; a notification bell with a count; toggle segments on the bar.
- GtkPopover on the Helm. Durations fold inline instead.
- Fading a selected row's background.
- Shadows or halos under glass.

## 12. Open questions the census could not settle (for the designer to take a position on)

1. Should the **ribbon** stay as pills above the search, or should the two sliders move elsewhere? It holds two sliders and two page doors; it shows no state.
2. **Doors for Power and Media**: should they have pointer doors? If so, where, without breaking "one door per thing"?
3. **Deck second row**: is it tile height (the grid rule) or row height (as it is now, "so search and the switches lead")?
4. The **page model**: a crossfaded stack inside the card versus expansion in place (a tile or pill grows into its page). The page model also sets the card's height: today it is the height of the tallest page.
5. **Confirmation**: settle one pattern (face change plus a timeout) for restart, shut down, log out, forget, clear all, clear history, switch user and back up now.
6. **Focus model** for pages (H-K2).
7. **Unavailable** as a third tile state, with its reason.
8. **Background apps** (tray items without their own window) as a row in the Helm: a roadmap candidate.
9. The control for the **focused window's layout** (tiling, tabbed, stacked) in the Helm: a roadmap candidate.

## 13. Incidental (free to change)

- The names: "telemetry ribbon", "flight deck", "action deck" and "deck stack" are code names. The user-facing name is "the Helm".
- Page titles ("System State & Power", "Display & Monitors", "Notifications Center").
- The order of the four switches and of the actions.
- The 340–420 px page body height, the 300 px results floor, and the 80 px compact height.
- The crossfade between pages.
- The left/right split of the deck's second row.
- The ribbon's pill shapes.
- The `⋯` menu on Bluetooth rows.
- That brightness's own section, with its marks, is on no page.
- That the prefix rows are not clickable.
