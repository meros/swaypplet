//! The tokens that do not move with the inputs: space, type, radius, the
//! base durations, the fill key and the component sizes (§3.4–§3.9).

use super::Rgb;

/// `--space-1` … `--space-7`. Box spacing and margins in Rust use these.
pub const SPACE: [i32; 7] = [2, 4, 8, 12, 16, 24, 32];

/// `--space-n`, 1-based as in the stylesheet; 0 is no space at all.
pub const fn space(n: usize) -> i32 {
    if n == 0 { 0 } else { SPACE[n - 1] }
}

pub const TYPE: [(&str, u32); 8] = [
    ("caption", 11),
    ("label", 12),
    ("body", 13),
    ("title-sm", 15),
    ("title", 18),
    ("display-sm", 28),
    ("display", 36),
    ("hero", 136),
];

/// The radius ladder (§3.6). Every rounded thing that sits inside another
/// rounded thing is concentric with it: its radius is the outer radius less
/// the inset between their edges (R_inner = R_outer - inset). So the ladder
/// is derived, not chosen: the row is a capsule, a fill nested
/// [`NEST`] inside it, a card's corner fill [`CARD_GUTTER`] + [`CARD_BORDER`]
/// inside the card, and the bar's pills [`BAR_INSET`] inside the bar. The
/// numbers stay literals because the owner's system config reads them out of
/// this file; `the_radius_ladder_is_concentric` holds them to the derivation.
///
/// - `mark`: a glyph-sized shape that nests in nothing (a check box, a
///   keycap, the face brackets).
/// - `nested`: a fill [`NEST`] inside a tile-radius fill (a menu's items, a
///   dropdown's rows, rows in a section's body).
/// - `thin`: thin glass, the bar: half its height, so a capsule.
/// - `tile`: rows, tiles, groups, wells, menus, sections; and every fill that
///   sits in a card's corner.
/// - `card`: every floating card.
/// - `pill`: controls (buttons, fields, chips, switches, sliders).
pub const RADIUS: [(&str, u32); 6] = [
    ("mark", 6),
    ("nested", 16),
    ("thin", 19),
    ("tile", 20),
    ("card", 33),
    ("pill", 999),
];

/// A card's padding: the space between its edge and the fills in its
/// corners (`--space-4`). One value on every card, or the one card radius
/// could not be concentric with all of them.
pub const CARD_GUTTER: u32 = 12;

/// A card's border: transparent on glass, a hairline on a solid card. Either
/// way it lies between the card's edge and its content.
pub const CARD_BORDER: u32 = 1;

/// What a fill inside a tile-radius fill is inset by (`--space-2`).
pub const NEST: u32 = 4;

/// The bar's height, and how far in from its edge its pills sit: the card's
/// 1px border and `--space-2`.
pub const BAR_HEIGHT: u32 = 38;
pub const BAR_INSET: u32 = 5;

/// `--radius-<name>` in px.
pub const fn radius(name: &str) -> u32 {
    let mut i = 0;
    while i < RADIUS.len() {
        if const_eq(RADIUS[i].0, name) {
            return RADIUS[i].1;
        }
        i += 1;
    }
    panic!("no such radius")
}

const fn const_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub const DURATION: [(&str, u32); 5] = [
    ("fast", 150),
    ("standard", 200),
    ("emphasis", 300),
    ("spatial", 400),
    ("long", 500),
];

/// The fill key: what a glass card paints so the compositor finds its
/// shape, and drops. The session's glass config
/// has to name the same colour.
pub const SURFACE_KEY: (Rgb, f64) = (Rgb::hex(0x32302f), 0.5);

/// Component tokens (§3.9): `--<name>` in px.
pub const COMPONENT: [(&str, u32); 10] = [
    ("control-height", 32),
    ("control-height-small", 24),
    ("field-height", 32),
    ("chip-height", 26),
    ("menu-item-height", 32),
    ("row-height", 40),
    ("row-height-dense", 32),
    ("tile-height", 52),
    ("track-height", 6),
    ("bar-height", BAR_HEIGHT),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_zero_is_nothing() {
        assert_eq!(space(0), 0);
        assert_eq!(space(1), 2);
        assert_eq!(space(7), 32);
    }

    fn component(name: &str) -> u32 {
        COMPONENT.iter().find(|(n, _)| *n == name).unwrap().1
    }

    /// R_inner = R_outer - inset, at every rung (§3.6).
    #[test]
    fn the_radius_ladder_is_concentric() {
        // A row is a capsule, and so is the field a surface is for.
        assert_eq!(radius("tile") * 2, component("row-height"));
        // A fill nested in a tile.
        assert_eq!(radius("nested") + NEST, radius("tile"));
        // A nested fill at its own menu-item height is a capsule too, and
        // so is a control: a button --space-2 in from a tile's corner is
        // concentric with it.
        assert_eq!(radius("nested") * 2, component("menu-item-height"));
        assert_eq!(radius("nested") * 2, component("control-height"));
        assert_eq!(radius("nested") * 2, component("field-height"));
        // The card around its corner fills.
        assert_eq!(radius("tile") + CARD_GUTTER + CARD_BORDER, radius("card"));
        // The bar: a capsule around 28px pill trays.
        assert_eq!(radius("thin") * 2, BAR_HEIGHT);
        let tray = BAR_HEIGHT - 2 * BAR_INSET;
        assert_eq!(tray / 2 + BAR_INSET, radius("thin"));
        // The gutter and the nest are on the space scale.
        assert!(SPACE.contains(&(CARD_GUTTER as i32)));
        assert!(SPACE.contains(&(NEST as i32)));
    }
}
