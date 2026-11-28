# The Helm redesign: feasibility against the real code (round 3)

Read-only review of `docs/helm/{requirements,round1-decisions,round2-decisions}.md` and the round-2 board/spec card, against the worktree `docs/helm-redesign` (main at 6ff61df). All paths are relative to the repo root. Effort: **S** ≤ ½ day, **M** 1–2 days, **L** 3+ days. Line numbers are as of this worktree.

---

## 0. Facts in the code that the design rounds got wrong

Read these first. Several decisions rest on them.

| Claim in the design | What the code does | Consequence |
|---|---|---|
| R1-13 says "keep the current large field at **body** size". R2-1 says "a 13 px query let Night Light (15/600) outrank the omnibox". | The query is already **15/400**: `searchentry.ui-entry.large { font-size: var(--type-title-sm) }` (`crates/ui/data/css/components/field.css:183-186`). Tile names are **13/600**, not 15/600: `.ui-tile-title { font-size: var(--type-body); font-weight: var(--w-strong) }` (`components/tile.css:26-29`). Tile status lines are **caption 11**, not label 12 (`tile.css:118-121`). | R2-1's ranking problem is milder than stated (15/400 vs 13/600). 18/400 is still a fine call, but the spec card's "tile name title-sm 15/600" and "status label 12" are a **type change to the tile component** that nobody decided. It touches every tile in the system, including settings' preview. Decide it explicitly or keep 13/600 + 11. |
| Spec card: "Card per output (**bar 40** at the bottom)", e.g. 1440×900 → usable 860. | The bar's exclusive zone is **≈61 logical px** (measured, `crates/ui/src/shell/fit.rs:249-253`; bar min-height 56 plus margins). | All usable heights are ~21 px too high. 1440×900 gives usable ≈839, not 860. The card (568) still fits: top = min(210, 0.4×271) = 108, not 117. 1200×480 gives usable ≈419: list = clamp(80, 387−316, 280) = 80 and card = 396, which is **9 px taller than avail (387)**. The compact pads must recover ≥9 px, or the stage overflows. The formula must use the **measured** chrome (see §1.3), never the constant 316. |
| R2-9: "Backup goes back on the Power page". | It never left: `power_container` holds power + users + backup (`crates/panel/src/lib.rs:309-318`). | Only round 1's mock had dropped it. No code change. |
| R2-18: "a read-only power mode is a row, not a segmented control". | It already is. `show_profile` hides the choices unless `Profile::Daemon` (`crates/widgets/src/power.rs:253-272`). | Only the voice changes: `owner: Some("auto-cpufreq")` (`power.rs:136`) becomes "Set by the system's power manager". |
| R2-8: Night Light off with a schedule reads "Off · on at sunset". | The Night Light tile means **the feature is enabled**, not "warm right now" (`gamma::enabled()` mirrors `night_light.enabled`, `crates/ambient/src/gamma/mod.rs:43-59`). With the tile off, **nothing happens at sunset**. Today `night_status()` (`crates/widgets/src/tiles.rs:576-585`) prints "Sun · 3500 K" even when the tile is **off**, which is a live bug of the same family. | "Off · on at sunset" would be a false statement. Use: on + Sun + daytime → "On · from sunset"; on + night → "Sun · 3500 K"; off → "Off". Or redefine the tile as "warm now", which is a behaviour change the owner has not been asked about. (Quiet's "Off · quiet from 22:00" is correct: `dnd_status` already models quiet hours, `tiles.rs:588-603`.) |
| Requirements §5.4: "a keystroke is one frame of work". | `LauncherView` builds a `gtk4::SearchEntry` without `search_delay` (`crates/launcher/src/lib.rs:154-158`). GTK 4's `search-delay` defaults to **150 ms**, so `search-changed`, and with it the local pass and the `:wifi` page switch, lands about 150 ms after the key. dmenu sets `.search_delay(0)` (`crates/dmenu/src/lib.rs:306`). | This is a cheap, independent fix (slice A5), but check it first. It changes the cost profile: the local pass would run on every key, not once per 150 ms burst. |

---

## 1. Decisions mapped onto the code

### 1.1 Focus model (R1-11, R2-6, R2-12, R2-13; H-K2/H-K4)

**Today.** `LauncherView::install_key_controller` puts one **capture-phase** `EventControllerKey` on the **window** (`crates/launcher/src/lib.rs:320-358`). The Helm installs it at `crates/panel/src/lib.rs:471-484`, and the standalone launcher at `crates/launcher/src/lib.rs:468-472`. Tab, Esc, ↑/↓ and Enter are stopped before any widget sees them. That is the whole H-K2 defect.

**The core fix (S, low risk).**
- Attach the same controller to **the entry** instead of the window: `widget.add_controller` with `&self.entry`.
  - A capture controller on the `SearchEntry` runs only when focus is in the entry (its `GtkText` child), so the omnibox keys still work exactly as now.
  - Everything else falls through to GTK. That brings back `GtkWindow`'s own Tab and arrow `move-focus` bindings, the password entry's `connect_activate` (`crates/widgets/src/network/wifi.rs:105`) and Rename's (`crates/widgets/src/rename.rs:54`).
- The standalone launcher has no other focusable widget, so the move changes nothing there. Change the API to take no widget (`install_key_controller(on_escape)`), so nobody re-adds it to a window.
- Then add **one bubble-phase controller on the window** for what is left:
  - the Esc ladder,
  - Ctrl+↓ and F6,
  - the "printable key while focus is in a page → back to the field" rule.

**Search-entry key capture.** `SearchEntry::set_key_capture_widget(&window)` is the cheap first try:
- GTK's capture controller is bubble phase and skips keynav keys (arrows, Tab, Ctrl/Alt chords), so a focused password field or Rename entry keeps its letters.
- Verify two behaviours in a render with `SWPP_KEYS`: that a forwarded first character also moves focus to the field, and what Esc does when forwarded.
- If either misbehaves, write the 15-line equivalent in the window's bubble controller: `keyval.to_unicode()` is printable, no Ctrl/Alt, and focus is not an `Editable`. Then `entry.grab_focus_without_selecting()` and `controller.forward(entry)`.
- Typing then changes the text, and the existing `search-changed` routing (`panel/src/lib.rs:415-437`) already sends `Route::Query` back to the launcher page (H-N13).

**Esc ladder (S).** Write a pure function so it can be unit-tested: `fn escape_step(focus_in_fold, focus_in_page_control, page, door) -> Step`. The steps are:
1. Close the open fold and focus its anchor. Find the fold by walking from `window.focus()` up to the nearest `gtk4::Revealer` with `reveal_child` and a `fold` class.
2. Otherwise, a control on a page returns focus to the page default. This step is optional; the round-2 spec goes straight to search.
3. A page opened by a typed or inside door goes back to search (clear the field and focus it). This is today's `return_to_search`, `panel/src/lib.rs:261-269`.
4. An outside door, or the search page, closes.

**Per-page default focus (M).** Today pages are anonymous boxes from `build_subsheet` (`panel/src/lib.rs:740-809`). Add a small page registry: `struct PageDef { name, title, prefixes, root, default: Box<dyn Fn() -> Option<gtk4::Widget>> }`.
- Each section exposes `default_focus()`: the Wi-Fi switch, Bluetooth's power switch, Sound's output slider, Power's mode buttons, and so on.
- `ROUTES` (`panel/src/lib.rs:53-78`) becomes that registry, so the prefix list (`build_prefix_list`) stays generated from one table (H-N14).

**Typed door (R2-6).**
- The field keeps focus. The default gets `ui::set_selected` with `set_instant` (one-frame fill, the same as result rows, `launcher/src/lib.rs:1150-1155`).
- ↓ or Tab: `default.grab_focus()` and clear the fill.
- Enter: the panel's existing `set_on_enter` hook (`panel/src/lib.rs:442-451`) already runs before the hidden selection. Extend it: "if the stack shows a page → act on the default, return true". That one line also ends Enter running **the hidden search row** on a page (H-K2's Enter half).
- **Hazard (see §2.1):** with Wi-Fi's default being the Wi-Fi switch, `:wifi⏎` turns Wi-Fi off.

