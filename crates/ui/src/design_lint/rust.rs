//! The Rust sources: spacing, colours, classes, motion and surfaces set by hand.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::Rule::*;
use super::css::*;
use super::{Rule, Violation};

/// Classes GTK's own theme gives meaning to, which Rust may add without a
/// rule in crates/ui/data/css/ (a widget that should look like GTK's own, or a state
/// GTK reads). Keep this to what is actually used.
const GTK_CLASSES: &[&str] = &[];

// ── Rust scan ───────────────────────────────────────────────────────────

/// The workspace root: the lint reads every crate's sources. Asked for when
/// it runs: a compiled-in path would be the worktree that built this first
/// (dev/warm.sh).
pub(super) fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run through cargo"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn rust_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let root = root();
    let mut out = Vec::new();
    walk(&root.join("crates"), &mut out);
    out.retain(|p| {
        let rel = p.strip_prefix(&root).unwrap();
        rel.components()
            .nth(2)
            .is_some_and(|c| c.as_os_str() == "src")
            && !rel.starts_with("crates/tokens")
            && !rel.starts_with("crates/ui/src/ui")
            && rel != Path::new("crates/ui/src/design_lint.rs")
            && !rel.starts_with("crates/ui/src/design_lint")
            && p.file_name().is_some_and(|n| n != "tests.rs")
    });
    out
}

