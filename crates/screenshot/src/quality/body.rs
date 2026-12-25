//! The text of a report and of a crash, below the title and the facts every
//! report has (`store.rs`). Pure, so it is tested rather than looked at.

/// One output as the report saw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
}

/// How long a title may be before it is cut, in characters.
const TITLE_CHARS: usize = 72;

/// The description's first line, cut at a word.
pub fn report_title(description: &str) -> String {
    let first = description
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no description");
    cut(first, TITLE_CHARS)
}

/// `mode` is `dark` or `light`: what was on screen.
pub fn report_text(description: &str, mode: &str, outputs: &[Output]) -> String {
    let mut out = match description.trim() {
        "" => "_No description._\n".to_string(),
        d => format!("{d}\n"),
    };
    out.push_str(&format!("\n- mode: {mode}\n"));
    for o in outputs {
        out.push_str(&format!(
            "- output {}: {}×{} at scale {}\n",
            o.name, o.width, o.height, o.scale
        ));
    }
    out
}

/// A crash, as `crash.rs` collected it.
#[derive(Clone, Debug, Default)]
pub struct Crash {
    /// The panic file (message, location, backtrace), when there was one.
    pub panic: Option<String>,
    /// The crashing thread's stack from coredumpctl, when there was one.
    pub stack: Option<String>,
    /// A leak's `posture census`.
    pub census: Option<String>,
}

pub fn crash_title(summary: &str) -> String {
    cut(summary.lines().next().unwrap_or_default(), TITLE_CHARS)
}

/// `signature` is `crash::Signature::key`.
pub fn crash_text(signature: &str, c: &Crash) -> String {
    let mut out = format!("Signature:\n\n{}", fenced(signature));
    for (heading, text) in [
        ("Panic", &c.panic),
        ("Stack of the crashing thread", &c.stack),
        ("Live widgets (`posture census`)", &c.census),
    ] {
        if let Some(text) = text {
            out.push_str(&format!("\n## {heading}\n\n{}", fenced(text.trim_end())));
        }
    }
    out
}

/// `text` in a code fence that nothing inside it can close: one backtick
/// longer than the longest run in the text. A log line is not trusted to
/// stay inside three.
pub fn fenced(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}text\n{text}\n{fence}\n")
}

/// At most `max` characters, cut at the last space when there is one in the
/// second half, with an ellipsis.
pub fn cut(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max - 1).collect();
    let at = head
        .rfind(' ')
        .filter(|i| *i > head.len() / 2)
        .unwrap_or(head.len());
    format!("{}\u{2026}", head[..at].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_carries_every_fact() {
        let outputs = [Output {
            name: "eDP-1".into(),
            width: 2880,
            height: 1800,
            scale: 1.25,
        }];
        let text = report_text("It overlaps\n\nAt 125 % scale.\n", "dark", &outputs);
        assert_eq!(
            text,
            "It overlaps\n\nAt 125 % scale.\n\n- mode: dark\n- output eDP-1: 2880×1800 at scale 1.25\n"
        );
        assert!(report_text("  ", "dark", &[]).starts_with("_No description._\n"));
    }

    #[test]
    fn a_log_line_cannot_close_its_fence() {
        let f = fenced("before\n```\n# injected heading\n````x");
        assert!(f.starts_with("`````text\n"), "{f}");
        assert!(f.ends_with("\n`````\n"));
    }

    #[test]
    fn titles_take_the_first_line_and_are_cut_at_a_word() {
        assert_eq!(report_title("\n  Bar flickers \nmore"), "Bar flickers");
        assert_eq!(report_title(""), "no description");
        let t = report_title(&"word ".repeat(40));
        assert!(t.chars().count() <= TITLE_CHARS, "{t}");
        assert!(t.ends_with("word\u{2026}"), "{t}");
        assert_eq!(crash_title("SIGSEGV in x\nmore"), "SIGSEGV in x");
    }

    #[test]
    fn a_crash_has_a_heading_for_what_there_is() {
        let c = Crash {
            panic: Some("message: index out of bounds\nbacktrace:\n  0: x".into()),
            ..Crash::default()
        };
        let text = crash_text("panic clock.rs:88 index out of bounds", &c);
        assert!(text.contains("panic clock.rs:88 index out of bounds"));
        assert!(text.contains("## Panic\n\n```text\nmessage: index"));
        assert!(!text.contains("## Stack") && !text.contains("## Live"));
    }
}
