# Architecture: where it stands, where it goes

A review written after the December 2026 leak (docs/LEAKS.md), which ran
the panel up by 1–2 GB a day for weeks while an hourly restart hid it. The
leak was a symptom. This page names the structures that made it easy, the
target that makes it hard, and the order to get there. Evidence is cited as
of commit 9eea8d8 (122k lines, 307 files, 41 crates).

## The diagnosis in one paragraph

Nothing in the code ties a closure to the lifetime of a widget. Services
take subscriptions they can never give back; handlers hold strong
references by default; lists are rebuilt instead of reconciled; and all of
it runs in the one process that also carries the bar and the notification
server, whose restart is the only cleanup there is. No automated gate runs
the tests, the widget tests skip themselves without a display, and the
restart that hid the leak logs at info. Each of those is reasonable alone;
together they let a cycle in one row cost gigabytes and go unseen.

## Findings

### State and lifetime (the cause)

1. **Subscriptions cannot be undone.** `Observed::connect_change`
   (crates/base/src/service.rs) returns `()` and pushes an `Rc<dyn Fn>`
   into a list owned by a service that lives as long as the process. About
   thirty other APIs copy the shape with their own `Vec<Rc<dyn Fn>>`
   (notifyd store, tray, sway IPC, label store, pins, audio): 56 call sites,
   no disconnect anywhere. `bar/src/workspaces.rs` says so in a comment and
   works around it with a weak upgrade, but the closures themselves stay
   when a bar goes with its monitor.
2. **Strong captures are the default.** 514 `connect_*` calls against 141
   `downgrade()`, most of those on `Rc<Self>` rather than widgets; no
   `glib::clone!`; 92 `Rc<dyn Fn>` helpers, which hide cycles (the
   Bluetooth row's `set_open`). 10 `SignalHandlerId`s in the codebase.
3. **Lists rebuild.** 37 `clear_children` sites, no `ListView`, one
   `ListStore` (a file filter). Even the keyed lists rebuild when
   membership changes, so a nearby-device scan rebuilt every row. Rebuilding
   is harmless only while rows are acyclic, so this multiplies 1 and 2.
4. **Re-entrancy is guarded by convention.** `Observed::set` clones its
   callbacks first, notifyd returns `PendingCallbacks` to fire after the
   borrow, the history list copies out of the store; all correct, all
   things the next change has to remember.
5. **Async work is not scoped.** `spawn_work` (71 sites) and
   `spawn_future_local` (21) hold their completion strongly until done, with
   no cancellation; 87 `idle_add`/`timeout_add` sites clean up by hand.
6. **God objects.** `panel/src/lib.rs` is 2 380 lines, `Panel::new` about
   600 of them; `AppState` is nine `Option`s in a `RefCell`. Built once, so
   not a leak source, but why lifetimes cannot be tested in isolation.

The precedent to copy is already here: `ui::shell::Surface` is destroyed
with its last handle, in the right order, and its backdrop gesture captures
weakly.

### Structure

7. **One process holds the long-lived and the transient.** The panel
   process hosts the bars, the Helm, the launcher, settings, the OSD, the
   popups, the tray host and the `org.freedesktop.Notifications` server.
   Its restart blinks the bar, loses notification history (memory only) and
   drops the bus name for about two seconds. Lock, greet, idle, polkit and
   the fingerprint agents are already their own processes, and well.
8. **Layering is written down, not enforced.** docs/DEVELOPMENT.md's rule (a crate uses
   only earlier rows) has no check. GTK reaches the bottom: `base` (handoff,
   watch, alpha, frame stats), `system` (mpris, inhibit), `model`
   (`glib::DateTime`). So `idle`, "no GTK" in `main.rs`, links GTK, and no
   crate but `tokens` is a pure, GTK-free model.
9. **Lopsided crates.** `ui` is 16.7k lines and every view crate rebuilds
   when it changes; the crash reporter lives in `screenshot`.