**Pointer and outside doors.** `default.grab_focus()`, then `window.set_focus_visible(false)` so the ring waits for the first key. GTK sets focus-visible again on keyboard navigation.

**One ring (R2-6/H-K4).**
- The field's ring is `:focus-within` (`field.css:31-34`); the tile halves use `:focus-visible` (`tile.css:55-58`). With real focus in exactly one place, only one ring draws. The typed door's "ring on the field plus a fill on the default" is fine, because a fill is not a ring.
- An open chevron uses `fill-3` instead of an outline. `DurationFold::mark` already toggles a class on the anchor (`tiles.rs:332-340`); restyle it in `tile.css` as `.ui-tile-detail.open { background-color: var(--fill-3) }` with an instant swap.

**Ctrl+↓ / F6 (R2-12).** Handle it in the entry controller before plain `Down`: check `state.contains(CONTROL_MASK)` and focus the first tile body. ↑ from the top tile row reaches the Now-playing line and then the field through GTK's geometric `move-focus`, as long as the results rows stay non-focusable boxes (they are, `launcher/src/lib.rs:1069-1148`).

**Sliders trap ↑/↓.**
- `GtkScale` binds ↑/↓ to value steps, so in the levels band ↑/↓ change the volume instead of moving focus.
- Add a capture controller on the two band sliders: ↑/↓ call `root.child_focus(DirectionType::Up/Down)` and stop, while ←/→ keep changing the value. Do this in `ui::slider::adopt` behind a flag (S).
- The design does not cover this case.

**Risk: medium.** The launcher is shared (H-P4). Re-render `--mode launcher` with `SWPP_KEYS` arrows, Enter and Tab as a regression check. GTK focus traversal into `GtkStack` pages that are not visible is safe (they are `child_visible=false`).

### 1.2 Doors: one-Esc close, ghost prefix (R2-13, amends H-N6/H-N7)

**Today:**
- `Panel::open_page` *types* the prefix into the field (`panel/src/lib.rs:617-624`). It is used by the bar glyph (`crates/app/src/lib.rs:488`), settings search (`app/src/lib.rs:340-358`) and launcher results.
- `show_notifications` flips the stack directly (`panel/src/lib.rs:599-604`).
- Ribbon and deck doors call `flip()` (`panel/src/lib.rs:839-847`). Pressing the same door again returns to search **without clearing** (the documented DEFECT).

**Change (M):**
- Add `enum Door { Typed, Pointer, Outside }` in the Panel state, set at every door:
  - `open_page`, `show_notifications` and `open_setting` set Outside;
  - tiles, levels and the actions line set Pointer;
  - `search-changed` routing sets Typed.
- Outside and pointer doors stop writing real text. They call a new `show_page(name, door)` that flips the stack, sets the ghost and focuses the default.
- The Esc ladder reads `door`. Any typed character resets the door to Typed.
- `flip()` must go: a door pressed again behaves like Esc, so both exits behave the same.

**Ghost prefix (S):**
- Use the entry's **placeholder**: `set_placeholder_text(Some(":power"))` while on a pointer-opened page with empty text, restored on return.
- The mono, faint look needs CSS on the `GtkText > placeholder` node. That is a type and colour rule, so the `surface-look` lint forbids it in `09-helm.css`. It goes in `components/field.css` as a component variant (`.ui-entry.ghost`, added to the `owns:` line) behind a `ui::entry::set_ghost(&e, bool)` call. The `rust-ui-class` lint forbids writing `"ui-…"` outside the component.

**Risk: low.** The harness types prefixes with `SWAYPPLET_PANEL_QUERY` (a typed door). Add `SWAYPPLET_PANEL_DOOR=outside::disp` to render the other two.

### 1.3 Fixed stage and its height formula (R1-2, R2-5, R2-15, R1-22) vs `shell/fit.rs`

**Today:**
- The Helm passes `CardSize { width: 800, height: None }` (`panel/src/lib.rs:38-41`) with an `on_compact: Fn(bool)` that drops every list to 80 (`panel/src/lib.rs:387-399`, `COMPACT_LIST_HEIGHT` at :112).
- The card's height is content: the deck stack is homogeneous, so the card stands at its tallest page. Pages are min 340 and max 420 (`SUBSHEET_HEIGHT`, :44 and :797-805), and results are min 300 (`launcher/src/lib.rs:51`).
- Placement is `top_offset = min(screen/4, room − card_min)` with `room = usable − 24` (`fit.rs:18, 326, 370-374`).
- The fit is **measurement-based** by design: `cap_list` measures "around" instead of assuming it (`fit.rs:376-390`).
- `fitted_to` prevents layout loops (`fit.rs:59-67, 308-311`).

**Feasible, and it simplifies the fit.** A height fixed per output is exactly what `fitted_to` makes safe: one fit per output and no re-fit while open. What has to change:

