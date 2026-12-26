//! The design system's enforcement (docs/design-system.md §7), as tests.
//!
//! What "every surface is on the design system" means, made checkable:
//!
//! | Rule id           | What it refuses                                              | Where |
//! |-------------------|--------------------------------------------------------------|-------|
//! | `colour-literal`  | hex, `rgb()`/`rgba()`/`hsl()`…, named colours (`white` …)    | all CSS |
//! | `colour-function` | `alpha()`, `shade()`, `mix()`, `lighter()`, `darker()`, `color-mix()` | all CSS |
//! | `at-name`         | `@name` colour references and `@define-color`                | all CSS |
//! | `token`           | `var(--x)` naming nothing the generator emits; a custom property defined outside the generator and the components (`crates/ui/data/css/components/`) | all CSS |
//! | `primitive`       | `var(--neutral-N)` / `var(--accent-N)`                       | all CSS |
//! | `font-size`       | a `font-size` (or `font`) that is not `var(--type-*)`        | all CSS |
//! | `font-weight`     | a `font-weight` that is not `var(--w-*)`                     | all CSS |
//! | `radius`          | a corner radius that is not `var(--radius-*)` or `0`         | all CSS |
//! | `space`           | padding, margin, border-spacing off the `--space-*` scale    | all CSS |
//! | `motion`          | a transition or animation off `--motion-*` / `--dur-*`+`--ease-*` | all CSS |
//! | `surface-look`    | colour, type, shape or state motion in a surface's own file  | CSS outside `crates/ui/data/css/components/` |
//! | `component-scope` | a rule in `components/X.css` whose last compound selector targets none of X's own classes (its `owns:` line), a class two files own, or a `ui-` class nobody owns | components/ |
//! | `rust-space`      | a box spacing or widget margin that is a non-zero literal    | Rust |
//! | `rust-colour`     | a Cairo / `gdk::RGBA` colour from numeric literals            | Rust |
//! | `rust-class`      | a CSS class added in Rust that no stylesheet styles          | Rust |
//! | `surface-on-window` | `ui::surface::adopt` / `ui::window::adopt` given a window rather than its root child | Rust |
//! | `rust-ui-class`   | a `"ui-…"` string literal: a component class named outside its component | Rust |
//! | `motion-bypass`   | a motion token's `.ms` read, or a `transition_duration` set, outside `anim::ms` / `ui::revealer` | Rust except crates/ui/src/anim.rs |
//! | `layer-window`    | a layer-shell window made outside `crates/ui/src/shell/` (`create_layer_window*`, `init_layer_shell`; `make_layer_window` outside the greeter): build a `shell::Surface` | Rust |
//! | `layer-namespace` | a layer-shell namespace spelled as a string (`namespace: "…"`, `set_namespace(Some("…"))`) outside `crates/ui/src/shell/namespace.rs`: use `shell::Namespace` | Rust |
//!
//! Every CSS rule reads the files in [`crate::theme::RULES`] with comments
//! removed (a comment may cite the colour a token was derived from). The
//! Rust rules read `crates/*/src/**/*.rs` from disk at test time, minus `crates/tokens/src/`
//! (the generator, where the numbers live), `crates/ui/src/ui/` (the components, which
//! are the one place allowed to pick classes and sizes) and anything under
//! `#[cfg(test)]`.
//!
//! ## The migration ledger
//!
//! The surfaces are being moved onto the system one at a time (§9), so the
//! lint could not pass on the day it was switched on. Instead of an `#[ignore]`
//! it carries [`LEDGER`]: one entry per file that is not migrated yet, with
//! the number of violations of each rule it still has. The tests fail when
//!
//! - a file that is **not** on the ledger violates a rule (a migrated file
//!   regressed, or a new file was written the old way);
//! - a file violates a rule its entry does not list;
//! - a count went **up** (someone added to the debt);
//! - a count went **down** or to zero (the ledger must shrink with the
//!   migration: lower the number, delete the rule, or delete the entry — the
//!   failure says exactly which line to change).
//!
//! So the ledger only ever shrinks, and a surface is migrated when its entry
//! is gone. `cargo test --release print_the_ledger -- --ignored --nocapture`
//! prints the ledger as the code stands; use it to fill in the new numbers
//! after a migration, never to raise one.

#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::OnceLock;

mod css;
mod rust;
mod scope;
mod tests;

use css::css_violations;
use rust::rust_violations;
use scope::component_scope_violations;

// ── Rules ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    Colour,
    ColourFn,
    AtName,
    Token,
    Primitive,
    FontSize,
    FontWeight,
    Radius,
    Space,
    Motion,
    SurfaceLook,
    ComponentScope,
    RustSpace,
    RustColour,
    RustClass,
    MotionBypass,
    SurfaceOnWindow,
    RustUiClass,
    LayerWindow,
    LayerNamespace,
}

