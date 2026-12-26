//! The rules held to the code, and the linter held to examples.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::Rule::*;
use super::css::*;
use super::rust::*;
use super::*;

// ── Tests ───────────────────────────────────────────────────────────────

/// §7.1: colours come from `var()`. No hex, `rgb()`, named colours,
/// `alpha()`/`shade()`/`mix()`, or `@name` from the deleted palette.
#[test]
fn css_colours_come_from_tokens() {
    check(Rule::CSS_COLOUR);
}

/// §7.2: every `var(--x)` is a token the generator emits (or a
/// component-local property of a component's stylesheet); never a primitive.
#[test]
fn css_names_only_semantic_tokens() {
    check(Rule::CSS_TOKENS);
}

/// §7.3: type, weight, radius, space and motion on their scales.
#[test]
fn css_sizes_are_on_the_scales() {
    check(Rule::CSS_SCALES);
}

/// §6 / §9 step 2: a surface's own file places things; its look is a
/// component's.
#[test]
fn surface_css_only_places_things() {
    check(Rule::CSS_HYGIENE);
}

/// §7.5: Rust spacing from `tokens::space`, colours from `tokens`, and every
/// class it adds styled somewhere.
#[test]
fn rust_takes_space_colour_and_classes_from_the_system() {
    check(Rule::RUST);
}

/// Every ledger entry names a file that exists, once, with no empty or
/// zero rows, so the ledger cannot carry dead weight.
#[test]
fn the_ledger_names_real_files() {
    let mut seen = BTreeSet::new();
    for (file, rules) in LEDGER {
        assert!(
            root().join(file).is_file(),
            "LEDGER names {file}, which does not exist: delete the entry"
        );
        assert!(
            seen.insert(*file),
            "LEDGER lists {file} twice: merge the entries"
        );
        assert!(
            !rules.is_empty(),
            "LEDGER entry for {file} lists no rules: delete it"
        );
        for (r, n) in *rules {
            assert!(*n > 0, "LEDGER: {file} ({r:?}, 0): delete that row");
        }
    }
}

/// The already-migrated pieces are clean on their own, whatever the ledger
/// says: the components, the OSD, and the builders.
#[test]
fn migrated_surfaces_are_clean() {
    let components = crate::theme::RULES
        .iter()
        .filter(|(n, _)| is_component(n))
        .map(|(n, _)| format!("crates/ui/data/css/{n}"));
    for file in components.chain([
        "crates/ui/data/css/05-osd.css".into(),
        "crates/osd/src/lib.rs".into(),
    ]) {
        let file = file.as_str();
        let vs: Vec<&Violation> = all_violations().iter().filter(|v| v.file == file).collect();
        assert!(
            vs.is_empty(),
            "{file} is migrated and must stay clean:\n{}",
            listing(&vs)
        );
        assert!(
            !LEDGER.iter().any(|(f, _)| *f == file),
            "{file} is migrated; it has no place on the ledger"
        );
    }
}

/// Spec and code cannot drift: every scale token the generator emits is
/// named in docs/design-system.md.
#[test]
fn every_scale_token_is_documented() {
    let doc = include_str!("../../../../docs/design-system.md");
    let mut missing = Vec::new();
    for name in emitted_tokens() {
        if !["motion-", "type-", "radius-", "space-", "w-"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            continue;
        }
        let needle = format!("--{name}");
        let named = doc
            .match_indices(&needle)
            .any(|(i, _)| !doc[i + needle.len()..].chars().next().is_some_and(is_ident));
        if !named {
            missing.push(needle);
        }
    }
    assert!(
        missing.is_empty(),
        "the generator emits tokens docs/design-system.md never names: {}.\n\
         Document each in §3 (its value and what it is for), or stop emitting it.",
        missing.join(", ")
    );
}