1. **`fit.rs` (M).**
   - Add a third sizing mode: `CardSize { width, height: Height::Stage(StageRule) }`, with `StageRule { list_full: 280, list_short: 232, short_below: 950, list_min: 80, compact_under: 120 }`. Keep `None` and `Some` for the launcher, OSD and others.
   - In `fit_card`:
     1. Measure the card with the results list at 0 to get `around`. This reuses `cap_list`'s trick; never write 316 or 336 down anywhere.
     2. Compute `list = clamp(list_min, avail − around, cap)` with `avail = usable − 32`.
     3. If `list < compact_under`, set compact (the trimmed pads), re-measure `around` and recompute.
     4. Then `card.set_height_request(around + list)`.
   - Placement: a separate `top_stage(usable, card) = min(0.25·usable, 0.4·(usable − card))`. Do not change `top_offset`: the launcher keeps its quarter, and it shares `fit.rs`.
   - Unit-test the pure function against the spec table, with the measured `around` as a parameter and the real bar of 61 px.
2. **`on_compact` must become richer than a bool** (`fit.rs:56, 71-75`): `Fn(StageFit { compact, narrow })`. "narrow" (card < 720) drives R2-15's chevron width and two-line actions. Set those as **widget properties** (`set_width_request` on chevrons, `set_visible` on a second actions row), not CSS classes. `fit.rs:48-53` explains why: a class reaches `measure` a frame late, so the fit would place the old height.
3. **The results list must stop carrying the height.**
   - Results: `vexpand(true)` with `min_content_height(80)`.
   - Page scrollers: `vexpand(true)`, `min_content_height(0..80)`, no `max_content_height(420)`.
   - The list then **absorbs** the chrome that comes and goes inside one fixed card: the Now-playing line (48), the band collapsing while typing (96), the foot. No layout constant has to know about them.
   - `elastic_lists` (`panel/src/lib.rs:655-678`) and `COMPACT_LIST_HEIGHT` go away.
   - **Risk:** any page whose minimum height is above `stage − field` (a big Sound page in compact) makes GTK grow the card past its `height_request`, because a request is a floor. Every page body must scroll from a small minimum. Audit `expand_for_page` in audio, network, bluetooth, display, power and notifications.

**Effort: M. Risk: medium** (the shell code is shared, and the layout-loop history is recorded in its comments). Acceptance: renders at 2560×1440, 1920×1080, `SWPP_SCALE=2 --res 2880x1800` and 1200×480, plus the fit unit tests.

### 1.4 A page takes the whole stage; page motion (Owner Q4, R2-14) vs GtkStack and the fill-key rule

**Today:**
- `ui::page_stack(Crossfade, EXPAND)` (`panel/src/lib.rs:246-249`; `crates/ui/src/ui/motion.rs:44-51`). The deck sits **outside** the stack (`panel/src/lib.rs:374-377`), so it never hides.
- A GTK crossfade is `push_cross_fade` on whole subtrees, so **fills fade too**. That is the key-colour ghost §3.1 forbids, and the current build already ships it on every page change.

**The stage restructure (M).** The stack becomes `[ "search": results + Now-playing + tiles + band + fold + foot ] | [ pages… ]` under the field. The field stays outside the stack.

**"Fills swap in one frame, content moves 8 px and fades" cannot be had literally in GTK.** Widget opacity applies to the widget's own CSS background as well. Pages are built from groups, rows and tiles that *are* fills, so fading the content fades its fills and ghosts. The options:

- **(a) Recommended, S.** `StackTransitionType::None` (everything, fills included, swaps on one frame), plus an **8 px settle with no fade**.
  - Wrap the stack in an `anim::SlideBin` (`crates/ui/src/anim.rs:951-1125`). It moves the child by allocation transform, which is a transform-only change: GTK skips the child's `size_allocate` when only the transform changes, and hit testing follows the drawing.
  - Forward: `jump_to(+8)` then settle to 0 on `enter`/decelerate. Back: `jump_to(-8)` (or −8 → 0) on `exit`/accelerate.
  - Needed: a `slide_to_with(target, motion, curve)`. Today `slide_to` is hard-wired to `standard` (`anim.rs:1089-1115`), and the duration must come through `anim::ms` (the `motion-bypass` lint).
  - Set `overflow: hidden` on the stack so the 8 px does not draw over the field.
- **(b) M, costly per frame.** Fade only the text layer: a CSS class on the page root with `label { transition: opacity }`. That is a restyle of every label on the page per transition, the same cost family as the theme fade R2-21 warns about.
- **(c) Not recommended.** Snapshot the outgoing page to a texture and fade only that over a solid swap. It is complex, and still a translucent fade of fill pixels.

Two more rules:
- Suppress page motion when the page is shown **as the surface opens** (outside doors). It must not stack an 8 px rise on the Reveal's 24 px rise.
- Reduced motion: `anim::duration` already collapses spans to one frame.

**The frame gate does not cover any of this.** `dev/frame-bench.sh:124-135` only opens and closes the Helm and pops notifications. A page switch repaints the whole card for 300 ms on a 4K output. Add a bench step (slice B0) before building it.

### 1.5 Folds open downward over the levels band (R2-4) — overlay vs revealer

**Today.** `DurationFold.root` is a `Revealer(SlideDown)` **below** the deck (`crates/widgets/src/tiles.rs:240-244`; `panel/src/lib.rs:1153-1158`). It pushes the card taller, which a fixed stage cannot allow.

**Cheapest faithful option (S).** Put the band and the fold in **one `gtk4::Stack`** of fixed height 96:
- child "band" (levels plus actions) and child "fold";
- `StackTransitionType::OverDown` to open and `UnderUp` to close, with the duration from `ui::page_stack(…, EXPAND)`.
- GTK's slide transitions are a translate and a clip, with no opacity, so no fill fades (the key rule holds), and nothing above moves.

The fold's content (a heading plus five small chips) fits in 96. A `GtkOverlay` would also work, but the band would show through the fold's 6 % fill unless the band were hidden anyway, so it buys nothing.

**Gaps the code exposes:**
- A fold open when the user starts typing in compact, where the band collapses, must close first.
- Esc closes the fold (§1.1).
- The fold already closes on unmap (`panel/src/lib.rs:992-996`).

### 1.6 Foot line, hint per focus (R1-10, R2-2, R2-12)