use Rule::*;

impl Rule {
    const CSS_COLOUR: &[Rule] = &[Colour, ColourFn, AtName];
    const CSS_TOKENS: &[Rule] = &[Token, Primitive];
    const CSS_SCALES: &[Rule] = &[FontSize, FontWeight, Radius, Space, Motion];
    const CSS_HYGIENE: &[Rule] = &[SurfaceLook, ComponentScope];
    const RUST: &[Rule] = &[
        RustSpace,
        RustColour,
        RustClass,
        MotionBypass,
        SurfaceOnWindow,
        RustUiClass,
        LayerWindow,
        LayerNamespace,
    ];

    fn id(self) -> &'static str {
        match self {
            Colour => "colour-literal",
            ColourFn => "colour-function",
            AtName => "at-name",
            Token => "token",
            Primitive => "primitive",
            FontSize => "font-size",
            FontWeight => "font-weight",
            Radius => "radius",
            Space => "space",
            Motion => "motion",
            SurfaceLook => "surface-look",
            ComponentScope => "component-scope",
            RustSpace => "rust-space",
            RustColour => "rust-colour",
            RustClass => "rust-class",
            MotionBypass => "motion-bypass",
            SurfaceOnWindow => "surface-on-window",
            RustUiClass => "rust-ui-class",
            LayerWindow => "layer-window",
            LayerNamespace => "layer-namespace",
        }
    }

    /// What to write instead.
    fn help(self) -> &'static str {
        match self {
            Colour => {
                "a colour comes from a semantic token, `var(--fg)`, `var(--fill-2)` … (§3.2; legacy map in §9)"
            }
            ColourFn => {
                "no derived colours in a rule: pick the semantic token for the job (§3.2), or the state overlay (§3.3) for a hover"
            }
            AtName => {
                "there is no named palette any more (the tokens replaced it): map `@name` to its token with the table in §9"
            }
            Token => {
                "only tokens the generator emits (crates/tokens/src/emit.rs `css`) and component-local properties in crates/ui/data/css/components/; a new value is a new token in the spec first"
            }
            Primitive => {
                "primitives are private to the generator: use the semantic token for the step's job (§3.1, §3.2)"
            }
            FontSize => {
                "`font-size: var(--type-*)` (§3.4), or better `ui::text` / `ui::set_text_style` in Rust"
            }
            FontWeight => "`font-weight: var(--w-regular|strong|heavy)` (§3.4)",
            Radius => "`var(--radius-mark|nested|thin|tile|card|pill)` or 0 (§3.6)",
            Space => {
                "`var(--space-1…7)`, 0, or `calc()` of space tokens (negative: `calc(-1 * var(--space-n))`) (§3.5)"
            }
            Motion => {
                "`var(--motion-*)` by meaning (§3.8), or `var(--dur-*) var(--ease-*)`; only a repeating @keyframes loop names its own period"
            }
            SurfaceLook => {
                "a surface's file only places things; colour, type, shape and state belong to a component in crates/ui/data/css/components/ + crates/ui/src/ui/ (§6, §9 step 2)"
            }
            ComponentScope => {
                "a component's file styles that component: put the rule in the file whose `owns:` line names the class it targets, or add the class to this file's `owns:`; a genuine reach into another component goes on COMPONENT_SCOPE_EXCEPTIONS with its reason"
            }
            RustSpace => {
                "`ui::vbox(n)` / `ui::hbox(n)` / `ui::pad(w, n)` or `tokens::space(n)` (§3.5)"
            }
            RustColour => {
                "take the colour from `crate::tokens` (scales, status, categorical), never numbers"
            }
            RustClass => {
                "the class is styled nowhere in crates/ui/data/css/: a typo, or a dead class; use a ui::* component or style it"
            }
            LayerWindow => {
                "build the surface with `shell::Surface::builder(app, Namespace::…)`; it owns the window's creation and its teardown order (docs/design-system.md §6.1)"
            }
            LayerNamespace => {
                "name the namespace with `shell::Namespace`; a new surface adds a variant there, and a glass row in the session's sway config"
            }
            RustUiClass => {
                "a component's classes are its own: call the component (`ui::set_weight`, `ui::set_busy`, `ui::entry::adopt` …), or give it the setter it lacks in crates/ui/src/ui/"
            }
            SurfaceOnWindow => {
                "put `ui::surface` on the window's root child: `window.background` outranks `.ui-surface` on the window node, so the class does nothing there"
            }
            MotionBypass => {
                "`ui::revealer(transition, motion)` / `ui::page_stack(..)` for a GTK transition, `anim::ms(motion)` / `anim::span(motion)` for a length: they go through `anim::duration`, so Look → Motion and reduced motion reach them"
            }
        }
    }
}

