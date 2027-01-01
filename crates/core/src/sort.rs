//! The PR list's order (NEX-159): in memory, over the rows a section
//! holds (at most `LIST_LIMIT`). The section's query and the cache key do
//! not change. A value gic does not know (size not read, CI not known)
//! sorts last in both directions: it is never taken as 0 or as passing.

use std::cmp::Ordering;

use gic_proto::{CiState, ReviewDecision};
use serde::{Deserialize, Serialize};

use crate::cache::PrSummary;
use crate::ci::CiNow;
use crate::review::ReviewNow;

/// What the list sorts by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum By {
    /// Newest update first: the order the host gives.
    #[default]
    Updated,
    /// Oldest first: what waits longest.
    Created,
    /// Most lines changed first (NEX-160).
    Size,
    /// Failing first, then running, passing, no checks.
    Ci,
    /// Changes requested first, then review required, then approved.
    Review,
    /// By `owner/name`, A to Z; newest update first in each.
    Repo,
}

impl By {
    /// Every order, in the popup's order.
    pub const ALL: [By; 6] = [
        By::Updated,
        By::Created,
        By::Size,
        By::Ci,
        By::Review,
        By::Repo,
    ];

    /// The stable name, in the prefs file and the header.
    pub fn name(self) -> &'static str {
        match self {
            By::Updated => "updated",
            By::Created => "created",
            By::Size => "size",
            By::Ci => "ci",
            By::Review => "review",
            By::Repo => "repo",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.name() == name)
    }

    /// What comes first, in words, for `reverse` or not.
    pub fn first(self, reverse: bool) -> &'static str {
        match (self, reverse) {
            (By::Updated, false) => "newest update first",
            (By::Updated, true) => "oldest update first",
            (By::Created, false) => "oldest first",
            (By::Created, true) => "newest first",
            (By::Size, false) => "largest first",
            (By::Size, true) => "smallest first",
            (By::Ci, false) => "failing first",
            (By::Ci, true) => "no checks first",
            (By::Review, false) => "changes requested first",
            (By::Review, true) => "approved first",
            (By::Repo, false) => "A to Z",
            (By::Repo, true) => "Z to A",
        }
    }

    /// The first rows have the larger value: newer, bigger.
    pub fn descending(self, reverse: bool) -> bool {
        let down = !matches!(self, By::Created | By::Repo);
        down != reverse
    }
}

/// An order: what to sort by, and whether it is turned round.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Order {
    pub by: By,
    pub reverse: bool,
}

/// An order as the prefs file keeps it. A name a newer gic wrote that
/// this one does not know reads as the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub by: String,
    pub reverse: bool,
}

impl From<Order> for Saved {
    fn from(o: Order) -> Self {
        Self {
            by: o.by.name().to_owned(),
            reverse: o.reverse,
        }
    }
}

impl From<&Saved> for Order {
    fn from(s: &Saved) -> Self {
        match By::parse(&s.by) {
            Some(by) => Self {
                by,
                reverse: s.reverse,
            },
            None => Self::default(),
        }
    }
}

/// A row's place for `by`, lower first; `None`: not known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Number(i64),
    Text(String),
}

fn key(pr: &PrSummary, by: By, now_ms: i64) -> Option<Key> {
    let d = pr.details.as_ref();
    Some(Key::Number(match by {
        By::Updated => -pr.updated_at_ms,
        By::Created => pr.created_at_ms,
        By::Size => {
            let s = d?.size?;
            -i64::try_from(s.additions.saturating_add(s.deletions)).unwrap_or(i64::MAX)
        }
        By::Ci => match d?.ci(now_ms) {
            CiNow::Unknown(_) => return None,
            CiNow::Known(Some(CiState::Failure | CiState::Error)) => 0,
            CiNow::Known(Some(CiState::Pending | CiState::Expected)) => 1,
            CiNow::Known(Some(CiState::Success)) => 2,
            CiNow::Known(None) => 3,
        },
        // As the list shows it (NEX-151, NEX-168).
        By::Review => match d.map_or(ReviewNow::Unknown, |d| d.review_now()) {
            ReviewNow::Unknown => return None,
            ReviewNow::Decision(ReviewDecision::ChangesRequested) => 0,
            ReviewNow::Decision(ReviewDecision::ReviewRequired) => 1,
            ReviewNow::Decision(ReviewDecision::Approved) => 2,
            ReviewNow::NoDecision(o) if o.changes_requested > 0 => 0,
            ReviewNow::NoDecision(o) if o.approved_counted() > 0 => 2,
            // Whether a review is required is not known.
            ReviewNow::NoDecision(_) => return None,
        },
        By::Repo => return Some(Key::Text(pr.pr_ref.full_name.to_lowercase())),
    }))
}

