# The Helm, round 2: round 1 against an independent critique

**Inputs:**
- Round 1 (`round1-decisions.md`, together with the owner's answers: Power ›, Quiet, a 3 × 2 deck with radios and a levels line, and a page that takes the stage).
- An independent critique of round 1 (`critique.md`, 20 items), written by a reviewer who had no part in it.
- The real renders of the current build.

The owner's four answers are fixed. This round makes round 1 calm, correct and complete.

The **Item** column gives the critique item each decision answers.

## Decisions

| # | Item | Decision | Why |
|---|---|---|---|
| R2-1 | 1 | **The query is set at 18/400**, a new "field-large" text style added to the design system. This reverses round-1 decision 13. | With six tiles named at 15/600, a 13 px query let "Night Light" outrank the omnibox. The one primary must lead through size, not colour. |
| R2-2 | 1 | **The foot at rest shows two hints:** `:` pages and `Ctrl ↓` controls. More hints appear only once focus or selection leaves the default. The foot is label 12 at `--fg-muted`. | It cuts about 9 keycaps of resting text, and it stays legible through the glass. |
| R2-3 | 1 | **The actions line loses its fill strip.** It is quiet verbs (glyph and label, no fill). The tiles keep the deck's only fills. | One slab fewer, and the hierarchy reads search → switches → verbs. |
| R2-4 | 2 | **A fold under the tiles opens downward over the levels and actions band** (96 px) and never moves what is above it. | The tile you just clicked stays under the pointer. In compact the fold costs no list height. |
| R2-5 | 3 | **Compact:** the Now-playing line is hidden and the foot is dropped. **While the query is not empty, the levels and actions band collapses**, so the list grows from 80 to about 176. At rest every control is on screen. | It keeps H-F2 ("the deck stays on screen") at rest, and it fixes the §5.5 defect (search lost the most). The reason is written down: *at rest the deck owns the stage; while typing, the results do.* |
| R2-6 | 4 | **Focus rule.** *Typed door:* the field keeps the caret and the ring, and the page's default control gets the **selection fill** (↵ acts on it; ↓ or Tab enter the page). *Pointer or outside door:* real focus goes to the page default, and the ring shows only after the first key. An open chevron shows `fill-3`, never an outline. **Only one ring is visible at any time.** | It matches the omnibox rule "focus never leaves the field", and it settles H-K4. |
| R2-7 | 5 | **Mockups use the true tints**, 0.50 dark and 0.30 light, over three backgrounds: the marble wallpaper, a white document and a black terminal. **Caption 11 at faint is kept for optional metadata only.** An APCA pass on the real material is required at implementation. | A mock that darkens the glass into a slab predicts nothing about legibility. |
| R2-8 | 6 | **Status grammar:** on gives the reason ("Sun · 3200 K"). Off with a schedule gives "Off · on at sunset" or "Off · quiet from 22:00". Working gives "Turning on…". | An off tile must not read as on (§3.6). |
| R2-9 | 7 | **MUST fixes:** Backup goes back on the Power page. Voice: "Set by the system's power manager" and "Set in the firmware", with no tool names. **Arm is 3 s, Undo is 8 s**, stated as separate windows. | These are requirements round 1 had dropped. |
| R2-10 | 10 | **`:quiet` and a new `:dnd` open Notifications**, where the Quiet switch is. The Alerts settings pane keeps `:alerts` only. "do not disturb" and "dnd" stay as synonyms. | The rename made `:quiet` a trap: it closed the Helm into settings. |
| R2-11 | 9 | **The Now-playing line shows only while a player is *Playing*.** It is one body that opens Now playing, plus Play/Pause. There is no Prev or Next (the bar has them, H-P2). ↑ from the tiles goes to it, then to the field. | A paused player kept the line forever and repeated the bar. |
| R2-12 | 11 | **`Ctrl ↓` is the advertised way into the controls**, with F6 as an alias. "Tab Windows" is hinted only when the selected app has windows, and the row shows the count. **Enter and Space both toggle a tile body**; "Open" is used only for a chevron. | On ThinkPads F6 is a brightness key, and a hint must never advertise a shake. |
| R2-13 | 12 | **A door from outside** (the bar glyph, the summary card, settings search) **closes on one Esc**. A page opened by pointer shows its prefix as faint mono ghost text in the field (`:power`). **Power's default focus is the power mode**, not Lock. This amends H-N6 and H-N7 explicitly. | One click in deserves one key out. The ghost text teaches the typed door. A stray Enter must not lock the screen. |
| R2-14 | 13 | **Page motion:** fills swap in one frame. Content moves 8 px and fades: forward rises on `enter` (300 ms, decelerate), back falls on `exit` (200 ms, accelerate). It uses transforms only. The Undo row appears in place and leaves on `exit`. | It honours the key-colour rule (§3.1), and it gives direction. Growing in place stays deferred. |
| R2-15 | 14 | **Sizing:** `top = min(0.25 × usable, 0.4 × (usable − card))`. Below 950 usable px the list caps at 232 (a 568 card). Compact is one rule: `list = clamp(80, avail − 316, 280)`, with compact pads when the list would be under 120. **Under a 720 px card:** the chevron cell is 28, the status line takes two-thirds of the body, and the actions reflow to two lines instead of becoming icons. | The laptop at 1440 × 900 had the card 29 px above the bar, and narrow windows truncated tile names. |
| R2-16 | 15 | **Glyph grammar:** › opens a page, ⌄ opens a fold, ↗ leaves the Helm. That makes Night Light ↗ and the full mixer ↗, and Clipboard gets ›. The brightness glyph is inert faint. There is an 8 px gap between a value and its chevron. | One grammar, readable before a click. |
| R2-17 | 16 | **Wi-Fi:** the header holds only the Wi-Fi switch. Airplane mode is a switch row at the top of the body. There is no "Turn on" button in the empty state. | Three controls doing one thing becomes one. |
| R2-18 | 17 | **Power:** a read-only power mode is a row, not a segmented control. No ellipses on verbs that arm. Armed state is said twice (the face and the warning line), not three times. | Honest controls. |
| R2-19 | 18 | **Notifications:** the Undo row sits **in place** of what went. The Quiet switch is the first body row. The header keeps only Clear all. | One header control per page. |
| R2-20 | 19 | **Keep the current two-line result rows**, name over subtitle (48 px), from today's build. | They scan faster than the inline name and subtitle. |
| R2-21 | 20 | **Implementation gate:** before building more, measure the theme fade and the open-close frame gate with the full resting card. There is no per-key result counter in the field. | The widget count is a cost; the field must not relayout per key. |
| R2-22 | 8 | **Draw the pages the most use goes to:**<br>• Wi-Fi on: the joining stage, 8 rows plus "Show all", the password fold with Wrong password.<br>• Bluetooth: pairing code, the inline Rename/Forget fold with Forget armed, a row error, nothing found.<br>• Displays opened from the bar glyph, with the extra screen on.<br>• Sound in full: over 100 %, profile chips, apps, the mic test.<br>• Clipboard with Undo.<br>• Prefixes on the full stage.<br>• Now playing.<br>• Search states: Tab to windows, the calculator, an armed Restart row. | Round 1 never proved its row grammar on the busy pages. |

## Rejected from the critique

- **A budget of at most 20 resting pointer controls**, which would mean merging the shots into a fold. Not taken: H-P6 is about *doors to pages*, and every page still has one. The shots are frequent, and a fold would add a click. Calm is bought with R2-1 to R2-3 instead.

## Owner answers (2026-11-28)
- Query at **18 px** (field-large 18/400): yes.
- Screenshot, Pick colour, Record stay **three separate actions** (no Capture fold).
- No further reactions; round 3 proceeds on the open items.
