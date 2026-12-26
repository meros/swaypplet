//! The stylesheets: reading them, and the rules on colour, type, shape, space and motion.

use std::collections::BTreeSet;

use super::Rule::*;
use super::{Rule, Violation};

/// Values in the components' stylesheets that sit off the space scale on
/// purpose.
/// Each is geometry of a knob against its track, not spacing between
/// things, so no space token is its value. (file-less: components only.)
const COMPONENT_SPACE_EXCEPTIONS: &[(&str, &str, &str, &str)] = &[
    (
        "scale.ui-slider slider",
        "margin",
        "-6px 0",
        "the 16 px knob overhangs the 6 px track: (16 − 6) / 2 + 1 above and below",
    ),
    (
        "switch.ui-switch slider",
        "margin",
        "3px",
        "the 16 px knob inset in the 22 px switch: (22 − 16) / 2",
    ),
];
// ── CSS parsing ─────────────────────────────────────────────────────────

/// One `property: value` with where it sits.
#[derive(Debug, Clone)]
pub(super) struct Decl {
    pub(super) line: usize,
    /// The rule's selector; inside @keyframes, the step (`0%`, `from`).
    pub(super) selector: String,
    /// The @keyframes this sits in, if any.
    pub(super) keyframes: Option<String>,
    pub(super) prop: String,
    pub(super) value: String,
}

#[derive(Debug, Default)]
pub(super) struct Sheet {
    pub(super) decls: Vec<Decl>,
    /// Top-level `@…;` statements (`@define-color`, `@import`).
    pub(super) statements: Vec<(usize, String)>,
    pub(super) selectors: Vec<String>,
    pub(super) keyframes: Vec<String>,
}

/// Comments replaced by spaces, newlines kept, so line numbers still hold.
pub(super) fn strip_css_comments(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let (mut i, mut quote) = (0, None::<u8>);
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            out.push(c);
            if c == b'\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let end = css[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
            for &x in &b[i..end] {
                out.push(if x == b'\n' { b'\n' } else { b' ' });
            }
            i = end;
            continue;
        }
        if c == b'"' || c == b'\'' {
            quote = Some(c);
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).expect("comment stripping keeps UTF-8 boundaries")
}

pub(super) fn parse(css: &str) -> Sheet {
    let src = strip_css_comments(css);
    let b = src.as_bytes();
    let line_at = |idx: usize| src[..idx].bytes().filter(|&c| c == b'\n').count() + 1;
    let mut sheet = Sheet::default();
    let mut stack: Vec<String> = Vec::new();
    let (mut start, mut i, mut paren, mut quote) = (0usize, 0usize, 0i32, None::<u8>);

    let chunk = |sheet: &mut Sheet, stack: &[String], from: usize, to: usize| {
        let raw = &src[from..to];
        let text = raw.trim();
        if text.is_empty() {
            return;
        }
        let lead = raw.len() - raw.trim_start().len();
        let line = line_at(from + lead);
        if stack.is_empty() {
            sheet.statements.push((line, text.to_string()));
            return;
        }
        let Some(colon) = text.find(':') else { return };
        let keyframes = stack
            .iter()
            .find_map(|p| p.strip_prefix("@keyframes").map(|n| n.trim().to_string()));
        let selector = stack
            .iter()
            .rev()
            .find(|p| !p.starts_with('@'))
            .cloned()
            .unwrap_or_default();
        let value = text[colon + 1..].trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim();
        sheet.decls.push(Decl {
            line,
            selector: collapse(&selector),
            keyframes,
            prop: text[..colon].trim().to_ascii_lowercase(),
            value: collapse(value),
        });
    };

    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' => quote = Some(c),
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'{' if paren == 0 => {
                let prelude = collapse(src[start..i].trim());
                let in_keyframes = stack.iter().any(|p| p.starts_with("@keyframes"));
                if let Some(name) = prelude.strip_prefix("@keyframes") {
                    sheet.keyframes.push(name.trim().to_string());
                } else if !prelude.starts_with('@') && !in_keyframes {
                    sheet.selectors.push(prelude.clone());
                }
                stack.push(prelude);
                start = i + 1;
            }
            b';' if paren == 0 => {
                chunk(&mut sheet, &stack, start, i);
                start = i + 1;
            }
            b'}' if paren == 0 => {
                chunk(&mut sheet, &stack, start, i);
                stack.pop();
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    sheet
}

/// Whitespace runs to one space.
pub(super) fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// String literals emptied, so a font name cannot look like a colour.
pub(super) fn without_strings(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut quote = None;
    for c in v.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                out.push(c);
            }
            Some(_) => {}
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out
}

