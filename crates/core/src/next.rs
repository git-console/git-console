//! `:next` (NEX-64, founder's decisions of 2026-09-26 and 2026-09-30):
//! the PRs that wait on me, one row per PR, each with its reasons.
//!
//! Derived from stored facts only, never from notifications. Three
//! built-in searches feed it; a reason that ngt cannot know stays out,
//! and the queue counts what it could not tell. Order, others first:
//! review requested; re-review; mine with changes requested or failing
//! CI; mine blocked by something I can act on; mine ready to merge or in
//! the merge queue. A PR of mine that waits only on others (reviews to
//! come, checks that run) is not in the queue. Within a group the PR with
//! the oldest update comes first.

use crate::cache::{PrDetailView, PrSummary, SyncStatus};
use crate::merge::{Blocker, QueueEntry, Verdict};
use crate::session::Section;
use ngt_proto::{CiState, ReviewDecision};

/// The built-in searches, by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// PRs that ask for my review (me or one of my teams).
    ReviewRequested,
    /// My open PRs.
    Mine,
    /// Others' open PRs I reviewed: new commits ask for a re-review.
    Reviewed,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::ReviewRequested, Source::Mine, Source::Reviewed];

    /// The search, as a section. A configured section with the same
    /// query has the same key and shares its rows.
    pub fn section(self) -> Section {
        let (title, query) = match self {
            Source::ReviewRequested => (
                "Next: review requested",
                "is:pr is:open review-requested:@me archived:false",
            ),
            Source::Mine => ("Next: mine", "is:pr is:open author:@me archived:false"),
            Source::Reviewed => (
                "Next: reviewed by me",
                "is:pr is:open reviewed-by:@me -author:@me archived:false",
            ),
        };
        Section::new(title, query).expect("a valid built-in section")
    }
}

/// The keys of the built-in searches: the prune must keep their rows, as
/// it keeps the configured sections' (NEX-36).
pub fn keys() -> Vec<String> {
    Source::ALL.iter().map(|s| s.section().key).collect()
}

/// Why a PR waits on me.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    ReviewRequested,
    /// New commits since my latest review.
    ReReview,
    ChangesRequestedOnMine,
    CiFailedOnMine,
    /// Mine and blocked, with what blocks it besides the reasons above.
    Blocked(Vec<Blocker>),
    InMergeQueue(QueueEntry),
    ReadyToMerge,
}

