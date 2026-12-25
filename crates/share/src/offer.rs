//! What the portal offers and what it takes back.
//!
//! xdg-desktop-portal-wlr (0.9.0, `src/screencast/chooser.c`) with
//! `chooser_type=dmenu` writes one line per thing the app may be given, the
//! screens first:
//!
//! ```text
//! Monitor: <connector> <description>
//! Window: <title> (<foreign toplevel identifier>)
//! ```
//!
//! and compares the first line of the answer, byte for byte, with the lines
//! it wrote. Nothing written is a no. So the bytes are kept as they came and
//! handed back untouched, and everything read out of them here is only for
//! showing: a title may hold bytes that are not UTF-8, a carriage return, or
//! something that looks like an identifier.
//!
//! A title with a line break in it arrives as several lines, and no one line
//! equals the portal's own label. Such a window cannot be shared through a
//! chooser at all; it is left out rather than offered and refused.

use serde::{Deserialize, Serialize};

const MONITOR: &[u8] = b"Monitor: ";
const WINDOW: &[u8] = b"Window: ";

/// One thing the app may be given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Screen {
        connector: String,
        /// The portal's words for it, for when the compositor has none.
        description: String,
    },
    Window {
        /// The `foreign_toplevel_identifier` in the compositor's tree.
        id: String,
        /// The title when the portal last heard of it.
        title: String,
    },
}