/// Comments blanked (newlines kept), and every `#[cfg(test)]` item blanked.
pub(super) fn rust_code(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for x in &mut out[from..to] {
            if *x != b'\n' {
                *x = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = src[i..].find('\n').map_or(b.len(), |e| i + e);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                blank(&mut out, i, end);
                i = end;
            }
            b'"' => {
                // A string (raw strings in this codebase hold no quotes
                // that would confuse this).
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'\'' => {
                // A char literal ('x', '\n', '"'), or a lifetime.
                if b.get(i + 1) == Some(&b'\\') {
                    i += src[i + 2..].find('\'').map_or(b.len(), |e| e + 3);
                } else if b.get(i + 2) == Some(&b'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    let mut code = String::from_utf8(out).expect("blanking keeps UTF-8 boundaries");
    // #[cfg(test)] items: from the attribute to the end of the item.
    let mut from = 0;
    while let Some(at) = code[from..].find("#[cfg(test)]").map(|a| from + a) {
        let rest = &code[at..];
        let (brace, semi) = (rest.find('{'), rest.find(';'));
        let end = match (brace, semi) {
            (Some(bi), Some(si)) if si < bi => at + si + 1,
            (Some(bi), _) => at + bi + matching(&rest[bi..]).unwrap_or(rest.len() - bi),
            (None, Some(si)) => at + si + 1,
            (None, None) => code.len(),
        };
        let mut bytes = code.into_bytes();
        blank(&mut bytes, at, end);
        code = String::from_utf8(bytes).unwrap();
        from = end;
    }
    code
}

/// Length up to and including the bracket closing the one `s` starts with.
fn matching(s: &str) -> Option<usize> {
    let open = s.chars().next()?;
    let close = match open {
        '(' => ')',
        '{' => '}',
        '[' => ']',
        _ => return None,
    };
    let (mut depth, mut quote) = (0i32, false);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if quote {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '"' {
                quote = false;
            }
        } else if c == '"' {
            quote = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Every call of `needle` (which ends in `(`): the byte offset and the
/// argument text.
pub(super) fn calls<'a>(code: &'a str, needle: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    for (at, _) in code.match_indices(needle) {
        let paren = at + needle.len() - 1;
        if let Some(len) = matching(&code[paren..]) {
            out.push((at, &code[paren + 1..paren + len - 1]));
        }
    }
    out
}

/// A Rust expression made only of number literals and arithmetic.
pub(super) fn numeric(e: &str) -> bool {
    let mut s = e.trim().to_string();
    for suffix in ["f64", "f32", "i32", "u32", "i64", "u8", "usize"] {
        s = s.replace(suffix, "");
    }
    s.chars().any(|c| c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_digit() || " ._+-*/()".contains(c))
}

pub(super) fn nonzero(e: &str) -> bool {
    numeric(e) && e.chars().any(|c| ('1'..='9').contains(&c))
}

pub(super) fn string_literals(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let b = args.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let s = i + 1;
            i = s;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            out.push(&args[s..i.min(args.len())]);
        }
        i += 1;
    }
    out
}

/// Every class any selector in crates/ui/data/css/ names.
fn styled_classes() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, css) in crate::theme::RULES {
        for sel in parse(css).selectors {
            let s: Vec<char> = sel.chars().collect();
            let mut i = 0;
            while i < s.len() {
                if s[i] == '.'
                    && s.get(i + 1)
                        .is_some_and(|c| c.is_ascii_alphabetic() || *c == '-' || *c == '_')
                {
                    let n: String = s[i + 1..].iter().take_while(|c| is_ident(**c)).collect();
                    i += n.len();
                    out.insert(n);
                }
                i += 1;
            }
        }
    }
    out
}

pub(super) fn rust_violations() -> Vec<Violation> {
    let styled = styled_classes();
    let root = root();
    let mut out = Vec::new();
    for path in rust_files() {
        let src = std::fs::read_to_string(&path).unwrap();
        let code = rust_code(&src);
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        let line_at = |i: usize| code[..i].bytes().filter(|&c| c == b'\n').count() + 1;
        let snippet = |_at: usize, args: &str, needle: &str| {
            let s = collapse(&format!("{needle}{args})"));
            if s.chars().count() > 90 {
                format!("{}…", s.chars().take(90).collect::<String>())
            } else {
                s
            }
        };
        let mut push = |at: usize, rule: Rule, text: String, why: String| {
            out.push(Violation {
                file: file.clone(),
                line: line_at(at),
                rule,
                text,
                why,
            });
        };

        // Spacing and margins.
        for needle in [
            ".spacing(",
            "set_spacing(",
            ".margin_top(",
            ".margin_bottom(",
            ".margin_start(",
            ".margin_end(",
            "set_margin_top(",
            "set_margin_bottom(",
            "set_margin_start(",
            "set_margin_end(",
        ] {
            for (at, args) in calls(&code, needle) {
                if nonzero(args) {
                    push(
                        at,
                        RustSpace,
                        snippet(at, args, needle),
                        "a literal spacing or margin".into(),
                    );
                }
            }
        }
        for (at, args) in calls(&code, "Box::new(") {
            let a = items_rs(args);
            if a.len() == 2 && a[0].contains("Orientation") && nonzero(a[1]) {
                push(
                    at,
                    RustSpace,
                    snippet(at, args, "Box::new("),
                    "a literal box spacing".into(),
                );
            }
        }

        // Colour literals.
        for needle in ["set_source_rgb(", "set_source_rgba(", "RGBA::new("] {
            for (at, args) in calls(&code, needle) {
                let a = items_rs(args);
                if a.len() >= 3 && a[..3].iter().any(|x| numeric(x)) {
                    push(
                        at,
                        RustColour,
                        snippet(at, args, needle),
                        "a colour from numbers".into(),
                    );
                }
            }
        }
        for (at, args) in calls(&code, "RGBA::parse(") {
            if !string_literals(args).is_empty() {
                push(
                    at,
                    RustColour,
                    snippet(at, args, "RGBA::parse("),
                    "a colour from a string".into(),
                );
            }
        }

        // Motion that skips `anim::duration` (Look → Motion, reduced motion).
        if !file.ends_with("crates/ui/src/anim.rs") {
            for (at, args) in calls(&code, "transition_duration(") {
                push(
                    at,
                    MotionBypass,
                    snippet(at, args, "transition_duration("),
                    "a GTK transition length set by hand".into(),
                );
            }
            for at in motion_token_ms(&code) {
                push(
                    at,
                    MotionBypass,
                    collapse(&code[at..(at + 24).min(code.len())]),
                    "a motion token's raw length".into(),
                );
            }
        }

        // A surface class on the window node, where it loses to GTK's own
        // `window.background`. Read off the argument: a window is named
        // `window`, `win`, `*_window` or reached by `.window()`.
        for needle in ["ui::surface::adopt(", "ui::window::adopt("] {
            for (at, args) in calls(&code, needle) {
                if names_a_window(args) {
                    push(
                        at,
                        SurfaceOnWindow,
                        snippet(at, args, needle),
                        "the class goes on the window's root child".into(),
                    );
                }
            }
        }

        // A layer-shell window, or its namespace, made outside the shell.
        if !file.starts_with("crates/ui/src/shell/") {
            let mut needles = vec![
                "create_layer_window(",
                "create_layer_window_on(",
                "init_layer_shell(",
            ];
            if !file.starts_with("crates/greet/src/") {
                needles.push("make_layer_window(");
            }
            for needle in needles {
                for (at, args) in calls(&code, needle) {
                    push(
                        at,
                        LayerWindow,
                        snippet(at, args, needle),
                        "a layer-shell window made outside crates/ui/src/shell/".into(),
                    );
                }
            }
        }
        if file != "crates/ui/src/shell/namespace.rs" {
            for (at, _) in code.match_indices("namespace: \"") {
                push(
                    at,
                    LayerNamespace,
                    collapse(&code[at..(at + 40).min(code.len())]),
                    "a namespace spelled as a string".into(),
                );
            }
            for (at, args) in calls(&code, "set_namespace(") {
                if !string_literals(args).is_empty() {
                    push(
                        at,
                        LayerNamespace,
                        snippet(at, args, "set_namespace("),
                        "a namespace spelled as a string".into(),
                    );
                }
            }
        }

        // A component class spelled outside the component.
        for (at, _) in code.match_indices("\"ui-") {
            let end = code[at + 1..].find('"').map_or(code.len(), |e| at + e + 2);
            push(
                at,
                RustUiClass,
                collapse(&code[at..end]),
                "a component class named outside crates/ui/src/ui/".into(),
            );
        }

        // Classes.
        for needle in ["add_css_class(", ".css_classes(", "set_css_classes("] {
            for (at, args) in calls(&code, needle) {
                for class in string_literals(args) {
                    if class.contains('{') || class.is_empty() {
                        continue; // built at runtime (format!)
                    }
                    if !styled.contains(class) && !GTK_CLASSES.contains(&class) {
                        push(
                            at,
                            RustClass,
                            snippet(at, args, needle),
                            format!("`.{class}` is styled nowhere in crates/ui/data/css/"),
                        );
                    }
                }
            }
        }
    }
    out
}

/// Whether a call argument names a window rather than a widget in it.
pub(super) fn names_a_window(arg: &str) -> bool {
    let a = arg.trim().trim_start_matches('&').trim();
    let last = a
        .rsplit(['.', ':'])
        .next()
        .unwrap_or(a)
        .trim_end_matches("()");
    last == "window" || last == "win" || last.ends_with("_window")
}

/// Offsets of every `<TOKEN>.ms` where TOKEN is a motion token's constant
/// (`EXPAND.ms`, `motion::ENTER.ms`): its length before the session's scale.
pub(super) fn motion_token_ms(code: &str) -> Vec<usize> {
    let names: Vec<String> = posture_tokens::motion::ALL
        .iter()
        .map(|m| m.name.to_ascii_uppercase())
        .collect();
    let mut out = Vec::new();
    for (at, _) in code.match_indices(".ms") {
        if code[at + 3..].chars().next().is_some_and(is_ident) {
            continue;
        }
        let head = &code[..at];
        let start = head
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_ident(*c))
            .last()
            .map_or(at, |(i, _)| i);
        if names.iter().any(|n| *n == head[start..]) {
            out.push(start);
        }
    }
    out
}

/// Split Rust call arguments at top-level commas.
fn items_rs(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in args.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(args[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(args[start..].trim());
    out.into_iter().filter(|s| !s.is_empty()).collect()
}
