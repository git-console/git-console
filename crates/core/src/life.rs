//! A PR's life on a time scale (NEX-263, round 3 mockup; founder
//! 2026-11-01 and 2026-11-02): when it opened, its first review, its
//! latest change request and approval, its last commit, and when it
//! merged or closed. The PR view draws it under its facts.
//!
//! Only stored facts count. A review GitHub gave no time for is left out;
//! when the host holds more reviews than the detail read (50), the latest
//! change request and approval are not known, so they are not marked.

use ngt_proto::PrState;

use crate::cache::ReviewRecord;
use ngt_proto::AuthorKind;

/// The facts the detail read gives for the life line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Life {
    pub merged_at_ms: Option<i64>,
    pub closed_at_ms: Option<i64>,
    /// The PR's first reviews, oldest first, as the host sent them.
    pub reviews: Vec<ReviewRecord>,
    /// How many reviews the host holds: more than `reviews` when it cut.
    pub reviews_total: u64,
}

/// What happened at a point of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Opened,
    /// `bot`: a bot gave it (founder 2026-11-02: bots count, marked).
    FirstReview {
        bot: bool,
    },
    ChangesRequested {
        bot: bool,
    },
    Approved {
        bot: bool,
    },
    LastCommit,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub mark: Mark,
    pub at_ms: i64,
}

fn bot(r: &ReviewRecord) -> bool {
    r.author_kind == AuthorKind::Bot
}

/// The line's events, in time order, and where it ends: when the PR
/// merged or closed, else `now_ms`. `head_at_ms`: the head commit's date.
pub fn events(
    created_at_ms: i64,
    state: PrState,
    head_at_ms: Option<i64>,
    life: &Life,
    now_ms: i64,
) -> (Vec<Event>, i64) {
    let mut out = vec![Event {
        mark: Mark::Opened,
        at_ms: created_at_ms,
    }];
    // A review the user submitted, with a time; a pending one is not one.
    let timed: Vec<(&ReviewRecord, i64)> = life
        .reviews
        .iter()
        .filter(|r| r.state != "PENDING")
        .filter_map(|r| Some((r, r.submitted_at_ms?)))
        .collect();
    if let Some((r, at)) = timed.iter().min_by_key(|(_, at)| *at) {
        out.push(Event {
            mark: Mark::FirstReview { bot: bot(r) },
            at_ms: *at,
        });
    }
    // The latest of a kind is known only from every review.
    if life.reviews_total <= life.reviews.len() as u64 {
        let latest = |state: &str| {
            timed
                .iter()
                .filter(|(r, _)| r.state == state)
                .max_by_key(|(_, at)| *at)
                .map(|(r, at)| (bot(r), *at))
        };
        if let Some((bot, at)) = latest("CHANGES_REQUESTED") {
            out.push(Event {
                mark: Mark::ChangesRequested { bot },
                at_ms: at,
            });
        }
        if let Some((bot, at)) = latest("APPROVED") {
            out.push(Event {
                mark: Mark::Approved { bot },
                at_ms: at,
            });
        }
    }
    if let Some(at) = head_at_ms {
        out.push(Event {
            mark: Mark::LastCommit,
            at_ms: at,
        });
    }
    let end = match state {
        PrState::Merged => life.merged_at_ms.map(|at| (Mark::Merged, at)),
        PrState::Closed => life.closed_at_ms.map(|at| (Mark::Closed, at)),
        PrState::Open => None,
    };
    if let Some((mark, at)) = end {
        out.push(Event { mark, at_ms: at });
    }
    // A commit made before the PR opened is its start, not after it.
    for e in &mut out {
        e.at_ms = e.at_ms.max(created_at_ms);
    }
    out.sort_by_key(|e| e.at_ms);
    let until = end.map_or(now_ms, |(_, at)| at).max(created_at_ms);
    (out, until)
}

