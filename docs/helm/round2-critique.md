# The Helm, round 1: an independent critique

**Inputs:**
- `requirements.md`
- `round1-decisions.md`, with the owner's answers
- the round-1 board (`board.png`, read in crops)
- `cleanroom/rationale.md`
- the real renders in `round1/current/`

**Not reopened** (the owner has accepted these):
- Power › with Lock at rest
- Quiet
- 3 × 2 tiles plus a levels line
- a page takes the whole stage

Frame numbers are the board's. "Logical" means logical px. Board pixels are at 0.9 zoom.

---

## 1. The resting card is not calmer than today's, and search still does not lead

**What is wrong.** Round 1 moved the controls around, but did not remove any.

**Evidence: the pointer controls at rest.**

| | Pointer controls at rest |
|---|---|
| **Round 1** (frame 1) | 12 tile halves, mute, 2 sliders, 2 level chevrons, 7 actions: **24**. The Now-playing line adds about 4 (frame 11): **28**. |
| **Today** (`helm-dark.png`) | 6 ribbon controls, 8 tile halves, 10 glyph buttons: **24**. |

H-P6 calls 25 "too many", and round 1 sits at or above it.

**Evidence: the text on the card outside the results.** Round 1 has about 34 separate text runs:
- 6 names and 6 status lines,
- 2 percentages,
- 7 action labels,
- about 13 foot words and keycaps.

Today has about 5.

**Evidence: how much room search gets.** The type and the space rank the deck above the field:
- The tiles carry title-sm 15/600 names on fill-2.
- The field's query is 13/400 on fill-1 (decision 13).
- So the largest, boldest text at rest is "Night Light", not the omnibox.
- The deck and the foot take 16 + 208 + 36 = **260 px of a 616 px card**. The list gets 280.

**Fix:**
- **The query.** Set it at **title 18/400**, as clean had it. Decision 13 was not one of the accepted items, and 13/400 in a 40 px field reads as a filter box.
- **The foot at rest.** Keep two hints, `:` pages and `Ctrl ↓` controls. Show ↑↓, ↵ and Esc only once the user moves off the default (a power user knows them; §1.2). The foot drops from 9 keycaps to 2.
- **The actions line.** Remove its fill-1 strip, so it reads as quiet verbs and not as a fourth slab. The tiles keep the only fills in the deck.
- **Then measure again.** Aim for at most 20 resting controls, and treat the Now-playing line as part of that budget (item 9).

## 2. Opening a fold moves the tile you just clicked out from under the pointer

**What is wrong.** The deck is anchored to the bottom (rationale §3, "a fold takes room from the list above"). So the No Sleep durations fold pushes both tile rows **up** by the fold's height.

**Evidence:**
- Frame 1: the No Sleep row sits 373 board px below the field.
- Frame 8: the same row sits 324 board px below the field.
- That is about 49 board px, or about **54 logical px of jump**, on the very chevron that was just pressed.
- A second click to close the fold lands on the row above (Wi-Fi / Bluetooth / Night Light).
- The same happens for every row-1 fold: the *Failed* "reason + Try again" fold and the *Unavailable* reason fold (frame 13).

**Fix.** A fold under the tiles **covers the levels and actions band**: it is 96 logical px tall (40 + 8 + 40 + 8) and opens downward in place.
- Nothing above the fold moves, and the list never shrinks.
- In compact this is also what keeps the list alive (item 3).
- The levels and actions come back when the fold closes.
- Focus is trapped naturally: Esc returns to the chevron, which has not moved.

## 3. Compact breaks as soon as anything transient appears, and the §5.5 compact defect is not fixed

**What is wrong.**
- Compact gives the list a fixed **80 px** (2 rows), next to a deck of 112 + 48 + 48 and a 28 px foot.
- Frame 7 shows 2 rows. Today shows 1.5. The defect §5.5 names ("the primary, search, loses the most") is still there.
- The fixed stage makes it worse:
  - The Now-playing line costs 48. The list drops to **32 px, under one row**.
  - A fold costs about 52. The list drops to **28 px**.
  - Both together leave a negative list.