/// The maximal identifier runs of `v`, with the character before each.
pub(super) fn words(v: &str) -> Vec<(Option<char>, &str)> {
    let mut out = Vec::new();
    let mut prev = None;
    let mut start = None;
    for (i, c) in v.char_indices() {
        match (start, is_ident(c)) {
            (None, true) => start = Some((i, prev)),
            (Some((s, p)), false) => {
                out.push((p, &v[s..i]));
                start = None;
            }
            _ => {}
        }
        prev = Some(c);
    }
    if let Some((s, p)) = start {
        out.push((p, &v[s..]));
    }
    out
}

/// Names of the functions called in `v` (`alpha` in `alpha(@fg, .5)`).
pub(super) fn functions(v: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (i, _) in v.match_indices('(') {
        let head = &v[..i];
        let s = head
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_ident(*c))
            .last()
            .map(|(s, _)| s);
        if let Some(s) = s {
            out.push(&v[s..i]);
        }
    }
    out
}

/// Every `var(--name…)` name in `v`, without the dashes.
pub(super) fn vars(v: &str) -> Vec<&str> {
    v.match_indices("var(")
        .filter_map(|(i, _)| {
            let rest = v[i + 4..].trim_start().strip_prefix("--")?;
            let end = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
            Some(&rest[..end])
        })
        .collect()
}

