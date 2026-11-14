//! A PR's life on a time scale (NEX-263, round 3 mockup; founder
//! 2026-11-01 and 2026-11-02): when it opened, its first review, its
//! latest change request and approval, its last commit, and when it
//! merged or closed. The PR view draws it under its facts.
//!
//! Only stored facts count. A review GitHub gave no time for is left out;
//! when the host holds more reviews than the detail read (50), the latest
//! change request and approval are not known, so they are not marked.
//!
//! The first review is the first review by a person who is not the PR's
//! author (NEX-383, founder 2026-11-14). A reply to a review thread is a
//! review by its writer, so the author's own replies came first on many
//! PRs. A bot's earlier review is only a note.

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
    /// The journey's facts (NEX-384). `None`: not asked (a detail stored
    /// before schema step 71), which is "not read yet", never "none".
    pub journey: Option<JourneyFacts>,
}

/// What the detail read gives for a PR's journey (NEX-384), as the host
/// sent it. `journey::of` makes the stages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JourneyFacts {
    /// The PR was a draft when it was read.
    pub draft: bool,
    /// Its ready, draft and merge-queue events, oldest first.
    pub items: Vec<Item>,
    /// How many such events the host holds (`filteredCount`): more than
    /// `items` when the read cut them.
    pub items_total: u64,
    /// Its first approving reviews, oldest first.
    pub approvals: Vec<ReviewRecord>,
    /// How many approving reviews the host holds.
    pub approvals_total: u64,
    /// Who merged it. `None`: not merged, or the host gave no one.
    pub merged_by: Option<Actor>,
}

/// One event of the journey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    /// Marked ready for review.
    Ready,
    /// Converted to a draft.
    Draft,
    /// Added to the merge queue.
    Queued,
    /// Removed from the merge queue, with GitHub's reason verbatim. A
    /// queue that merges the PR also removes it, with the reason `merged`.
    Unqueued { reason: Option<String> },
    /// A review was dismissed. GitHub then gives the review the state
    /// `DISMISSED`, so a dismissed approval is not in `approvals`.
    /// `previous`: its state before, verbatim (`APPROVED`). `review`: its
    /// author and time, with `state` set to `previous`; `None`: GitHub
    /// gave no review (a deleted one).
    Dismissed {
        previous: Option<String>,
        review: Option<ReviewRecord>,
    },
}

/// An account as the host gave it: its login and its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub login: String,
    pub kind: AuthorKind,
}

/// What happened at a point of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Opened,
    /// The first review by a person who is not the PR's author.
    FirstReview,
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

/// The login GitHub gives every deleted account.
const GHOST: &str = "ghost";

fn bot(r: &ReviewRecord) -> bool {
    r.author_kind == AuthorKind::Bot
}

/// The first reviews of a PR (NEX-383). Never counts a review by the
/// PR's author.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstReviews {
    /// The first review by a person, when the read holds it.
    pub person_at_ms: Option<i64>,
    /// The first review by a bot, when the read holds it.
    pub bot_at_ms: Option<i64>,
    /// The read holds every review. Else a first review that the read
    /// does not hold is not known, not "none".
    pub complete: bool,
}

/// A review the user submitted, with a time; a pending one is not one.
fn timed(life: &Life) -> impl Iterator<Item = (&ReviewRecord, i64)> {
    life.reviews
        .iter()
        .filter(|r| r.state != "PENDING")
        .filter_map(|r| Some((r, r.submitted_at_ms?)))
}

/// The first review by a person and by a bot. `author`: the PR's author
/// login, as the same host gave it. A review by that login is the
/// author's own and never counts. An author not known excludes no one,
/// and a deleted one too: GitHub gives every deleted account the login
/// `ghost`, so a deleted reviewer is not the author (NEX-393).
pub fn first_reviews(life: &Life, author: Option<&str>) -> FirstReviews {
    let (person_at_ms, bot_at_ms) = first_of(&life.reviews, author);
    FirstReviews {
        person_at_ms,
        bot_at_ms,
        complete: life.reviews_total <= life.reviews.len() as u64,
    }
}

/// The first of `reviews` by a person and by a bot, by the rule of
/// `first_reviews`: the one rule for the first review and the first
/// approval (NEX-384). A pending review, or one with no time, is none.
pub fn first_of<'a>(
    reviews: impl IntoIterator<Item = &'a ReviewRecord>,
    author: Option<&str>,
) -> (Option<i64>, Option<i64>) {
    let author = author.filter(|a| *a != GHOST);
    let (mut person, mut bot_at): (Option<i64>, Option<i64>) = (None, None);
    for r in reviews {
        let Some(at) = r.submitted_at_ms.filter(|_| r.state != "PENDING") else {
            continue;
        };
        if author.is_some() && r.author_login.as_deref() == author {
            continue;
        }
        let slot = if bot(r) { &mut bot_at } else { &mut person };
        *slot = Some(slot.map_or(at, |t| t.min(at)));
    }
    (person, bot_at)
}

