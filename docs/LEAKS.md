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

### Subscriptions to services

The services (`Observed` and the observer lists built on
`swaypplet_base_core::service::Slots`) live for the process, so a callback
registered on one outlives any widget unless it leaves. Every way in says
how long it stays:

- `service.changes().watch(&owner, |owner| …)` (and the modules' `watch`):
  tied to `owner`, held weakly, removed when `owner` is disposed. The
  default for anything built more than once or owned by a widget.
- `subscribe(f) -> Subscription`: removed when the guard drops, for a
  subscriber that is not a widget.
- `.forever(f)` / `observe_forever(f)`: for something built once per
  process (a `Panel::new` section, the OSD, the notification daemon). The
  name is the decision; a `watch` is cheaper to get right.

A drop test for something that subscribes also checks the service's
`len()` / `slot_count()` is back where it was once the widget is freed.

### Surfaces dropped on close

The Helm and settings are built when they open and dropped once they have
stayed closed for 45 s (`crates/app/src/surfaces.rs`); together they were
5 300 of the 5 700 widgets a panel kept, built at startup and never let go.
Settings builds each pane the first time it is shown. A dropped surface is
torn down (`Surface::teardown`): its window is destroyed and every signal
handler and controller on its tree is cut (`swaypplet_ui::teardown::cut`),
which frees a tree whose handlers hold their own widgets or a pane's
`Rc<State>`, the shapes in the table above.

What the cut cannot reach is a holder outside the tree:

- a subscription that does not leave: `forever` on anything a surface
  builds is a leak per open; `watch(&owner, …)` or `.subscribe(…).bind(&w)`
  leaves when the owner goes.
- work in flight: a `spawn_work` completion or a timer holds what it
  captures until it runs, and a slow NetworkManager or elephant makes that
  ten seconds. Hold widgets weakly in them, as the Look pane's thumbnail
  decode does, and whatever owns widgets too: one unanswered launcher
  search held the host's callbacks, and through them the whole Helm.
- the window's focus, through a GTK bug (4.22): a widget hidden or removed
  with the focus in it is held until the next frame, and a second one
  before that frame makes GTK forget to let go of the first, for good. A
  page hidden, then its slab, kept the page. Move the focus out before
  hiding what holds it (`Pager::take_focus`).
- a thread-local or a service field that stores an `Rc` into the surface
  (the Helm's pager is held weakly for this).
- a service started per build: the surface's services are started once and
  handed to each build (`HelmServices`), or every open would start its
  threads again.

Not dispose: GTK 4 widgets are disposed once, at their last unref, and
some (`GtkScrollbar`) crash on a second dispose. Rows rebuilt inside a
surface that stays (the bar, a list while it is open) get no teardown, so
the rule above still holds there.

## The tests

`swaypplet_ui::gtk_test` (crates/ui/src/gtk_test.rs). The tests build real
widgets only with a display; with `SWAYPPLET_REQUIRE_DISPLAY=1` a missing
one is a failure rather than a skip. `checks.tests` runs them in a
headless sway with it set, and the pre-push hook sets it whenever the
session has a display.

- `run(what, || …)`: every widget test runs its body on the one GTK thread.
- `assert_freed(what, root)`: drops `root` and fails, naming the surviving
  types and the top of each surviving tree (its type, classes and text,
  usually enough to find the builder), if it or anything under it is still
  alive.
- `settle(ms)`: runs the main loop, for work a widget started off the
  thread, whose completion holds what it updates until it runs.
- `wait_until(what, cond)`: runs the main loop until `cond` holds, for
  everything a test expects to happen. A `settle` before an assertion
  guesses at the machine's speed and fails on a busy one; keep it for
  checking that something does *not* happen.
- `watch(&root)` / `Watched::assert_gone(what)`: for a list that rebuilds,
  watch it before the update and check after that the rows it let go of went
  too. `watch_children(&container)` watches only the rows of a container
  that stays, for "refill, then the old rows are gone".

**Everything built more than once gets a drop test**: a row a list
rebuilds, a card, a sheet built per open. Build it with the real builder
(services have `fixture` constructors), drop it, assert. The test must
hold no other handle itself (`let ui::Row { root, .. } = ui::row(…)`), or it
reports its own handle as a leak. A surface dropped on close gets one too, through
its teardown: `crates/panel/src/lib.rs` (`a_dropped_helm_is_freed`, every
page opened) and `crates/settings/src/lib.rs`
(`every_pane_is_freed_with_settings`). See `crates/widgets/src/bluetooth.rs`
(`a_dropped_device_row_is_freed`), `crates/widgets/src/audio.rs` (a picker,
updated, then dropped), `crates/notifications/src/card.rs`, and
`crates/ui/src/ui/leak_tests.rs` for the building blocks.

## The soak

`dev/leak-soak.sh` boots a headless sway in a session of its own
(`dev/private-session.sh`), starts the panel
with a Bluetooth scan that never settles (`SWAYPPLET_FAKE_BLUETOOTH`), and
repeats each scenario N times between censuses (with the Helm and
settings dropped 300 ms after they close, so every open is a new build):
the Helm, every page and every settings pane,
the omnibox search, the launcher, notifications (normal, low, replaced
progress), the OSD, the keybind sheet, workspace switches, windows coming
and going, and the Bluetooth churn. A widget type that grows by N/2 or more
over N repetitions, in both halves (a third census is taken halfway), while
the total grows by N/2 or more too, grows with the repetitions; the run
names it and fails. A type that grows while the total stays flat is churn
(the fake scan swaps which rows exist), and one that grows in one half only
is a step (a list that filled or emptied once, late): both are shown but
not counted.

The panel in the soak never talks to the host's elephant
(`SWAYPPLET_ELEPHANT_SOCKET` points at nothing), so the omnibox does not
depend on the host's daemon, its index or its load. Its replies race the
next query, and under load `pages` and `search` used to fail on one late
burst (`GtkLabel +6, GtkBox +6`) that never grew again. Such a burst can
still come from another late fill; the halves rule is what keeps it from
failing the gate.

It runs in two places: the pre-push hook, against the debug binary the
tests just built (`--reps 10`, skipped with `SWPP_SKIP_GATE=1` like the
frame gate), and `nix flake check` as `checks.soak`, against the package,
inside the build sandbox on software rendering (nix/headless-session.sh).

```
dev/leak-soak.sh --bin target/debug/swaypplet            # all of them, 20 each
dev/leak-soak.sh --only workspaces,notify --reps 40
dev/leak-soak.sh --list
```

A new surface or list gets a scenario; `swaypplet page <prefix>` opens any
Helm page, and text that is not a prefix is typed into the omnibox.

## The gauges

`crates/base-gtk/src/census.rs` counts live widgets per type in the panel: it
wraps GtkWidget's `constructed`, so every widget built after startup is
counted and carries a mark whose destroy notify uncounts it when it is
finalized (not a weak reference: GObject notifies those at dispose).
(GObject's own counts need a debug GLib, which nixpkgs does not ship.)

- `swaypplet census` prints the running panel's count, most first;
  `swaypplet census windows` counts per window instead, hidden or visible,
  which says which surface holds them.
- The panel takes a census ten minutes after start and every hour after,
  and logs at **error** level when the widget count has grown by more than
  10 000 since: `census: 12034 more live widgets than at start …; a leak.
  Grew: GtkEntry +1530, GtkLabel +6120, …`. The journal names the type
  within the hour, long before memory would.
- `swaypplet census` starts with `grown since start: +N (was -> is): …`,
  the types that grew since that settled census.
- Every five minutes the panel logs `rss_mb=… anon_mb=… widgets=… grown
  since start: …` under the `swaypplet::metrics` target
  (`journalctl --user -t swaypplet -g rss_mb`): the slope, without a debugger.
- The nixos repo's `swaypplet-memcheck` is the last resort: past 1 GB of
  anonymous memory it runs `swaypplet crash-report --leak MB` first, which
  files an issue (or comments "seen again") with the census, keyed by the
  type that grew most, so a leak lands in the Quality tab; then it restarts
  the panel and logs the restart at warning.

## Finding one

1. `swaypplet census` twice, some use apart; or `dev/leak-soak.sh`.
2. The type that grows, and what you did between, name the builder.
3. Write the drop test for that builder; watch it fail with the type named.
4. Find the handler that holds its own widget or an owner (the table above),
   make it weak, watch the test pass.

heaptrack (`nix run nixpkgs#heaptrack`) remains useful for memory that is
not widgets; run it on `.swaypplet-wrapped`, not the wrapper, or the preload
does not reach the panel.

## GPU memory

A hidden window is not a leak and costs like one: GTK keeps its renderer,
and the renderer keeps four images the size of the window. On a 4K screen
that was 127 MiB for each surface that spans its output, from its first open
to the end of the session, and the compositor had all of them imported
(2026-12: Helm and its veil, 256 MiB behind a desktop showing neither).

- `shell::Surface` gives them back once a surface that spans its output has
  been hidden for 5 s (`release_buffers`): the window is unrealized, which
  frees the renderer, and realized again, so that the next show misses only
  the buffers. Closing and opening again at once finds them as they were.
- One colour over the whole output is `shell::FlatSheet`, not a window: one
  pixel the compositor stretches, and no buffer on either side.

`dev/hidden-buffers.sh` opens and closes every such surface on a headless 4K
output and fails if a full-size buffer is left at rest. The pre-push hook
runs it; it needs a GPU, so CI does not.
