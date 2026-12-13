# Leaks: the rule, the tests, the gauges

The panel is one process that runs for days and rebuilds rows, cards and
pages all day. A widget that outlives its last handle is not freed at the
next GC, because there is none: it stays until the process ends. Twice now
that has cost gigabytes before anyone saw why: every screenshot selector
kept 155 MB (2026-09), and every Bluetooth row the list rebuilt during a
scan kept itself, with its Rename editor and its fold, which with a busy
street outside grew the panel by 6–14 MB per scan, 1–2 GB a day (2026-12).
Neither showed as anything but `g_malloc0` in a heap profile.

## The rule

**A handler never holds its own widget, or anything that owns it, strongly.**

GTK frees a widget when its last reference goes. A closure connected on a
widget, or on a controller added to it, is owned by that widget; if the
closure holds the widget, or an ancestor, or an `Rc` that owns either, the
widget owns itself and nothing will ever drop it. GTK does not break the
cycle when the parent lets go: unparenting only drops the parent's
reference.

The shapes this has taken here, all fixed:

| Shape | Where it was | Fix |
|---|---|---|
| A controller's handler holds the widget it is added to | the rename entry's Escape, the reply field's click and Escape | reach it through the handler: `keys.widget()`, `gesture.widget()` |
| A child's handler holds its parent | the section/disclosure header held the root | `root.downgrade()`, upgrade inside |
| A popover's items hold the popover | the notification card's `⋯` menu | `button.ancestor(gtk4::Popover::static_type())` |
| A shared `Rc` closure holds widgets, and is stored in handlers inside them | the Bluetooth row's `set_open` | weak handles inside the shared closure |
| An `Rc<State>` that owns the whole tree, captured by a handler in it | the Look pane's thumbnails (the pane holds itself; harmless while it is built once, a leak per open the day it is not) | `Rc::downgrade(&self)` |

The test is what is left once the parent lets go: a rebuilt row leaks only
if a chain of strong handles leads from something inside the row back into
the row. A row's handler that holds the pane's state, which owns the
*container*, does not leak the row: unparented, nothing on that chain leads
back to it (it pins the pane instead, which matters only if the pane is
rebuilt). A handler that holds its own widget, the row's root, a widget
inside the row, or an `Rc` that owns any of those does leak it.

What a handler may hold strongly: strings, ids, services, a store, state
that does not own the row. When in doubt, hold it weakly: the cost is one
`upgrade()`, and the drop test says whether you were right.

## The tests

`swaypplet_ui::gtk_test` (crates/ui/src/gtk_test.rs):

- `run(what, || …)`: every widget test runs its body on the one GTK thread.
- `assert_freed(what, root)`: drops `root` and fails, naming the surviving
  types, if it or anything under it is still alive.
- `watch(&root)` / `Watched::assert_gone(what)`: for a list that rebuilds,
  watch it before the update and check after that the rows it let go of went
  too. `watch_children(&container)` watches only the rows of a container
  that stays, for "refill, then the old rows are gone".

**Everything built more than once gets a drop test**: a row a list
rebuilds, a card, a sheet built per open. Build it with the real builder
(services have `fixture` constructors), drop it, assert. The test must
hold no other handle itself (`let ui::Row { root, .. } = ui::row(…)`), or it
reports its own handle as a leak. See `crates/widgets/src/bluetooth.rs`
(`a_dropped_device_row_is_freed`), `crates/widgets/src/audio.rs` (a picker,
updated, then dropped), `crates/notifications/src/card.rs`, and
`crates/ui/src/ui/leak_tests.rs` for the building blocks.

## The soak

`dev/leak-soak.sh` boots a headless sway on a private bus, starts the panel
with a Bluetooth scan that never settles (`SWAYPPLET_FAKE_BLUETOOTH`), and
repeats each scenario N times between two censuses: the Helm, every page,
the omnibox search, the launcher, notifications (normal, low, replaced
progress), the OSD, the keybind sheet, workspace switches, windows coming
and going, and the Bluetooth churn. A widget type that grows by N/2 or more
over N repetitions grows with the repetitions; the run names it and fails.

```
dev/leak-soak.sh --bin target/debug/swaypplet            # all of them, 20 each
dev/leak-soak.sh --only workspaces,notify --reps 40
dev/leak-soak.sh --list
```

A new surface or list gets a scenario; `swaypplet page <prefix>` opens any
Helm page, and text that is not a prefix is typed into the omnibox.

## The gauges

`crates/base/src/census.rs` counts live widgets per type in the panel: it
wraps GtkWidget's `constructed`, so every widget built after startup is
counted and carries a weak reference that uncounts it when it is finalized.
(GObject's own counts need a debug GLib, which nixpkgs does not ship.)

- `swaypplet census` prints the running panel's count, most first.
- The panel takes a census ten minutes after start and every hour after,
  and logs at **error** level when the widget count has grown by more than
  10 000 since: `census: 12034 more live widgets than at start …; a leak.
  Grew: GtkEntry +1530, GtkLabel +6120, …`. The journal names the type
  within the hour, long before memory would.
- The nixos repo's `swaypplet-memcheck` stays as the last resort: it
  restarts the panel past 1.5 GB of anonymous memory.

## Finding one

1. `swaypplet census` twice, some use apart; or `dev/leak-soak.sh`.
2. The type that grows, and what you did between, name the builder.
3. Write the drop test for that builder; watch it fail with the type named.
4. Find the handler that holds its own widget or an owner (the table above),
   make it weak, watch the test pass.

heaptrack (`nix run nixpkgs#heaptrack`) remains useful for memory that is
not widgets; run it on `.swaypplet-wrapped`, not the wrapper, or the preload
does not reach the panel.
