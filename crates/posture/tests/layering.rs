//! The layering docs/DEVELOPMENT.md writes down, checked against every crate's
//! Cargo.toml (docs/ARCHITECTURE.md finding 8, "The order" step 7).
//!
//! Four rules:
//!
//! 1. A crate depends only on crates in earlier rows of its code
//!    layout table, or earlier in its own row. The table is read from
//!    that document, so moving a crate is one edit to the document the
//!    rule lives in.
//! 2. No GTK below the view layer, which starts at `base-gtk`: the crates
//!    before it in the Foundation row and the whole Services row take no
//!    gtk4, gdk4 or layer shell; the crates before it take no glib or gio
//!    either (the pure core, docs/ARCHITECTURE.md "Structure").
//! 3. The crates in `GTK_FREE` do not reach GTK through our own crates
//!    either: the processes they run as draw nothing.
//! 4. No settings pane (a module in `crates/settings/src/panes/`) uses another.
//!
//! The manifests are parsed directly instead of through `cargo metadata`,
//! which would want the registry inside the Nix build sandbox.
//!
//! Today's violations are listed in `ALLOWED_*` below, so the test passes
//! now and fails on any new one. An entry that no longer happens fails the
//! test as well: delete it, and the ratchet holds the ground gained.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Upward edges that exist today: (from, to), crate names without the
/// `posture-` prefix.
const ALLOWED_UPWARD: &[(&str, &str)] = &[
    // The bar shows the workspace labels; `label` is later in the Surfaces
    // row. Moving `label` before `bar` in docs/DEVELOPMENT.md is the fix.
    ("bar", "label"),
];

/// GTK (gtk4, gdk4, layer shell) below the view layer, today.
const ALLOWED_GTK: &[(&str, &str)] = &[
    // The wallpaper on battery fades behind a layer surface, and both it
    // and night light read the theme from `ui`: docs/DEVELOPMENT.md already says "the
    // services other than ambient".
    ("ambient", "gtk4"),
    ("ambient", "gtk4-layer-shell"),
];

/// glib or gio in the pure core (the crates before `ui`), today.
const ALLOWED_GLIB_IN_CORE: &[(&str, &str)] = &[
    // The main loop: spawned work, timers and file watches land on it, and
    // `service` ties a subscription to a GObject's lifetime.
    ("base-core", "glib"),
    ("base-core", "gio"),
    // `store::watch` takes a GObject owner, for the same reason.
    ("model", "glib"),
];

/// Crates that must not reach GTK at all, through any of our crates.
const GTK_FREE: &[&str] = &["idle", "notifyd", "fp"];

const GTK: &[&str] = &[
    "gtk4",
    "gdk4",
    "gtk4-layer-shell",
    "gtk4-session-lock",
    "gdk4-wayland",
    "gdk4-x11",
];
const GLIB: &[&str] = &["glib", "gio"];
const PREFIX: &str = "posture-";

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run through cargo")).join("../..")
}

/// One place per crate, from docs/DEVELOPMENT.md's code layout table: (row, rank).
/// The rank orders every crate in reading order.
struct Layers {
    place: BTreeMap<String, (String, usize)>,
}

impl Layers {
    fn from_doc(doc: &str) -> Self {
        let mut lines = doc
            .lines()
            .skip_while(|l| !l.starts_with("| Layer | Crates |"));
        assert!(
            lines.next().is_some(),
            "docs/DEVELOPMENT.md has no `| Layer | Crates |` table: the layering test reads the rule from it"
        );
        let mut place = BTreeMap::new();
        let mut row = String::new();
        let mut rank = 0;
        for line in lines.take_while(|l| l.starts_with('|')) {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            // ["", layer, crates, what, ""]
            let (Some(layer), Some(names)) = (cells.get(1), cells.get(2)) else {
                continue;
            };
            if layer.starts_with("---") {
                continue;
            }
            if !layer.is_empty() {
                row = layer.to_string();
            }
            for name in names.split('`').skip(1).step_by(2) {
                rank += 1;
                place.insert(name.to_string(), (row.clone(), rank));
            }
        }
        Self { place }
    }
}