/// The linter, on examples, so a rule that stops catching what it should
/// fails here rather than silently passing everything.
#[test]
fn the_linter_catches_what_it_should() {
    let s = parse(
        "/* #ffffff */ .a { color: #fff; background: alpha(@fg, 0.5); }\n\
         .b { font-size: 13px; padding: calc(var(--space-2) * 2) 0; margin: -4px; }\n\
         .c { transition: color var(--motion-state); animation: pulse 1s ease infinite; }\n\
         @keyframes pulse { from { opacity: 0; } to { opacity: 1; } }\n\
         .d { font-family: \"Red Hat\"; border-radius: 0 var(--radius-tile); }",
    );
    assert_eq!(s.decls.len(), 11, "{:#?}", s.decls);
    assert_eq!(s.decls[0].line, 1);
    assert_eq!(s.decls[2].line, 2);
    assert_eq!(s.keyframes, ["pulse"]);
    assert_eq!(s.decls[7].keyframes.as_deref(), Some("pulse"));
    assert!(space_part_ok("calc(var(--space-2) * 2)"));
    assert!(space_part_ok("calc(-1 * var(--space-3))"));
    assert!(!space_part_ok("-4px"));
    assert!(!space_part_ok("calc(var(--fg) * 2)"));
    assert!(is_var_with("var(--type-body)", "type-"));
    assert!(!is_var_with("var(--type-body) 2px", "type-"));
    assert_eq!(functions("alpha(@fg, 0.5)"), ["alpha"]);
    assert_eq!(
        vars("calc(var(--space-7) + var(--space-5))"),
        ["space-7", "space-5"]
    );
    assert!(
        words(&without_strings("\"Red Hat\", sans"))
            .iter()
            .all(|(_, w)| *w != "Red")
    );
    assert!(is_primitive("neutral-3") && is_primitive("accent-12"));
    assert!(!is_primitive("accent-bg") && !is_primitive("accent"));
    assert!(nonzero("6") && nonzero("-4") && !nonzero("0") && !nonzero("space(3)"));
    assert!(numeric("0.408") && !numeric("r as f64 / 255.0") && !numeric("c.0"));
    let code = rust_code(
        "fn a() { b.set_spacing(6); } // .spacing(4)\n#[cfg(test)]\nmod t { fn x() { y.spacing(8); } }",
    );
    assert_eq!(calls(&code, ".spacing(").len(), 0);
    assert_eq!(calls(&code, "set_spacing(").len(), 1);
    assert!(names_a_window("&window") && names_a_window("surface.window()"));
    assert!(names_a_window("&self.picker_window") && !names_a_window("&backdrop"));
    assert!(!names_a_window("surface.pane()") && !names_a_window("&window_box"));
    assert_eq!(
        motion_token_ms("a(motion::EXPAND.ms as u32); ENTER.ms; x.msg; EXPANDED.ms").len(),
        2
    );
    let code = rust_code(
        "fn a() { layer::create_layer_window_on(app, &C, None); w.set_namespace(Some(\"x\")); }\n\
         static C: Config = Config { namespace: \"posture-x\", };",
    );
    assert_eq!(calls(&code, "create_layer_window_on(").len(), 1);
    assert_eq!(calls(&code, "create_layer_window(").len(), 0);
    assert_eq!(code.matches("namespace: \"").count(), 1);
    assert_eq!(string_literals(calls(&code, "set_namespace(")[0].1), ["x"]);
}

/// Prints [`LEDGER`] as the code stands. Run after migrating a surface to
/// read off the lower numbers; a reviewer rejects a number that grew.
#[test]
#[ignore]
fn print_the_ledger() {
    let found = counts(&[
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
    ]);
    let mut s = String::new();
    for (file, by_rule) in &found {
        let rows: Vec<String> = by_rule
            .iter()
            .map(|(r, v)| format!("({r:?}, {})", v.len()))
            .collect();
        let _ = writeln!(s, "    (\"{file}\", &[{}]),", rows.join(", "));
    }
    println!("{s}");
    for v in all_violations() {
        eprintln!(
            "{}:{} [{}] {} -- {}",
            v.file,
            v.line,
            v.rule.id(),
            v.text,
            v.why
        );
    }
}