There is no such widget today (M):
- One `hbox` of `ui::key` caps plus labels. `ui-key` exists in `components/chip.css:7`.
- Swap the text on two triggers:
  - `window.connect_notify_local(Some("focus-widget"))` for the focused control;
  - a **new** `LauncherView::set_on_selection(Fn(&SearchResult))` hook, called from `move_selection_state`/`compose` (`launcher/src/lib.rs:542-566, 685-692`).
- Keep a fixed pool of three caps and labels, and only `set_label` on change. That costs nothing per key.

The other two jobs:
- **"Backend down"** needs a signal the launcher does not have: `run_search` swallows elephant failures. Plumb `Result` out of `elephant.rs` → `on_backend(bool)`.
- **"Armed for 3 s"** comes from the existing `Sections.armed` cell (`panel/src/lib.rs:132, 1312-1330`).

**"Tab Windows only when the selected app has windows, and the row shows the count" (R2-12)** needs a per-app window count on a selection change. `running_windows` reads sway's tree on a worker per query, and only for the best match (`launcher/src/windows.rs:14-40`). Cheaper: read the tree **once per open** (after the entrance, in `Sections::refresh`), cache `app_id → count`, and look it up on selection. S–M.

### 1.7 Wi-Fi and Bluetooth tiles with state (R1-4, R1-5, R2-8)

The specs already exist: `wifi_spec`, `bluetooth_spec` (`crates/widgets/src/tiles.rs:99-128`, used by the preview quick strip). `deck_specs()` (`tiles.rs:93-97`) would add them.

**Bluetooth status (S).** `BluetoothService` is push-based and always on (`crates/devices/src/bluetooth.rs:1-10, 112-134`). Derive "WH-1000XM6", "2 devices" or "Off" from `state()` in a `connect_change` handler. No polling.

**Wi-Fi status (M).**
- The NetworkManager watch runs **only while the Wi-Fi page is mapped** (`crates/widgets/src/network/mod.rs:362-364`). The snapshot is otherwise read once per open in `Sections::refresh` → `network.refresh()` (`network/mod.rs:510-532`, a worker read).
- Have `NetworkSection::apply` publish a small `Summary { radio, ssid, wired, airplane, nm_missing }` to an observer. The tile reads that.
- For live state while the Helm is open, move the watch's on-screen gate from "page mapped" to "**Helm shown**". It is still zero cost at rest. Bursts during a scan only fire the summary observer (gate the full row rebuild on the page being mapped, or it is widget churn while the deck is on screen).
- The tile's state for the 360 ms entrance is last open's. That is acceptable and the same as the other tiles today.

**Five tile states (R1-19, M).**
- "Unavailable" today makes the tile **insensitive** (`tiles.rs:505-521`). An insensitive widget cannot take focus, so the reason is unreachable by keyboard and has no accessible name.
- Instead, keep it sensitive, put an `unavailable` class on the root, show the reason in the status line, and make the body a no-op.
- Failed: `wire()` already reverts after 2 s (`tiles.rs:373`). Add a `failed` class and status text for those 2 s.
- Working: the `loading` class exists (`tile.css:75-77`). Note that its `opacity: 0.6` with an `opacity` transition (`tile.css:41-44`) **fades a fill** toward the key. Replace it with a tone change (an instant swap).

**Grid and chevrons (S).**
- 3×2: the switches are one homogeneous `hbox` (`panel/src/lib.rs:980-987`); two homogeneous rows, or a `gtk4::Grid` with `column_homogeneous`.
- Chevron glyph grammar (R2-16): `tile_split` hard-codes `pan-end-symbolic` and the tooltip `"{title} settings"` (`crates/ui/src/ui/tile.rs:89-90`, H-K7). Add `tile_split_with(icon, title, Detail::{Page, Fold, Leave})` that picks ›, ⌄ or ↗, with a tooltip that says what it opens.
- R2-15's "status takes ⅔ of the body" cannot be expressed in a `GtkBox`. Drop `set_max_width_chars(18)` (`tile.rs:79`) and let the label ellipsize to its allocation, which gives the same visual result.

**Quiet rename (S).**
- `deck_actions` "Do not disturb" (`panel/src/lib.rs:1240-1247`) becomes "Quiet", with "dnd" and "do not disturb" as synonyms.
- Change the tile label in `tiles::build_dnd_split`.
- Check the notifyd quiet summary card's wording.

### 1.8 Now-playing line (R1-9, R2-11): MPRIS state while hidden, no timers

**Feasible at no rest cost.**
- `MprisService` keeps state from D-Bus signals on its own thread. `snapshot()` is a clone of cached state, and `position()` counts from the last read with no I/O (`crates/system/src/mpris.rs:160-210`).
- The line reads `snapshot()` **on open** and shows only when the status is `Playing`. Play/Pause is `mpris.control(PlayPause)`.

**What must change:**
- **Latch per open.** "Never a shift within one open" and "only while Playing" conflict as soon as the user presses Pause *on the line itself*: the line would vanish under the pointer. Decide visibility on open, keep the line (with a Play glyph) until close, and decide again on the next open. Subscribe to `connect_change` only for the title and glyph.
- **The existing defect** (H §8.8): `MediaSection::apply_state` starts a **500 ms** `timeout_add_local` progress tick whenever something plays, panel hidden or not (`crates/widgets/src/media.rs:279-300`). Start the tick on the page root's `map` and cancel it on `unmap`. That is the same pattern as `network/mod.rs:362-364`. S, and independent.
- "Nothing playing" empty state: `root.set_visible(false)` today (`media.rs:259-262`) gives the blank page. S.

### 1.9 Arm 3 s vs `ui::arm` 6 s; the Undo row (8 s) (R1-12, R2-9)

**Today there are four mechanisms:**
- `ui::ARMED = 6 s` (`crates/ui/src/ui/button.rs:126`);
- `power::wire_confirm`, 3 s, tooltip only (`crates/widgets/src/power.rs:416-436`);
- the typed `CONFIRM_FOR = 3 s` (`panel/src/lib.rs:1312`);
- Bluetooth Forget's own `asking` cell with **no timeout** (`crates/widgets/src/bluetooth.rs` ≈159-185).

Log out has **no** confirm on the rail (`power.rs:372-374`) or the typed path (`panel/src/lib.rs:1406-1409`).

**Change (S):**
- `ARMED` becomes 3 s.
- Replace `wire_confirm` with `ui::arm`, with a face question such as "Restart now?".
- Route Bluetooth Forget through `ui::arm`.
- Add Log out to the typed `confirmed()` path.
- Fix a latent bug in `ui::arm` while there: the timeout is not cancelled when `act` runs. A re-arm within the old window is cut short by the stale timer (`button.rs:163-174`). Keep the `SourceId` and remove it on act.