/// The line's events, in time order, and where it ends: when the PR
/// merged or closed, else `now_ms`. `head_at_ms`: the head commit's date.
/// `author`: the PR's author login (see `first_reviews`).
pub fn events(
    created_at_ms: i64,
    state: PrState,
    author: Option<&str>,
    head_at_ms: Option<i64>,
    life: &Life,
    now_ms: i64,
) -> (Vec<Event>, i64) {
    let mut out = vec![Event {
        mark: Mark::Opened,
        at_ms: created_at_ms,
    }];
    if let Some(at) = first_reviews(life, author).person_at_ms {
        out.push(Event {
            mark: Mark::FirstReview,
            at_ms: at,
        });
    }
    // The latest of a kind is known only from every review.
    if life.reviews_total <= life.reviews.len() as u64 {
        let latest = |state: &str| {
            timed(life)
                .filter(|(r, _)| r.state == state)
                .max_by_key(|(_, at)| *at)
                .map(|(r, at)| (bot(r), at))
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
/// the last at most at the end. Events near the end move left so each
/// keeps its own cell and the line stays `cells` wide (review of #556),
/// when they fit.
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
    let n = out.len();
    if n <= cells {
        for (i, x) in out.iter_mut().enumerate() {
            *x = (*x).min(last - (n - 1 - i));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;
    const AUTHOR: Option<&str> = Some("sam-k");

    fn review(state: &str, at: Option<i64>, kind: AuthorKind) -> ReviewRecord {
        by("lena-s", state, at, kind)
    }

    fn by(login: &str, state: &str, at: Option<i64>, kind: AuthorKind) -> ReviewRecord {
        ReviewRecord {
            author_login: Some(login.into()),
            author_kind: kind,
            state: state.into(),
            submitted_at_ms: at,
            body: None,
        }
    }

    fn marks(events: &[Event]) -> Vec<(Mark, i64)> {
        events.iter().map(|e| (e.mark, e.at_ms / H)).collect()
    }

    /// Opened, the first person's review (not the bot's before it), the
    /// latest change request and approval, the last commit and the merge,
    /// in time order.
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
            journey: None,
        };
        let (got, until) = events(0, PrState::Merged, AUTHOR, Some(30 * H), &life, 99 * H);
        assert_eq!(
            marks(&got),
            [
                (Mark::Opened, 0),
                (Mark::FirstReview, 12),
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
        let (got, until) = events(2 * H, PrState::Open, AUTHOR, Some(0), &life, 9 * H);
        assert_eq!(
            marks(&got),
            [
                (Mark::Opened, 2),
                (Mark::LastCommit, 2),
                (Mark::FirstReview, 5),
            ]
        );
        assert_eq!(until, 9 * H);
        let closed = Life {
            closed_at_ms: None,
            ..Life::default()
        };
        let (got, _) = events(0, PrState::Closed, AUTHOR, None, &closed, 9 * H);
        assert_eq!(marks(&got), [(Mark::Opened, 0)], "no time, no end mark");
    }

    /// NEX-383: the author's own reviews never count; with only a bot's
    /// review there is no first person's review; a cut read that holds
    /// no person's review does not know the first one.
    #[test]
    fn the_author_and_bots_do_not_give_the_first_review() {
        let life = |reviews: Vec<ReviewRecord>, total: u64| Life {
            reviews,
            reviews_total: total,
            ..Life::default()
        };
        let author_only = life(vec![by("sam-k", "COMMENTED", Some(H), AuthorKind::User)], 1);
        assert_eq!(
            first_reviews(&author_only, AUTHOR),
            FirstReviews {
                person_at_ms: None,
                bot_at_ms: None,
                complete: true,
            }
        );
        let (got, _) = events(0, PrState::Open, AUTHOR, None, &author_only, 9 * H);
        assert_eq!(marks(&got), [(Mark::Opened, 0)]);

        let bot_only = life(
            vec![
                by("sam-k", "COMMENTED", Some(H), AuthorKind::User),
                by("coderabbitai", "COMMENTED", Some(3 * H), AuthorKind::Bot),
            ],
            2,
        );
        assert_eq!(
            first_reviews(&bot_only, AUTHOR),
            FirstReviews {
                person_at_ms: None,
                bot_at_ms: Some(3 * H),
                complete: true,
            }
        );
        let (got, _) = events(0, PrState::Open, AUTHOR, None, &bot_only, 9 * H);
        assert_eq!(marks(&got), [(Mark::Opened, 0)], "a bot's review is a note");

        // A bot authored the PR: its own review is the author's.
        let by_bot = life(
            vec![
                by("renovate", "COMMENTED", Some(H), AuthorKind::Bot),
                by("lena-s", "APPROVED", Some(4 * H), AuthorKind::User),
            ],
            2,
        );
        assert_eq!(
            first_reviews(&by_bot, Some("renovate")),
            FirstReviews {
                person_at_ms: Some(4 * H),
                bot_at_ms: None,
                complete: true,
            }
        );

        // NEX-393: every deleted account is `ghost`. A deleted author
        // excludes no one, so a deleted reviewer's review counts.
        let deleted = life(
            vec![by("ghost", "COMMENTED", Some(2 * H), AuthorKind::User)],
            1,
        );
        assert_eq!(
            first_reviews(&deleted, Some("ghost")).person_at_ms,
            Some(2 * H)
        );

        let cut = life(
            vec![by("sam-k", "COMMENTED", Some(H), AuthorKind::User)],
            51,
        );
        assert!(!first_reviews(&cut, AUTHOR).complete, "not known, not none");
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
            [9, 10],
            "never past the end, one cell each"
        );
        // Review of #556: a first review, a change request and a push
        // near the end each keep a cell inside the line.
        assert_eq!(
            places(&[at(0), at(119), at(119), at(120)], 0, 120 * H, 48),
            [0, 45, 46, 47]
        );
        // More events than cells cannot fit: they stay in order.
        assert_eq!(places(&[at(1), at(1), at(1)], 0, 2 * H, 2), [1, 1, 1]);
    }
}
