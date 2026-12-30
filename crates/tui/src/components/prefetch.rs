//! Which rows prefetch reads, for every view that lists PRs (NEX-94,
//! #460): the selected row and the rows past it in the way the cursor
//! last moved, nearest first (report 52). The session reads them once
//! they held still for its dwell. Landed and activity name their PRs by
//! repo and number (NEX-381).

use gic_core::cache::PrefetchWant;
use gic_core::session::Command;

/// Rows past the selected one that prefetch reads: below it, or above it
/// after a move up.
pub(crate) const AHEAD: usize = 5;

/// The rows to read from row `at` down.
pub(crate) fn below(at: usize, len: usize) -> std::ops::Range<usize> {
    at..len.min(at + 1 + AHEAD)
}

/// One view's prefetch: where the cursor was, which way it moved, and
/// what the session was last asked for.
#[derive(Debug, Default)]
pub(crate) struct Prefetch {
    sent: Vec<PrefetchWant>,
    from: Option<usize>,
    up: bool,
    /// The session holds another view's wish: the next `ask` sends, also
    /// an empty one (review of #550).
    stale: bool,
}

impl Prefetch {
    /// The rows to read, `selected` first, then `AHEAD` past it, below
    /// unless the cursor last moved up. `len`: how many rows there are.
    pub(crate) fn rows(&mut self, selected: Option<usize>, len: usize) -> Vec<usize> {
        if let (Some(at), Some(from)) = (selected, self.from)
            && at != from
        {
            self.up = at < from;
        }
        self.from = selected;
        match selected {
            None => Vec::new(),
            Some(at) if self.up => (0..=AHEAD).map_while(|i| at.checked_sub(i)).collect(),
            Some(at) => below(at, len).collect(),
        }
    }

    /// The command for `want` in order, each PR once, when it changed
    /// since the last one.
    pub(crate) fn ask(&mut self, want: impl IntoIterator<Item = PrefetchWant>) -> Option<Command> {
        let mut ids: Vec<PrefetchWant> = Vec::new();
        for id in want {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids == self.sent && !self.stale {
            return None;
        }
        self.stale = false;
        self.sent.clone_from(&ids);
        Some(Command::Prefetch(ids))
    }

    /// The view is on top again: the session holds another view's rows,
    /// so the next frame asks again, even for nothing.
    pub(crate) fn came_back(&mut self) {
        self.stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_proto::{Host, PrId};

    fn want(number: u64) -> PrefetchWant {
        PrefetchWant::Id(PrId {
            host: Host::parse("github.com").unwrap(),
            repo_db_id: 1,
            number,
        })
    }

    /// Review of #550: back on top, a view that now wants nothing still
    /// says so, or the session reads the other view's rows on; the same
    /// wish again sends nothing after that.
    #[test]
    fn back_on_top_it_asks_again_even_for_nothing() {
        let mut p = Prefetch::default();
        assert_eq!(p.ask([want(1)]), Some(Command::Prefetch(vec![want(1)])));
        assert_eq!(p.ask([want(1)]), None, "no change");
        p.came_back();
        assert_eq!(p.ask([want(1)]), Some(Command::Prefetch(vec![want(1)])));
        assert_eq!(p.ask([]), Some(Command::Prefetch(vec![])));
        p.came_back();
        assert_eq!(p.ask([]), Some(Command::Prefetch(vec![])), "nothing, again");
        assert_eq!(p.ask([]), None);
    }
}