- H-F2 says "the lists just show fewer rows". Here they show **zero**.

**Fix:**
- With item 2, a fold no longer costs list height.
- Hide the Now-playing line in compact. It is a door only, and `:media` and the bar still reach Media.
- **While the query is non-empty in compact, collapse the levels and actions band** (the tiles stay). The list grows from 80 to 176, about 4 rows. At rest, with an empty field, every control is on screen as H-F2 demands.
  - Write the reason down: "the deck stays on screen at rest; while typing, results own the stage".
  - Or drop the foot in compact (+28). It is the cheapest saving and needs no owner call.

## 4. The frames contradict the focus spec they claim to implement

**What is wrong.** Decision 11 adopts clean §4: "page opened by a typed prefix: **the field keeps focus**, so `:wifi home` can be typed on (H-N11)". Yet every typed-prefix frame shows the field without its ring and a focus ring inside the page, with the foot offering ↵ on that page control:

| Frame | Focus ring on |
|---|---|
| 3 (`:wifi`) | Turn on |
| 5 (`:media`) | Open Spotify |
| 6 (`:notif`) | Undo |

Frame 8 shows **three** accent outlines at once:
- the field ring,
- the open No Sleep chevron,
- the "1 hour" chip.

That breaks H-K4 and §3.2's "one focus ring".

**Fix.** Write one rule and redraw the frames to it:
- **Typed door.** The field keeps the caret and the ring. The page's default control gets the **selection fill** (fill-2, as on a result row), not a ring. ↵ activates it, and ↓ or Tab moves real focus into the page.
  - This matches the omnibox model "focus never leaves the field" (§5.3), and ↵ is never dead.
- **Pointer or bar door.** Focus goes to the page's default control. The ring shows only after the first key (`:focus-visible`).
- **An open fold's chevron** shows "open" with fill-3 only, never an outline.

## 5. The contrast evidence is not valid; the board's glass is not the real material

**What is wrong.**
- The board overrides the tints to `--tint .56` (dark) and `.42` (light). Requirement §3.1 fixes them at **0.50 and 0.30**.
- Light mode (frame 9) is drawn on **flat grey**. The rationale itself (§10 Glass) says the contrast test "must run with the worst wallpaper, not a mid-grey".
- The real renders (`helm-dark.png`, `c-light.png`) show the compositor's glass reading **bright and busy** over the marble wallpaper. The CSS mock reads as a dark navy slab. Nothing in the mock predicts the real legibility.
- The riskiest text is exactly what round 1 added, all in caption 11 at `--fg-faint`:
  - the foot (white at 0.46 alpha; dark ink at 0.50),
  - the "Appearance › Night light" places,
  - the "9 results" count,
  - "Managed by auto-cpufreq".

**Fix:**
- Re-render the board at **0.50 / 0.30** over three backgrounds: the marble wallpaper, a white document window, and a black terminal.
- Give an APCA Lc number for each text level in each mode.
- Move the foot to **label 12 at `--fg-muted`**. A discoverability line that cannot be read does nothing.
- Keep the 11 px faint level for metadata that is truly optional, such as places.

## 6. Night Light reads as on while it is off; the status grammar is inconsistent

**What is wrong.**
- Frame 1: the Night Light tile has a grey (off) disc and the status line **"Sun · 3200 K"**.
- The search row in frame 2 says "Off · Sun · 3200 K".
- Frame 11's foot says "Night Light is off".
- §3.6 says the status line says *why it is on*, so an off tile that shows a schedule reads as on.
- Frame 13's *Working* state reads "Turning on…". Clean §6.1 says the status is "unchanged" while working.

**Fix:**
- Off with a schedule: **"Off · on at sunset"** (or "On from 16:12").
- On: "Sun · 3200 K".
- *Working*: "Turning on…", and amend the five-state table to match.
- Apply the same grammar to Quiet ("Quiet from 22:00" means off with a schedule, so write "Off · quiet from 22:00").