impl Reason {
    /// The stable code, for records and snapshots.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::ReviewRequested => "review_requested",
            Reason::ReReview => "re_review",
            Reason::ChangesRequestedOnMine => "changes_requested_on_mine",
            Reason::CiFailedOnMine => "ci_failed_on_mine",
            Reason::Blocked(_) => "blocked",
            Reason::InMergeQueue(_) => "in_merge_queue",
            Reason::ReadyToMerge => "ready_to_merge",
        }
    }

    /// Its group in the order, 1 first.
    pub fn group(&self) -> u8 {
        match self {
            Reason::ReviewRequested => 1,
            Reason::ReReview => 2,
            Reason::ChangesRequestedOnMine | Reason::CiFailedOnMine => 3,
            Reason::Blocked(_) => 4,
            Reason::InMergeQueue(_) | Reason::ReadyToMerge => 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRow {
    pub pr: PrSummary,
    /// At least one; the first decides the row's group.
    pub reasons: Vec<Reason>,
}

impl NextRow {
    pub fn group(&self) -> u8 {
        self.reasons
            .iter()
            .map(Reason::group)
            .min()
            .unwrap_or(u8::MAX)
    }
}

/// What ngt could not tell, counted, so the queue never looks complete
/// when it is not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unknown {
    /// My PRs whose merge state was not read for their head.
    pub merge_not_read: usize,
    /// My PRs whose CI or review decision is not known.
    pub state_not_known: usize,
    /// PRs I reviewed whose latest review of mine is not known.
    pub review_not_known: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextQueue {
    pub rows: Vec<NextRow>,
    pub unknown: Unknown,
    /// Each built-in search's freshness: `None` when never synced.
    pub sources: Vec<(Source, Option<SyncStatus>)>,
}

/// What the cache holds for the queue: each source's rows and freshness,
/// and the stored details of my PRs.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub review_requested: Vec<PrSummary>,
    pub mine: Vec<PrSummary>,
    pub reviewed: Vec<PrSummary>,
    pub syncs: Vec<(Source, Option<SyncStatus>)>,
    /// By PR ID, only for my PRs.
    pub details: std::collections::HashMap<ngt_proto::PrId, PrDetailView>,
}

/// Whether the author can act on a blocker. Reviews to come, checks that
/// still run and workflows that wait for a maintainer wait on others;
/// changes requested has its own reason.
fn mine_to_act_on(b: &Blocker) -> bool {
    match b {
        Blocker::Draft
        | Blocker::Conflicts
        | Blocker::BehindBase
        | Blocker::RequiredChecksFailing(_)
        | Blocker::RequiredChecksMissing(_)
        | Blocker::ThreadsUnresolved(_)
        | Blocker::Unexplained => true,
        Blocker::WorkflowsWaiting(_)
        | Blocker::RequiredChecksPending(_)
        | Blocker::ChangesRequested
        | Blocker::ReviewRequired(_) => false,
    }
}

/// The queue at `now_ms`.
pub fn derive(inputs: Inputs, now_ms: i64) -> NextQueue {
    use std::collections::HashMap;
    let mut unknown = Unknown::default();
    // One row per PR, in the order its first reason was found.
    let mut rows: Vec<NextRow> = Vec::new();
    let mut at: HashMap<ngt_proto::PrId, usize> = HashMap::new();
    let mut add = |pr: &PrSummary, reason: Reason, rows: &mut Vec<NextRow>| match at.get(&pr.id) {
        Some(&i) => {
            if !rows[i].reasons.contains(&reason) {
                rows[i].reasons.push(reason);
            }
        }
        None => {
            at.insert(pr.id.clone(), rows.len());
            rows.push(NextRow {
                pr: pr.clone(),
                reasons: vec![reason],
            });
        }
    };
    let mine: std::collections::HashSet<_> = inputs.mine.iter().map(|p| p.id.clone()).collect();
    for pr in inputs
        .review_requested
        .iter()
        .filter(|p| !mine.contains(&p.id))
    {
        add(pr, Reason::ReviewRequested, &mut rows);
    }
    for pr in inputs.reviewed.iter().filter(|p| !mine.contains(&p.id)) {
        match pr
            .details
            .as_ref()
            .map(|d| (&d.my_review, d.head_sha.as_deref()))
        {
            Some((Some(_), Some(_))) => {
                if pr
                    .details
                    .as_ref()
                    .is_some_and(|d| d.changed_since_my_review())
                {
                    add(pr, Reason::ReReview, &mut rows);
                }
            }
            _ => unknown.review_not_known += 1,
        }
    }
    for pr in &inputs.mine {
        let Some(d) = pr.details.as_ref() else {
            unknown.state_not_known += 1;
            continue;
        };
        let mut own = Vec::new();
        let mut not_known = false;
        match d.review() {
            Some(Some(ReviewDecision::ChangesRequested)) => {
                own.push(Reason::ChangesRequestedOnMine)
            }
            Some(_) => {}
            None => not_known = true,
        }
        match d.ci(now_ms) {
            crate::ci::CiNow::Known(Some(CiState::Failure | CiState::Error)) => {
                own.push(Reason::CiFailedOnMine)
            }
            crate::ci::CiNow::Known(_) => {}
            crate::ci::CiNow::Unknown(_) => not_known = true,
        }
        unknown.state_not_known += usize::from(not_known);
        let (verdict, blockers) = crate::merge::of(pr, inputs.details.get(&pr.id));
        match verdict {
            // Ready means approved and green (the scope): GitHub also
            // allows a merge while checks that are not required fail.
            Verdict::Ready if own.is_empty() => own.push(Reason::ReadyToMerge),
            Verdict::Ready => {}
            Verdict::InQueue(q) => own.push(Reason::InMergeQueue(q)),
            Verdict::Blocked => {
                // What I can act on (founder, 2026-09-30), and what the
                // reasons above do not already say.
                let rest: Vec<Blocker> = blockers
                    .into_iter()
                    .filter(mine_to_act_on)
                    .filter(|b| {
                        !(matches!(b, Blocker::RequiredChecksFailing(_))
                            && own.contains(&Reason::CiFailedOnMine))
                    })
                    .collect();
                if !rest.is_empty() {
                    own.push(Reason::Blocked(rest));
                }
            }
            Verdict::Unknown | Verdict::NotRead => unknown.merge_not_read += 1,
        }
        for reason in own {
            add(pr, reason, &mut rows);
        }
    }
    for row in &mut rows {
        row.reasons.sort_by_key(Reason::group);
    }
    // Others first, by group; the oldest update first within a group.
    rows.sort_by(|a, b| {
        a.group()
            .cmp(&b.group())
            .then(a.pr.updated_at_ms.cmp(&b.pr.updated_at_ms))
            .then(a.pr.id.to_string().cmp(&b.pr.id.to_string()))
    });
    NextQueue {
        rows,
        unknown,
        sources: inputs.syncs,
    }
}