**Risk.** `ui::arm` is also used in settings: launcher "Forget all of it?", system "Commit, build, push?", quality "Stop and discard?", "Close the PR?", "Merge and deploy?", and form resets (`settings-launcher/src/lib.rs:216`, `settings-system/src/lib.rs:279`, `settings-quality/src/lib.rs:471-605`, `settings-kit/src/form.rs:483`). Three seconds to read a question in settings and click again is tight. Either accept it ("one pattern") or let the timer restart while the pointer is over the armed button. That keeps 3 s for a stray click and is not a race for someone reading.

**Undo, 8 s (M).** Undo cannot be built as "do it, then restore":
- `NotificationStore::clear_all` / `close_all_of` (`crates/notifyd/src/store.rs:316-355`) emit `NotificationClosed` to the sending apps right away. Restoring entries afterwards brings back notifications whose actions the app has already dropped.
- `ClipboardService::clear` drops the bytes (`crates/system/src/clipboard.rs:262-265`).

Both need a **deferred commit**:
- The UI hides the rows and shows the Undo row in place.
- The real clear runs on the 8 s timeout, **or as soon as the Helm hides**. The design does not say what happens to a pending Undo on close, and committing on hide is the only safe answer.
- Store: a `pending: Option<(Vec<u32>, SourceId)>` filtered out of `all()`.
- Clipboard: the page filters a pending flag; `clear()` runs on commit.
- The 8 s timer is a new timer and needs its written reason (§10).

### 1.10 `:quiet` / `:dnd` routing vs settings Alerts prefixes and route tests (R2-10)

`route::resolve` reads deck pages **before** panes (`crates/launcher/src/route.rs:58-63`), so adding `":quiet", ":dnd"` to the notifications row of `ROUTES` (`panel/src/lib.rs:71`) already routes them. Two panel tests then fail, as intended, until settings gives `:quiet` up:
- `no_prefix_is_claimed_by_two_pages` (`panel/src/lib.rs:1495-1508`);
- `every_prefix_routes_to_its_own_page` (`panel/src/lib.rs:1470-1482`).

Remove it from Alerts (`crates/settings/src/lib.rs:121`).

**Ambiguity.** R2-10 says "Alerts keeps `:alerts` only", which also drops `:shot` and `:capture`. They are unrelated to the rename, and `:capture` is the case the `set_on_enter` comment exists for (`panel/src/lib.rs:440-441`). Recommend removing only `:quiet`. Add `assert_eq!(resolve(":dnd"), Route::Deck("notifications"))` and the same for `:quiet`. S, no risk.

### 1.11 field-large 18/400 vs tokens and `design_lint` (R2-1)

No new token is needed:
- `--type-title` is 18 (`crates/tokens/src/fixed.rs:14-23`) and `--w-regular` is 400.
- `.ui-entry.large { font-size: var(--type-title); font-weight: var(--w-regular) }` in `components/field.css` passes the `font-size` and `font-weight` rules (value-based, `crates/ui/src/design_lint.rs:836-850`) and `surface-look` (it is a component file).
- `every_scale_token_is_documented` (`design_lint.rs:1791-1817`) only fires for a **new emitted token**. A `--type-field-large` token would also need a doc row in §3.4. Document "field-large = title size at regular weight" as a *text style* in §3.4's table instead.

Effect: the standalone launcher is the only other `FieldSize::Large` user (`launcher/src/lib.rs:158`), so it grows to 18 too, which H-P4 wants. The field's `min-height: var(--row-height)` (40) holds an 18 px line. S, no risk.

### 1.12 One-Esc close for outside doors

Covered by `Door` in §1.2. S once §1.1 lands.

The interplay to define: an outside-door page where the user Tabs into a Rename field. Esc closes the fold first, then the second Esc closes the Helm. It does not go back to search, since `door` is still Outside. A typed character makes `door = Typed`.

### 1.13 The remaining decisions in brief

| Decision | Maps to | Change | Effort | Risk |
|---|---|---|---|---|
| R1-3 ribbon dissolved; R1-6 levels line | `build_telemetry_ribbon` (`panel/src/lib.rs:924-968`) | Delete it. The levels line reuses `ribbon_slider`'s shared-adjustment trick (`:880-918`), with a mute glyph button (needs a small `AudioService` mute API; none on `AudioSection` today, `crates/widgets/src/audio.rs:745`), a tabular % label bound to `value-changed`, and a › chevron. Brightness: inert glyph. "No backlight" state needs `BrightnessSection` to expose availability. | M | low |
| R1-7 session enders to Power ›, Lock at rest; R2-13 Power default = mode | `power::build_session_row` (`power.rs:352-384`), deck second row (`panel/src/lib.rs:1134-1149`) | Move Suspend, Log out, Restart and Shut down into `power_container`. Lock goes on the actions line. Power's `default_focus` = the active mode toggle. **Gap:** with no daemon (read-only) or no battery there is no mode control; see §2.1. | S–M | low |
| R2-3 actions line without fill | `ui::group(0)` (`panel/src/lib.rs:1072`) | Flat `hbox` of `ui::button_with(Face::Child(glyph+label), Flat)`. Two-line reflow under 720: two boxes toggled by the fit's `narrow` (§1.3). | S | low |
| R1-14 window thumb 80×50 trailing | `window_row` prepends the picture (`launcher/src/lib.rs:1038-1050`) | `row.append`; the app icon in the rail. | S | low |
| R1-15 hover + pointer moves the selection | rows rebuilt per key (`rebuild_results_ui`) | Motion controller per row. **Risk:** rows rebuilt under a resting pointer get synthetic enter events, so the selection jumps off row 0 while typing. React to `motion` only when the pointer has actually moved since the last rebuild. | S | medium |
| R1-21 program path subtitle | `sources::row` / elephant subtext (`crates/launcher/src/sources.rs:259`) | Drop a subtext that starts with `/` or holds `/nix/store`. Fall back to empty. | S | none |
| R1-18 no-results rows | `sources::local` | Add "Search the web for …", "Run … as a command", "Look in settings" rows when `results.is_empty()` after the remote answer. | S–M | low |
| R1-20 Bluetooth ⋯ popover → inline fold | `bluetooth.rs` ≈150-201 (`ui::popover`) | Per-row `ui::revealer` with Rename and Forget (armed). | M | low |
| R2-17 Wi-Fi header holds only the switch | `network/mod.rs` header and empty state | Move Airplane into a body row; drop the "Turn on" button. | S | low |
| R2-19 Notifications: Quiet switch first, header only Clear all | `crates/widgets/src/notifications.rs:33-56` | Add the Quiet switch row bound to the store. Clear all `set_sensitive(!empty)`, plus Undo (§1.9). | M | low |
| R1-17 page titles | `build_subsheet` titles (`panel/src/lib.rs:274-352`) | Rename, and drop the glyph from the title (one heading). | S | none |
| R1-16 eager build | unchanged | — | — | — |
| R2-21 measure first | `dev/frame-bench.sh` | Add a theme-fade step and a page-switch step (wtype `:wifi`, Esc) and the 2560×1440 resolution, *before* layout slices. | S | — |

