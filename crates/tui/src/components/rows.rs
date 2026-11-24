//! Where a view is in its rows (NEX-441, doc 73): the chosen row by its
//! key, the first row on screen, and the keys that move. State only: a
//! view lays out its rows, says what each one is, and draws them.
//!
//! A view keeps its rows in a list of its own. After each change of that
//! list it calls `placed` and `put`; on a key, `moved` and `put`; in its
//! `render`, `window`. Keys are compared borrowed (`placed` gives the old
//! key to the view's own finder), and only the chosen row's key is kept.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use crossterm::event::KeyCode;

/// What a row is to the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The cursor can be on it.
    Item,
    /// The heading of the rows under it: on screen with the first one.
    Head,
    /// Neither: a note, a blank line.
    Text,
}

/// Where the cursor goes when its item is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// A sync took it: the row in its place.
    Place,
    /// The user narrows the rows: the first one.
    First,
}

/// The cursor and the scroll of a list of rows. `K` names the chosen
/// item across reads.
#[derive(Debug, Clone)]
pub struct Rows<K> {
    /// The row the cursor is on, or was on before it went.
    at: usize,
    key: Option<K>,
    /// The first row on screen, as the last frame left it.
    offset: Cell<usize>,
    /// Lines on screen less one, as the last frame left it: a page.
    page: Cell<usize>,
}

/// Where the user was in a tab.
#[derive(Debug, Clone)]
pub struct Place<K> {
    pub at: usize,
    pub key: Option<K>,
    pub offset: usize,
}

/// Each tab's place, kept while another tab is on screen: Tab away and
/// back is exact. `under` is what narrows the rows (the `/` filter, the
/// scope): a place among other rows is no place in these.
#[derive(Debug, Clone)]
pub struct Places<T, K>(HashMap<T, (Place<K>, String)>);

impl<T, K> Default for Places<T, K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T: Eq + Hash, K: Clone> Places<T, K> {
    /// The user leaves `tab` at `place`, with its rows under `under`.
    pub fn leave(&mut self, tab: T, place: Place<K>, under: String) {
        self.0.insert(tab, (place, under));
    }