## 7. MUSTs and constraints that round 1 does not meet, or has not shown

- **H-K4 / §3.2, one focus ring:** broken in frame 8 (item 4).
- **H-F2, lists keep rows in compact:** broken with Now-playing or a fold (item 3).
- **§5.5 DEFECT, compact search loses the most:** not fixed (2 rows against 1.5).
- **H-P2, the Helm must not repeat the bar:** the Now-playing line carries ⏮ ⏯ ⏭ (frame 11), and the bar already shows the same transport (bottom right of `helm-dark.png`).
- **§8.7 Backup:** missing from the Power page (frame 4). Backup is listed content, with a status chip and *Back up now*.
- **§3.6 Voice:** "Managed by auto-cpufreq" and "changing it needs **root**" (frame 4) name a tool and a mechanism. The requirement text quotes the first one, but the voice rule wins. Use "Set by the system's power manager" and "Set in the firmware".
- **H-N12 against the rename:** `:quiet` is an **Alerts settings** prefix. After DND became Quiet, typing `:quiet` + Enter closes the Helm into settings instead of reaching the Quiet switch or Notifications (item 10).
- **§8 "every page needs empty, loading, unavailable and error states":** shown only for Wi-Fi off (frame 3), Media empty (frame 5), search no-match and backend down (frame 10), and tiles (frame 13). There is nothing for Bluetooth, Displays, Sound, Clipboard, Power or the levels. The brightness "No backlight" state (§7 DEFECT) is written in rationale §6.1 but never drawn.
- **§6.2 / clean §5, Undo window:**
  - The board says "Undo for **3 s**" (frame 6 foot).
  - The rationale says **8 s**.
  - Decision 12 says "one window of 3 s", which was meant for *arming*.
  - Three seconds is too short to notice that 12 notifications vanished.
  - **Fix:** arm 3 s, Undo 8 s, stated separately.
- **Clean's "at most one page-level control in the header":**
  - Wi-Fi has Airplane mode plus the Wi-Fi switch (frame 3).
  - Notifications has the Quiet switch plus Clear all (frame 6).

## 8. The most used pages and states have never been drawn

**What is wrong.** Round 1 drew Wi-Fi *off*, Power, empty Media, Notifications and a compact Sound. The board's own footnote admits that Bluetooth's inline fold is "shown only as the shared fold pattern". The frames still missing, in priority order:

1. **Wi-Fi on:**
   - the current connection card with its stage line ("Getting an address…"),
   - the networks list with 8 rows and "Show all N",
   - Scan,
   - the inline password fold with peek,
   - "Wrong password" keeping what was typed,
   - captive portal and "No internet".

   This is the page people open most.
2. **Bluetooth:**
   - Connected (battery %), My devices, and Nearby · searching…,
   - the **pairing code** ("Does Keyboard show 123 456?"),
   - the **inline Rename / Forget fold** that replaces `⋯` (decision 20), with Forget armed,
   - an error on a row with Try again,
   - nothing found,
   - off,
   - no adapter.

   Today's page (`c-page-bt.png`) shows six devices with a visible *Connect* on each. Round 1 must prove its row grammar is as fast.
3. **Displays:**
   - with an **extra screen** in each state: searching, starting, on with *Stop*, and a problem line,
   - "Profiles that fit" with *Apply*,
   - opened **from the bar's warning glyph** (H-N3), with default focus on the extra-screen control.
4. **Sound, full:**
   - more than 100 % in the warning fill,
   - Bluetooth profile chips,
   - Apps,
   - Input with **Test microphone** (the meter),
   - "sound server not answering".
5. **Clipboard:**
   - the list,
   - a restore (the old page-collapse defect),
   - Clear history → Undo,
   - empty and unavailable.
