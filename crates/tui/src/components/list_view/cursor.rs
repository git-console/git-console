//! The selected position in a list.

/// A selection that is always valid: `None` only when the list is empty,
/// otherwise a position below `total`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListCursor {
    selected: Option<usize>,
    total: usize,
}

impl ListCursor {
    /// A cursor on the first row, or on nothing if the list is empty.
    pub fn new(total: usize) -> Self {
        Self {
            selected: (total > 0).then_some(0),
            total,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn total(&self) -> usize {
        self.total
    }

    /// Change the list length. A selection past the new end moves to the
    /// last row.
    pub fn set_total(&mut self, total: usize) {
        self.total = total;
        self.selected = match (total, self.selected) {
            (0, _) => None,
            (_, None) => Some(0),
            (_, Some(s)) => Some(s.min(total - 1)),
        };
    }

    /// Select `index`, or the last row if `index` is past the end.
    pub fn select(&mut self, index: usize) {
        if self.total > 0 {
            self.selected = Some(index.min(self.total - 1));
        }
    }

    /// Move one row down. Stays on the last row.
    pub fn down(&mut self) {
        if let Some(s) = self.selected {
            self.select(s + 1);
        }
    }

    /// Move one row up. Stays on the first row.
    pub fn up(&mut self) {
        if let Some(s) = self.selected {
            self.select(s.saturating_sub(1));
        }
    }

    pub fn first(&mut self) {
        self.select(0);
    }

    pub fn last(&mut self) {
        self.select(usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_list_has_no_selection_and_moves_do_nothing() {
        let mut c = ListCursor::new(0);
        c.down();
        c.up();
        c.last();
        assert_eq!(c.selected(), None);
    }

    #[test]
    fn cursor_stays_on_the_last_row() {
        let mut c = ListCursor::new(3);
        c.last();
        c.down();
        assert_eq!(c.selected(), Some(2));
        c.first();
        c.up();
        assert_eq!(c.selected(), Some(0));
    }

    #[test]
    fn shrinking_moves_the_selection_to_the_new_last_row() {
        let mut c = ListCursor::new(10);
        c.last();
        c.set_total(4);
        assert_eq!(c.selected(), Some(3));
        c.set_total(0);
        assert_eq!(c.selected(), None);
        c.set_total(2);
        assert_eq!(c.selected(), Some(0));
    }
}
