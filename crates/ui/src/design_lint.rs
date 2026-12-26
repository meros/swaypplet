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
//! No file is excused: a violation anywhere fails the test of its rule. The
//! few values that break a rule on purpose are listed, each with its reason,
//! beside the rule (`COMPONENT_SPACE_EXCEPTIONS`, `COMPONENT_SCOPE_EXCEPTIONS`).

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

#[derive(Debug, Clone)]
struct Violation {
    file: String,
    line: usize,
    rule: Rule,
    text: String,
    why: String,
}

// ── Checking ────────────────────────────────────────────────────────────

fn all_violations() -> &'static [Violation] {
    static ALL: OnceLock<Vec<Violation>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut v = css_violations();
        v.extend(component_scope_violations());
        v.extend(rust_violations());
        v
    })
}

/// Fails with every violation of `rules`, and what to write instead.
fn check(rules: &[Rule]) {
    let mut report = String::new();
    let mut count = 0;
    for rule in rules {
        let mut found = all_violations()
            .iter()
            .filter(|v| v.rule == *rule)
            .peekable();
        if found.peek().is_none() {
            continue;
        }
        let _ = writeln!(report, "\n[{}] Fix: {}", rule.id(), rule.help());
        for v in found {
            count += 1;
            let _ = writeln!(
                report,
                "    {}:{} {}\n        {}",
                v.file, v.line, v.text, v.why
            );
        }
    }
    assert!(
        count == 0,
        "design lint (docs/design-system.md §7): {count} violation(s).\n{report}"
    );
}