/// The cell of each event on a line of `cells` cells from `from_ms` to
/// `until_ms`: proportional, each at least one cell after the one before,
/// the last at most at the end.
pub fn places(events: &[Event], from_ms: i64, until_ms: i64, cells: usize) -> Vec<usize> {
    let span = (until_ms - from_ms).max(1) as f64;
    let last = cells.saturating_sub(1);
    let mut out: Vec<usize> = Vec::with_capacity(events.len());
    for e in events {
        let x = (((e.at_ms - from_ms) as f64 / span) * last as f64).round() as usize;
        let x = match out.last() {
            Some(prev) => x.max(prev + 1),
            None => x,
        };
        out.push(x.min(last));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    fn review(state: &str, at: Option<i64>, kind: AuthorKind) -> ReviewRecord {
        ReviewRecord {
            author_login: Some("lena-s".into()),
            author_kind: kind,
            state: state.into(),
            submitted_at_ms: at,
            body: None,
        }
    }

    fn marks(events: &[Event]) -> Vec<(Mark, i64)> {
        events.iter().map(|e| (e.mark, e.at_ms / H)).collect()
    }

    /// Opened, the first review (a bot's, marked), the latest change
    /// request and approval, the last commit and the merge, in time order.
    #[test]
    fn a_merged_pr_has_its_story() {
        let life = Life {
            merged_at_ms: Some(50 * H),
            closed_at_ms: Some(50 * H),
            reviews: vec![
                review("COMMENTED", Some(9 * H), AuthorKind::Bot),
                review("CHANGES_REQUESTED", Some(12 * H), AuthorKind::User),
                review("CHANGES_REQUESTED", Some(20 * H), AuthorKind::User),
                review("PENDING", Some(H), AuthorKind::User),
                review("APPROVED", None, AuthorKind::User),
                review("APPROVED", Some(40 * H), AuthorKind::User),
            ],
            reviews_total: 6,
        };
        let (got, until) = events(0, PrState::Merged, Some(30 * H), &life, 99 * H);
        assert_eq!(
            marks(&got),
            [
                (Mark::Opened, 0),
                (Mark::FirstReview { bot: true }, 9),
                (Mark::ChangesRequested { bot: false }, 20),
                (Mark::LastCommit, 30),
                (Mark::Approved { bot: false }, 40),
                (Mark::Merged, 50),
            ]
        );
        assert_eq!(until, 50 * H, "it ends at the merge, not now");
    }

    /// More reviews than read: the latest of a kind is not known. An open
    /// PR runs to now; a commit older than the PR is its start.
    #[test]
    fn what_is_not_known_is_not_marked() {
        let life = Life {
            reviews: vec![review("CHANGES_REQUESTED", Some(5 * H), AuthorKind::User)],
            reviews_total: 51,
            ..Life::default()
        };
        let (got, until) = events(2 * H, PrState::Open, Some(0), &life, 9 * H);
        assert_eq!(
            marks(&got),
            [
                (Mark::Opened, 2),
                (Mark::LastCommit, 2),
                (Mark::FirstReview { bot: false }, 5),
            ]
        );
        assert_eq!(until, 9 * H);
        let closed = Life {
            closed_at_ms: None,
            ..Life::default()
        };
        let (got, _) = events(0, PrState::Closed, None, &closed, 9 * H);
        assert_eq!(marks(&got), [(Mark::Opened, 0)], "no time, no end mark");
    }

    /// Proportional places, each after the one before, the last in range.
    #[test]
    fn events_take_proportional_places() {
        let at = |h: i64| Event {
            mark: Mark::LastCommit,
            at_ms: h * H,
        };
        assert_eq!(places(&[at(0), at(5), at(10)], 0, 10 * H, 11), [0, 5, 10]);
        assert_eq!(places(&[at(0), at(0), at(0)], 0, 10 * H, 11), [0, 1, 2]);
        assert_eq!(
            places(&[at(10), at(10)], 0, 10 * H, 11),
            [10, 10],
            "never past the end"
        );
    }
}
