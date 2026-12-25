//! Which offer is picked: the filter, the selection and the answer, without
//! a widget.
//!
//! Sharing is never a default. An answer exists only while an item that is
//! shown and still open is selected: a filter that matches nothing has none,
//! and when the selected window closes the selection goes with it instead of
//! moving on to a neighbour somebody was about to press Enter on.

/// One row of the list.
///
/// A window that may not be shared (Poise's private windows, to come) gets
/// its mark here, beside `gone`: `refresh` keeps it in the list, and `step`,
/// `select` and `filter` pass it by, so it can be seen and never answered.
/// `Facts::detail` says why, and nothing of it is captured, because only the
/// selected item is.
pub struct Item {
    /// What the filter looks in.
    pub words: String,
    /// The window closed while the chooser was up.
    pub gone: bool,
}

pub struct Choice {
    items: Vec<Item>,
    /// Items that match, in the portal's order.
    visible: Vec<usize>,
    selected: Option<usize>,
    query: String,
}

impl Choice {
    /// Every item shown, the first one selected.
    pub fn new(items: Vec<Item>) -> Choice {
        let mut c = Choice {
            items,
            visible: Vec::new(),
            selected: None,
            query: String::new(),
        };
        c.filter("");
        c
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn visible(&self) -> &[usize] {
        &self.visible
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Show the items every word of `query` is in, the first one selected.
    pub fn filter(&mut self, query: &str) {
        self.query = query.to_string();
        self.refresh();
        self.selected = self.visible.first().copied();
    }

    fn refresh(&mut self) {
        let terms: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let words = item.words.to_lowercase();
                !item.gone && terms.iter().all(|t| words.contains(t.as_str()))
            })
            .map(|(i, _)| i)
            .collect();
    }

    /// Move `delta` items, around both ends. With nothing selected, to the
    /// first or the last.
    pub fn step(&mut self, delta: i32) {
        let len = self.visible.len() as i32;
        if len == 0 {
            return;
        }
        let at = self
            .selected
            .and_then(|s| self.visible.iter().position(|v| *v == s));
        let next = match at {
            Some(at) => (at as i32 + delta).rem_euclid(len),
            None if delta > 0 => 0,
            None => len - 1,
        };
        self.selected = Some(self.visible[next as usize]);
    }

    /// Select `item`, if it is shown.
    pub fn select(&mut self, item: usize) {
        if self.visible.contains(&item) {
            self.selected = Some(item);
        }
    }

    /// A window got new words (its title changed). The list keeps what it
    /// shows until the next key, so nothing moves under a hand.
    pub fn reword(&mut self, item: usize, words: String) {
        self.items[item].words = words;
    }

    /// The window closed: it is not shown again, and not selected.
    pub fn close(&mut self, item: usize) {
        self.items[item].gone = true;
        self.visible.retain(|v| *v != item);
        if self.selected == Some(item) {
            self.selected = None;
        }
    }

    pub fn is_open(&self, item: usize) -> bool {
        !self.items[item].gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(words: &[&str]) -> Choice {
        Choice::new(
            words
                .iter()
                .map(|w| Item {
                    words: w.to_string(),
                    gone: false,
                })
                .collect(),
        )
    }

    #[test]
    fn typing_filters_and_selects_the_first_match() {
        let mut c = choice(&["Built-in display", "Inbox Chrome", "Shell ghostty"]);
        assert_eq!((c.visible(), c.selected()), (&[0, 1, 2][..], Some(0)));
        c.filter("CHROME in");
        assert_eq!((c.visible(), c.selected()), (&[1][..], Some(1)));
        c.filter("");
        assert_eq!((c.visible().len(), c.selected()), (3, Some(0)));
    }

    #[test]
    fn a_filter_that_matches_nothing_selects_nothing() {
        let mut c = choice(&["a", "b"]);
        c.filter("zzz");
        assert_eq!(c.selected(), None);
        c.step(1);
        c.select(0);
        assert_eq!(c.selected(), None);
    }

    #[test]
    fn a_window_that_closes_takes_the_selection_with_it() {
        let mut c = choice(&["a", "b", "c"]);
        c.step(1);
        c.close(1);
        assert_eq!((c.visible(), c.selected()), (&[0, 2][..], None));
        assert!(!c.is_open(1));
        c.select(1);
        assert_eq!(c.selected(), None);
        c.step(1);
        assert_eq!(c.selected(), Some(0));
        // Another one closing leaves it alone, and no filter brings it back.
        c.close(2);
        assert_eq!(c.selected(), Some(0));
        c.filter("");
        assert_eq!(c.visible(), [0]);
    }

    #[test]
    fn the_selection_goes_around_both_ends() {
        let mut c = choice(&["a", "b", "c"]);
        c.step(-1);
        assert_eq!(c.selected(), Some(2));
        c.step(1);
        assert_eq!(c.selected(), Some(0));
    }

    #[test]
    fn no_items_is_no_selection() {
        let mut c = choice(&[]);
        c.step(1);
        assert_eq!(c.selected(), None);
    }
}
