//! What this binary was built from.
//!
//! Only the binary crate (`crates/swaypplet`) reads the build environment
//! and hands it over here at startup. A new commit then recompiles that one
//! small crate, and every library crate stays in the Nix store.

use std::sync::OnceLock;

static REV: OnceLock<&'static str> = OnceLock::new();

/// The swaypplet commit, from `SWAYPPLET_REV` (the flake sets it; a
/// `cargo build` has none). Called once, first thing in `main`.
pub fn set_rev(rev: Option<&'static str>) {
    let _ = REV.set(rev.unwrap_or_default());
}

/// The commit set by [`set_rev`], or `None` for a `cargo build`.
pub fn rev() -> Option<&'static str> {
    REV.get().copied().filter(|r| !r.is_empty())
}

/// [`rev`] as a short hash, or that there is none.
pub fn short_rev() -> &'static str {
    shorten(rev())
}

fn shorten(rev: Option<&'static str>) -> &'static str {
    match rev {
        Some(r) if r.len() >= 12 => &r[..12],
        Some(r) if !r.is_empty() => r,
        _ => "unknown (a cargo build)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_revision_is_short_or_says_why_it_is_missing() {
        assert_eq!(
            shorten(Some("0123456789abcdef0123456789abcdef01234567")),
            "0123456789ab"
        );
        assert_eq!(shorten(Some("abc-dirty")), "abc-dirty");
        assert_eq!(shorten(Some("")), "unknown (a cargo build)");
        assert_eq!(shorten(None), "unknown (a cargo build)");
    }
}
