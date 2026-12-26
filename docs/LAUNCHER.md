# Launcher

The search at the top of the Helm card. `posture launcher` opens the Helm on
it. Code: `crates/launcher/src/` finds and runs, and
`crates/panel/src/search_sheet.rs` and its folder draw the results. Settings: the Launcher tab
(`launcher` in the settings file, docs/SETTINGS.md). The field is the one
primary on the card: a row tall, the query at 18/400 (field-large,
docs/design-system.md §3.4).

## What a query can be

| Typed | Lists | Enter |
|---|---|---|
| nothing | what you launch most, then the installed apps | launches |
| `firefox` | apps, open windows, commands, pages and the other kinds switched on | launches the row; a page row opens that page |
| `dark`, `blur` | a setting the words name, above the apps; one they only start, below them (docs/SETTINGS.md, Search) | opens the settings on that row and lights it |
| `2*21`, `sqrt 2` | a `= 42` row on top when the text is arithmetic | copies the result |
| `=expr` | the calculator only; what it cannot read goes to elephant's `calc` (units, currencies) | copies |
| `>cmd` | a "Run cmd" row, then commands on `PATH` from elephant's `runner` | runs `$SHELL -c cmd` through sway's `exec`, so it outlives the panel |
| `:prefix` | the Helm card's pages (unchanged; a bare `:` lists them) | |

Tab on an app row shows every open window of that app as live cards
(`crates/panel/src/cinemascope.rs`).

## Where results come from

The installed apps are read from their desktop entries (`apps.rs`): the
user's data directory first, then `XDG_DATA_DIRS`, each time the launcher
opens. An app is started by the compositor's `exec`, so it outlives the panel;
a terminal program runs in `xdg-terminal-exec`, `$TERMINAL`, or the first
known terminal installed.

Elephant (the walker daemon) is optional. When it runs, it is asked over its
socket for the other providers the Launcher settings switch on
(`sources::providers`): commands on `PATH`, clipboard, web search, files, and
units and currencies. Without its socket those kinds are left out, "Search
the web" opens the browser, and nothing says anything is wrong; a socket that
does not answer gets a line above the list. The launcher makes three kinds
of row itself, on the main thread: the calculator (`calc.rs`, a
recursive-descent parser over `f64`, no code evaluated), the command row, and
the pages by name. Open windows come from sway's tree, on a worker
(`windows.rs`), with the name and icon of the app they are of. The window in
front has no row: going there does nothing, so Enter starts the app.

Elephant's own `calc` is kept for what arithmetic is not: it runs `qalc`,
which costs a process start per query, so plain arithmetic never reaches it.

## Speed

A keystroke is one frame of work: the local rows are made, and the rows
elephant gave for the previous query are narrowed to those that still have
every query word in their name. The list redraws from that at once. Elephant
is asked 40 ms after the last key, on a worker, and its answer replaces the
narrowed rows when it lands; an answer to an older query is dropped by its
generation number. Nothing on the main thread waits on a socket or a file.

## Ranking by use

`frecency.rs`: one score per launched item that gains 1 per launch and halves
every 7 days, decayed lazily when read. A row keeps the order it was found in (the apps the query names, then those it describes and elephant's rows, and never out of its own part) and moves
up 3 places per unit of `ln(1 + score)`: ten launches this week lift a row
about seven places, one launch a month ago barely moves it. Frecency reorders
what matched and never adds what did not. Elephant is asked for twice the
rows shown, so a frecent row just below the cut can rise into view.

The empty query opens with up to six of the most used items, drawn from
memory before elephant answers. Calculator results, clipboard entries, symbols
and windows are not remembered: they are gone by the next launch.

The store is `$XDG_STATE_HOME/posture/launcher-frecency.json`, read on a
worker once per process, written on a worker 2 s after the last launch (write
then rename), at most 300 items. Forget history on the Launcher tab deletes it.
