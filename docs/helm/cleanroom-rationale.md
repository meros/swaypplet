# The Helm: a clean-room redesign, with its rationale

The only input was `requirements.md`. Requirement ids (H-…, §…) cite that document. The mockup board is `index.html` next to this file, and `board.png` is a full render of it.

## 0. The design in five sentences

1. **One card with one fixed stage.** The search field stays on top, a key-hint line sits at the foot, and between them a stage of fixed height plays either the search page or any device page. The card is measured once per output and never changes height while open.
2. **The ribbon becomes part of the deck.** Wi-Fi and Bluetooth become split tiles that show their state. With the four switches that makes six tiles in a 3 × 2 grid. Volume and brightness get a full line of their own, the *levels*.
3. **One grammar for every control: the body acts, the chevron opens.** It applies to tiles, the levels, the Now-playing line, Bluetooth rows and the Power button.
4. **Every page gets exactly one pointer door, plus its prefix.** Power › on the action line opens Power & system, which now also holds the session enders. The Now-playing line, shown only while a player has state, opens Media.
5. **Keyboard-first, with a real focus model.** Focus lives where you are. F6 moves between the field and the controls, Esc unwinds one step at a time, and the foot line always says what Enter, Tab and Esc will do next.

---

## 1. Information architecture: what lives where, and why

| Zone (top to bottom) | Contents | Why here |
|---|---|---|
| **Field** | The search field, the one primary on the surface (§3.2). On a page it shows the typed prefix, or "Type to search everything". | The Helm is an omnibox first. The field never moves, so typing always works from any state (H-N13). |
| **Stage: search page** | The results list, the Now-playing line (contextual), and the deck. | Results sit next to the field they answer. The deck sits below as a stable base that never shifts while you type. |
| **Stage: a page** | A page header (Back · Esc, one title, at most one page-level control) and a scrolling body. | Pages are one surface's content (H-N16). They replace the stage and leave the field and foot alone. |
| **Foot** | Left: context (a quiet notice, the backend-down line, "armed for 3 s"). Right: the keys that apply *now*. | It makes the keyboard path visible (H-K1) without a tooltip (H-K6), and it is a quiet place for status that is not a status colour. |

**The deck**, from the top:

1. **Tiles, 3 × 2:** Wi-Fi · Bluetooth · Night Light / No Sleep · No Lock · Quiet.
   - Row one is *radios and screen*. Row two is *what the machine is allowed to do to you*.
   - "DND" is renamed **Quiet**, which matches its own status lines ("Quiet until 07:00") and §3.6.
2. **Levels:** volume (its icon is the mute, its chevron opens Sound) and brightness (its chevron opens Displays).
3. **Actions:** Screenshot · Pick colour · Record · Clipboard, then Settings, then Lock · Power ›.

**Doors, one per page (H-P6):**

| Page | Pointer door | Typed |
|---|---|---|
| Wi-Fi & network | Wi-Fi tile chevron | `:wifi` … |
| Bluetooth | Bluetooth tile chevron | `:bt` `:blue` |
| Sound | volume level chevron | `:audio` … |
| Displays | brightness level chevron; bar warning glyph (H-N3) | `:disp` `:screen` |
| Notifications | Quiet tile chevron; the held-summary card (H-N4) | `:notif` |
| Clipboard | Clipboard action | `:clip` `:cb` |
| Power & system | **Power ›** action (new) | `:power` `:sys` |
| Now playing | **Now-playing line** (new, contextual) | `:media` `:music` |
| Prefixes | the foot hint "`:` pages" (a typed door, by design) | `:` |

The bar's warning glyph and the summary card are doors from *other surfaces*, so they do not break the rule.

**What left the resting card:**

- **Suspend, Log out, Restart and Shut down** moved to the Power page. Session enders are no longer one stray click from the pointer, and the resting card gets calmer.
- **Lock stays at rest** because it is frequent and harmless.
- All of these are still typed actions (H-D1, H-D3).

**What the card never shows (H-P2):** battery level, notification count and the clock. Tile status lines show things the bar does not: the network name, the connected device, why a switch is on.

---

## 2. Layout and numbers

All sizes are logical px (H-F4), and every height is a §3.4 token.

