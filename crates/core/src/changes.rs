//! What changed in a section between two reads (NEX-255): the rows the
//! list marks and tints after a sync. Only stored facts on both sides
//! count: a row read for the first time, a fact not read before, or a
//! first load is no change. A healthy change (CI turned green, approved)
//! changes the glyph only and is no change here.

use crate::cache::PrSummary;
use crate::ci::CiNow;
use crate::review::ReviewNow;
use ngt_proto::{CiState, Mergeable, PrId, PrState, ReviewDecision};

/// How a row changed, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// CI turned red, changes were requested, or the PR now conflicts.
    Escalation,
    /// A new push, a new comment, or a row new to the section.
    Update,
}

/// The rows of `new` that changed since `old`, a read of the same
/// section, in `new`'s order. `now_ms` decides the CI shown, as the
/// list does. By reference: a view's rows are never cloned for it.
pub fn of<'a>(
    old: impl IntoIterator<Item = &'a PrSummary>,
    new: impl IntoIterator<Item = &'a PrSummary>,
    now_ms: i64,
) -> Vec<(PrId, Change)> {
    let before: std::collections::HashMap<&PrId, &PrSummary> =
        old.into_iter().map(|p| (&p.id, p)).collect();
    new.into_iter()
        .filter_map(|p| {
            let change = match before.get(&p.id) {
                None => Some(Change::Update),
                Some(o) => row(o, p, now_ms),
            };
            change.map(|c| (p.id.clone(), c))
        })
        .collect()
}

fn row(old: &PrSummary, new: &PrSummary, now_ms: i64) -> Option<Change> {
    let (Some(a), Some(b)) = (&old.details, &new.details) else {
        // Not read before, or not now: nothing to compare.
        return (new.comments_count > old.comments_count).then_some(Change::Update);
    };
    let red = |ci: CiNow| matches!(ci, CiNow::Known(Some(CiState::Failure | CiState::Error)));
    let ci_known = |ci: CiNow| matches!(ci, CiNow::Known(_));
    let (ci_a, ci_b) = (a.ci(now_ms), b.ci(now_ms));
    let changes = |r: ReviewNow| match r {
        ReviewNow::Decision(ReviewDecision::ChangesRequested) => Some(true),
        ReviewNow::NoDecision(o) => Some(o.changes_requested > 0),
        ReviewNow::Decision(_) => Some(false),
        ReviewNow::Unknown => None,
    };
    let conflict = |p: &PrSummary| match p.details.as_ref().and_then(|d| d.mergeable) {
        _ if p.state != PrState::Open => Some(false),
        Some((Mergeable::Conflicting, _)) => Some(true),
        Some((Mergeable::Mergeable, _)) => Some(false),
        _ => None,
    };
    let escalated = (ci_known(ci_a) && !red(ci_a) && red(ci_b))
        || changes(a.review_now()) == Some(false) && changes(b.review_now()) == Some(true)
        || conflict(old) == Some(false) && conflict(new) == Some(true);
    if escalated {
        return Some(Change::Escalation);
    }
    let pushed = matches!((&a.head_sha, &b.head_sha), (Some(x), Some(y)) if x != y);
    (pushed || new.comments_count > old.comments_count).then_some(Change::Update)
}