6. **Prefixes (bare `:`) on a full stage:** a gutter of 150 px with mono prefixes, the rows now selectable, narrowing as you type.
7. **Now playing:**
   - the page with a player (art, progress, transport),
   - the **Now-playing line at rest in compact and in light mode**.
8. **Search states:**
   - Tab → the windows sub-list, and the shake,
   - the calculator row (52 px, 18/600),
   - a typed armed Restart row ("Press Enter again"),
   - long names,
   - Quiet with context ("Quiet: screen shared", with its override).
9. **Doors:**
   - the summary card → Notifications (H-N4),
   - settings search → a page (H-N5),
   - a new output appearing while open (H-S3).

**Fix:** round 2 draws items 1–4 at the fixed stage, with keyboard focus visible, before more resting-card polish.

## 9. The Now-playing line is not really contextual, and it adds controls

**What is wrong.**
- "Only while a player has state." Media players keep reporting *Paused* indefinitely: a Spotify window paused yesterday still has state.
- So the line is effectively **permanent** for anyone who leaves a player open. The list is then 232 for good, and there are 28 resting controls.
- Its transport repeats the bar (H-P2).
- It also sits between the list and the tiles, so the geometric ↑ from the top tile row (clean §4) now lands on it, not on the field. The spec does not cover this.

**Fix:**
- Show the line only while the status is **Playing**.
- Make it a single body that opens Media, with at most Play/Pause. Prev and Next live on the bar and the page.
- Write down that ↑ from the tiles goes to the line, then the field.
- Hide it in compact (item 3).

## 10. The Quiet rename collides with the prefixes and the typed names

**What is wrong.**
- `:quiet` routes to settings › Alerts on Enter (§4.3 H-N12).
- With the tile and the page header now saying "Quiet", the obvious typed door does the wrong thing and *closes the Helm*.
- H-D1's synonyms list "dnd, quiet, silence, notifications". It must keep "do not disturb" and "dnd", now that the label no longer says them.

**Fix:**
- Make `:quiet` (and a new `:dnd`) open **Notifications**, where the Quiet switch sits in the header.
- Leave Alerts on `:alerts`.
- Add "do not disturb" to the synonyms.

## 11. F6 and Ctrl+↓ are hard to discover, and the foot's key hints are inaccurate

**What is wrong.**
- **F6 is a brightness key on ThinkPads.** The renders show a ThinkPad dock, and on these keyboards F5/F6 send brightness unless Fn-Lock is on. So "F6 Controls" (frames 1 and 11) often won't reach the Helm at all. Ctrl+↓ is never shown.
- **↓ never reaches the deck.** The list is clamped (§5.3) and, with an empty query, holds all apps. Tab is taken by Windows.
- **"Tab Windows" shows on every row**, including rows with nothing to list, so the hint advertises a key that shakes.
- **↵ and Space disagree.** Frame 11's foot says "Space Turn on · ↵ Open" on a tile body. The focus table says Enter *toggles* the body.

**Fix:**
- Advertise **Ctrl+↓** ("Ctrl ↓ Controls") as the primary key, and keep F6 as an alias.
- Show "Tab Windows" only when the selected app has windows; draw the count as the row's caption.
- Enter and Space both toggle a body. ↵ "Open" belongs only to chevrons.

## 12. Doors from outside the Helm: two Escs, and a field that says nothing

**What is wrong.**
- **Esc twice.** A click on the bar's warning glyph (H-N3) or the summary card (H-N4) opens a page. H-N7 then needs **two Escs** to dismiss what a single click opened: page → search → closed.
- **A requirement conflict nobody settled.** H-N6 says "every open lands on search", which contradicts H-N3 and H-N4.
- **An empty field.** A page opened by pointer shows the placeholder "Type to search everything" (frame 4), which teaches nothing.
- **An unsafe default.** The Power page's default focus is **Lock**, so a stray Enter after Power › locks the screen.