/// Every workspace crate (its directory name) and the dependencies its
/// manifest names: (normal and build, dev).
fn manifests() -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(root().join("crates")).expect("crates/") {
        let dir = entry.expect("crates/ entry").path();
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&manifest).expect("Cargo.toml");
        let toml: toml::Table = text
            .parse()
            .unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
        let (mut normal, mut dev) = (BTreeSet::new(), BTreeSet::new());
        let mut tables = vec![&toml];
        if let Some(targets) = toml.get("target").and_then(|t| t.as_table()) {
            tables.extend(targets.values().filter_map(|t| t.as_table()));
        }
        for t in tables {
            for section in ["dependencies", "build-dependencies", "dev-dependencies"] {
                let Some(deps) = t.get(section).and_then(|d| d.as_table()) else {
                    continue;
                };
                let into = if section == "dev-dependencies" {
                    &mut dev
                } else {
                    &mut normal
                };
                for (key, spec) in deps {
                    // A renamed dependency names its package.
                    let package = spec.get("package").and_then(|p| p.as_str()).unwrap_or(key);
                    into.insert(package.to_string());
                }
            }
        }
        out.insert(name, (normal, dev));
    }
    out
}

fn check_allow_list(
    what: &str,
    found: &BTreeSet<(String, String)>,
    allowed: &[(&str, &str)],
    errors: &mut Vec<String>,
) {
    let allowed: BTreeSet<(String, String)> = allowed
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    for (from, to) in found.difference(&allowed) {
        errors.push(format!("new {what}: {from} -> {to}"));
    }
    for (from, to) in allowed.difference(found) {
        errors.push(format!(
            "{what} {from} -> {to} is allow-listed but no longer happens: \
             delete it from crates/posture/tests/layering.rs"
        ));
    }
}

/// The path from `from` to a GTK dependency through our own crates' normal
/// dependencies, or `None` when there is none.
fn path_to_gtk(
    manifests: &BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>,
    from: &str,
) -> Option<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![(from.to_string(), from.to_string())];
    while let Some((c, path)) = todo.pop() {
        if !seen.insert(c.clone()) {
            continue;
        }
        let (normal, _) = manifests
            .get(&c)
            .unwrap_or_else(|| panic!("`{c}` is not a crate in crates/"));
        for dep in normal {
            let path = format!("{path} -> {dep}");
            if GTK.contains(&dep.as_str()) {
                return Some(path);
            }
            if let Some(own) = dep.strip_prefix(PREFIX) {
                todo.push((own.to_string(), path));
            }
        }
    }
    None
}