impl Source {
    /// The same screen or window, whatever it is called by now.
    pub fn is(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::Screen { connector: a, .. }, Source::Screen { connector: b, .. })
            | (Source::Window { id: a, .. }, Source::Window { id: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// A source and the line that names it to the portal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub line: Vec<u8>,
    pub source: Source,
}

/// The offers in what the portal wrote, in its order.
pub fn parse(input: &[u8]) -> Vec<Offer> {
    let mut offers: Vec<Offer> = Vec::new();
    // Inside a title with a line break, until the line that ends its label.
    let mut broken = false;
    for line in input.split(|b| *b == b'\n') {
        if broken {
            broken = split_id(line).is_none();
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let source = if let Some(rest) = line.strip_prefix(MONITOR) {
            let rest = String::from_utf8_lossy(rest);
            let (connector, description) = rest.split_once(' ').unwrap_or((&rest, ""));
            Source::Screen {
                connector: connector.to_string(),
                description: description.trim().to_string(),
            }
        } else if let Some(rest) = line.strip_prefix(WINDOW) {
            let Some((title, id)) = split_id(rest) else {
                log::warn!("share: a window with a line break in its title is left out");
                broken = true;
                continue;
            };
            Source::Window {
                id: String::from_utf8_lossy(id).into_owned(),
                title: String::from_utf8_lossy(title).into_owned(),
            }
        } else {
            log::warn!("share: a line that is no screen and no window is left out");
            continue;
        };
        // The portal takes the first of two equal lines whichever is meant.
        if offers.iter().all(|o| o.line != line) {
            offers.push(Offer {
                line: line.to_vec(),
                source,
            });
        }
    }
    offers
}

/// A window label's title and identifier: the last ` (…)` of it, whatever
/// brackets the title has of its own.
fn split_id(label: &[u8]) -> Option<(&[u8], &[u8])> {
    let inner = label.strip_suffix(b")")?;
    let at = inner.windows(2).rposition(|w| w == b" (")?;
    let id = &inner[at + 2..];
    (!id.is_empty() && !id.contains(&b' ')).then_some((&inner[..at], id))
}

/// Only what was offered may be answered: the offer `answer` is the line of,
/// for a chooser that prints lines of its own making (dmenu prints what was
/// typed when nothing matches).
pub fn offered<'a>(offers: &'a [Offer], answer: &[u8]) -> Option<&'a Offer> {
    let first = answer.split(|b| *b == b'\n').next()?;
    offers.iter().find(|o| o.line == first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: &str, title: &str) -> Source {
        Source::Window {
            id: id.into(),
            title: title.into(),
        }
    }

    fn sources(input: &[u8]) -> Vec<Source> {
        parse(input).into_iter().map(|o| o.source).collect()
    }

    #[test]
    fn screens_and_windows_are_told_apart() {
        let got = sources(
            b"Monitor: eDP-1 Samsung Display Corp. ATNA40HQ02-0 Unknown (eDP-1)\n\
              Window: New Tab - Google Chrome (poise-16a-7)\n",
        );
        assert_eq!(
            got,
            [
                Source::Screen {
                    connector: "eDP-1".into(),
                    description: "Samsung Display Corp. ATNA40HQ02-0 Unknown (eDP-1)".into(),
                },
                window("poise-16a-7", "New Tab - Google Chrome"),
            ]
        );
        assert_eq!(
            sources(b"Monitor: HEADLESS-1\n"),
            [Source::Screen {
                connector: "HEADLESS-1".into(),
                description: String::new(),
            }]
        );
    }

    #[test]
    fn a_title_keeps_its_own_brackets_and_prefixes() {
        assert_eq!(
            sources(
                b"Window: notes (draft) (abc)\nWindow: Monitor: eDP-1 (d)\nWindow:  (e)\nWindow: Window: x (f)\n"
            ),
            [
                window("abc", "notes (draft)"),
                window("d", "Monitor: eDP-1"),
                window("e", ""),
                window("f", "Window: x"),
            ]
        );
    }

    #[test]
    fn the_line_is_kept_byte_for_byte() {
        let lines: [&[u8]; 5] = [
            b"Window: trailing return\r (a)",
            b"Window: \xff\xfe not utf-8 (b)",
            b"Window:   spaces  \t (c)",
            "Window: å 漢字 🦀 'quoted' \"$(rm)\" \\ (d)".as_bytes(),
            b"Window: \x1b[31mred (e)",
        ];
        let offers = parse(&lines.join(&b'\n'));
        assert_eq!(offers.len(), lines.len());
        for (offer, line) in offers.iter().zip(lines) {
            assert_eq!(offer.line, line);
        }
    }

    #[test]
    fn two_windows_of_one_title_stay_two() {
        let offers = parse(b"Window: ~ (a-1)\nWindow: ~ (a-2)\n");
        assert_eq!(offers[0].line, b"Window: ~ (a-1)");
        assert_eq!(offers[1].line, b"Window: ~ (a-2)");
        assert_eq!(offers[1].source, window("a-2", "~"));
    }

    #[test]
    fn a_title_with_a_line_break_is_left_out_whole() {
        // The second line of the first label reads like a window, or like a
        // screen, of its own.
        assert_eq!(
            sources(b"Window: one\nWindow: fake (x-1)\nWindow: real (x-2)\n"),
            [window("x-2", "real")]
        );
        assert_eq!(
            sources(b"Window: one\nMonitor: eDP-1 fake (x-1)\nWindow: real (x-2)\n"),
            [window("x-2", "real")]
        );
    }

    #[test]
    fn only_an_offered_line_is_an_answer() {
        let offers = parse(b"Monitor: eDP-1 Panel\nWindow: a (1)\n");
        assert!(offered(&offers, b"Window: a (1)\n").is_some());
        assert!(offered(&offers, b"Window: a (1)").is_some());
        for no in [
            &b""[..],
            b"\n",
            b"typed text\n",
            b"Window: a",
            b"window: a (1)",
            b" Window: a (1)",
            b"\nWindow: a (1)\n",
            b"Monitor: eDP-1",
        ] {
            assert_eq!(offered(&offers, no), None, "{no:?}");
        }
    }

    #[test]
    fn nothing_offered_is_nothing() {
        assert!(parse(b"").is_empty());
        assert!(parse(b"\n\n").is_empty());
        assert!(parse(b"Window: (a)\nsomething else\n").is_empty());
    }
}
