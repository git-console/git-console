//! A scrollable, filterable list of any item that has a text form.

mod cursor;
mod filter;
mod viewport;

pub use cursor::ListCursor;
pub use filter::ListFilter;
pub use viewport::Viewport;

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::Theme;

pub struct ListView<T> {
    items: Vec<T>,
    filter: ListFilter,
    cursor: ListCursor,
    /// The scroll position depends on the height, which is known only at
    /// render time. `render` takes `&self`, so it keeps the window here.
    viewport: Cell<Viewport>,
}

impl<T: AsRef<str>> ListView<T> {
    pub fn new(items: Vec<T>) -> Self {
        let cursor = ListCursor::new(items.len());
        Self {
            items,
            filter: ListFilter::default(),
            cursor,
            viewport: Cell::new(Viewport::default()),
        }
    }

    /// The number of rows after the filter.
    pub fn len(&self) -> usize {
        self.filter
            .matches()
            .map_or(self.items.len(), <[usize]>::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn cursor(&self) -> ListCursor {
        self.cursor
    }

    /// The selected item, if any row is visible.
    pub fn selected(&self) -> Option<&T> {
        self.selected_index().map(|i| &self.items[i])
    }

    /// Move the cursor. Returns `false` for keys the list does not use.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.cursor.down(),
            KeyCode::Up | KeyCode::Char('k') => self.cursor.up(),
            KeyCode::Home => self.cursor.first(),
            KeyCode::End => self.cursor.last(),
            _ => return false,
        }
        true
    }

    pub fn filter_query(&self) -> &str {
        self.filter.query()
    }

    pub fn filter_push(&mut self, c: char) {
        let keep = self.selected_index();
        self.filter.push(c, &self.items);
        self.reselect(keep);
    }

    pub fn filter_pop(&mut self) {
        let keep = self.selected_index();
        self.filter.pop();
        self.reselect(keep);
    }

    /// Draw the rows in `area`. Only the visible rows are built.
    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let view = self
            .viewport
            .get()
            .resize(usize::from(area.height), self.len())
            .follow(self.cursor.selected());
        self.viewport.set(view);

        let pad = " ".repeat(Span::raw(theme.icons.cursor).width());
        let lines: Vec<Line> = view
            .range()
            .map(|pos| {
                let text = self.items[self.item_index(pos)].as_ref();
                if Some(pos) == self.cursor.selected() {
                    Line::styled(format!("{} {text}", theme.icons.cursor), theme.selected)
                } else {
                    Line::raw(format!("{pad} {text}"))
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// The item index behind row `pos`.
    fn item_index(&self, pos: usize) -> usize {
        self.filter.matches().map_or(pos, |m| m[pos])
    }

    fn selected_index(&self) -> Option<usize> {
        self.cursor.selected().map(|pos| self.item_index(pos))
    }

    /// Keep the same item selected if it still matches. Otherwise keep the
    /// row position, moved back to the last row if the list got shorter.
    fn reselect(&mut self, keep: Option<usize>) {
        self.cursor.set_total(self.len());
        let pos = match (keep, self.filter.matches()) {
            (Some(item), Some(m)) => m.binary_search(&item).ok(),
            (Some(item), None) => Some(item),
            (None, _) => None,
        };
        if let Some(pos) = pos {
            self.cursor.select(pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: [&str; 6] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];

    fn list() -> ListView<&'static str> {
        ListView::new(ITEMS.to_vec())
    }

    #[test]
    fn filter_keeps_the_selected_item_when_it_still_matches() {
        let mut l = list();
        l.cursor.select(3); // delta
        l.filter_push('t'); // beta, delta, zeta
        assert_eq!(l.selected(), Some(&"delta"));
        l.filter_pop();
        assert_eq!(l.selected(), Some(&"delta"));
    }

    #[test]
    fn filter_shrinking_below_the_cursor_keeps_a_valid_selection() {
        let mut l = list();
        l.cursor.last(); // zeta
        l.filter_push('m'); // gamma only
        assert_eq!(l.len(), 1);
        assert_eq!(l.cursor().selected(), Some(0));
        assert_eq!(l.selected(), Some(&"gamma"));
    }

    #[test]
    fn filter_with_no_match_selects_nothing_and_recovers() {
        let mut l = list();
        l.filter_push('q');
        assert!(l.is_empty());
        assert_eq!(l.selected(), None);
        l.filter_pop();
        assert_eq!(l.len(), ITEMS.len());
        assert!(l.selected().is_some());
    }
}
