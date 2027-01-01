//! A PR's life facts (NEX-263, founder 2026-11-02): its reviews, when it
//! merged or closed, and the journey's events (NEX-384). `journey::of`
//! makes the stages; the PR view's Journey line (NEX-385) draws them on a
//! time scale, with `places`.
//!
//! Only stored facts count. A review GitHub gave no time for is left out.
//!
//! The first review is the first review by a person who is not the PR's
//! author (NEX-383, founder 2026-11-14). A reply to a review thread is a
//! review by its writer, so the author's own replies came first on many
//! PRs. A bot's earlier review is only a note.

use crate::cache::ReviewRecord;
use gic_proto::AuthorKind;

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

impl ItemKind {
    /// A removal from the merge queue that did not merge the PR: the PR
    /// left its path. The one rule for the journey and the change log.
    pub fn is_left_queue(&self) -> bool {
        matches!(self, Self::Unqueued { reason }
            if !reason.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("merged")))
    }
}

/// An account as the host gave it: its login and its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub login: String,
    pub kind: AuthorKind,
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

/// The cell of each time, oldest first, on a line of `cells` cells from
/// `from_ms` to `until_ms`: proportional, each at least one cell after the
/// one before, the last at most at the end. Times near the end move left
/// so each keeps its own cell and the line stays `cells` wide (review of
/// #556), when they fit. The PR view's Journey line marks its stages so
/// (NEX-385).
pub fn places(times: &[i64], from_ms: i64, until_ms: i64, cells: usize) -> Vec<usize> {
    let span = (until_ms - from_ms).max(1) as f64;
    let last = cells.saturating_sub(1);
    let mut out: Vec<usize> = Vec::with_capacity(times.len());
    for at in times {
        let x = (((at - from_ms) as f64 / span) * last as f64).round() as usize;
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
            author_association: None,
            state: state.into(),
            submitted_at_ms: at,
            body: None,
            commit: None,
        }
    }

    /// The first person's review, not the bot's before it; a pending
    /// review and one with no time do not count.
    #[test]
    fn the_first_review_is_a_persons() {
        let life = Life {
            merged_at_ms: Some(50 * H),
            closed_at_ms: Some(50 * H),
            reviews: vec![
                review("COMMENTED", Some(9 * H), AuthorKind::Bot),
                review("PENDING", Some(H), AuthorKind::User),
                review("APPROVED", None, AuthorKind::User),
                review("CHANGES_REQUESTED", Some(12 * H), AuthorKind::User),
                review("CHANGES_REQUESTED", Some(20 * H), AuthorKind::User),
            ],
            reviews_total: 5,
            journey: None,
        };
        assert_eq!(
            first_reviews(&life, AUTHOR),
            FirstReviews {
                person_at_ms: Some(12 * H),
                bot_at_ms: Some(9 * H),
                complete: true,
            }
        );
    }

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
        let at = |h: i64| h * H;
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