/// Split at `sep` outside parentheses.
pub(super) fn split_top(v: &str, sep: fn(char) -> bool) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if depth == 0 && sep(c) => {
                out.push(v[start..i].trim());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(v[start..].trim());
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

pub(super) fn parts(v: &str) -> Vec<&str> {
    split_top(v, char::is_whitespace)
}

pub(super) fn items(v: &str) -> Vec<&str> {
    split_top(v, |c| c == ',')
}

/// `var(--prefix…)` and nothing else.
pub(super) fn is_var_with(part: &str, prefix: &str) -> bool {
    let Some(inner) = part.strip_prefix("var(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    inner
        .trim()
        .strip_prefix("--")
        .is_some_and(|n| n.starts_with(prefix) && n.chars().all(is_ident))
}

// ── CSS rules ───────────────────────────────────────────────────────────

const NAMED_COLOURS: &[&str] = &[
    "white", "black", "red", "green", "blue", "yellow", "orange", "purple", "gray", "grey",
    "silver", "pink", "cyan", "magenta", "lime", "navy", "teal", "maroon", "olive", "aqua",
    "fuchsia", "gold", "brown", "violet", "indigo",
];
const COLOUR_FUNCTIONS: &[&str] = &[
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch",
];
const DERIVED_FUNCTIONS: &[&str] = &["alpha", "shade", "mix", "lighter", "darker", "color-mix"];
const KEYWORD_EASINGS: &[&str] = &[
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "linear",
    "step-start",
    "step-end",
];

/// Values that reset a property to nothing, which a surface file may write
/// to clear GTK's own paint without choosing a look.
const NEUTRAL: &[&str] = &["none", "transparent", "0", "inherit", "initial", "unset"];

/// Properties that are a component's business (§6, §9 step 2). A surface
/// file may set them only to a [`NEUTRAL`] value.
///
/// Deliberately *not* here, so a surface file may set them: `opacity` (how
/// a whole surface or part of it fades in, out or dims for a state the
/// surface owns: the bar on an inactive output, a card while it animates;
/// GTK has no token for it), `transform` and `-gtk-icon-transform` (motion
/// of a surface's own layout), `-gtk-icon-size`/`-gtk-icon-style`,
/// `min-width`/`min-height`, `border-width`/`border-style`, `outline-offset`,
/// and every margin and padding (checked against the space scale instead).
const SURFACE_FORBIDDEN: &[&str] = &[
    // colour
    "color",
    "background",
    "background-color",
    "background-image",
    "border-color",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "box-shadow",
    "outline",
    "outline-color",
    "caret-color",
    "text-shadow",
    "-gtk-icon-shadow",
    "text-decoration-color",
    "-gtk-icon-palette",
    // type
    "font",
    "font-size",
    "font-weight",
    "font-family",
    "font-style",
    "letter-spacing",
    "font-feature-settings",
    "text-transform",
    "line-height",
    // shape
    "border-radius",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
];

/// What a surface file may transition or animate: its own layout, never a
/// colour (a colour change on state is `--motion-state` on a component).
const SURFACE_MOTION_PROPS: &[&str] = &[
    "opacity",
    "transform",
    "-gtk-icon-transform",
    "min-width",
    "min-height",
    "margin",
    "margin-top",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "padding",
    "padding-top",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "border-spacing",
];
/// The token names the generator emits, without the dashes.
pub(super) fn emitted_tokens() -> BTreeSet<String> {
    posture_tokens::css(posture_tokens::Inputs::default())
        .lines()
        .filter_map(|l| l.trim().strip_prefix("--"))
        .filter_map(|l| l.split(':').next())
        .map(str::to_string)
        .collect()
}

pub(super) fn is_primitive(name: &str) -> bool {
    ["neutral-", "accent-"].iter().any(|p| {
        name.strip_prefix(p)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn is_time(p: &str) -> bool {
    let n = p.strip_suffix("ms").or_else(|| p.strip_suffix('s'));
    n.is_some_and(|n| {
        !n.is_empty()
            && n.trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.')
    })
}

fn is_number(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

fn is_easing(p: &str) -> bool {
    KEYWORD_EASINGS.contains(&p) || p.starts_with("cubic-bezier(") || p.starts_with("steps(")
}

/// A space value part: 0, a space token, or a calc() of space tokens.
pub(super) fn space_part_ok(p: &str) -> bool {
    if p == "0" || is_var_with(p, "space-") {
        return true;
    }
    let Some(inner) = p.strip_prefix("calc(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    let names = vars(inner);
    if names.is_empty() || !names.iter().all(|n| n.starts_with("space-")) {
        return false;
    }
    // What is left once the var()s are gone: numbers and arithmetic.
    let mut rest = inner.to_string();
    while let Some(i) = rest.find("var(") {
        let end = rest[i..].find(')').map_or(rest.len(), |e| i + e + 1);
        rest.replace_range(i..end, " ");
    }
    rest.chars()
        .all(|c| c.is_ascii_digit() || " .+-*/()".contains(c))
}

/// A component's stylesheet (`crates/ui/data/css/components/*.css`), where colour,
/// type, shape and component-local properties belong; every other file is a
/// surface's.
pub(super) fn is_component(name: &str) -> bool {
    name.starts_with("components/")
}

pub(super) fn css_violations() -> Vec<Violation> {
    let tokens = emitted_tokens();
    let sheets: Vec<(&str, Sheet)> = crate::theme::RULES
        .iter()
        .map(|(name, css)| (*name, parse(css)))
        .collect();
    let keyframes: BTreeSet<&str> = sheets
        .iter()
        .flat_map(|(_, s)| s.keyframes.iter().map(String::as_str))
        .collect();
    // Component-local custom properties: defined in a component's file.
    let local: BTreeSet<String> = sheets
        .iter()
        .filter(|(n, _)| is_component(n))
        .flat_map(|(_, s)| s.decls.iter())
        .filter_map(|d| d.prop.strip_prefix("--").map(str::to_string))
        .collect();

    let mut out = Vec::new();
    for (name, sheet) in &sheets {
        let file = format!("crates/ui/data/css/{name}");
        let components = is_component(name);
        let mut push = |line: usize, rule: Rule, text: String, why: String| {
            out.push(Violation {
                file: file.clone(),
                line,
                rule,
                text,
                why,
            });
        };

        for (line, st) in &sheet.statements {
            if st.starts_with("@define-color") {
                push(
                    *line,
                    AtName,
                    st.clone(),
                    "defines a palette colour in a rule file".into(),
                );
            }
        }

        for d in &sheet.decls {
            let shown = format!("{}: {}", d.prop, d.value);
            let v = without_strings(&d.value);

            // ── colour ──
            {
                let mut lits = Vec::new();
                for (i, _) in v.match_indices('#') {
                    let hex: String = v[i + 1..]
                        .chars()
                        .take_while(char::is_ascii_hexdigit)
                        .collect();
                    let next = v[i + 1 + hex.len()..].chars().next();
                    if [3, 4, 6, 8].contains(&hex.len()) && !next.is_some_and(is_ident) {
                        lits.push(format!("#{hex}"));
                    }
                }
                for (prev, w) in words(&v) {
                    if NAMED_COLOURS.contains(&w.to_ascii_lowercase().as_str())
                        && !matches!(prev, Some('#' | '@' | '-'))
                    {
                        lits.push(w.to_string());
                    }
                }
                let fns = functions(&v);
                lits.extend(
                    fns.iter()
                        .filter(|f| COLOUR_FUNCTIONS.contains(&f.to_ascii_lowercase().as_str()))
                        .map(|f| format!("{f}()")),
                );
                if !lits.is_empty() {
                    push(d.line, Colour, shown.clone(), lits.join(", "));
                }
                let derived: Vec<String> = fns
                    .iter()
                    .filter(|f| DERIVED_FUNCTIONS.contains(&f.to_ascii_lowercase().as_str()))
                    .map(|f| format!("{f}()"))
                    .collect();
                if !derived.is_empty() {
                    push(d.line, ColourFn, shown.clone(), derived.join(", "));
                }
                let ats: Vec<String> = v
                    .match_indices('@')
                    .filter_map(|(i, _)| {
                        let n: String = v[i + 1..].chars().take_while(|c| is_ident(*c)).collect();
                        (!n.is_empty()).then(|| format!("@{n}"))
                    })
                    .collect();
                if !ats.is_empty() {
                    push(d.line, AtName, shown.clone(), ats.join(", "));
                }
            }

            // ── tokens ──
            if let Some(defined) = d.prop.strip_prefix("--")
                && !components
            {
                push(
                    d.line,
                    Token,
                    shown.clone(),
                    format!(
                        "defines the custom property --{defined} outside the generator and the components"
                    ),
                );
            }
            let mut unknown = Vec::new();
            let mut primitives = Vec::new();
            for n in vars(&v) {
                if is_primitive(n) {
                    primitives.push(format!("--{n}"));
                } else if !tokens.contains(n) && !local.contains(n) {
                    unknown.push(format!("--{n}"));
                }
            }
            if !unknown.is_empty() {
                push(
                    d.line,
                    Token,
                    shown.clone(),
                    format!("no such token: {}", unknown.join(", ")),
                );
            }
            if !primitives.is_empty() {
                push(d.line, Primitive, shown.clone(), primitives.join(", "));
            }

            // ── scales ──
            let p = d.prop.as_str();
            let inherit = v == "inherit";
            if (p == "font-size" && !inherit && !is_var_with(&v, "type-"))
                || (p == "font" && !inherit)
            {
                push(
                    d.line,
                    FontSize,
                    shown.clone(),
                    "not a --type-* token".into(),
                );
            }
            if p == "font-weight" && !inherit && !is_var_with(&v, "w-") {
                push(
                    d.line,
                    FontWeight,
                    shown.clone(),
                    "not a --w-* token".into(),
                );
            }
            if p.starts_with("border") && p.ends_with("radius") && !inherit {
                let bad: Vec<&str> = parts(&v)
                    .into_iter()
                    .filter(|x| *x != "0" && !is_var_with(x, "radius-"))
                    .collect();
                if !bad.is_empty() {
                    push(
                        d.line,
                        Radius,
                        shown.clone(),
                        format!("off the scale: {}", bad.join(" ")),
                    );
                }
            }
            if p.starts_with("padding") || p.starts_with("margin") || p == "border-spacing" {
                let excepted = components
                    && COMPONENT_SPACE_EXCEPTIONS
                        .iter()
                        .any(|(sel, prop, val, _)| *sel == d.selector && *prop == p && *val == v);
                let bad: Vec<&str> = parts(&v)
                    .into_iter()
                    .filter(|x| !space_part_ok(x))
                    .collect();
                if !bad.is_empty() && !excepted {
                    push(
                        d.line,
                        Space,
                        shown.clone(),
                        format!("off the scale: {}", bad.join(" ")),
                    );
                }
            }
            if matches!(p, "transition" | "animation") {
                for item in items(&v) {
                    if item == "none" {
                        continue;
                    }
                    let ps = parts(item);
                    let lit_time = ps.iter().any(|x| is_time(x));
                    let lit_ease = ps.iter().any(|x| is_easing(x));
                    let has = |pre: &str| ps.iter().any(|x| is_var_with(x, pre));
                    let tokened = has("motion-") || (has("dur-") && has("ease-"));
                    let looping = p == "animation"
                        && ps.iter().any(|x| *x == "infinite" || is_number(x))
                        && ps.iter().any(|x| keyframes.contains(*x));
                    if looping {
                        continue; // an attention loop names its own period (§3.8)
                    }
                    if lit_time || lit_ease || !tokened {
                        push(
                            d.line,
                            Motion,
                            shown.clone(),
                            format!("`{item}` is off the motion scale"),
                        );
                        break;
                    }
                }
            }
            if matches!(
                p,
                "transition-duration"
                    | "transition-timing-function"
                    | "animation-duration"
                    | "animation-timing-function"
            ) && parts(&v).iter().any(|x| is_time(x) || is_easing(x))
            {
                push(
                    d.line,
                    Motion,
                    shown.clone(),
                    "a literal duration or curve".into(),
                );
            }

            // ── surface hygiene ──
            if !components {
                if SURFACE_FORBIDDEN.contains(&p) && !NEUTRAL.contains(&v.as_str()) {
                    let what = if d.keyframes.is_some() {
                        "animates"
                    } else {
                        "sets"
                    };
                    push(
                        d.line,
                        SurfaceLook,
                        shown.clone(),
                        format!("a surface file {what} `{p}`"),
                    );
                }
                if matches!(p, "transition" | "transition-property") && v != "none" {
                    let bad: Vec<String> = items(&v)
                        .into_iter()
                        .map(|item| {
                            parts(item)
                                .into_iter()
                                .find(|x| {
                                    x.chars()
                                        .next()
                                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '-')
                                        && !is_time(x)
                                        && !is_easing(x)
                                        && !x.starts_with("var(")
                                })
                                .unwrap_or("all")
                                .to_string()
                        })
                        .filter(|prop| !SURFACE_MOTION_PROPS.contains(&prop.as_str()))
                        .collect();
                    if !bad.is_empty() {
                        push(
                            d.line,
                            SurfaceLook,
                            shown.clone(),
                            format!("a surface file transitions {}", bad.join(", ")),
                        );
                    }
                }
            }
        }
    }
    out
}