/// Sort `rows`, positions in `prs`, by `order` as of `now_ms`. Stable:
/// rows that tie keep their place, and the list comes newest update
/// first, so a tie is broken by the newest update. Unknown values come
/// last, in their list order, whatever the direction.
pub fn sort(rows: &mut [usize], prs: &[PrSummary], order: Order, now_ms: i64) {
    if order == Order::default() {
        // The list already comes in this order.
        return;
    }
    let mut keyed: Vec<(Option<Key>, usize)> = rows
        .iter()
        .map(|&i| (prs.get(i).and_then(|p| key(p, order.by, now_ms)), i))
        .collect();
    keyed.sort_by(|(a, _), (b, _)| match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) if order.reverse => b.cmp(a),
        (Some(a), Some(b)) => a.cmp(b),
    });
    for (slot, (_, i)) in rows.iter_mut().zip(keyed) {
        *slot = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{PrDetailsView, Size};
    use crate::ci::{DAY_MS, Retention};
    use crate::review::Opinions;
    use gic_proto::{Host, PrId, PrRef, PrState};

    const NOW: i64 = 400 * DAY_MS;

    fn pr(number: u64, repo: &str, created: i64, updated: i64) -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: repo.into(),
                number,
            },
            title: "t".into(),
            author_login: Some("lena".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: created,
            updated_at_ms: updated,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn details(
        ci: Option<CiState>,
        review: Option<ReviewDecision>,
        size: Option<u64>,
    ) -> PrDetailsView {
        PrDetailsView {
            runs: None,
            review_decision: review,
            review_known: true,
            ci_state: ci,
            ci_known: true,
            ci_at_ms: NOW - 3_600_000,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW - 3_600_000),
            retention: Retention::default(),
            head_sha: Some("a".repeat(40)),
            base_ref: None,
            head_ref: None,
            fetched_at_ms: NOW - 3_600_000,
            my_review: None,
            stack: None,
            read_by_viewer: None,
            opinions: None,
            size: size.map(|n| Size {
                additions: n,
                deletions: 0,
                changed_files: 1,
            }),
            mergeable: None,
            areas: None,
            auto_merge: None,
        }
    }

    /// The numbers of the rows of `prs` (in list order) in `order`.
    fn sorted(prs: &[PrSummary], by: By, reverse: bool) -> Vec<u64> {
        let mut rows: Vec<usize> = (0..prs.len()).collect();
        sort(&mut rows, prs, Order { by, reverse }, NOW);
        rows.iter().map(|&i| prs[i].id.number).collect()
    }

    /// The list as the host sends it: newest update first.
    fn list() -> Vec<PrSummary> {
        let mut prs = vec![
            pr(1, "org/web", 30, 600),
            pr(2, "Org/api", 10, 500),
            pr(3, "org/api", 20, 400),
            pr(4, "org/web", 40, 300),
            pr(5, "org/zed", 50, 200),
        ];
        // 1: 300 lines, failing, changes requested. 2: 20 lines, passing,
        // approved. 3: not read at all. 4: 0 lines, no checks, review
        // required. 5: size not read, CI not known (no answer), no
        // decision and no opinions.
        prs[0].details = Some(details(
            Some(CiState::Failure),
            Some(ReviewDecision::ChangesRequested),
            Some(300),
        ));
        prs[1].details = Some(details(
            Some(CiState::Success),
            Some(ReviewDecision::Approved),
            Some(20),
        ));
        prs[3].details = Some(details(None, Some(ReviewDecision::ReviewRequired), Some(0)));
        let mut d = details(Some(CiState::Pending), None, None);
        d.ci_known = false;
        d.opinions = Some(Opinions {
            approved: 0,
            changes_requested: 0,
            bots: None,
        });
        prs[4].details = Some(d);
        prs
    }

    #[test]
    fn each_order_puts_unknown_values_last_in_both_directions() {
        let prs = list();
        assert_eq!(sorted(&prs, By::Updated, false), [1, 2, 3, 4, 5]);
        assert_eq!(sorted(&prs, By::Updated, true), [5, 4, 3, 2, 1]);
        assert_eq!(sorted(&prs, By::Created, false), [2, 3, 1, 4, 5]);
        assert_eq!(sorted(&prs, By::Created, true), [5, 4, 1, 3, 2]);
        // A size not read is not 0 lines: 4 changed 0 lines, 3 and 5 are
        // not known.
        assert_eq!(sorted(&prs, By::Size, false), [1, 2, 4, 3, 5]);
        assert_eq!(sorted(&prs, By::Size, true), [4, 2, 1, 3, 5]);
        // CI not known is not "no checks".
        assert_eq!(sorted(&prs, By::Ci, false), [1, 2, 4, 3, 5]);
        assert_eq!(sorted(&prs, By::Ci, true), [4, 2, 1, 3, 5]);
        assert_eq!(sorted(&prs, By::Review, false), [1, 4, 2, 3, 5]);
        assert_eq!(sorted(&prs, By::Review, true), [2, 4, 1, 3, 5]);
        // Case does not split a repo; newest update first in each.
        assert_eq!(sorted(&prs, By::Repo, false), [2, 3, 1, 4, 5]);
        assert_eq!(sorted(&prs, By::Repo, true), [5, 1, 4, 2, 3]);
    }

    /// NEX-237: with no decision from GitHub, a bot's approval alone is
    /// not "approved": whether a review is required stays unknown, so it
    /// sorts last, as a row with no opinions does.
    #[test]
    fn a_bot_approval_alone_does_not_sort_as_approved() {
        let mut prs = list();
        let d = prs[4].details.as_mut().unwrap();
        d.opinions = Some(Opinions {
            approved: 1,
            changes_requested: 0,
            bots: Some(crate::review::Bots {
                approved: 1,
                changes_requested: 0,
            }),
        });
        assert_eq!(sorted(&prs, By::Review, false), [1, 4, 2, 3, 5]);
        assert_eq!(sorted(&prs, By::Review, true), [2, 4, 1, 3, 5]);
    }

    /// Ties keep the list order: the newest update first.
    #[test]
    fn ties_keep_the_newest_update_first() {
        let mut prs = list();
        for p in &mut prs {
            p.details = Some(details(Some(CiState::Failure), None, Some(5)));
        }
        assert_eq!(sorted(&prs, By::Size, false), [1, 2, 3, 4, 5]);
        assert_eq!(sorted(&prs, By::Ci, true), [1, 2, 3, 4, 5]);
    }

    /// The prefs file keeps names; one this build does not know is the
    /// default order.
    #[test]
    fn saved_orders_read_back_and_unknown_names_are_the_default() {
        for by in By::ALL {
            for reverse in [false, true] {
                let o = Order { by, reverse };
                assert_eq!(Order::from(&Saved::from(o)), o);
            }
        }
        let newer = Saved {
            by: "stars".into(),
            reverse: true,
        };
        assert_eq!(Order::from(&newer), Order::default());
        assert!(By::Updated.descending(false) && !By::Created.descending(false));
        assert!(By::Repo.descending(true));
    }
}