// ── The ledger ──────────────────────────────────────────────────────────

/// Files not yet migrated, and what they still violate. Shrinks only; see
/// the module docs. Paths are relative to the crate root.
#[rustfmt::skip]
pub const LEDGER: &[(&str, &[(Rule, usize)])] = &[
    // LEDGER-START (generated by `print_the_ledger` on main ec8f215; from here on only ever lowered)
    // ── Stylesheets ──
    // ── Rust ──
    // LEDGER-END
];

#[derive(Debug, Clone)]
struct Violation {
    file: String,
    line: usize,
    rule: Rule,
    text: String,
    why: String,
}

// ── Checking against the ledger ─────────────────────────────────────────

fn all_violations() -> &'static [Violation] {
    static ALL: OnceLock<Vec<Violation>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v = css_violations();
        v.extend(component_scope_violations());
        v.extend(rust_violations());
        v
    })
}

fn counts(rules: &[Rule]) -> BTreeMap<String, BTreeMap<Rule, Vec<&'static Violation>>> {
    let mut out: BTreeMap<String, BTreeMap<Rule, Vec<&Violation>>> = BTreeMap::new();
    for v in all_violations().iter().filter(|v| rules.contains(&v.rule)) {
        out.entry(v.file.clone())
            .or_default()
            .entry(v.rule)
            .or_default()
            .push(v);
    }
    out
}

fn listing(vs: &[&Violation]) -> String {
    let mut s = String::new();
    for v in vs {
        let _ = writeln!(
            s,
            "    {}:{} [{}] {}\n        {}",
            v.file,
            v.line,
            v.rule.id(),
            v.text,
            v.why
        );
    }
    s
}

/// The rules in `rules`, held to the ledger.
fn check(rules: &[Rule]) {
    let found = counts(rules);
    let mut problems = Vec::new();

    for (file, by_rule) in &found {
        let entry = LEDGER.iter().find(|(f, _)| f == file).map(|(_, r)| *r);
        for (rule, vs) in by_rule {
            let allowed = entry
                .and_then(|r| r.iter().find(|(x, _)| x == rule))
                .map(|(_, n)| *n);
            match allowed {
                None => problems.push(format!(
                    "NEW: {file} breaks [{}] {} time(s), and the ledger {}.\n  Fix: {}\n{}",
                    rule.id(),
                    vs.len(),
                    if entry.is_some() { "does not list that rule for it" } else { "has no entry for it (migrated files stay clean)" },
                    rule.help(),
                    listing(vs)
                )),
                Some(n) if vs.len() > n => problems.push(format!(
                    "UP: {file} [{}] was {n} on the ledger, is {} now: new debt. Every one in the file:\n  Fix: {}\n{}",
                    rule.id(),
                    vs.len(),
                    rule.help(),
                    listing(vs)
                )),
                Some(n) if vs.len() < n => problems.push(format!(
                    "DOWN: {file} [{}] went from {n} to {}. Shrink the ledger in crates/ui/src/design_lint.rs: \
                     in the entry for \"{file}\", change `({rule:?}, {n})` to `({rule:?}, {})`.",
                    rule.id(),
                    vs.len(),
                    vs.len()
                )),
                Some(_) => {}
            }
        }
    }
    for (file, rs) in LEDGER {
        for (rule, n) in rs.iter().filter(|(r, _)| rules.contains(r)) {
            let now = found
                .get(*file)
                .and_then(|m| m.get(rule))
                .map_or(0, Vec::len);
            if now == 0 {
                let left = all_violations().iter().filter(|v| v.file == *file).count();
                problems.push(if left == 0 {
                    format!(
                        "DONE: {file} has no violations left. Delete its whole entry \
                         `(\"{file}\", &[...])` from LEDGER in crates/ui/src/design_lint.rs."
                    )
                } else {
                    format!(
                        "DONE: {file} no longer breaks [{}] (ledger said {n}). Delete `({rule:?}, {n})` \
                         from its entry in LEDGER in crates/ui/src/design_lint.rs.",
                        rule.id()
                    )
                });
            }
        }
    }

    if !problems.is_empty() {
        let mut summary = String::new();
        for (file, by_rule) in &found {
            let parts: Vec<String> = by_rule
                .iter()
                .map(|(r, v)| format!("{} {}", r.id(), v.len()))
                .collect();
            let _ = writeln!(summary, "  {file}: {}", parts.join(", "));
        }
        panic!(
            "design lint (docs/design-system.md §7): {} problem(s).\n\n{}\n\nCounts now, per file, for these rules:\n{summary}",
            problems.len(),
            problems.join("\n\n")
        );
    }
}