---

## 2. Contradictions and gaps the code reveals

### 2.1 Behaviour the design does not cover, or gets wrong

1. **Typed-door Enter on a switch default is destructive.** R2-6: "the page's default gets the selection fill (↵ acts on it)". R2-17 makes the Wi-Fi header hold only the Wi-Fi switch, so it is the natural default. Then `:wifi⏎` turns Wi-Fi **off**, and `:bt⏎` powers Bluetooth off. Launcher users press Enter by reflex, and today `:wifi⏎` is harmless (it activates the "Wi-Fi Networks · Open" page row). **Fix:** a page's default carries a flag `acts_on_enter`. Radios and session enders never act; Enter moves focus into the page, the same as ↓. Or pick a non-mutating default: the first network row, or Scan.
2. **Power default when there is no mode control.** Without the profile daemon the mode is a read-only row (`power.rs:266-272`), and on a desktop there may be no battery either. Since the session enders now live on this page, "the first focusable" would be **Suspend**. The page needs an explicit non-acting default, or none (focus stays in the field).
3. **Night Light "Off · on at sunset" is false** under the current semantics (§0).
4. **Now-playing: "only while Playing" vs "no shift within an open".** It must latch per open (§1.8), and the line's own Pause must not remove it.
5. **Undo across a close.** A pending Undo when the Helm hides inside the 8 s window is not specified. Commit on hide, and say so in the spec.
6. **Undo cannot be literal for notifications.** `clear_all` signals the apps right away (§1.9). It has to be a deferred commit.
7. **The fold while typing in compact.** The band collapses under an open fold. The fold must close first.
8. **↑/↓ inside the levels band** move the slider, not the focus (§1.1). The arrow model has to say that sliders take only ←/→.
9. **R2-10's "Alerts keeps `:alerts` only"** silently removes `:shot` and `:capture` too (§1.10).
10. **Outside door → typed navigation.** The Door state has to reset on the first typed character, or Esc from a page reached by typing after an outside open would close instead of returning. The spec does not say which wins.
11. **The H-S6 "never unmap" rule is already broken by the pointer paths that leave:**
    - `rail_action` and `shot()` (`panel/src/lib.rs:1188-1190, 1432`) unmap with `window.set_visible(false)`;
    - so does `power::hide_panel_for_widget` (`power.rs:339-346`), used for Lock and Suspend.

    The redesign moves Lock to the actions line and the rest to Power, so these paths stay. Keep them (screenshots need an instant hide, H-N9), but the black frame H-S6 describes is still possible on Lock and Suspend.
12. **The Wi-Fi tile needs live NetworkManager state while the Helm is open**, but the watch is gated on the page being mapped (§1.7). The design's "nothing polls at rest" holds; the gate has to move to "Helm shown".
13. **Window counts for "Tab Windows (N)"** have no cheap source per selection today (§1.6).

### 2.2 Numbers that cannot work as written

1. **Bar 40 vs ≈61 (§0).** The 1200×480 compact case overflows by ≈9 px with the constant 316. All tables are ~21 px off. Measure the chrome instead.
2. **"avail = usable − 32"** vs the fit's `CARD_BOTTOM_MARGIN = 24` (`fit.rs:18`). Pick one. The stage code is new, so 32 is fine, but the launcher keeps 24.
3. **Spec card type: tile name title-sm 15/600 and status label 12** vs the code's 13/600 and 11 (§0). Either this is a tile component change (it touches settings' preview and every quick tile) or the card is wrong.
4. **Card padding.** The mock appears to use 16; `.helm-card` is 12 (`09-helm.css:12-14`), and compact 8. With the measured approach this only shifts the list by a few px, but the board's pixel heights will not match renders exactly.
5. **R2-15 "status takes ⅔ of the body"** is not a GtkBox layout. Ellipsizing to the allocation gives the intended result (§1.7).
6. **Page motion, "content fades while fills swap in one frame",** is not expressible with GTK widget opacity (§1.4).

---

## 3. Implementation slices, in dependency order

Every slice is one reviewable PR. Common acceptance for every slice:
- `cargo test` (the design lint and contrast tests included);
- `dev/frame-bench.sh --gate` before the push;
- named renders through `dev/render.sh` (`SWAYPPLET_PANEL_QUERY`, `SWPP_KEYS`, `SWAYPPLET_NET_FIXTURE`, `SWPP_THEME=light`);
- `dev/render-all.sh compare BEFORE AFTER` for slices that should move no pixel.

### Phase A — defects, independent of the layout (ship first)

**A1. Real focus on pages: the omnibox keys only while the field has focus.**
- **Scope:**
  - Move the capture controller to the entry.
  - Add a bubble-phase window controller with the Esc ladder (fold → page → search → close) as a pure function with unit tests.
  - Add search-entry key capture (or the forward fallback).
  - Panel `set_on_enter`: on a page, never run the hidden search row (no-op until B3 gives defaults).
  - Slider ↑/↓ pass-through.
- **Files:** `crates/launcher/src/lib.rs` (320-358, 468-472), `crates/panel/src/lib.rs` (442-451, 471-484), `crates/ui/src/ui/slider.rs`.
- **Accept:**
  - `SWAYPPLET_NET_FIXTURE=<secured> SWPP_KEYS=":wifi -k Tab -k Tab …"` shows the ring moving.
  - The password field submits on Return.
  - `SWPP_KEYS=":bt …"` Rename commits on Return.
  - Esc in Rename closes Rename, not the page.
  - `--mode launcher` with `SWPP_KEYS="fire -k Down -k Return"` behaves as before.
  - Unit tests for `escape_step`.
- **Depends on:** nothing.

