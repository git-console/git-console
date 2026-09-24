//! Which rows of a list are on screen.

use std::ops::Range;

/// The visible window of a list: `height` rows from `offset`, out of `total`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Viewport {
    pub offset: usize,
    pub height: usize,
    pub total: usize,
}

impl Viewport {
    /// Set a new size. The offset moves back so that the window does not show
    /// empty rows past the end of the list.
    pub fn resize(self, height: usize, total: usize) -> Self {
        let offset = self.offset.min(total.saturating_sub(height));
        Self {
            offset,
            height,
            total,
        }
    }

    /// Scroll the least amount that makes `selected` visible.
    pub fn follow(self, selected: Option<usize>) -> Self {
        let Some(s) = selected else { return self };
        if self.height == 0 {
            return self;
        }
        let offset = if s < self.offset {
            s
        } else if s >= self.offset + self.height {
            s + 1 - self.height
        } else {
            self.offset
        };
        Self { offset, ..self }
    }

    /// The positions to draw. Rows are built only for this range.
    pub fn range(&self) -> Range<usize> {
        let start = self.offset.min(self.total);
        start..(self.offset + self.height).min(self.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(offset: usize, height: usize, total: usize) -> Viewport {
        Viewport {
            offset,
            height,
            total,
        }
    }

    #[test]
    fn empty_list_draws_nothing() {
        let v = view(0, 10, 0).follow(None);
        assert_eq!(v.range(), 0..0);
    }

    #[test]
    fn follow_scrolls_only_as_far_as_needed() {
        let v = view(0, 5, 100).follow(Some(7));
        assert_eq!(v.range(), 3..8);
        // Moving up inside the window does not scroll.
        let v = v.follow(Some(4));
        assert_eq!(v.range(), 3..8);
        let v = v.follow(Some(1));
        assert_eq!(v.range(), 1..6);
    }

    #[test]
    fn cursor_on_the_last_row_is_visible() {
        let v = view(0, 5, 20).follow(Some(19));
        assert_eq!(v.range(), 15..20);
    }

    #[test]
    fn shrinking_the_list_pulls_the_window_back() {
        let v = view(15, 5, 20).resize(5, 8).follow(Some(7));
        assert_eq!(v.range(), 3..8);
        // A taller window than the list starts at the top.
        let v = view(15, 5, 20).resize(30, 20);
        assert_eq!(v.range(), 0..20);
    }

    #[test]
    fn zero_height_draws_nothing() {
        let v = view(0, 0, 5).follow(Some(3));
        assert_eq!(v.range(), 0..0);
    }
}