10. **The config contract is half migrated.** Three files come from Nix
    (`/etc/posture/{switch-user,glass,settings}.json`), unversioned and
    unschema'd; nine tables are still held by hand in both repos and policed
    by `cross-repo-guard.nix`, which scrapes Rust source with regexes and
    breaks on refactors.

### Quality and observability

11. **Nothing runs the tests automatically.** No CI; merged PRs carry no
    checks; the deploy build runs no tests; `nx-check` does not build; the
    pre-push hook is the only gate and it is skippable; squash merges are
    never tested as merged.
12. **Widget tests passed without running.** `gtk_test::run` skipped its
    body without a display, so in `nix flake check` every widget test was
    green, a failing one (`anim::a_slid_child_is_picked_where_it_is_drawn`)
    included. Only two files used it before this branch. *Fixed:* that test
    was right about a real bug. `SlideBin` installed a `BinLayout`, and GTK
    allocates through a widget's layout manager *instead of* its
    `size_allocate`, so the slide and scale transform of #30 never reached
    the child: cards were drawn and picked at their layout position. The
    bin now measures by hand and has no layout manager. (The test's hit
    check also used `contains`, which is false for any unmapped widget; it
    now checks the card's own box.) `checks.tests` runs every widget test
    in a headless sway with the display required.
13. **Signals exist but nobody looks.** RUST_LOG is error-only; frame stats
    are off in production; wakeups, idle CPU and RSS are not tracked; the
    memcheck restarted the panel six times in the four days the journal
    keeps, logging each at info. Crash reporting is solid, but cores are
    truncated, so a segfault's signature is the exit line.
14. **No adversarial testing.** 1 116 tests, all example-based: no property
    tests or fuzzing of the parsers that take untrusted input (notification
    markup and bodies from any D-Bus client, the tray, polkit, sway JSON);
    76 `unsafe` sites never under miri or a sanitizer; no clippy, fmt or
    cargo-deny gate. The design lint is the exception: 20 rules, fully
    enforced.

## The target

### Lifetime: Elm semantics without a framework

Services publish coarse snapshots (they already do, with `PartialEq` and
`set_if_changed`). Widgets subscribe through guards owned by the widget or
a scope; lists reconcile by key; a row owns a scope; dropping the row frees
everything it registered. Relm4's factories and controllers map one to one
onto these blocks, which is the benefit without a port of 122k lines and a
custom kit (glass, layer surfaces, the focus and Esc ladders).

| Block | Shape | Replaces |
|---|---|---|
| **Subscription guard** | `obs.subscribe(f) -> Subscription` (`#[must_use]`, Drop removes the slot); `obs.watch(&owner, \|owner, state\| …)` holds the owner weakly and prunes itself | `connect_change` and the ~30 hand-rolled observer vectors |
| **Scope** | a bag owned by a component or row: `scope.watch`, `scope.timer`, `scope.spawn_local` (aborted on drop), `scope.connect` (disconnected on drop), `scope.work` (completion skipped once the scope is gone) | loose timeouts, raw `SignalHandlerId`s, detached `spawn_work` completions |
| **Handlers get their widget** | `ui::on_click(&b, \|b\| …)`; `glib::clone!(#[weak] …)` by default | strong captures; the self-cycle class |
| **`Keyed<K, R>`** | `Keyed::new(&container, make, update)`; `keyed.sync(items)` creates, updates in place, reorders, drops (and the row's scope with it) | the list-shaped `clear_children` sites (Bluetooth, notifications, bar workspaces, network, audio, displays, clipboard…) |
| **Model-backed lists** | `gio::ListStore` + `ListView` + factory, rows recycled, widget count bounded by the viewport | launcher results, dmenu, clipboard and notification history, settings search |
| **Census as a gate** | `crates/base-gtk/src/census.rs` + `dev/leak-soak.sh` in CI, the hourly check in production | finding leaks by RSS a week later |

Removal during dispatch has to be deferred (mark dead, prune after the
loop), or a row dropped by the callback that fires panics in a `RefCell`.
A `Surface` stays an explicit member, not a scope item, so its teardown
order (alpha handle first) keeps holding.

### Structure

- **Layers, enforced.** L0 pure core (model, schema, naming, fmt, time, sway
  and lock protocol types; no gtk4/glib/gio), L1 adapters (system, audio,
  devices, displays, notifyd, cast, fp, switch-user; glib for channels, no
  gtk4), L2 view kit (`ui` split into theme, shell and components), L3
  features and panes, L4 surfaces and processes. A test reads
  `cargo metadata` against a layer table and fails on an upward edge;
  cargo-deny bans gtk4 below L2. `base` splits into `base-core` and
  `base-gtk`; the crash reporter moves to its own `quality` crate.
- **Processes by lifetime.** `notifyd` becomes its own unit
  (`Type=dbus`, `BusName=org.freedesktop.Notifications`) that keeps history
  in `$XDG_STATE_HOME`; the popups and the Helm list become its clients.
  Settings runs on demand and exits on close, which bounds any leak in its
  many short-lived trees to one visit. The bar, Helm, launcher and OSD stay
  together: they share the resolved theme and the handoff that measures the
  bar to place the Helm. The hourly memcheck becomes `MemoryHigh`,
  `MemoryMax` and `Restart=always` in the unit.
- **One contract with the nixos repo.** Rust types with
  `deny_unknown_fields` and a `version`, a JSON Schema generated from them
  into the repo, the nixos side validating its `toJSON` against it at
  evaluation, so failures stay at `nx-check` time. The nine hand-held
  tables move into those files one by one (workspace labels first), and
  each `cross-repo-guard` assertion is deleted as its table moves.

### Quality

| When | What |
|---|---|
| Per commit | fmt and clippy on the touched crates, next to the Cargo.nix hook |
| Per push and PR (CI on a self-hosted runner, on the PR head and the merge ref) | `cargo test` inside a headless sway with `POSTURE_REQUIRE_DISPLAY=1`, so widget tests fail rather than skip; clippy `-D warnings` with `unsafe_op_in_unsafe_fn` and `undocumented_unsafe_blocks`; cargo-deny; the leak soak; frame-bench `--gate`; the hidden-panel wakeup budget |
| Nightly (a timer on the laptop, results through the existing issue path) | cargo-fuzz on markup, bodies and IPC parsers; miri on the pure-Rust `unsafe`, ASan plus the soak for the FFI; a two-hour soak whose widget census and RSS slope must stay flat |
| In production | one structured journal line a minute (RSS, anonymous memory, census top deltas, wakeups, late frames, idle CPU) as journald fields, so `journalctl -o json` is the time series; the census check at error level; a memcheck restart filed as a crash-class event with the census attached, so a leak lands in the Quality tab instead of blinking the bar; full-size cores; 30 days of journal |

The headless check exists (`checks.tests`, nix/headless-session.sh): a
committed sway config (nix/headless-sway.conf), wlroots' headless backend
on `WLR_RENDERER=pixman`, GTK on `GSK_RENDERER=cairo`, a private session
bus, `XDG_RUNTIME_DIR` and `HOME` in `$TMPDIR`, one pinned font. It runs in
the ordinary Nix build sandbox: no GPU, no seat, no network, no VM. Cairo
is fine for tests, which assert on widgets and geometry; the frame gate
still wants a GPU-like renderer (`gles2` on llvmpipe with
`WLR_RENDERER_ALLOW_SOFTWARE=1`, GTK on ngl), and frame timings are then
gated relative to a baseline from main in the same job, not as absolute
numbers.

## The order

Each step is shippable alone and makes the next cheaper.

1. **Done in the leak branch:** the cycles fixed (Bluetooth rows, rename,
   section and disclosure headers, notification card menu and reply field,
   and what the audits of every rebuild site found), the census
   (`posture census`, the hourly check), `gtk_test::assert_freed` and
   `watch`, drop tests for every rebuilt row, `dev/leak-soak.sh`,
   `POSTURE_REQUIRE_DISPLAY`, docs/LEAKS.md.
2. **Make leaks loud** (S): the memcheck restart files a crash-class issue
   with the census; the per-minute metric line; full cores; longer journal.
3. **Make tests real** (S–M). *Done:* the anim test (a real bug, finding
   12); `checks.tests` runs `cargo test` in a headless sway inside the
   sandbox with `POSTURE_REQUIRE_DISPLAY=1`; `checks.soak` runs
   `dev/leak-soak.sh --reps 10` against the package; `checks.clippy`
   (`-D warnings`, with `[workspace.lints]`) and `checks.fmt`; the pre-push
   hook requires the display when there is one and runs the soak before
   the frame gate. *Left:* cargo-deny; CI on PRs and merge refs (the
   checks are what it would run: `nix flake check`); the lints that do not
   pass yet (Cargo.toml lists them with counts, `undocumented_unsafe_blocks`
   first).
4. **Subscription guards and handler helpers** (M, mechanical): the 56
   `connect_change` sites and the bespoke observer vectors onto
   `subscribe`/`watch`; a lint that rejects new raw `connect_change`.
5. **`Keyed` and `Scope`** (M) on the lists that churn most: Bluetooth,
   notifications, bar workspaces, network; the rest as they are touched; a
   lint against new `clear_children` on list containers.
6. **notifyd as its own process with persisted history** (M), then
   **settings on demand** (M).
7. **Layering test and cargo-deny bans** (S), allow-listing today's
   violations; then split `base`, move `quality` out of `screenshot`, split
   `ui` (L). *Done:* `crates/posture/tests/layering.rs` reads docs/DEVELOPMENT.md's
   code layout table and every manifest, and fails on an upward edge, on
   gtk4/gdk4/layer shell below the view layer (the Foundation crates
   before `base-gtk` and the Services row), and on glib/gio in the crates
   before it. Today's violations are allow-listed (`bar` -> `label`; GTK in
   `ambient`; glib in `base-core` and `model`), and an entry that stops
   happening fails too, so the list only shrinks. `base` is split into
   `base-core` (no GTK; GLib stays, since spawned work and subscriptions
   live on its main loop) and `base-gtk`; `system` takes no GTK; `idle`,
   `notifyd` and `fp` reach none through any of our crates, which the test
   follows. A process loads what its executable links, not what its crate
   uses, so the idle manager is a binary of its own, `posture-idle`, which
   `posture idle` execs (in a nested headless sway, three runs each: PSS
   18.3 MB before, 6.5 MB after; anonymous memory 4.7 MB and 1.1 MB). The
   logger and the panic hook moved to
   `base-core` for it. `ambient` keeps GTK: its curtain is a layer surface
   and it reads the theme from `ui`. *Left:* cargo-deny; `quality` out of
   `screenshot`; splitting `ui`; `fp-agent` and the other GTK-free verbs
   still run in the big binary.
8. **Schema'd, versioned config** (M), then the guarded tables one by one.
9. **Adversarial and nightly** (M): property tests and D-Bus contract tests
   on a private bus, golden screenshots from the render harness, fuzzing,
   miri and ASan, the long soak.
10. **`ListView`** for the long lists (M), last, and only where the custom
    focus ladder and row animations do not fight recycling.

## Risks

- A subscription whose weak upgrade fails silently looks like a frozen UI:
  log the prune at debug, and count live subscriptions per service in the
  census.
- Reordering rows with running revealers can glitch and move focus: cover
  with the render harness.
- A half-migrated codebase leaks through the old style: the lints have to
  land with the blocks, not after.
- Cancelling `spawn_work` drops results that used to land; callers whose
  completion writes or notifies keep that part outside the scope.
- Each extra GTK process costs 40–80 MB and settings gains a few hundred ms
  of cold start; a notifyd split adds a bus hop and needs DND shared across
  processes.
- Runtime-read configuration moves failures from build to run unless the
  schema is checked at evaluation.
- Process splits bound the blast radius; they do not fix cycles. The rule
  in docs/LEAKS.md still holds everywhere.