**A2. Clipboard: a restore no longer blanks the page; "Unavailable" is visible.**
- **Scope:** `build_entry_row` calls `w.section.set_open(false)` (`crates/widgets/src/clipboard.rs:135`) and `render(None)` does too (:97). In page mode (`show_as_page` hides the header, `crates/ui/src/ui/expander.rs:115-122`) that collapses the only content. Skip `set_open(false)` when the section is shown as a page (a `Section::is_page()`).
- **Accept:** `SWPP_SEED_CLIPBOARD=1 SWAYPPLET_PANEL_QUERY=:clip`, click restore (or `SWPP_KEYS` after A1), and the rows stay.
- **Depends on:** nothing. S.

**A3. One confirm: Log out asks; one 3 s arm everywhere.**
- **Scope:**
  - `ui::ARMED` becomes 3 s and the stale-timeout fix (`button.rs:126-185`).
  - Replace `wire_confirm` with `ui::arm` (`power.rs:376-381, 416-436`).
  - Log out armed on the rail and the typed path (`panel/src/lib.rs:1406-1409`, add to `confirmed`, with "Press Enter again to log out").
  - Bluetooth Forget through `ui::arm`.
  - Update `CONFIRM_FOR` docs and the H-D3 test strings.
- **Accept:**
  - `SWPP_KEYS="'log out' -k Return"` renders the armed row text.
  - A second render with `-s 3500 -k Return` shows the arm lapsed.
  - Settings' `ui::arm` users are re-checked in `swaypplet --preview components.controls`.
- **Depends on:** nothing. S.

**A4. Media: no ticking while hidden; "Nothing playing".**
- **Scope:**
  - The progress timer lives only between the media root's `map` and `unmap` (`crates/widgets/src/media.rs:279-300`).
  - The empty state replaces `root.set_visible(false)` (:259-262).
- **Accept:**
  - `SWAYPPLET_PANEL_QUERY=:media` with no player shows the empty text.
  - A log line or counter shows no tick after close.
- **Depends on:** nothing. S.

**A5. Search correctness.**
- **Scope:**
  - No program path as a subtitle (`sources.rs`).
  - `search_delay(0)` on the Helm's entry, if measuring confirms 150 ms (§0).
  - No-results rows (web, command, settings).
  - A quiet "backend down" row until the foot exists.
- **Accept:**
  - The `SWAYPPLET_LAUNCHER_QUERY=ghostty` render has no `/nix/store`.
  - A `SWAYPPLET_PANEL_QUERY=zzzz` render shows the ways forward.
  - Unit tests in `sources.rs`.
  - The frame gate (a per-key local pass is now unthrottled).
- **Depends on:** nothing. S–M.

**A6. Empty and unavailable states on pages.**
- **Scope:**
  - Bluetooth: unavailable and nothing found.
  - Wi-Fi: NetworkManager missing, and a hard-blocked radio where readable.
  - Notifications: Clear all insensitive when empty.
  - Tile "unavailable" stays focusable with a reason (`tiles.rs:505-521`), and `loading` stops fading opacity.
- **Accept:** fixture renders (`SWAYPPLET_NET_FIXTURE`, a BT fixture env if one exists, else the preview `BluetoothService::fixture`).
- **Depends on:** nothing. M; it can split per page.

**A7. Routing: `:quiet` and `:dnd` open Notifications.**
- **Scope:** `ROUTES` notifications row; drop `:quiet` from `crates/settings/src/lib.rs:121` (keep `:shot` and `:capture` unless the owner says otherwise); tests in `panel/src/lib.rs` and `launcher/src/route.rs`.
- **Accept:**
  - `cargo test -p swaypplet-panel -p swaypplet-launcher -p swaypplet-settings`.
  - `SWAYPPLET_PANEL_QUERY=:quiet` renders the Notifications page.
- **Depends on:** nothing. S. (It can land together with the Quiet rename in C2.)

**A8. Names for glyph buttons and correct chevron tooltips (H-K5, H-K7).**
- **Scope:** accessible labels in `ui::button_with(Face::Glyph/Icon)` from the tooltip (`button.rs:63-77`), and tile tooltips by detail kind.
- **Accept:** a unit test that every `Face::Glyph` gets an accessible label; renders unchanged (`render-all.sh compare`).
- **Depends on:** nothing. S.

**A9. field-large 18/400.**
- **Scope:** `components/field.css:183-186`, and a §3.4 doc row.
- **Accept:** design lint; panel and launcher renders in both modes, light over a white document (R2-7).
- **Depends on:** nothing. S.

### Phase B — foundations for the new layout

**B0. Measure first (R2-21).**
- **Scope:** add to `dev/frame-bench.sh` a page-switch step (wtype `:wifi`, Esc, `:audio`, Esc) and a theme-fade step (mode toggle), plus a `--res 2560x1440` run. Record the baseline numbers in the PR.
- **Depends on:** nothing. S. **Do it before B2 and C-anything.**

**B1. Fixed stage in `shell/fit.rs`.**
- **Scope:**
  - `Height::Stage(StageRule)`, measured chrome, `top_stage()`;
  - `on_compact` becomes `Fn(StageFit)` (compact, narrow);
  - unit tests against the spec table with a 61 px bar;
  - Helm scrollers vexpand from small minima, with `elastic_lists` removed;
  - the launcher untouched.
- **Accept:**
  - Renders at 2560×1440, 1920×1080, `SWPP_SCALE=2 --res 2880x1800` and 1200×480: the card's height is equal on the search page and every page (`SWAYPPLET_PANEL_QUERY=:wifi`, `:notif`, `:media`).
  - No "layout continuously requested" in the log.
  - The frame gate.
- **Depends on:** B0. M.

**B2. The stage: a page takes the whole stage; page motion.**
- **Scope:**
  - Restructure into a stack of [search: results + deck] | pages, under the field.
  - `StackTransitionType::None` plus a `SlideBin` 8 px settle on enter/exit curves (`anim.rs` gets `slide_to_with(curve)`), no motion while the surface itself is entering.
  - The page registry (`PageDef`) replaces `ROUTES` and `build_subsheet`, and the prefix list is generated from it.
  - Page titles in plain words (R1-17).
- **Accept:**
  - Filmstrip of `:wifi` then Esc (`dev/filmstrip.sh`): no fill fade, an 8 px move.
  - Reduced motion makes it one frame.
  - The B0 page-switch numbers are within the gate.
  - Routing tests still pass.
- **Depends on:** B1. M–L.

