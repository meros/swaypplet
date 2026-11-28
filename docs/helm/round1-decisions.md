# The Helm, round 1: the current build against the clean-room redesign

**Inputs:**
- The current Helm, from real renders in a nested headless sway at main 209b0e0. It is called *current* below.
- The clean-room redesign (`cleanroom/index.html` and `rationale.md`), made from `requirements.md` alone. It is called *clean*.

The verdict uses three words:
- **take**: from clean.
- **keep**: from current.
- **merge**: a mix of the two.

## What the renders show about the current build

- **The ribbon draws as much as the search field does.** The two sliders and the two pills sit above the field. Neither pill shows any state.
- **Pages float in a body at the height of the tallest page.** The Notifications, Media and Clipboard pages leave about 300 px of empty glass. Media with no player shows only a header.
- **Search rows sometimes show a program path as their subtitle** (`/nix/store/…/bin/ghostty …`).
- **Compact mode squeezes the wrong thing.** At 480 px tall the results list keeps about 1.5 rows, while the ribbon and the deck keep their full size.
- **What works and should survive:**
  - The width of 800.
  - The 52 px split tiles, with their status lines.
  - The prefix list.
  - The inline duration fold.
  - The quiet 40 px action groups.
  - The live elephant results.

## Decisions

| # | Topic | Verdict | Why |
|---|---|---|---|
| 1 | Card width 800, centred, top at ¼ | **keep** (both agree) | The owner chose it, and the clean room arrived at it on its own. |
| 2 | Card height | **take**: one fixed height per output (stage 504, compact 300) | The current build already stands at the height of its tallest page, by accident (GtkStack homogeneous). Clean makes it deliberate and measures it from the output, never from the content. That ends re-fitting and settles open question §12.4. |
| 3 | Ribbon | **take**: dissolve it. The field is the first thing in the card. | "One primary" says the search field should lead. The two pills held no state and were doors only. |
| 4 | Wi-Fi and Bluetooth as split tiles with state ("Home-5G", "AirPods Pro") | **take** | It gives the radios the body-toggles, chevron-opens rule, and finally shows what the bar does not. Bluetooth's "connected device" is not on the bar. |
| 5 | Six tiles in 3 × 2 | **take**, rename DND to **Quiet**: *ask the owner* | Six on one line is 121 px per tile, which is too narrow. "Quiet" matches its own status lines, but it is a name change, so the owner decides. |
| 6 | Levels line (volume and brightness under the tiles, 40 px, mute icon and chevron) | **take** | The sliders stay reachable at rest (§7 MUST) at the deck's height grid. The chevron is the page door, which replaces the glyph-as-door that no one could read as a button. |
| 7 | Session enders (Suspend, Log out, Restart, Shut down) move to the Power page behind **Power ›**; Lock stays at rest | **take**: *ask the owner* | It gives Power & system its missing pointer door and gets session enders away from a stray click. It reverses the 7220c77 layout, which kept them on the deck since June, so the owner decides. |
| 8 | Restart and Shut down neutral at rest, danger only when armed | **take** if 7 is taken | Behind a door they always ask, and the colour arrives when it matters. |
| 9 | Now-playing line, only while a player has state; it is Media's door | **take** | Media gets a door without a permanent control. It is static, with no progress at rest (no ticking). The list shrinks by 48 while something plays, a known and accepted layout shift between opens, never within one open. |
| 10 | Foot line with key hints ("↑↓ Move · Enter Open · Tab Windows · Esc Close") | **merge**: keep the line, and make it the quiet status line too (backend down, armed for 3 s) | It is the discoverability that the typed deck and F6 need. Cost: two labels plus pooled keycaps, swapped on selection change only. Measure it against the theme fade. |
| 11 | Focus model (window keys in bubble phase, the search entry's key capture, page default focus, F6 or Ctrl+↓ into the deck, an Esc ladder) | **take** | It fixes the worst defect found (H-K2). The tables in clean §4 become the spec. |
| 12 | Confirmation: arm on the face for what can't be undone (Restart, Shut down, **Log out**, Switch user, Forget), Undo for what can (Clear all, Clear history, Dismiss group) | **take**, with one window of **3 s** | One pattern, built from today's `ui::arm`, whose window drops from 6 s to 3 s (the typed path already uses 3 s). Undo fits what the design system already does for Reset. |
| 13 | Query text 18/400 | **keep** the current large field at body size | The clean design bends the type scale for taste. The field already leads through its size and its accent ring. |
| 14 | Window thumbnail 80 × 50, trailing | **take** | Three rows at 112 × 70 would eat the list, and trailing keeps one icon rail. |
| 15 | Pointer hover on rows, and pointer motion moves the selection | **take** | It fixes a defect. Selection still changes in one frame. |
| 16 | Pages built lazily | **keep** eager build for now | The eager build is what the frame gate has passed, with no first-visit jank. Revisit only if the theme fade measures worse with all pages built. |
| 17 | Page titles in plain words (Sound, Now playing, Power & system, Displays) | **take** | §3.6. Prefixes are unchanged. |
| 18 | No-results rows (search the web, run as command, look in settings, search files); backend-down line in the foot | **take** | It fixes defects. |
| 19 | Five tile states (off, on, working, failed, unavailable with a reason) | **take** | It fixes defects; it is the Android model. |
| 20 | Bluetooth `⋯` popover becomes an inline fold | **take** | It removes the last popover. |
| 21 | Program path as a subtitle | **fix** (not in either design) | Show the app's generic name or comment, else nothing. |
| 22 | Compact | **merge**: keep the rule "every control keeps its place and size". With the fixed stage, a page replaces the deck and gets 252 px instead of 80. | The owner's rule stands. The renders show the gain that matters is on pages, not at rest. |
| 23 | Background apps as result rows; window-layout typed actions | **defer** | Roadmap items, out of scope for the Helm's layout. |
| 24 | Growing in place from the door (shared-element motion) | **defer** to after the frame gate on 4K | The clean design marks it optional, and it is the one thing that would repaint the card per frame. |

## Still open for the owner (asked on a card)

- **Q1** Session enders behind Power › (decision 7), or kept at rest?
- **Q2** DND renamed to Quiet?
- **Q3** Six tiles in 3 × 2 with the radios included, or the radios kept out of the tiles?
- **Q4** Anything in the clean redesign you want to push further, or reject outright?

## Owner answers (2026-11-28)
- Q1 Session enders behind **Power ›**: yes (Lock stays at rest).
- Q2 DND → **Quiet**: yes.
- Q3 Six tiles 3×2 with radios, levels under the tiles: yes.
- Q4 (pages) An open page **takes the whole stage**; the deck hides until Esc: yes.