**Fix:**
- On a page opened by pointer or from outside, show the page's prefix as **ghost text in mono, faint** (`:power`). It teaches the typed door at zero cost.
- For doors from *outside* the Helm, make Esc close (one step). Write it as an amendment to H-N7, and amend H-N6 to say "except H-N3, H-N4 and H-N5".
- Give Power a neutral default focus: the power-mode control, or the first section. Do not use Lock.

## 13. Motion: the page crossfade is a constraint risk and has no direction

**What is wrong:**
- **A key-colour risk.** A 200 ms crossfade of the whole stage fades every fill (tiles, groups, the selected row) toward the card colour. §3.1 forbids exactly that ("no translucent fades of fills back to the card colour"; near-key pixels drop, so the fill ghosts dark).
- **No direction.** Forward and back are identical, so nothing tells the user that a page is "deeper".
- **No link to the door.** The door was a chevron at the bottom of the card (Wi-Fi tile, levels). The page's Back is about 450 px away at the top-left, and the deck that held the door vanishes in the same frame.
- **No motion for the Undo row.** Nothing specifies how it enters and leaves.
- **Fold timing.** The fold's 200 ms `expand` is fine. With item 2 it only reveals downward.

**Fix:**
- Swap the fills **in one frame**.
- Animate only the content (text and glyphs): an **8 px rise with fade on `enter`** (300 ms, decelerate) for forward, and an 8 px fall on `exit` (200 ms, accelerate) for back. Use transforms only, so the card is never repainted per frame.
- Test the existing crossfade on swayfx's key colour before keeping it, since today's build already crossfades.
- Put the in-place growth (decision 24) back on the roadmap as the real answer to the door-to-Back distance.

## 14. Sizing on real outputs (the numbers)

The usable height assumes a bar of about 40 at the bottom. The rationale's `list = clamp(80, avail − 336, 280)` is used, with `avail = usable − 32`.

| Output (logical) | Usable | Card | Top → bottom | Verdict |
|---|---|---|---|---|
| 1440 × 900 (the laptop at scale 2) | ~860 | 616 | 215 → 831 | **29 px above the bar, 215 px of gap above.** The card fills 72 % of the height and looks bottom-heavy, the opposite of "stands on the screen". |
| 1920 × 1080 | ~1040 | 616 | 260 → 876 | Fine. |
| 2560 × 1440 | ~1400 | 616 | 350 → 966 | Fine. The list caps at 7 rows by design. |
| ~450 short | ~410 | 396 (compact) | 16 → 412 | **Overlaps the bar zone by 2 px, with no margin.** It fits only if "450" means usable height. |
| ~600 wide window | n/a | 568 wide | n/a | The tiles are 173 px. The text column is **79 px**, so "Night Light" (about 82 px at 15/600) truncates and "Quiet until 07:00" becomes "Quiet unti…". The actions collapse to icons, which is hover-only (H-K6). |
| ≤ 480 wide | n/a | n/a | n/a | Tiles in 2 × 3 plus stacked levels make a deck of about 300 px. On anything short as well, compact leaves no list at all. Not drawn. |

**The formula is also ambiguous.** "Below 120 the compact paddings apply" conflicts with "compact stage 300", whose list is fixed at 80. Between 416 and 456 of `avail`, it is unclear whether the card is 396 or `316 + list`.

**Fix:**
- **Position.** Use `top = min(0.25 × usable, 0.4 × (usable − card))`. On 900 that puts the card about 98 from the top, with balanced margins. Or cap the list at **232** below 950 usable (card 568).
- **Compact.** Define it as one rule: `list = clamp(80, avail − 316, 280)` with the compact pads whenever `avail − 336 < 120`.
- **Below a 720 px card:**
  - drop the chevron's separate 34 px cell to 28,
  - let the status line take two-thirds of the body,
  - reflow the actions onto two lines rather than to icons.
- **Draw** one frame each at 568 × 410 and 368 wide.

## 15. Chevron and glyph grammar is no longer one grammar