**B3. Doors, default focus, ghost prefix, one-Esc close.**
- **Scope:**
  - The `Door` state.
  - `show_page(name, door)` replaces `flip()`, and `open_page`/`show_notifications` no longer type text.
  - `PageDef::default` with `acts_on_enter`.
  - The typed door's selection fill; Enter, ↓ and Tab semantics.
  - Pointer and outside doors: grab and `set_focus_visible(false)`.
  - `ui::entry::set_ghost` (component variant in `field.css`).
  - The Esc ladder reads `door`.
  - Power default with its fallback.
- **Accept:**
  - `SWAYPPLET_PANEL_QUERY=:power` render: the field ring plus the fill on the mode.
  - A new `SWAYPPLET_PANEL_DOOR=outside::disp` hook: the ghost `:disp`, and one Esc closes (`SWPP_KEYS="-k Escape"`, then a render shows nothing).
  - `SWPP_KEYS=":wifi -k Return"` does **not** turn Wi-Fi off (fixture).
- **Depends on:** A1, B2. M.

### Phase C — the resting card (each one keeps the frame gate green)

**C1. Ribbon out, levels line in.**
- **Scope:** delete `build_telemetry_ribbon`; levels row (mute glyph, slider, tabular %, › to Sound; inert brightness glyph, slider, %, › to Displays); a mute API on `AudioService`; brightness "no backlight" state; sliders' ↑/↓ pass-through (from A1).
- **Accept:** resting renders in both modes over three backgrounds (R2-7); OSD volume keys move the band slider (H §7), checked with a `refresh_audio` render; the theme-fade bench.
- **Depends on:** B2. M.

**C2. The 3×2 deck: radios, Quiet, glyph grammar.**
- **Scope:**
  - Wi-Fi and Bluetooth split tiles. The Bluetooth status comes from the BtState push; the Wi-Fi status from a NetworkSection `Summary` observer, with the NetworkManager watch gated on "Helm shown".
  - The DND tile becomes **Quiet**, and the action row is renamed.
  - `tile_split_with(Detail::{Page, Fold, Leave})` gives ›, ⌄ or ↗ with correct tooltips.
  - Night Light status grammar fixed (§0).
  - Status ellipsizes to the allocation.
- **Accept:**
  - `SWAYPPLET_NET_FIXTURE` renders showing the "Home-5G" and "Off · on Ethernet" statuses.
  - A Bluetooth fixture shows a connected device.
  - The narrow render (`--res 700x900`) keeps the names whole.
- **Depends on:** B2, A6 (tile states). M.

**C3. Five tile states.**
- **Scope:** `unavailable`, `failed` and `working` classes plus status text (`tiles.rs` `wire` and `apply_tile_state`; `tile.css`); one-frame fill swaps.
- **Accept:** a component preview (`--preview components.tiles`) shows all five; contrast tests.
- **Depends on:** C2. S–M.

**C4. Fold over the band.**
- **Scope:** `DurationFold` moves into a band|fold `Stack` (`OverDown`/`UnderUp`, EXPAND); the anchor chevron at fill-3; Esc closes it; it closes when the band collapses.
- **Accept:** `SWAYPPLET_PANEL_FOLD=no-sleep` render: the tiles do not move and the band is covered; the card's height is unchanged.
- **Depends on:** C1, C2. S.

**C5. Actions line; session enders to Power.**
- **Scope:**
  - Quiet verbs (glyph and label, no group fill): Screenshot, Pick colour, Record, Clipboard ›, Settings ↗, Lock, Power ›.
  - Suspend, Log out, Restart and Shut down on the Power page, armed, neutral at rest (R1-8).
  - Power voice strings.
  - Two-line reflow under 720.
- **Accept:**
  - A resting render.
  - `SWAYPPLET_PANEL_QUERY=:power` shows the enders.
  - `SWPP_KEYS="'restart' -k Return"` shows the armed row.
  - The narrow render shows two lines.
- **Depends on:** A3, B3 (Power default), C1. M.

**C6. Now-playing line.**
- **Scope:** latched per open from `MprisService::snapshot()`; body opens Now playing, plus Play/Pause; the list absorbs its 48 px; hidden in compact.
- **Accept:** a render with a fake MPRIS player playing (`playerctl`-compatible test player in the nested session) and one with nothing playing; no timer at rest (A4).
- **Depends on:** B1, B2, A4. S–M.

**C7. Foot line.**
- **Scope:** two resting hints; per-focus and per-selection hints with a pooled caps model; armed status; backend down (needs the elephant error plumbed); the "Tab Windows (N)" hint from the per-open window count cache; hidden in compact.
- **Accept:**
  - Renders: rest; a selected app with windows (`SWPP_KEYS` arrows); `'restart' -k Return` shows "armed".
  - Elephant stopped shows "backend down".
  - The theme-fade bench.
- **Depends on:** B3, C5. M.

**C8. Compact behaviour.**
- **Scope:** the band collapses while the query is non-empty (only on empty↔non-empty transitions); the foot and the Now-playing line are dropped in compact; compact pads.
- **Accept:** a 1200×480 render at rest (everything on screen) and with `SWAYPPLET_PANEL_QUERY=fire` (list ≈ +96).
- **Depends on:** B1, C1–C7. S.

### Phase D — search and page content (parallel once B2 lands)

**D1. Result rows: hover and pointer selection (with the stationary-pointer guard), window rows 80×50 trailing.**
- Files: `launcher/src/lib.rs:1032-1155`.
- Accept: `--mode launcher` and panel renders.
- Depends on: A5. M.

**D2. Bluetooth ⋯ popover → inline fold (Rename / Forget armed).**
- Accept: a fixture render with the fold open and Forget armed.
- Depends on: A1, A3. M.

**D3. Wi-Fi page header and body (R2-17).**
- Accept: the Wi-Fi fixture renders (on, joining, off, airplane, NetworkManager missing).
- Depends on: A6, B3. S–M.

**D4. Notifications page: the Quiet switch row, Clear all plus deferred Undo, Dismiss group Undo; clipboard Clear history with deferred Undo.**
- Accept:
  - Notifications in the nested session through `notify-send`.
  - Clear all shows the Undo row in place.
  - Close before 8 s commits (the store is empty on the next open).
  - Unit tests for the store's pending filter.
- Depends on: B2. M.

---

## 4. Order at a glance

1. **A1–A9** in any order. A1 first: it unblocks keyboard checks in every later render.
2. **B0 → B1 → B2 → B3.**
3. **C1 → C2 → C3/C4 → C5 → C6 → C7 → C8.**
4. **D1–D4** in parallel after B2/B3.