#[test]
fn crates_depend_only_on_earlier_layers_and_gtk_stays_above_the_core() {
    let manifests = manifests();
    let crates: BTreeSet<String> = manifests.keys().cloned().collect();
    let doc =
        std::fs::read_to_string(root().join("docs/DEVELOPMENT.md")).expect("docs/DEVELOPMENT.md");
    let layers = Layers::from_doc(&doc);
    let mut errors = Vec::new();

    for c in &crates {
        if !layers.place.contains_key(c) {
            errors.push(format!(
                "crate `{c}` is not in docs/DEVELOPMENT.md's code layout table: give it a row"
            ));
        }
    }
    for listed in layers.place.keys() {
        if !crates.contains(listed) {
            errors.push(format!(
                "docs/DEVELOPMENT.md's code layout table names `{listed}`, which is not a crate in crates/"
            ));
        }
    }

    for c in GTK_FREE {
        if let Some(path) = path_to_gtk(&manifests, c) {
            errors.push(format!("`{c}` must not reach GTK: {path}"));
        }
    }

    let (view_row, view_rank) = layers
        .place
        .get("base-gtk")
        .cloned()
        .expect("`base-gtk` in the layer table");
    let services_row = "Services";
    let mut upward = BTreeSet::new();
    let mut gtk = BTreeSet::new();
    let mut glib = BTreeSet::new();
    for (c, (normal, dev)) in &manifests {
        let Some((row, rank)) = layers.place.get(c).cloned() else {
            continue;
        };
        for dep in normal.iter().chain(dev) {
            let Some(own) = dep.strip_prefix(PREFIX) else {
                continue;
            };
            if layers.place.get(own).is_some_and(|(_, r)| *r >= rank) {
                upward.insert((c.clone(), own.to_string()));
            }
        }
        let core = row == view_row && rank < view_rank;
        let below_view = core || row == services_row;
        for dep in normal {
            if below_view && GTK.contains(&dep.as_str()) {
                gtk.insert((c.clone(), dep.clone()));
            }
            if core && GLIB.contains(&dep.as_str()) {
                glib.insert((c.clone(), dep.clone()));
            }
        }
    }

    check_allow_list(
        "upward dependency (a crate may use only earlier rows of docs/DEVELOPMENT.md's code layout table, \
         or earlier in its own row)",
        &upward,
        ALLOWED_UPWARD,
        &mut errors,
    );
    check_allow_list(
        "GTK dependency below the view layer (`base-gtk`)",
        &gtk,
        ALLOWED_GTK,
        &mut errors,
    );
    check_allow_list(
        "glib/gio dependency in the pure core (the crates before `base-gtk`)",
        &glib,
        ALLOWED_GLIB_IN_CORE,
        &mut errors,
    );

    assert!(
        errors.is_empty(),
        "layering (docs/DEVELOPMENT.md \"Code layout\", docs/ARCHITECTURE.md \"Structure\"):\n  {}",
        errors.join("\n  ")
    );
}

/// A pane is on its own: what two of them need is in `settings-kit`. They were
/// ten crates once, and the table above held them apart.
#[test]
fn no_settings_pane_uses_another() {
    let panes = root().join("crates/settings/src/panes");
    let mut files = Vec::new();
    let mut dirs = vec![panes.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("the panes' directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.push(path);
            }
        }
    }
    let pane_of = |path: &std::path::Path| {
        let first = path.strip_prefix(&panes).unwrap().components().next();
        let name = first.unwrap().as_os_str().to_string_lossy();
        name.trim_end_matches(".rs").to_string()
    };
    let names: BTreeSet<String> = files.iter().map(|f| pane_of(f)).collect();
    assert!(names.len() >= 10, "the panes moved: {names:?}");
    let mut bad = Vec::new();
    for file in &files {
        let own = pane_of(file);
        let text = std::fs::read_to_string(file).expect("a source file");
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            // Another pane is reached by its path, or by a list of panes.
            let other = names.iter().any(|n| {
                *n != own
                    && ["panes::", "super::"]
                        .iter()
                        .any(|p| code.contains(&format!("{p}{n}::")))
            });
            if other || code.contains("panes::{") {
                bad.push(format!("{}:{}: {}", file.display(), i + 1, line.trim()));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "a settings pane uses another; share it through settings-kit:\n  {}",
        bad.join("\n  ")
    );
}

/// A new worktree starts from another one's compiled output (dev/warm.sh),
/// and cargo reuses it without a look at the paths compiled into it. A test
/// that had its worktree's path from `env!` would then read the other tree,
/// and pass or fail on sources that are not the ones under test.
#[test]
fn no_worktree_path_is_compiled_in() {
    // Split, so this file does not name them itself.
    let banned = [
        concat!("env!(\"CARGO_", "MANIFEST_DIR"),
        concat!("env!(\"CARGO_", "MANIFEST_PATH"),
        concat!("env!(\"CARGO_", "BIN_EXE_"),
    ];
    let mut bad = Vec::new();
    let mut dirs = vec![root().join("crates")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("a source file");
                if banned.iter().any(|b| text.contains(b)) {
                    bad.push(path.display().to_string());
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "read it with std::env::var when the test runs instead:\n  {}",
        bad.join("\n  ")
    );
}