### 2.1 Width
- **800 px** (H-S5). The width clamps to the output width minus 32.
- **Inner width** is 768 (card padding 16).
- **Tiles:** 3 × 250.67, with gaps of 8. Each tile is a body of about 214 and a chevron of 34, joined by a 2 px seam, so the focus ring can draw on all four sides of each half (§6.1).
- **Levels:** 2 × 380. Each is mute 32 · track (flex, ≥ 44) · value 40 · chevron 32.
- **Narrow outputs (H-F1)**, in the order things give way:
  1. Slider tracks shrink to their 44 px floor.
  2. Below a 640 px card, the action labels collapse to icons. Each keeps its accessible name and is still found by typing.
  3. Below a 480 px card, the tiles reflow to 2 × 3, and the levels stack.
  4. Status lines truncate with … at about 18 characters as before (§3.6).

### 2.2 Height: fixed per output
| Part | Normal | Compact |
|---|---|---|
| top pad | 16 | 12 |
| field (large field) | 40 | 40 |
| gap | 12 | 8 |
| **stage** | **504** | **300** |
| · results list (flex) | 280 (232 with Now playing) | 80 |
| · gap list → deck | 16 | 12 |
| · tiles 52 + 8 + 52 | 112 | 112 |
| · levels | 8 + 40 | 8 + 40 |
| · actions | 8 + 40 | 8 + 40 |
| gap + foot | 8 + 28 | 4 + 24 |
| bottom pad | 8 | 6 |
| **card** | **616** | **396** |

- **The list height is the only number measured from the output.** Let `avail = usable height − 32`. Then `list = clamp(80, avail − 336, 280)`. Below 120 the compact paddings apply.
- **It cannot loop (H-F3).** It depends only on output geometry, never on content. It is measured on map and on output change, on the card's own output.
- **Vertical position (H-S4):** `top = max(16, min(0.25 × usable, usable − card − 16))`. On a 900-high laptop the top is at 217 and the bottom at 833. On a 450-high output the compact card is centred.
- **Pages get the same stage.** A page body is `stage − 40 (header) − 8`: 456 normally and 252 compact. That is far more than the old 80 px compact list, and the deck rule still holds, because a page *replaces* the deck rather than squeezing it.

### 2.3 Rows and rails
- **Result row:** 40. The icon rail is at x = 12 (24 px icon), and the text column starts at x = 48.
  - Name: body 13/400, `--fg`. Subtitle: inline, label 12, `--fg-muted`.
  - The place, kind or badge is caption 11, `--fg-faint`, right-aligned on **one value rail**.
- **Window row:** 60, with an 80 × 50 live thumbnail on the trailing side. This keeps the icon rail intact. See the bends in §9.
- **Calculator row:** 52, with the result at 18/600 in tabular figures.

### 2.4 Tokens in use
- **Fills:**
  - `--fill-1` 6 %: the field, the levels and actions strips, page groups, folds, notification cards.
  - `--fill-2` 10 %: tile halves, buttons, chips, the selected row.
  - `--fill-3` 16 %: slider tracks, an off-tile's disc, an open chevron, the selected segment or chip.
- **Accent:** the field ring, an on-tile's disc, an on switch, the one marked dot, and the focus ring. Accent text never appears.
- **Slider fill:** neutral `--fg` (the warning colour above 100 % on output volume). A slider reports a level, not on/off, so it does not wear the accent.
- **Status colour:**
  - Warning: the backend-down dot, a weak-signal glyph, "held back" reasons, volume above 100 %.
  - Danger: an armed button's fill, the glyph beside error text, a critical notification's glyph.
  - Green: a healthy backup and a live extra screen.
  - Error *text* stays in `--fg`, so it passes APCA through the glass. Only the glyph and the field outline carry the colour (§3.2: coloured text only at ≥ 15 bold).
- **Type:**
  - title 18/600: page title.
  - title-sm 15/600: tile name, section name.
  - body 13: rows.
  - label 12: status lines, buttons, chips.
  - caption 11: places, foot hints.
  - mono: prefixes, keys, connector facts, hardware addresses, pairing codes.
  - display-sm 28: the media title and the pairing code.
- **Radii:** card 18; tiles, rows, strips and groups 10; controls 6; chips, switches and the play button 999.
- **No shadows anywhere.** The card has only an inner 1 px edge light, which the compositor's glass can supply instead.

---

## 3. The page model and motion

- **Fixed stage, crossfaded pages (§12.4).** Opening a page crossfades the stage content over `expand` (200 ms, standard). The card does not resize, so nothing animates layout and nothing re-measures.
  - The "card keeps the height of its tallest page" rule disappears, and so does its cost.
