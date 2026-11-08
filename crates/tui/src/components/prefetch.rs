//! Which rows prefetch reads, for every view that lists PRs (NEX-94,
//! #460): the selected row and the rows past it in the way the cursor
//! last moved, nearest first (report 52). The session reads them once
//! they held still for its dwell.

use ngt_core::session::Command;
use ngt_proto::PrId;

/// Rows past the selected one that prefetch reads: below it, or above it
/// after a move up.
pub(crate) const AHEAD: usize = 5;

/// One view's prefetch: where the cursor was, which way it moved, and
/// what the session was last asked for.
#[derive(Debug, Default)]
pub(crate) struct Prefetch {
    sent: Vec<PrId>,
    from: Option<usize>,
    up: bool,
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
            Some(at) => (at..len.min(at + 1 + AHEAD)).collect(),
        }
    }

    /// The command for `want` in order, each PR once, when it changed
    /// since the last one.
    pub(crate) fn ask(&mut self, want: impl IntoIterator<Item = PrId>) -> Option<Command> {
        let mut ids: Vec<PrId> = Vec::new();
        for id in want {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids == self.sent {
            return None;
        }
        self.sent.clone_from(&ids);
        Some(Command::Prefetch(ids))
    }

    /// The view is on top again: the session holds another view's rows,
    /// so the next frame asks again.
    pub(crate) fn came_back(&mut self) {
        self.sent.clear();
    }
}