    /// Where the user left `tab`, and where the cursor goes when its item
    /// is gone: its place while the rows are still under `under`, else the
    /// first row. `None`: not on it yet.
    pub fn back<Q: Eq + Hash + ?Sized>(&self, tab: &Q, under: &str) -> Option<(Place<K>, Gone)>
    where
        T: std::borrow::Borrow<Q>,
    {
        let (place, left) = self.0.get(tab)?;
        let gone = if left == under {
            Gone::Place
        } else {
            Gone::First
        };
        Some((place.clone(), gone))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// What narrows a view's rows, as `Places` compares it.
pub fn under(filter: Option<&str>, scope: &ngt_core::scope::Active) -> String {
    let scope = scope.scope().map_or("", |s| s.label());
    format!("{}\n{scope}", filter.unwrap_or("").trim())
}

impl<K> Default for Rows<K> {
    fn default() -> Self {
        Self {
            at: 0,
            key: None,
            offset: Cell::new(0),
            page: Cell::new(20),
        }
    }
}

impl<K> Rows<K> {
    /// The row the cursor is on. The row can be no item when none is.
    pub fn at(&self) -> usize {
        self.at
    }

    /// The chosen item.
    pub fn key(&self) -> Option<&K> {
        self.key.as_ref()
    }

    /// Lines on screen less one, from the last frame.
    pub fn page(&self) -> usize {
        self.page.get()
    }

    /// The cursor on row `at`, which is the item `key`; on no row with
    /// `None`.
    pub fn put(&mut self, at: Option<usize>, key: Option<K>) {
        self.at = at.unwrap_or(0);
        self.key = key;
    }

    /// The place to come back to.
    pub fn park(&self) -> Place<K>
    where
        K: Clone,
    {
        Place {
            at: self.at,
            key: self.key.clone(),
            offset: self.offset.get(),
        }
    }

    /// Back to `place`: `placed` then finds its item in the rows of now.
    pub fn restore(&mut self, place: Place<K>) {
        self.at = place.at;
        self.key = place.key;
        self.offset.set(place.offset);
    }

    /// The item nearest to row `to`, below it first when `down`.
    pub fn near(to: usize, down: bool, len: usize, kind: impl Fn(usize) -> Kind) -> Option<usize> {
        let last = len.checked_sub(1)?;
        let to = to.min(last);
        let item = |i: &usize| kind(*i) == Kind::Item;
        if down {
            (to..=last).find(item).or_else(|| (0..to).rev().find(item))
        } else {
            (0..=to)
                .rev()
                .find(item)
                .or_else(|| (to + 1..=last).find(item))
        }
    }

    /// The row a move key goes to: `j` `k` and the arrows, `g` `G` Home
    /// and End, PgUp, PgDn and Space.
    pub fn moved(&self, code: KeyCode, len: usize, kind: impl Fn(usize) -> Kind) -> Option<usize> {
        let at = self.at;
        match code {
            KeyCode::Char('k') | KeyCode::Up => Self::near(at.saturating_sub(1), false, len, kind),
            KeyCode::Char('g') | KeyCode::Home => Self::near(0, true, len, kind),
            KeyCode::Char('G') | KeyCode::End => Self::near(usize::MAX, false, len, kind),
            // The last item a page reaches, never past it over a heading:
            // else PgUp counts the rows that PgDn skipped, and stops short
            // (NEX-264). With none in a page, the next item.
            KeyCode::PageUp => (at.saturating_sub(self.page())..at)
                .find(|i| *i < len && kind(*i) == Kind::Item)
                .or_else(|| Self::near(at.saturating_sub(1), false, len, kind)),
            KeyCode::PageDown | KeyCode::Char(' ') => (at + 1..=at + self.page())
                .rev()
                .find(|i| *i < len && kind(*i) == Kind::Item)
                .or_else(|| Self::near(at + 1, true, len, kind)),
            _ => Self::near(at + 1, true, len, kind),
        }
    }

    /// The row for the cursor after the rows changed: `find` gives the
    /// row that holds the chosen item now; with none, `gone` says.
    pub fn placed(
        &self,
        gone: Gone,
        len: usize,
        kind: impl Fn(usize) -> Kind,
        find: impl FnOnce(&K) -> Option<usize>,
    ) -> Option<usize> {
        self.key.as_ref().and_then(find).or_else(|| {
            let to = match gone {
                Gone::Place => self.at,
                Gone::First => 0,
            };
            Self::near(to, true, len, kind)
        })
    }

    /// The rows on screen, of `len`, in `height` lines; row `i` takes
    /// `lines(i)`. The one scroll rule: the chosen row is whole on screen,
    /// with its headings; the rows move by as little as that takes; and
    /// no line is blank below while a row is hidden above. On the first
    /// item the rows before it show too, and on the last one those after
    /// it, when they fit.
    pub fn window(
        &self,
        height: usize,
        len: usize,
        kind: impl Fn(usize) -> Kind,
        lines: impl Fn(usize) -> usize,
    ) -> Range<usize> {
        self.page.set(height.saturating_sub(1).max(1));
        let (Some(last), true) = (len.checked_sub(1), height > 0) else {
            return 0..0;
        };
        let at = self.at.min(last);
        // The first row of those that fit above and with `end`.
        let fit = |end: usize| {
            let mut used = lines(end);
            let mut from = end;
            while from > 0 && used + lines(from - 1) <= height {
                from -= 1;
                used += lines(from);
            }
            from
        };
        let lowest = fit(at);
        let mut head = at;
        while head > lowest && kind(head - 1) == Kind::Head {
            head -= 1;
        }
        // The first item, with every row before it.
        if lowest == 0 && (0..at).all(|i| kind(i) != Kind::Item) {
            head = 0;
        }
        let mut top = self.offset.get().min(head).max(lowest);
        let bottom = fit(last);
        top = top.min(bottom);
        // The last item, with the rows after it.
        if bottom <= head && (at + 1..len).all(|i| kind(i) != Kind::Item) {
            top = bottom;
        }
        self.offset.set(top);
        let mut end = top;
        let mut used = 0;
        while end < len && used < height {
            used += lines(end);
            end += 1;
        }
        top..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `h` a heading, `i` an item, `t` text.
    fn kinds(s: &str) -> impl Fn(usize) -> Kind {
        let kinds: Vec<Kind> = s
            .chars()
            .map(|c| match c {
                'h' => Kind::Head,
                'i' => Kind::Item,
                _ => Kind::Text,
            })
            .collect();
        move |i| kinds[i]
    }

    fn on(at: usize, offset: usize) -> Rows<usize> {
        let rows = Rows {
            at,
            key: Some(at),
            ..Rows::default()
        };
        rows.offset.set(offset);
        rows
    }

    fn one(_: usize) -> usize {
        1
    }

    #[test]
    fn a_move_stops_on_items_only() {
        let k = kinds("hiihit");
        let mv = |at, code| on(at, 0).moved(code, 6, &k);
        assert_eq!(mv(2, KeyCode::Char('j')), Some(4));
        assert_eq!(mv(4, KeyCode::Char('j')), Some(4));
        assert_eq!(mv(4, KeyCode::Up), Some(2));
        assert_eq!(mv(1, KeyCode::Char('k')), Some(1));
        assert_eq!(mv(4, KeyCode::Home), Some(1));
        assert_eq!(mv(1, KeyCode::Char('G')), Some(4));
        assert_eq!(mv(1, KeyCode::PageDown), Some(4));
        assert_eq!(mv(4, KeyCode::PageUp), Some(1));
        // A page of 3 from row 1 ends on a text row.
        let k2 = kinds("hiihthii");
        let paged = |at, code| {
            let rows = on(at, 0);
            rows.page.set(3);
            rows.moved(code, 8, &k2)
        };
        assert_eq!(paged(1, KeyCode::PageDown), Some(2), "not past a heading");
        assert_eq!(paged(2, KeyCode::PageUp), Some(1), "and back");
        assert_eq!(paged(2, KeyCode::PageDown), Some(6), "none in a page");
        assert_eq!(paged(2, KeyCode::Char(' ')), Some(6));
        assert_eq!(paged(7, KeyCode::PageUp), Some(6));
        assert_eq!(paged(7, KeyCode::PageDown), Some(7));
        assert_eq!(on(0, 0).moved(KeyCode::Char('j'), 0, &k), None);
        assert_eq!(on(0, 0).moved(KeyCode::Char('j'), 1, kinds("t")), None);
    }

    #[test]
    fn the_cursor_keeps_its_item_or_its_place() {
        let k = kinds("hiii");
        let placed = |gone, found| on(2, 0).placed(gone, 4, &k, |_| found);
        assert_eq!(placed(Gone::Place, Some(3)), Some(3));
        assert_eq!(placed(Gone::First, Some(3)), Some(3));
        assert_eq!(placed(Gone::Place, None), Some(2));
        assert_eq!(placed(Gone::First, None), Some(1));
        // The last item went: the one that is last now.
        assert_eq!(on(9, 0).placed(Gone::Place, 4, &k, |_| None), Some(3));
        assert_eq!(on(2, 0).placed(Gone::Place, 0, &k, |_| None), None);
    }

    #[test]
    fn a_tab_comes_back_to_its_item_and_scroll() {
        let mut places: Places<&str, usize> = Places::default();
        assert!(places.back("a", "").is_none());
        let mut rows = on(7, 5);
        places.leave("a", rows.park(), "".into());
        rows.put(Some(0), Some(0));
        let (place, gone) = places.back("a", "").expect("the place");
        assert_eq!(gone, Gone::Place);
        // Another filter or scope since: its place is among other rows.
        let (_, gone) = places.back("a", "fix").expect("the place");
        assert_eq!(gone, Gone::First);
        rows.restore(place);
        assert_eq!((rows.at(), rows.key()), (7, Some(&7)));
        assert_eq!(rows.window(4, 10, kinds("iiiiiiiiii"), one), 5..9);
        places.clear();
        assert!(places.back("a", "").is_none());
    }

    #[test]
    fn the_window_follows_the_cursor_and_leaves_no_hole() {
        let k = kinds("iiiiiiiiii");
        let w = |at, offset, height| on(at, offset).window(height, 10, &k, one);
        assert_eq!(w(0, 0, 4), 0..4);
        assert_eq!(w(3, 0, 4), 0..4);
        // By as little as it takes.
        assert_eq!(w(4, 0, 4), 1..5);
        assert_eq!(w(2, 5, 4), 2..6);
        assert_eq!(w(6, 4, 4), 4..8);
        // Fewer rows, or a taller screen: the rows hidden above show.
        assert_eq!(w(9, 9, 4), 6..10);
        assert_eq!(w(9, 6, 20), 0..10);
        assert_eq!(w(3, 0, 0), 0..0);
        assert_eq!(on(3, 3).window(4, 0, &k, one), 0..0);
    }

    #[test]
    fn headings_and_the_last_rows_show_with_their_item() {
        let k = kinds("hhiiithiiitt");
        let w = |at, offset, height| on(at, offset).window(height, 12, &k, one);
        assert_eq!(w(2, 2, 4), 0..4, "both headings");
        assert_eq!(w(7, 7, 4), 6..10, "the section's heading");
        assert_eq!(w(8, 8, 3), 8..11, "not the first: no heading");
        assert_eq!(w(9, 6, 4), 8..12, "the last item, and what follows");
        // Text before the first item, not its heading: `g` shows the top.
        let t = kinds("httiii");
        let w2 = |at, height| on(at, 5).window(height, 6, &t, one);
        assert_eq!(w2(3, 4), 0..4);
        assert_eq!(w2(4, 4), 2..6, "not the first");
        assert_eq!(w2(3, 3), 3..6, "no room for them");
        // No room for the headings: the item alone.
        assert_eq!(w(2, 2, 1), 2..3);
        assert_eq!(w(2, 2, 2), 1..3);
    }

    #[test]
    fn rows_of_more_lines_stay_whole() {
        let k = kinds("iiii");
        let lines = |i: usize| [1, 3, 2, 2][i];
        let w = |at, offset, height| on(at, offset).window(height, 4, &k, lines);
        assert_eq!(w(0, 0, 4), 0..2);
        assert_eq!(w(2, 0, 5), 1..3);
        assert_eq!(w(3, 0, 4), 2..4);
        // Taller than the screen: from its first line.
        assert_eq!(w(1, 0, 2), 1..2);
    }
}