**What is wrong:**
- **The same glyph leaves the Helm.** The Night Light chevron opens *settings* and closes the Helm (§6.1), yet it is the same › as the page chevrons.
- **Clipboard has no ›.** It opens a page, while Power › does have one.
- **Two identical glyphs behave differently on the levels line.** The speaker glyph is a button (mute). The sun glyph looks identical but is inert.
- **The levels' chevrons sit hard against the "50 %" value**, so the value and the door read as one control.

**Fix:**
- **›** opens a page, **⌄** opens a fold, **↗** leaves the Helm. Apply this to the Night Light chevron and to "Open the full mixer".
- Give Clipboard a › too ("Clipboard ›").
- Make the sun glyph `--fg-faint` with no hover, or make the mute a filled small control so the two clearly differ.
- Put 8 px of space or a seam between the value and the chevron.

## 16. Wi-Fi page: three controls do one thing

**What is wrong.** Frame 3 has three controls that turn Wi-Fi on, all on one sheet:
- the header switch,
- the body's *Turn on*,
- the deck tile one Esc away.

Airplane mode is drawn as a **chip**, which looks like a filter, not a switch.

**Fix:**
- The header keeps the Wi-Fi switch only.
- The empty state's *Turn on* goes, and the empty-state text points at the switch.
- Airplane mode becomes a switch row at the top of the body. It is a radio state, not page chrome.

## 17. Power page details

**What is wrong:**
- **A read-only control looks operable.** Power mode is "Managed by …", yet the Saver / Balanced / Performance segmented control is drawn fully live, with Balanced marked.
- **Ellipses that promise a dialog.** "Log out…" and "Shut down…" suggest a dialog; they arm on the face instead.
- **Backup is missing** (item 7).
- **The armed Restart is said three times:** on the face, in the warning line, and in the foot.

**Fix:**
- When the mode is read-only, draw it as a row (`Balanced · Set by the system's power manager`), not a segmented control.
- Drop the ellipses.
- Add the Backup section.
- When armed, drop the foot status: the face and the warning line are enough.

## 18. Notifications page details

**What is wrong:**
- The Undo row shows at the **top**, but the dismissed group was elsewhere, so the user loses where things were.
- The header holds both the Quiet switch and Clear all.
- With the deck hidden on the page, the Quiet switch is the only Quiet control there. That is fine, but it was drawn with a "name pending" tag that the owner has now settled.

**Fix:**
- Put the Undo row **in place** of what was removed (clean §5 says this; frame 6 does not).
- Move the Quiet switch to the first body row ("Quiet · Off · Quiet from 22:00") and leave Clear all as the one header control.
- Remove the pending tags everywhere.

## 19. What today's real Helm does better

- **It is calmer.** About 5 text runs outside the results against about 34, and a ~580 px card against 616 (item 1).
- **Results scan better.** Today's two-line app rows (name over subtitle) scan faster than round 1's inline "Slack Slack Client for Linux", where the name and the description run together at one baseline. Either stack them at 48, or put the subtitle at `--fg-faint` with 12 px of space, so the name ends visibly.
- **Its glass reads as glass.** The real material shows the wallpaper. Round 1's mock darkens it into a slab (item 5), so the redesign looks better on the board than it will on screen.
- **Its device pages show the verb on every row** (Bluetooth *Connect*, Sound *Rename*). Round 1 has not yet shown that its fold-based rows keep that one-click speed (item 8).

## 20. Cost of the theme fade and the frame gate is unmeasured

**What is wrong.** Every item below is a widget restyled per step of the 500 ms theme fade (§10). The rationale names "the search page with results" as the worst case:
- 6 tiles, each with body, chevron, disc and 2 labels,
- 7 labelled actions,
- a pooled foot of about 9 keycaps,
- the Now-playing line,
- a "9 results" counter in the field that relayouts on every key.

**Fix:**
- Measure the theme fade with the full round-1 resting card before round 2 adds more.
- Drop the per-key counter, or make it a fixed-width label.
- With item 1, the foot drops to 2 keycaps at rest.
