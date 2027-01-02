//! How many rows the next page of a search asks for (NEX-99). GitHub
//! stops a query at 10 s, so a page that asked too much is read again
//! with half as many. The size grows back when pages answer: one slow
//! page of 1,000 PRs made every page after it small, and the read twice
//! as long.

use crate::search::MIN_PAGE_SIZE;

/// Good pages at a smaller size before the next larger one is tried.
/// Each failure at a larger size doubles it: a try that fails costs 10 s.
const GROWS_AFTER: u64 = 4;

pub struct PageSize {
    max: u64,
    size: u64,
    /// The first page's own, smaller size (NEX-169).
    first: Option<u64>,
    /// Pages that answered since the size changed.
    good: u64,
    grows_after: u64,
}

impl PageSize {
    pub fn new(max: u64, first: Option<u64>) -> Self {
        Self {
            max,
            size: max,
            first: first.map(|n| n.clamp(MIN_PAGE_SIZE, max)),
            good: 0,
            grows_after: GROWS_AFTER,
        }
    }

    /// Rows to ask the next page for.
    pub fn ask(&self) -> u64 {
        self.first.map_or(self.size, |n| n.min(self.size))
    }

    /// The page asked too much: the same page is read again, smaller.
    /// `false`: it cannot be smaller. A small first page halves alone:
    /// later pages halve from their own size, not from it (second review
    /// of NEX-422: 10 made every page 6).
    pub fn too_much(&mut self) -> bool {
        if self.ask() <= MIN_PAGE_SIZE {
            return false;
        }
        let half = |n: u64| (n / 2).max(MIN_PAGE_SIZE);
        if self.size < self.max {
            self.grows_after *= 2;
        }
        self.first = self.first.filter(|n| *n < self.size).map(half);
        self.size = half(self.size);
        self.good = 0;
        true
    }

    /// The page answered.
    pub fn answered(&mut self) {
        self.first = None;
        if self.size == self.max {
            return;
        }
        self.good += 1;
        if self.good >= self.grows_after {
            self.size = (self.size * 2).min(self.max);
            self.good = 0;
        }
    }
}

/// Requests one search sends at most: every page at the smallest size,
/// and the tries that fail.
pub const MAX_REQUESTS: u64 = crate::search::RESULT_CAP.div_ceil(MIN_PAGE_SIZE) + 16;

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes asked for over `pages` answers, where a page above
    /// `limit(n)` rows fails at the `n`th request.
    fn asked(first: Option<u64>, pages: usize, limit: impl Fn(usize) -> u64) -> Vec<(u64, bool)> {
        let (mut size, mut out, mut good) = (PageSize::new(25, first), Vec::new(), 0);
        while good < pages {
            let n = size.ask();
            let ok = n <= limit(out.len());
            out.push((n, ok));
            if ok {
                size.answered();
                good += 1;
            } else {
                assert!(size.too_much(), "{out:?}");
            }
        }
        out
    }

    /// One slow page: four small ones after it, then the full size again.
    #[test]
    fn the_size_grows_back_after_one_slow_page() {
        let got = asked(None, 8, |n| if n == 1 { 12 } else { 25 });
        let sizes: Vec<u64> = got.iter().map(|x| x.0).collect();
        assert_eq!(sizes, [25, 25, 12, 12, 12, 12, 24, 24, 24]);
    }

    /// Where full pages always fail, the tries get rare: over the whole
    /// 1,000 rows four tries after the first failure, 10 s each.
    #[test]
    fn a_size_that_always_fails_is_tried_less_and_less() {
        let got = asked(None, 84, |_| 12);
        let failed: Vec<usize> = (got.iter().enumerate())
            .filter(|(_, x)| !x.1)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(failed, [0, 5, 14, 31, 64]);
        assert!(got.iter().filter(|x| x.1).all(|x| x.0 == 12));
    }

    /// The first page is small to come sooner; when it fails, it alone
    /// halves from its own size. At the smallest size there is no less.
    #[test]
    fn a_small_first_page_does_not_make_the_rest_small() {
        let got = asked(Some(10), 3, |n| if n == 0 { 6 } else { 25 });
        assert_eq!(got, [(10, false), (6, true), (12, true), (12, true)]);
        let mut size = PageSize::new(25, Some(6));
        assert!(!size.too_much());
        // A first size above the page's own is that size.
        assert_eq!(PageSize::new(25, Some(90)).ask(), 25);
        assert_eq!(PageSize::new(25, Some(1)).ask(), 6);
    }
}
