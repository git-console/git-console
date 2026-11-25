//! Rows that keep their place while change marks are pending (NEX-255).

use std::collections::HashMap;
use std::hash::Hash;

/// `rows`, in the list's order, in the order on screen before, `before`.
/// A row that was not there goes above the first one there that the
/// list's order puts after it (#761): a sync sends its pages one by one,
/// and the rows of a page must not go above newer ones of the page before.
pub fn hold<'a, K: Eq + Hash + 'a>(rows: &mut [usize], before: &[K], id: impl Fn(usize) -> &'a K) {
    let place: HashMap<&K, usize> = before.iter().enumerate().map(|(i, id)| (id, i)).collect();
    // Each row with its rank in the list's order.
    let mut held: Vec<(usize, usize, usize)> = Vec::with_capacity(rows.len());
    let mut new: Vec<(usize, usize)> = Vec::new();
    for (rank, &row) in rows.iter().enumerate() {
        match place.get(id(row)) {
            Some(&at) => held.push((at, rank, row)),
            None => new.push((rank, row)),
        }
    }
    held.sort_unstable();
    let mut new = new.into_iter().peekable();
    let mut out = rows.iter_mut();
    for (_, rank, row) in held {
        while let Some((_, row)) = new.next_if(|(r, _)| *r < rank) {
            put(&mut out, row);
        }
        put(&mut out, row);
    }
    for (_, row) in new {
        put(&mut out, row);
    }
}

fn put<'a>(out: &mut impl Iterator<Item = &'a mut usize>, row: usize) {
    if let Some(slot) = out.next() {
        *slot = row;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `now` in the list's order, after `before` was on screen.
    fn held(before: &[u64], now: &[u64]) -> Vec<u64> {
        let mut rows: Vec<usize> = (0..now.len()).collect();
        hold(&mut rows, before, |i| &now[i]);
        rows.into_iter().map(|i| now[i]).collect()
    }

    #[test]
    fn a_new_row_goes_above_the_first_one_that_sorts_after_it() {
        // Newest first; 9 was updated and keeps its place.
        assert_eq!(held(&[8, 7, 9], &[9, 8, 7]), [8, 7, 9]);
        // New rows at the top, in the middle and at the end.
        assert_eq!(held(&[8, 4], &[9, 8, 6, 5, 4, 1]), [9, 8, 6, 5, 4, 1]);
        // Above the first that sorts after it, also when a newer one that
        // keeps its place is below.
        assert_eq!(held(&[8, 4, 10], &[10, 9, 8, 4]), [9, 8, 4, 10]);
        // One that left, and nothing there before.
        assert_eq!(held(&[8, 6, 4], &[9, 8, 4]), [9, 8, 4]);
        assert_eq!(held(&[], &[3, 2, 1]), [3, 2, 1]);
        assert_eq!(held(&[3, 2], &[]), Vec::<u64>::new());
    }

    /// The pages of one sync, one after another, stay in the list's order,
    /// also when they come out of it.
    #[test]
    fn the_pages_of_a_sync_stay_in_order() {
        let mut shown = vec![3, 2, 1];
        for page in [[9, 8], [7, 6], [5, 4]] {
            let mut now: Vec<u64> = shown.iter().copied().chain(page).collect();
            now.sort_by_key(|n| std::cmp::Reverse(*n));
            shown = held(&shown, &now);
        }
        assert_eq!(shown, [9, 8, 7, 6, 5, 4, 3, 2, 1]);
        let mut shown = vec![3, 2, 1];
        for page in [[5, 4], [9, 8], [7, 6]] {
            let mut now: Vec<u64> = shown.iter().copied().chain(page).collect();
            now.sort_by_key(|n| std::cmp::Reverse(*n));
            shown = held(&shown, &now);
        }
        assert_eq!(shown, [9, 8, 7, 6, 5, 4, 3, 2, 1]);
    }
}