- **Pages are built lazily.**
  - A page's widgets are created the first time it is visited and kept.
  - Page *data* is read after the 300 ms entrance (§10), never during it.
  - Scans, discovery, thumbnails and ticking timers run only while their page or rows are on screen (§8, §10).
- **Folds** (durations, Details, a password, pairing, a row's Rename/Forget) open inline with a revealer over `expand` (200 ms). Inside the search page the deck is bottom-anchored, so a fold takes room from the list above, never from the deck.
- **Open and close are unchanged (§3.5).** Open is `enter` (300 ms decelerate) with a 24 px rise. Close is `exit` (200 ms accelerate) with a 24 px fall. Both run on one clock, interruptible and reversible, and the compositor does alpha and slide.
  - The card is not repainted per frame, because nothing inside it animates on open.
- **State changes:**
  - Hover, press and a tile flipping use `state` (150 ms) on the *control's own* colour.
  - **Selection is one frame**, never faded (the key-colour constraint).
- **Confirm drain:** a 2 px line on an armed button runs once over 3 s, linear. It is not a loop. The doc allows an attention pulse there, and I chose the calmer one-shot line instead.
- **Reduced motion:** every animation becomes one frame, and the drain becomes a static "3 s" on the button face. Half speed scales all tokens.
- **Later (roadmap, allowed by §3.5): growing in place from the door.** On page open, one fill rectangle grows from the tile or chevron rect to the stage rect over `move` (300 ms), and the page content fades in over its last 200 ms. It is one widget animating, and it stays inside the card. It ships only if the frame gate passes on a 4K output (see the risks in §10).
- **No ambient motion.** The caret blinks only for GTK's blink timeout and then stays solid. No timer runs on the resting card. The Now-playing line shows no progress (only the Media page does, and only while visible).

---

## 4. The keyboard focus model (H-K2, H-K3, H-K4)

**Principle: the focused widget gets every key first.**
- The window's own key controller runs in the **bubble** phase and sees only keys nobody used. Today it runs first and takes everything.
- The search field forwards ↑/↓/Enter/Tab to the results list itself.
- Type-to-search uses GTK's search-entry key-capture: any printable key that no text field consumes goes to the field, which returns to search (H-N13).

| Context | Initial focus | Tab / Shift+Tab | ↑ / ↓ | ← / → | Enter / Space | Esc | Printable keys |
|---|---|---|---|---|---|---|---|
| **Search page, field** (default on every open, H-N6) | The field. The selection is on the first row. | Tab: list the selected app's windows; again to go back; **shake** if there is nothing (§5.3). | Move the selection in one frame, clamped, scrolling just enough. | Caret in the field. | Run the selected row. A settings prefix takes Enter first (H-N12). | Close the Helm. | Type into the field. |
| **Search page, windows sub-list** (after Tab) | The first window. | Tab / Shift+Tab: back to the app list. | Move. | — | Go to that window (closes). | Back to the app list. | Type into the field (the sub-list closes). |
| **Search → deck** | **F6** or **Ctrl+↓** from the field. The first tile body, or the last-focused deck control. | Linear through the deck: tile body → its chevron → next tile … levels → actions. Shift reverses. | Geometric: to the control above or below, at the nearest x. ↑ from the top tile row goes back to the field. | Geometric within a line. **On a slider: change the value** (step 5 %; Shift = 1 %, PgUp/PgDn = 10 %). | Body: toggle. Chevron: open the fold or page. Action: run it. Mute: toggle. | Back to the field. The selection is kept. | Back to the field, and the key is typed. |
| **Deck fold open** (e.g. No Sleep durations) | The marked chip (the duration in use, or "1 hour" if off). | Through the chips, then Turn off, then out to the levels line. | Out of the fold, geometrically. | Between chips. | Choose (the tile updates, the fold stays). | Close the fold, and focus returns to its chevron. | To the field. |
| **Page opened by a door** (a chevron, Power ›, the Now-playing line, a bar glyph) | **The page's default control** (table below). | Linear through the page in reading order: the header (Back, page switch) → body. | Through rows of a list. A row is one stop, and its buttons are reached with →. | Within a row: row → its primary verb → its chevron. On a slider: the value. | Activate the focused control. | **Back to search**: the field is cleared and focused (H-N7). | To the field: back to search with that key typed (H-N13). |
| **Page opened by a typed prefix** (`:wifi`) | **The field keeps focus**, so `:wifi home` can be typed on (H-N11). | Tab or ↓: into the page, at its default control. | ↓ enters the page. | Caret. | Nothing to run. The page is already open. | Clear the field and go back to search (H-N7). | Typed. Text that is no longer a prefix returns to search. |
| **Text field inside a page** (Wi-Fi password, Rename, inline reply, Exit-node search) | Gets focus when its fold opens. | Leave the field to the next control (Join, Cancel). | Not consumed: moves to the row above or below. | Caret. | **Submit its own form**: Join, commit the Rename, Send. | **First: cancel the edit and close the fold**, and focus returns to its row. It never leaves the page. | Typed into the field (they never go to search). |
| **Armed confirm** (any arm, §5) | Stays on the armed control. | Moving focus away **disarms**. | Moving away disarms. | Moving away disarms. | **Second press: act.** | Disarm. Nothing happens. | Disarm, then go to the field. |
| **Pairing question** (Bluetooth) | Pair. | Pair ↔ Cancel. | — | Pair ↔ Cancel. | The focused button. | Cancel the pairing. | Ignored while the question shows. |
| **Prefixes page** (bare `:`) | The field, with the selection on the first row. | — | Move the selection. | Caret. | Open that page, or settings pane. | Clear the field and go back to search. | Narrow the list. |

**The Esc ladder, always one step:** text field → fold → armed state → page → search → closed.

**Default focus per page.** The rule: what the door was opened *for*.

| Page | Default focus |
|---|---|
| Wi-Fi | The first row of Networks (or the Wi-Fi switch when Wi-Fi is off) |
| Bluetooth | The first device row. On a pairing question, Pair |
| Sound | The output volume slider |
| Displays | The extra-screen control when a session or its warning is live (H-N3). Otherwise the Night light switch |
| Notifications | The newest entry's first action. Otherwise Clear all |
| Clipboard | The first entry |
| Power & system | Lock (the first session button, and the safe one) |
| Now playing | Play/Pause |

**The focus ring:**
- It is 2 px accent with a 2 px offset (H-K4), and it is the only ring on the card.
- It shows only for keyboard focus (`:focus-visible` semantics). The pointer never draws it.
- The field's own accent border is its primary mark. When focus moves into a page, that border goes away, so there is never a second ring.

**Accessible names (H-K5, H-K7):**
- Every control has a role and a name, and glyphs are SVG with labels, not private-use characters.
- Chevrons are named after what they open: "Open Wi-Fi", "No Sleep durations", "Night warmth in settings", "Open Notifications". That fixes the wrong tooltips.
- Tooltips repeat the name and nothing more (H-K6).

**The pointer:**
- Rows have hover at 7 %.
- Pointer *motion* moves the selection in one frame (§5.3 DEFECT). A list scrolling under a still pointer does not.

---

## 5. Confirmation: one pattern (§12.5)

**Rule: if it can be put back, act and offer Undo. If it cannot, ask on the control's own face.**

| Action | Pattern | Detail |
|---|---|---|
| Restart, Shut down | **Arm** | Face: "Restart now? · Press again". Danger fill, plus the line "Firefox and Code have open windows. Unsaved work in them will be lost." |
| **Log out** | **Arm** | This fixes the defect. It loses unsaved work exactly like Restart. |
| Switch user | **Arm** | Face: "Lock and switch to Mia?". The row has said "Switching locks this session" since before it was pressed. |
| Forget a Wi-Fi network | **Arm** | Face: "Forget? You'll need the password again." |
| Forget a Bluetooth device | **Arm** | Face: "Forget? It will need pairing again." The timeout that never ran out is fixed. |
| Clear all notifications | **Undo** | It runs. The list is replaced by one row: "Cleared 12 notifications · Undo". Disabled when the list is empty. |
| Dismiss all from a sender | **Undo** | The same Undo row, scoped to that group. |
| Clear clipboard history | **Undo** | The ring lives in memory, so Undo is cheap. |
| Back up now | **Neither** | Starting a backup destroys nothing. It shows "Running · Stop" and names the disk or repository from config, not a hard-coded host. |
| Apply a display layout | **Neither** | It is never sent when it changes nothing. A failure posts a notification (§8.4). |

**Arm, exactly:**
- The first press arms: the control's face changes in place (no popover, no dialog) and takes the danger fill.
- A **3 s window**, the same everywhere (H-D3 keeps its 3 s), shown by a draining 2 px line.
- A second press or Enter within the window acts.
- Esc, moving focus away, the pointer leaving the card, or the timeout disarms. The face changes back in one `state` step.
- Typed rows use the same window: "Restart · Press Enter again to restart now" (H-D3). A first typed Restart keeps the Helm open (H-D4).

**Undo, exactly:**
- An inline row in place of what was removed, with focus moved to Undo.
- It holds until the page is left or 8 s pass. One new timer, with its reason written down (§10): it exists only while the row is visible.

---

## 6. State handling

### 6.1 Tiles: five states (§12.7)
| State | Look | Status line | Activation |
|---|---|---|---|
| Off | `fill-2` halves, disc `fill-3` | "Off", or a schedule ("Quiet from 22:00") | Turns it on |
| On | Disc in accent, glyph `on-accent` | Why it is on ("Until 14:30", "Sun · 3500 K", "Home-5G") | Turns it off |
| Working (optimistic) | Flips at once. The disc shows a thin accent ring instead of a fill | Unchanged | Ignored until it settles |
| Failed | Reverts after 2 s (§6.1) | "Couldn't turn on" for 4 s | A fold opens with the reason in words and *Try again* |
| **Unavailable** | `fill-1` halves (quieter), outlined disc, name `--fg-muted` | **Why**, ≤ 18 chars: "Not on this screen", "No Bluetooth here", "Power service down" | Stays focusable. Pressing it folds out the full reason and a way forward. The chevron still opens its page, so the page can explain. |

**Levels:**
- Brightness has an unavailable state: "No backlight", the track dimmed and inert, the chevron still opening Displays.
- Volume unavailable reads "Sound isn't answering".
- Both are kept in step with the pages and the OSD. A slider held by the pointer ignores incoming values (§7).

### 6.2 Page states
| Page | Empty | Loading | Unavailable | Error |
|---|---|---|---|---|
| Wi-Fi | "No other networks in range" | "Looking for networks…" on the Scan control | Separate lines: "No Wi-Fi hardware" / "Network service isn't running" (no longer "Wi-Fi is off") / "Wi-Fi is turned off by a switch on the computer" (hard block) / "Airplane mode is on" with *Turn off* | Errors sit on the row in words. Permission errors say so ("You don't have permission to change this network"). Hidden and enterprise networks: a row "Join another network…" that opens the full connection editor (an honest door until the gap is fixed). |
| Bluetooth | "Nothing found nearby yet. Put the device in pairing mode." | "Nearby · searching…" | "No Bluetooth on this computer" / "Bluetooth service isn't running" | On the row, with Try again / Dismiss |
| Sound | (n/a) | (instant) | "The sound server is not answering. Audio settings return when it does." | Per slider, inline |
| Displays | (n/a) | "Looking for TVs…" | Extra screen: "No TV found" with *Search* | A problem line in words; a failed apply posts a notification |
| Clipboard | "No clipboard history" | — | "Clipboard history unavailable" | — The page-collapse defect is fixed by the fixed stage: the list is never resized by a restore. |
| Notifications | "No notifications", and Clear all is disabled | — | — | — |
| Power | Sections that don't apply are absent (no battery, no users) | — | "Managed by auto-cpufreq" (read-only) | Backup chip: Failed, with the reason and *Try again* |
| Media | **"Nothing playing"**, with *Open {most-used media app}* | — | — | — |
| Search | **No match**: ways forward as rows (§5.5) | Remote rows appear when they arrive; local rows never wait | **Backend down**: one quiet foot line with a warning dot | — |

**Long names:**
- A name ellipsizes at the end. A tile status truncates at about 18 characters.
- An SSID or device name keeps its row height. The full value is in the row's accessible description, and in Details or the fold, never only in a tooltip.

**Many items:**
- Wi-Fi shows 8 rows, then "Show all N".
- Bluetooth groups scroll inside the page body.
- Notifications fold "N earlier".

**Live data:** relative times tick once a minute *only while the Notifications page is visible*. The media progress ticks only while the Media page is visible.

---

## 7. Positions on §12

1. **The ribbon: dissolve it.**
   - The two sliders become the *levels* line in the deck, at rest, with no page needed (§7 MUST).
   - Wi-Fi and Bluetooth become split tiles that finally show state (network, device).
   - There are no pills above the search any more, so the field is the first thing in the card, as an omnibox should be.
2. **Doors for Power and Media: yes, one each.**
   - Power › on the action line, which also takes in the session enders.
   - Media through the Now-playing line, which exists only while a player has state. With nothing playing, there is nothing to go to, and `:media` shows "Nothing playing".
3. **The deck's second row: row height, 40.**
   - "A grid has one height" holds *per grid*. The tile grid is all 52, and the levels and actions lines form a second grid, all 40.
   - The step down keeps the hierarchy: search, then switches, then continuous controls and verbs.
   - The doc's "every deck control is tile height" should be reworded to "every *tile* is tile height".
4. **The page model: a fixed stage with a crossfade now, and in-place growth later.**
   - The fixed stage settles the height question for good: the card is one height per output, never the tallest page's.
   - Growth from the door is an optional enhancement inside the stage (§3).
5. **Confirmation:** Undo when it can be put back, otherwise arm on the face, one 3 s window everywhere (§5).
6. **The focus model:** see the table in §4. Bubble-phase window keys, F6 / Ctrl+↓ into the deck, page default focus, and the Esc ladder.
7. **Unavailable: yes, a third (in fact fifth) tile state**, with its reason in the status line. It stays focusable (§6.1).
8. **Background apps: in results, not on the resting card.**
   - Tray items without a window appear as result rows with a quiet "Background" badge, alongside their app.
   - Tab on such a row folds out its menu inline (the same gesture as Tab → windows). Enter runs its default action.
   - It stays off the resting card because it is not a "right now" control for most people. It should be a provider the user can switch off (§5.2).
9. **The focused window's layout: typed actions only.**
   - "Tabbed", "Stacked", "Split side by side", "Float" act on the window that had focus before the Helm opened, and close the Helm.
   - No pointer control. It is window management, better served by the bar or key bindings, and a resting control would add a door that most opens never use.

---

## 8. Defects fixed (checklist)

- **No-results state:**
  - Ways forward as rows (frame m).
  - The quiet backend-down notice (frame b2).
- **Pointer and rows:**
  - Rows have hover.
  - The pointer moves the selection.
- **Exits and focus:**
  - Two exits behaving differently: every exit from a page is the same (clear the field, focus it).
  - Tab, Enter, arrows and Esc on pages (H-K2): fixed by the focus model.
  - Esc in a rename field no longer leaves the page.
- **Tiles and controls:**
  - Tiles have error text and an unavailable state with a reason.
  - Brightness has a "no backlight" state.
  - Glyph-only buttons now have labels and names, and the chevron names are correct.
- **Confirmation:**
  - Log out confirms.
  - One confirm pattern, with one window.
  - Bluetooth Forget times out.
- **Clipboard:**
  - Clear history offers Undo.
  - The page no longer collapses after a restore.
- **Notifications:**
  - Times tick (only while visible).
  - Clear all offers Undo and is disabled when empty.
  - Inline reply is a real field.
- **Power & system:**
  - The page has a pointer door.
  - Switch user warns and confirms.
  - Back up now names its target.
- **Media:**
  - It has a pointer door.
  - "Nothing playing" replaces the blank page.
  - No timer runs while hidden.
- **Wi-Fi:**
  - Network-manager-missing and hard-block are told apart from "Wi-Fi is off".
  - Permission and switch errors are said in words.
- **Bluetooth:**
  - The `⋯` popover is gone. Rename and Forget fold inline.
  - Unavailable and nothing-found states have text.

---

## 9. Requirements I knowingly bend

| Id | Requirement | What I do | Why |
|---|---|---|---|
| §6.1 | "The switches share one line at equal widths." | Six tiles at equal widths **in two lines of three**. | Adding Wi-Fi and Bluetooth as tiles gives them state and dissolves the ribbon (§12.1). Six on one line would be 121 px each, too narrow for "Night Light" plus a status line plus a chevron. The rule's intent (equal widths, one height) is kept, and each line is still one grid. |
| §5.2 #5 | Window thumbnail "about 112 × 70". | 80 × 50 in a 60 px row, trailing. | Three 86 px window rows would eat the whole 280 px list. The trailing position keeps the one icon rail. Thumbnails render only while their row is visible. |
| H-S5 (NOW) | "No fixed height; the content decides." | A fixed height per output (616 / 396). | It ends height jumps and re-measuring, and it makes the compact rule trivially true. The cost is some empty glass on short pages (Media). Tagged NOW, so free. |
| §3.3 | title 18 is weight 600. | The *query text* is set at 18/400. | A bold query is heavy and competes with the results. Placeholder and typed text are content, not a title. It is a variant to add to the scale, or else drop to title-sm 15/600. |
| §3.6 / §6.2 | Restart and Shut down "in the danger tone" (NOW). | Neutral at rest; the danger fill only while armed. | They now sit behind a door and always ask. Colour arrives exactly when the action is live, which makes it louder when it matters. |
| H-P6 | No two doors for the same thing. | **Lock** appears both at rest and on the Power page. | Lock is an action, not a page, and the Power page lists the full session set in one place. If the owner prefers it, remove it from the page. |
| H-K6 | No hover-only information. | Below a 640 px card, the action labels collapse to icons (tooltip and accessible name). | A narrow-screen fallback only. Every action is still found by name in search. |
| §12.3 doc text | "Every deck control is tile height." | Tiles 52; levels and actions 40. | Settled above as one height *per grid*. |
| §8.3 page title | (incidental) | The Audio page is titled **Sound**, Media is **Now playing**, and DND is **Quiet**. | Plain words (§3.6). The prefixes are unchanged. |

**Not bent, though it may look like it:**
- The 3 s drain line is a one-shot, not a loop (§3.5).
- The foot line is static text that changes only on focus or selection change, never on a timer.

---

## 10. Risks

**Performance**
- **Widget count.** There are six tiles instead of four, a foot line, and the Now-playing line. The theme fade (§10) restyles every widget per step, and the search page with results is the named worst case.
  - Mitigations: tiles and strips are flat boxes. The foot line is two labels plus keycaps from a small pool. Pages are created lazily, so an unvisited page costs nothing.
  - **Measure the theme fade with all pages built.**
- **The foot line updates on every selection move.** It must be a label text swap (no relayout of siblings). Keep keycap widgets pooled and hidden, not rebuilt.
- **Window thumbnails.** These are three live captures while their rows are visible. They must stop the moment the query changes them out of view.
- **Crossfading a full page.** For 200 ms, two stage children are drawn. That is fine at 800 × 504, but in-place growth (§3, later) repaints the card per frame and must pass the frame gate on 4K before shipping.
- **Open path.** It is unchanged: the field has focus at once, the stage is built at park time, and data is read after the entrance.

**Glass**
- **More glass at rest.** A fixed 616 px card shows more glass than a content-sized card, so the compositor blurs a larger region on every open. This needs checking against the frame gate on 4K at scale 2.
- **Light mode at tint 0.30** over a bright, busy wallpaper is where `--fg-faint` (caption 11) is most at risk of failing APCA.
  - Mitigation: the light tokens use a stronger ink (0.50 faint).
  - **The contrast test must run with the worst wallpaper, not a mid-grey.**
- **The armed danger fill** next to the glass edge must stay a hair off the key colour. It is solid, so it is not at risk of being dropped, but test it.
- **The solid twin.** Everything reads as fills and type, so a solid surface needs only a tint change.

**Implementation cost (GTK4)**
- **Focus model: medium.** Move the window key controller to bubble phase. Use `gtk_search_entry_set_key_capture_widget` for type-to-search. Each page declares its default focus widget. Geometric arrows in the deck need a small custom `focus` vfunc on the deck container (a 3 × 2 grid plus two lines).
- **Inline fold spanning the tile grid: low–medium.** The tiles are two `GtkBox` rows with a `GtkRevealer` between them and after the second row, not a `GtkGrid` cell.
- **Fixed stage: low.** A `GtkStack` with crossfade inside a box of fixed height, set from the output measure.
- **Arm and Undo as one shared component: low.** It replaces the two existing ones. Timers live only while armed or visible.
- **The foot line: low**, but it touches every focusable control, which needs a "hint" property. A typed hint table per widget kind (tile body, chevron, slider, row, field) keeps it small.
- **Bluetooth `⋯` → inline fold: low.** It removes the last popover.

**Product risks**
- **The Wi-Fi tile toggles the radio at rest,** so an accidental click turns Wi-Fi off. Android and macOS accept this. The status line ("Off") and the instant revert keep it cheap to undo.
- **Session enders moved one step away.** Typing still reaches them in one word (H-D3 keeps them whole-name only).
- **F6 / Ctrl+↓ as the way into the deck** is new. The foot line advertises F6 at rest, which should be enough for discovery.