/// The landed commits of `new` that changed since `old`, a read of the
/// same window (NEX-255, NEX-262), by `(repo, oid)`: a commit new to
/// the window is an update; one whose CI failed since is an escalation.
/// CI that was not known before is no change.
pub fn landed(
    old: &[crate::landed::LandedRow],
    new: &[crate::landed::LandedRow],
    now_ms: i64,
) -> Vec<((String, String), Change)> {
    use crate::landed::Ci;
    let before: std::collections::HashMap<(&str, &str), Ci> = old
        .iter()
        .map(|r| ((r.repo.as_str(), r.oid.as_str()), r.ci_at(now_ms)))
        .collect();
    // The oldest row read before: a commit older than it was not new,
    // only out of the rows read (an older read, `m`).
    let oldest = old.iter().map(|r| r.landed_at_ms).min();
    new.iter()
        .filter_map(|r| {
            let ci = r.ci_at(now_ms);
            let change = match before.get(&(r.repo.as_str(), r.oid.as_str())) {
                None if oldest.is_some_and(|o| r.landed_at_ms >= o) => Change::Update,
                None => return None,
                Some(was) => match (was, ci) {
                    (Ci::Pass | Ci::Running | Ci::Cancelled | Ci::NoRuns, Ci::Fail) => {
                        Change::Escalation
                    }
                    _ => return None,
                },
            };
            Some(((r.repo.clone(), r.oid.clone()), change))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::PrDetailsView;
    use crate::overlap::tests::summary;

    const NOW: i64 = 1_790_000_000_000;

    fn details(ci: Option<CiState>, review: Option<ReviewDecision>, head: &str) -> PrDetailsView {
        PrDetailsView {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: review,
            ci_state: ci,
            head_sha: Some(head.repeat(40)),
            fetched_at_ms: NOW,
            ci_known: true,
            ci_at_ms: NOW,
            waiting: None,
            checking_waiting: false,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW),
            retention: crate::ci::Retention::default(),
            review_known: true,
            opinions: None,
            size: None,
            mergeable: Some((Mergeable::Mergeable, NOW)),
            areas: None,
        }
    }

    fn pr(n: u64, d: Option<PrDetailsView>) -> PrSummary {
        let mut p = summary(1, n, NOW);
        p.details = d;
        p
    }

    /// NEX-255: escalations (CI turned red, changes requested, a new
    /// conflict) and updates (a push, a comment, a new row); a healthy
    /// change, a first read and an unchanged row are none.
    #[test]
    fn changes_are_escalations_updates_or_none() {
        use CiState::{Failure, Pending, Success};
        let base = || details(Some(Pending), Some(ReviewDecision::ReviewRequired), "a");
        let mut conflict = base();
        conflict.mergeable = Some((Mergeable::Conflicting, NOW));
        let old = vec![
            pr(1, Some(base())),
            pr(2, Some(base())),
            pr(3, Some(base())),
            pr(4, Some(base())),
            pr(5, Some(base())),
            pr(6, Some(base())),
            pr(7, None),
            pr(8, Some(base())),
        ];
        let mut commented = pr(6, Some(base()));
        commented.comments_count = 2;
        let new = vec![
            pr(
                1,
                Some(details(
                    Some(Failure),
                    Some(ReviewDecision::ReviewRequired),
                    "a",
                )),
            ),
            pr(
                2,
                Some(details(
                    Some(Pending),
                    Some(ReviewDecision::ChangesRequested),
                    "a",
                )),
            ),
            pr(3, Some(conflict)),
            pr(
                4,
                Some(details(Some(Success), Some(ReviewDecision::Approved), "a")),
            ),
            pr(
                5,
                Some(details(
                    Some(Pending),
                    Some(ReviewDecision::ReviewRequired),
                    "b",
                )),
            ),
            commented,
            pr(7, Some(details(Some(Failure), None, "a"))),
            pr(8, Some(base())),
            pr(9, Some(base())),
        ];
        let got: Vec<(u64, Change)> = of(&old, &new, NOW)
            .into_iter()
            .map(|(id, c)| (id.number, c))
            .collect();
        assert_eq!(
            got,
            [
                (1, Change::Escalation),
                (2, Change::Escalation),
                (3, Change::Escalation),
                (5, Change::Update),
                (6, Change::Update),
                (9, Change::Update),
            ]
        );
    }

    fn row(n: u64, at: i64, ci: crate::landed::Ci) -> crate::landed::LandedRow {
        use crate::landed::{LandedRow, PrLink, Release, RevertLink};
        LandedRow {
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "o/r".into(),
            oid: format!("{n:0>40}"),
            headline: format!("commit {n}"),
            author_login: None,
            landed_at_ms: at,
            kind: "pr_merge".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::Pr(n),
            ci,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverted_by: RevertLink::None,
            retention: crate::ci::Retention { days: Some(90) },
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            timing: Default::default(),
            failed_checks: Vec::new(),
        }
    }

    /// NEX-255: a landing new to the window is an update; CI that failed
    /// since is an escalation; an older row read by `m`, CI not known
    /// before, a first read and a healthy change are none.
    #[test]
    fn landed_changes_are_new_landings_and_new_failures() {
        use crate::landed::Ci;
        let h = 3_600_000;
        let old = vec![
            row(2, NOW - h, Ci::Running),
            row(3, NOW - 2 * h, Ci::Unknown),
            row(4, NOW - 3 * h, Ci::Running),
        ];
        let new = vec![
            row(1, NOW, Ci::Running),
            row(2, NOW - h, Ci::Fail),
            row(3, NOW - 2 * h, Ci::Fail),
            row(4, NOW - 3 * h, Ci::Pass),
            row(5, NOW - 9 * h, Ci::Pass),
        ];
        let got: Vec<(String, Change)> = landed(&old, &new, NOW)
            .into_iter()
            .map(|((_, oid), c)| (oid.trim_start_matches('0').to_owned(), c))
            .collect();
        assert_eq!(
            got,
            [
                ("1".into(), Change::Update),
                ("2".into(), Change::Escalation)
            ]
        );
        assert!(landed(&[], &new, NOW).is_empty(), "a first read");
    }

    /// CI that was not known turning red is no escalation: it was not
    /// read before, so nothing changed that ngt saw.
    #[test]
    fn unknown_ci_turning_red_is_no_escalation() {
        let mut was = details(None, None, "a");
        was.ci_known = false;
        let old = vec![pr(1, Some(was))];
        let new = vec![pr(1, Some(details(Some(CiState::Failure), None, "a")))];
        assert!(of(&old, &new, NOW).is_empty());
    }
}
