//! A PR's journey (NEX-384, part a of NEX-235; doc 59): each stage from
//! opened to its first release, with its time and the wait from the
//! stage before, or why gic does not know it. `pr status` prints it; the
//! PR view's Journey line (NEX-385) draws it.
//!
//! Only stored facts count. A stage gic cannot tell is `Unknown` with a
//! reason, never a plausible default: no GitHub approval is not "not
//! approved" (repos such as kubernetes approve by labels), and CI that
//! gic did not read is not "passing".
//!
//! The stage boundaries, as GitHub's review stages, Graphite, LinearB and
//! Swarmia define them (doc 59, section 5):
//! - ready: the first "ready for review" of a PR opened as a draft
//!   (Graphite, GitHub). A PR opened ready has no ready stage.
//! - first review: the first review by a person who is not the PR's
//!   author (GitHub's review stages leave out bots and the author; founder
//!   2026-11-14). A bot's earlier review is a note.
//! - approved: the first approving review by a person, the same way. A
//!   bot's earlier approval is a note. A later push can dismiss an
//!   approval; it still counts (GitHub gives it the state `DISMISSED`,
//!   and its dismissal event keeps the review).
//! - queued: the last time the PR entered the merge queue, with the
//!   first entry and the time in the queue over every entry. A queue
//!   that merges the PR also removes it, with the reason `merged`: that
//!   is not a removal. Queue time is apart from review time, and counts
//!   all of it (Swarmia).
//! - merged: GitHub's merge time, and who merged.
//! - CI on the default branch: when the last workflow run on the landed
//!   commit ended, as the landed store reads it (NEX-50, NEX-333).
//! - release: the first stable release that holds the landed commit, by
//!   ancestry (NEX-65, NEX-313), unless the change was reverted or that
//!   is not known (#662, `LandedRow::ship_placement`, the rule of an
//!   issue's ship); its publish time when it is a GitHub Release, none
//!   for a tag. Its wait counts from the merge (DORA's lead time, the
//!   "released in" bots). A prerelease is a stop on the way (#904, #945,
//!   `Journey::prerelease`), as the standing says: in a repo that has
//!   only ever published prereleases, the first prerelease is the
//!   release (`Standing::ended`). For a PR that Landed does not hold, the
//!   host's answer for this one PR (#42, `first_release`).

use gic_proto::PrState;

use crate::landed::{Ci, NoTime, Placement, PrLanding, PrLink, Release, RevertLink};
use crate::life::{self, ItemKind, Life};

/// The stages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Opened,
    Ready,
    FirstReview,
    Approved,
    Queued,
    Merged,
    CiOnBase,
    Release,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Ready => "ready",
            Self::FirstReview => "first_review",
            Self::Approved => "approved",
            Self::Queued => "queued",
            Self::Merged => "merged",
            Self::CiOnBase => "ci_on_base",
            Self::Release => "release",
        }
    }
}

/// Where a stage stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It happened. Its time can still be missing: a release that is a
    /// tag has no publish time.
    Done,
    /// It did not happen, or not yet.
    None,
    /// gic does not know.
    Unknown(Why),
    /// The PR merged into a branch that is not the default branch, and
    /// Landed, whole around the merge, holds no landing of it: CI on the
    /// default branch and its release do not apply. The base's name alone
    /// does not say so (#1016): a stack's layer and a PR from before the
    /// default branch was renamed are on it.
    NotOnDefaultBranch,
    /// The repo has no release and no tag.
    NoReleases,
    /// A stored commit reverts the change before any release: none holds
    /// it (#662).
    Reverted,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::None => "none",
            Self::Unknown(_) => "unknown",
            Self::NotOnDefaultBranch => "not_on_default_branch",
            Self::NoReleases => "no_releases",
            Self::Reverted => "reverted",
        }
    }
}

/// Why a stage is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No detail read holds it: none yet, or one stored before gic asked.
    NotRead,
    /// GitHub holds more than the read: the stage may be in the rest.
    Cut,
    /// GitHub gave no time.
    NoTime,
    /// The repo's default branch is not synced in Landed.
    NotSynced,
    /// The landed store does not hold the PR's commit: it merged more
    /// than 30 days ago, or it is not mapped yet.
    NotLanded,
    /// The landed store holds the commit but not this fact (`gic landed`
    /// says `unknown` for it).
    LandedUnknown,
    /// Whether the change was reverted, or the revert undone, is not
    /// known (#662), as the issue path says it.
    Ship(crate::issues::ShipUnknown),
    /// A force push dropped its commit from the default branch (#902):
    /// the CI and release gic holds are of a commit the branch lost.
    Rewritten,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::Cut => "cut",
            Self::NoTime => "no_time",
            Self::NotSynced => "not_synced",
            Self::NotLanded => "not_landed",
            Self::LandedUnknown => "landed_unknown",
            Self::Ship(why) => why.key(),
            Self::Rewritten => "branch_rewritten",
        }
    }

    /// The reason in words, for the PR view's Journey line (NEX-385).
    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "not read yet",
            Self::Cut => "GitHub holds more than gic read",
            Self::NoTime => "GitHub gave no time",
            Self::NotSynced => "its default branch is not synced",
            Self::NotLanded => "not in :landed, which holds 30 days",
            Self::LandedUnknown => ":landed has not read it yet",
            Self::Ship(why) => why.words(),
            Self::Rewritten => "its default branch was rewritten",
        }
    }
}

/// The time since an earlier stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    /// The nearest stage before this one, in order, that has a time no
    /// later than this one's. A review of a draft comes before "ready":
    /// its wait counts from "opened". A release counts from the merge
    /// only (DORA's lead time): no merge time, no wait.
    pub from: Kind,
    pub ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub kind: Kind,
    pub state: State,
    pub at_ms: Option<i64>,
    pub wait: Option<Wait>,
}

/// A PR's draft periods (NEX-384).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drafts {
    pub opened_as_draft: bool,
    /// How often it went back to a draft.
    pub back_to_draft: u32,
    /// How long it was a draft in all, up to the merge, the close or now.
    pub draft_ms: i64,
    /// It was a draft when the detail was read.
    pub draft_now: bool,
}

/// One removal from the merge queue that did not merge the PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub at_ms: i64,
    /// GitHub's reason, verbatim. `None`: GitHub gave none.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journey {
    /// In `Kind` order: opened, ready, first review, approved, queued,
    /// merged, CI on the default branch, release.
    pub stages: Vec<Stage>,
    /// The first review by a bot, when it came before the first person's
    /// review or there is none. `None`: no such review in the read.
    pub bot_review_at_ms: Option<i64>,
    /// The first approval by a bot, the same way.
    pub bot_approval_at_ms: Option<i64>,
    /// `None`: not known (not read, or the events are cut).
    pub drafts: Option<Drafts>,
    /// Times the PR entered the merge queue. `None`: not known.
    pub queue_entries: Option<u32>,
    /// Removals from the queue that did not merge it, oldest first.
    /// `None`: not known.
    pub removals: Option<Vec<Removal>>,
    /// When it first entered the queue: `Some(None)` never; `None`: not
    /// known.
    pub queue_first_at_ms: Option<Option<i64>>,
    /// Its time in the queue over every entry, up to each removal, else
    /// to the merge, the close or now. `None`: not known.
    pub in_queue_ms: Option<i64>,
    /// When the open PR's current entry into the merge queue began: its
    /// newest entry with no removal after it (NEX-385, review of #577:
    /// the PR view's "in queue" is this wait, not the sum). `Some(None)`:
    /// not in the queue now, or not open; `None`: not known.
    pub in_queue_since_ms: Option<Option<i64>>,
    /// Who merged it. `None`: not merged, or not known.
    pub merged_by: Option<life::Actor>,
    /// The landed commit's CI on the default branch. `None`: not merged,
    /// or no landed commit.
    pub ci: Option<Ci>,
    /// Why CI's stage, `done`, has no time (#663). `None`: it has one, or is
    /// not done.
    pub ci_no_time: Option<NoTime>,
    /// The release that holds it, when it is a release or a tag, and
    /// whether it is a prerelease: the first stable one (#945), or the
    /// first prerelease in a repo that has only ever published them.
    pub release: Option<(String, bool)>,
    /// The first prerelease that holds it, before any stable one (#945,
    /// as `Standing::prerelease`): a stop on the way. With no stable
    /// release yet the release stage is not done. `None`: none, or not
    /// known; and in a repo that has only ever published prereleases,
    /// where `release` is the prerelease (as `issue_journey`).
    pub prerelease: Option<crate::standing::Prerelease>,
    /// The commit that reverts it, or one of a rebase merge's commits, and
    /// its PR (#662): also one after its release. `None`: none stored.
    pub reverted_by: Option<(String, PrLink)>,
    /// It merged, and whether a commit reverts it is not known: its landing
    /// is not known, or `RevertLink::Unknown`. `reverted_by` is then `None`.
    pub reverted_by_unknown: bool,
}

impl Journey {
    pub fn stage(&self, kind: Kind) -> &Stage {
        self.stages
            .iter()
            .find(|s| s.kind == kind)
            .expect("every kind has a stage")
    }

    /// The wait to `at_ms` by the rule of the stage `kind`: from the
    /// nearest stage before it, in order, with a time no later. For what
    /// is not a stage but sits in its place: a bot's earlier review or
    /// approval, a close in the place of the merge (NEX-385).
    pub fn wait_before(&self, kind: Kind, at_ms: i64) -> Option<Wait> {
        wait_to(&self.stages, kind, at_ms)
    }

    /// The removal that took an open PR out of the merge queue, while it
    /// is out of it: what the PR view's Journey line says as `left the
    /// queue` (NEX-411), and what escalates its tint (NEX-417). `None`
    /// also when not known.
    pub fn left_queue(&self, open: bool) -> Option<&Removal> {
        if !open
            || self.in_queue_since_ms != Some(None)
            || self.stage(Kind::Queued).state != State::Done
        {
            return None;
        }
        self.removals.as_ref()?.last()
    }
}

/// The wait of a stage `kind` at `at`: from the nearest stage before it
/// in `stages`, in order, with a time no later. A release counts from the
/// merge, as DORA's lead time and the "released in" bots do: never from
/// CI's end.
fn wait_to(stages: &[Stage], kind: Kind, at: i64) -> Option<Wait> {
    stages
        .iter()
        .rev()
        .filter(|s| s.kind < kind && (kind != Kind::Release || s.kind == Kind::Merged))
        .find_map(|s| s.at_ms.filter(|t| *t <= at).map(|t| (s.kind, t)))
        .map(|(from, t)| Wait { from, ms: at - t })
}

/// The facts the journey is made of.
pub struct Input<'a> {
    pub created_at_ms: i64,
    pub state: PrState,
    pub author: Option<&'a str>,
    /// The detail's life facts. `None`: no detail, or one stored before
    /// schema step 52.
    pub life: Option<&'a Life>,
    /// The landed commits of a PR that `landed` (`PrView::landing`).
    pub landing: Option<&'a PrLanding>,
    /// The PR's base branch.
    pub base: Option<&'a str>,
    /// When it merged, where the detail does not say (the Shipped census).
    pub merged_at_ms: Option<i64>,
    pub now_ms: i64,
}

/// The journey of a stored PR.
pub fn of_view(pr: &crate::cache::PrView, now_ms: i64) -> Journey {
    of(&Input {
        created_at_ms: pr.summary.created_at_ms,
        state: pr.summary.state,
        author: pr.summary.author_login.as_deref(),
        life: pr.detail.as_ref().and_then(|d| d.life.as_ref()),
        landing: pr.landing.as_ref(),
        base: pr
            .summary
            .details
            .as_ref()
            .and_then(|d| d.base_ref.as_deref()),
        merged_at_ms: None,
        now_ms,
    })
}

/// Whether the PR went to the default branch or another base: GitHub
/// merged it, or it is closed and Landed holds its commits. Some projects
/// push the commits and close the PR (pytorch/pytorch, curl/curl,
/// apache/spark; cache-schema rule 121). `landing`: what the cache knows
/// of it.
pub fn landed(state: PrState, landing: Option<&PrLanding>) -> bool {
    match state {
        PrState::Open => false,
        PrState::Merged => true,
        PrState::Closed => landing.is_some_and(|l| !l.commits.is_empty()),
    }
}

/// Done at a time, none, or not known for a reason.
fn done(at: Option<i64>) -> (State, Option<i64>) {
    (State::Done, at)
}

const NOT_READ: (State, Option<i64>) = (State::Unknown(Why::NotRead), None);
const CUT: (State, Option<i64>) = (State::Unknown(Why::Cut), None);
const NONE: (State, Option<i64>) = (State::None, None);

/// Whether a stored detail with `life` is from before the PR ended (#661):
/// GitHub gives an ended PR's time with its state. A detail with no life
/// facts (from before schema step 52) says nothing of the end.
pub fn before_end(state: PrState, life: Option<&Life>) -> bool {
    match state {
        PrState::Open => false,
        PrState::Merged => life.is_none_or(|l| l.merged_at_ms.is_none()),
        PrState::Closed => life.is_none_or(|l| l.closed_at_ms.is_none()),
    }
}

pub fn of(input: &Input<'_>) -> Journey {
    let life = input.life;
    let facts = life.and_then(|l| l.journey.as_ref());
    let ended = match input.state {
        PrState::Merged => life.and_then(|l| l.merged_at_ms),
        PrState::Closed => life.and_then(|l| l.closed_at_ms),
        PrState::Open => None,
    };

    // The list or a state read said merged or closed since the detail
    // (#661). What had not happened then can have happened since.
    let before_end = life.is_some() && before_end(input.state, life);
    let later = |s: (State, Option<i64>)| match s.0 {
        State::None if before_end => NOT_READ,
        _ => s,
    };

    // Ready and the draft periods.
    let mut drafts = None;
    let ready = match facts {
        None => NOT_READ,
        Some(f) => {
            let complete = f.items_total <= f.items.len() as u64;
            let first_switch = f
                .items
                .iter()
                .find(|i| matches!(i.kind, ItemKind::Ready | ItemKind::Draft));
            let opened_as_draft = match first_switch {
                Some(i) => Some(i.kind == ItemKind::Ready),
                None if complete => Some(f.draft),
                None => None,
            };
            if complete
                && !before_end
                && let Some(opened_as_draft) = opened_as_draft
            {
                drafts = Some(draft_periods(
                    input.created_at_ms,
                    opened_as_draft,
                    f,
                    ended.unwrap_or(input.now_ms),
                ));
            }
            match opened_as_draft {
                None => CUT,
                Some(false) => NONE,
                Some(true) => match f.items.iter().find(|i| i.kind == ItemKind::Ready) {
                    Some(i) => done(Some(i.at_ms)),
                    None if complete => later(NONE),
                    None => CUT,
                },
            }
        }
    };

    // The first review: a person's; a bot's is a note (life::first_reviews).
    let mut bot_review_at_ms = None;
    let first_review = match life {
        None => NOT_READ,
        Some(l) => {
            let first = life::first_reviews(l, input.author);
            bot_review_at_ms = first
                .bot_at_ms
                .filter(|b| first.person_at_ms.is_none_or(|p| b < &p));
            match first.person_at_ms {
                Some(at) => done(Some(at)),
                None if first.complete => later(NONE),
                None => CUT,
            }
        }
    };

    // The first approval, by the same rule (life::first_of), from the
    // approving reviews and the dismissed ones: GitHub makes a dismissed
    // approval `DISMISSED`, so `approvals` does not hold it.
    let mut bot_approval_at_ms = None;
    let approved = match facts {
        None => NOT_READ,
        Some(f) if f.items_total > f.items.len() as u64 => CUT,
        Some(f) => {
            let dismissed = f.items.iter().filter_map(|i| match &i.kind {
                ItemKind::Dismissed { previous, review }
                    if previous.as_deref() == Some("APPROVED") =>
                {
                    Some(review.as_ref())
                }
                _ => None,
            });
            // A dismissed approval with no review or no time: who gave
            // it and when are not known, so the first approval is not.
            let mut lost = false;
            let mut dismissed_reviews = Vec::new();
            for review in dismissed {
                match review.filter(|r| r.submitted_at_ms.is_some()) {
                    Some(r) => dismissed_reviews.push(r),
                    None => lost = true,
                }
            }
            let (person, bot) = life::first_of(
                f.approvals.iter().chain(dismissed_reviews.iter().copied()),
                input.author,
            );
            bot_approval_at_ms = bot.filter(|b| person.is_none_or(|p| b < &p));
            // `approvals` is oldest first: past a cut, every approval is
            // after the last one held.
            let held_until = if f.approvals_total <= f.approvals.len() as u64 {
                i64::MAX
            } else {
                f.approvals
                    .iter()
                    .filter_map(|r| r.submitted_at_ms)
                    .max()
                    .unwrap_or(i64::MIN)
            };
            match person {
                _ if lost => (State::Unknown(Why::NoTime), None),
                Some(at) if at <= held_until => done(Some(at)),
                None if held_until == i64::MAX => later(NONE),
                _ => CUT,
            }
        }
    };

    // The merge queue.
    let (mut queue_entries, mut removals) = (None, None);
    let (mut queue_first_at_ms, mut in_queue_ms) = (None, None);
    let mut in_queue_since_ms = None;
    let queued = match facts {
        None => NOT_READ,
        Some(_) if before_end => {
            in_queue_since_ms = Some(None);
            NOT_READ
        }
        Some(f) if f.items_total > f.items.len() as u64 => CUT,
        Some(f) => {
            let entries: Vec<i64> = f
                .items
                .iter()
                .filter(|i| i.kind == ItemKind::Queued)
                .map(|i| i.at_ms)
                .collect();
            queue_entries = Some(entries.len() as u32);
            queue_first_at_ms = Some(entries.first().copied());
            in_queue_ms = Some(queue_time(f, ended.unwrap_or(input.now_ms)));
            removals = Some(
                f.items
                    .iter()
                    .filter_map(|i| match &i.kind {
                        ItemKind::Unqueued { reason } if i.kind.is_left_queue() => Some(Removal {
                            at_ms: i.at_ms,
                            reason: reason.clone(),
                        }),
                        _ => None,
                    })
                    .collect(),
            );
            in_queue_since_ms = Some(queue_entry(f).filter(|_| input.state == PrState::Open));
            match entries.last() {
                Some(at) => done(Some(*at)),
                None => NONE,
            }
        }
    };

    // The merge, and who merged.
    let merged = match (input.state, life) {
        (PrState::Merged, None) => NOT_READ,
        (PrState::Merged, Some(l)) => match l.merged_at_ms {
            Some(at) => done(Some(at)),
            // The detail is from before the merge (`before_end`).
            None => NOT_READ,
        },
        _ => NONE,
    };
    let merged_by = match input.state {
        PrState::Merged => facts.and_then(|f| f.merged_by.clone()),
        _ => None,
    };

    // CI on the default branch and the first release, from Landed.
    let mut ci = None;
    let mut ci_no_time = None;
    let mut release = None;
    let mut prerelease = None;
    let reverted_by = input.landing.and_then(|l| {
        l.commits.iter().find_map(|c| match &c.reverted_by {
            RevertLink::Commit { oid, pr } => Some((oid.clone(), *pr)),
            _ => None,
        })
    });
    let landed = landed(input.state, input.landing);
    let reverted_by_unknown = landed
        && reverted_by.is_none()
        && input.landing.is_none_or(|l| {
            l.commits.is_empty() || (l.commits.iter()).any(|c| c.reverted_by == RevertLink::Unknown)
        });
    let (ci_on_base, released) = match (landed, input.landing) {
        (true, None) => (NOT_READ, NOT_READ),
        (true, Some(l)) => match l.commits.first() {
            None => {
                let at = life.and_then(|l| l.merged_at_ms).or(input.merged_at_ms);
                let away = matches!((input.base, &l.branch), (Some(b), Some(m)) if b != m)
                    && at.is_some_and(|at| l.covers(at));
                let not = if away {
                    (State::NotOnDefaultBranch, None)
                } else if !l.synced {
                    (State::Unknown(Why::NotSynced), None)
                } else {
                    (State::Unknown(Why::NotLanded), None)
                };
                // What the host said when gic asked for this PR (#42).
                // A release can hold a merge into another branch too.
                use crate::first_release::{Answer, Named};
                let pre = |p: &Named| crate::standing::Prerelease {
                    name: p.name.clone(),
                    at_ms: p.at_ms,
                    only: false,
                };
                let first = l.first_release.as_ref();
                let released = match first.map(|f| &f.answer) {
                    Some(Answer::Released { release: r, pre }) => {
                        release = Some((r.name.clone(), *pre));
                        done(r.at_ms)
                    }
                    Some(Answer::NotYet) if !away => NONE,
                    Some(Answer::NoReleases) if !away => (State::NoReleases, None),
                    _ => not,
                };
                if released.0 != not.0 {
                    prerelease = first.and_then(|f| f.prerelease.as_ref()).map(pre);
                }
                (not, released)
            }
            Some(tip) if tip.rewritten => {
                let not = (State::Unknown(Why::Rewritten), None);
                (not, not)
            }
            Some(tip) => {
                let now = tip.ci_at(input.now_ms);
                ci = Some(now);
                let ci_stage = match now {
                    Ci::Pass | Ci::Fail | Ci::Cancelled => {
                        ci_no_time = tip.no_time(input.now_ms);
                        done(tip.timing_at(input.now_ms).ended_at_ms)
                    }
                    Ci::Running | Ci::Waiting | Ci::Pending | Ci::NoRuns => NONE,
                    Ci::Unknown => (State::Unknown(Why::LandedUnknown), None),
                };
                // Only a stable release ends the path, as the standing
                // says (#904, #945), by the rule of an issue's ship
                // (#927). In a repo that has only ever published
                // prereleases, the prerelease is the release itself, and
                // no stop on the way (as `issue_journey`).
                let only = tip.only_prereleases();
                prerelease = match only {
                    true => None,
                    false => {
                        (tip.first_prerelease()).map(|(name, at_ms)| crate::standing::Prerelease {
                            name: name.to_owned(),
                            at_ms,
                            only,
                        })
                    }
                };
                let (placement, after) = tip.ship_placement();
                let release_stage = match &placement {
                    // In a prerelease, no stable yet: on the way. Reverted
                    // before any stable release: none will hold it, and
                    // the revert decides (#927).
                    Placement::Release(Release::Tag {
                        prerelease: true, ..
                    }) if !only => match reverted_by {
                        Some(_) => (State::Reverted, None),
                        None => NONE,
                    },
                    Placement::Release(Release::Tag {
                        name,
                        prerelease: pre,
                    }) => {
                        release = Some((name.clone(), *pre));
                        done(after.map(|after| tip.landed_at_ms + after))
                    }
                    Placement::Release(Release::NotYet) => NONE,
                    Placement::Release(Release::NoReleases) => (State::NoReleases, None),
                    Placement::Release(Release::Unknown) => {
                        (State::Unknown(Why::LandedUnknown), None)
                    }
                    Placement::Reverted => (State::Reverted, None),
                    Placement::RevertReverted
                    | Placement::RevertUndoneNotKnown
                    | Placement::RevertReleaseNotKnown
                    | Placement::RevertNotKnown => (
                        placement
                            .unknown()
                            .map_or(NOT_READ.0, |w| State::Unknown(Why::Ship(w))),
                        None,
                    ),
                };
                (ci_stage, release_stage)
            }
        },
        (false, _) => (NONE, NONE),
    };

    let parts = [
        (Kind::Opened, done(Some(input.created_at_ms))),
        (Kind::Ready, ready),
        (Kind::FirstReview, first_review),
        (Kind::Approved, approved),
        (Kind::Queued, queued),
        (Kind::Merged, merged),
        (Kind::CiOnBase, ci_on_base),
        (Kind::Release, released),
    ];
    let mut stages: Vec<Stage> = Vec::with_capacity(parts.len());
    for (kind, (state, at_ms)) in parts {
        // With no merge, a wait on main has no start: an approval is none.
        let on_main = matches!(kind, Kind::CiOnBase | Kind::Release);
        let wait = at_ms
            .filter(|_| !on_main || input.state != PrState::Closed)
            .and_then(|at| wait_to(&stages, kind, at));
        stages.push(Stage {
            kind,
            state,
            at_ms,
            wait,
        });
    }
    Journey {
        stages,
        bot_review_at_ms,
        bot_approval_at_ms,
        drafts,
        queue_entries,
        removals,
        queue_first_at_ms,
        in_queue_ms,
        in_queue_since_ms,
        merged_by,
        ci,
        ci_no_time,
        release,
        prerelease,
        reverted_by,
        reverted_by_unknown,
    }
}

/// The time in the merge queue from a complete list of events: from each
/// entry to the next removal (a merge by the queue removes it too), else
/// to `until`.
fn queue_time(f: &life::JourneyFacts, until: i64) -> i64 {
    let mut since = None;
    let mut total = 0;
    for i in &f.items {
        match i.kind {
            ItemKind::Queued => since = since.or(Some(i.at_ms)),
            ItemKind::Unqueued { .. } => {
                if let Some(s) = since.take() {
                    total += (i.at_ms - s).max(0);
                }
            }
            _ => {}
        }
    }
    if let Some(s) = since {
        total += (until - s).max(0);
    }
    total
}

/// When the current entry into the merge queue began, from a complete
/// list of events: the first entry after the last removal, by the rule of
/// `queue_time`. `None`: not in the queue at the end of the list.
fn queue_entry(f: &life::JourneyFacts) -> Option<i64> {
    let mut since = None;
    for i in &f.items {
        match i.kind {
            ItemKind::Queued => since = since.or(Some(i.at_ms)),
            ItemKind::Unqueued { .. } => since = None,
            _ => {}
        }
    }
    since
}

/// The draft periods from a complete list of events: a draft from the
/// open (when opened as one) or each "converted to draft", to the next
/// "ready", else to `until`.
fn draft_periods(
    created_at_ms: i64,
    opened_as_draft: bool,
    f: &life::JourneyFacts,
    until: i64,
) -> Drafts {
    let mut since = opened_as_draft.then_some(created_at_ms);
    let mut draft_ms = 0;
    let mut back_to_draft = 0;
    for i in &f.items {
        match i.kind {
            ItemKind::Draft => {
                back_to_draft += 1;
                since = since.or(Some(i.at_ms));
            }
            ItemKind::Ready => {
                if let Some(s) = since.take() {
                    draft_ms += (i.at_ms - s).max(0);
                }
            }
            _ => {}
        }
    }
    if let Some(s) = since {
        draft_ms += (until - s).max(0);
    }
    Drafts {
        opened_as_draft,
        back_to_draft,
        draft_ms,
        draft_now: f.draft,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::ReviewRecord;
    use crate::landed::{Actions, CiTiming};
    use crate::life::{Actor, Item, JourneyFacts};
    use gic_proto::AuthorKind;

    const H: i64 = 3_600_000;

    fn review(login: &str, kind: AuthorKind, state: &str, at: i64) -> ReviewRecord {
        ReviewRecord {
            author_login: Some(login.into()),
            author_kind: kind,
            author_association: None,
            state: state.into(),
            submitted_at_ms: Some(at),
            body: None,
            commit: None,
        }
    }

    fn item(kind: ItemKind, h: i64) -> Item {
        Item { kind, at_ms: h * H }
    }

    fn input<'a>(state: PrState, life: Option<&'a Life>) -> Input<'a> {
        Input {
            merged_at_ms: None,
            created_at_ms: 0,
            state,
            author: Some("sam-k"),
            life,
            landing: None,
            base: Some("main"),
            now_ms: 100 * H,
        }
    }

    /// (stage, state, hours, wait from, wait hours)
    fn shape(
        j: &Journey,
    ) -> Vec<(
        &'static str,
        &'static str,
        Option<i64>,
        Option<&'static str>,
    )> {
        j.stages
            .iter()
            .map(|s| {
                (
                    s.kind.as_str(),
                    match s.state {
                        State::Unknown(w) => w.as_str(),
                        other => other.as_str(),
                    },
                    s.at_ms.map(|a| a / H),
                    s.wait.map(|w| w.from.as_str()),
                )
            })
            .collect()
    }

    /// A detail stored before the journey facts: every stage it needs is
    /// "not read", never "none"; what step 52 stored still counts.
    #[test]
    fn a_detail_from_before_says_not_read() {
        let life = Life {
            merged_at_ms: Some(50 * H),
            closed_at_ms: Some(50 * H),
            reviews: vec![review("lena-s", AuthorKind::User, "COMMENTED", 5 * H)],
            reviews_total: 1,
            journey: None,
        };
        let j = of(&input(PrState::Merged, Some(&life)));
        assert_eq!(
            shape(&j),
            [
                ("opened", "done", Some(0), None),
                ("ready", "not_read", None, None),
                ("first_review", "done", Some(5), Some("opened")),
                ("approved", "not_read", None, None),
                ("queued", "not_read", None, None),
                ("merged", "done", Some(50), Some("first_review")),
                ("ci_on_base", "not_read", None, None),
                ("release", "not_read", None, None),
            ]
        );
        assert_eq!((j.drafts, j.queue_entries, j.merged_by), (None, None, None));
        let none = of(&input(PrState::Open, None));
        assert_eq!(
            none.stage(Kind::FirstReview).state,
            State::Unknown(Why::NotRead)
        );
        assert_eq!(
            none.stage(Kind::Merged).state,
            State::None,
            "open: not merged"
        );
    }

    /// Opened as a draft, back to draft once; a review of the draft counts
    /// its wait from "opened"; a bot's earlier review and approval are
    /// notes; a queue removal that merged it is no removal.
    #[test]
    fn stages_and_waits_follow_the_events() {
        let life = Life {
            merged_at_ms: Some(40 * H),
            closed_at_ms: Some(40 * H),
            reviews: vec![
                review("sam-k", AuthorKind::User, "COMMENTED", H),
                review("coderabbitai", AuthorKind::Bot, "COMMENTED", 2 * H),
                review("lena-s", AuthorKind::User, "COMMENTED", 3 * H),
            ],
            reviews_total: 3,
            journey: Some(JourneyFacts {
                draft: false,
                items: vec![
                    item(ItemKind::Ready, 5),
                    item(ItemKind::Draft, 10),
                    item(ItemKind::Ready, 12),
                    item(ItemKind::Queued, 30),
                    item(
                        ItemKind::Unqueued {
                            reason: Some("CI_FAILED".into()),
                        },
                        31,
                    ),
                    item(ItemKind::Queued, 35),
                    item(
                        ItemKind::Unqueued {
                            reason: Some("merged".into()),
                        },
                        40,
                    ),
                ],
                items_total: 7,
                approvals: vec![
                    review(
                        "copilot-pull-request-reviewer",
                        AuthorKind::Bot,
                        "APPROVED",
                        6 * H,
                    ),
                    review("lena-s", AuthorKind::User, "APPROVED", 20 * H),
                ],
                approvals_total: 2,
                merged_by: Some(Actor {
                    login: "lena-s".into(),
                    kind: AuthorKind::User,
                }),
            }),
        };
        let j = of(&input(PrState::Merged, Some(&life)));
        assert_eq!(
            shape(&j),
            [
                ("opened", "done", Some(0), None),
                ("ready", "done", Some(5), Some("opened")),
                ("first_review", "done", Some(3), Some("opened")),
                ("approved", "done", Some(20), Some("first_review")),
                ("queued", "done", Some(35), Some("approved")),
                ("merged", "done", Some(40), Some("queued")),
                ("ci_on_base", "not_read", None, None),
                ("release", "not_read", None, None),
            ]
        );
        assert_eq!(j.stage(Kind::Merged).wait.unwrap().ms, 5 * H);
        assert_eq!(
            (j.bot_review_at_ms, j.bot_approval_at_ms),
            (Some(2 * H), Some(6 * H))
        );
        assert_eq!(
            j.drafts,
            Some(Drafts {
                opened_as_draft: true,
                back_to_draft: 1,
                draft_ms: 7 * H,
                draft_now: false,
            })
        );
        assert_eq!(j.queue_entries, Some(2));
        assert_eq!(j.queue_first_at_ms, Some(Some(30 * H)));
        assert_eq!(j.in_queue_ms, Some(6 * H), "30 to 31, then 35 to 40");
        assert_eq!(
            j.removals,
            Some(vec![Removal {
                at_ms: 31 * H,
                reason: Some("CI_FAILED".into()),
            }])
        );
        assert_eq!(j.merged_by.unwrap().kind, AuthorKind::User);
    }

    /// NEX-385: a merged PR is in no queue; an open one is while its last
    /// entry has no removal after it. A note in a stage's place waits by
    /// that stage's rule.
    #[test]
    fn the_queue_now_and_a_notes_wait() {
        let life = |items: Vec<Item>| Life {
            reviews: vec![review("coderabbitai", AuthorKind::Bot, "COMMENTED", 9 * H)],
            reviews_total: 1,
            journey: Some(JourneyFacts {
                items_total: items.len() as u64,
                items,
                ..JourneyFacts::default()
            }),
            ..Life::default()
        };
        let queued = life(vec![item(ItemKind::Ready, 5), item(ItemKind::Queued, 30)]);
        let j = of(&input(PrState::Open, Some(&queued)));
        assert_eq!(j.in_queue_since_ms, Some(Some(30 * H)));
        assert_eq!(j.in_queue_ms, Some(70 * H), "30 to now");
        let wait = j.wait_before(Kind::FirstReview, j.bot_review_at_ms.unwrap());
        assert_eq!(
            wait.map(|w| (w.from, w.ms)),
            Some((Kind::Ready, 4 * H)),
            "the bot came 4h after ready"
        );
        assert_eq!(
            j.wait_before(Kind::Release, 50 * H),
            None,
            "a release waits from the merge only"
        );
        let removed = life(vec![
            item(ItemKind::Queued, 30),
            item(
                ItemKind::Unqueued {
                    reason: Some("CI_FAILED".into()),
                },
                31,
            ),
        ]);
        let j = of(&input(PrState::Open, Some(&removed)));
        assert_eq!(j.in_queue_since_ms, Some(None));
        // Review of #577: back in the queue, the current entry counts;
        // the sum stays in `in_queue_ms`.
        let mut back = removed.clone();
        let facts = back.journey.as_mut().unwrap();
        facts.items.push(item(ItemKind::Queued, 90));
        facts.items_total = 3;
        let j = of(&input(PrState::Open, Some(&back)));
        assert_eq!(j.in_queue_since_ms, Some(Some(90 * H)));
        assert_eq!(j.in_queue_ms, Some(11 * H), "30 to 31, then 90 to 100");
        let j = of(&input(PrState::Merged, Some(&queued)));
        assert_eq!(
            j.in_queue_since_ms,
            Some(None),
            "a merged PR is in no queue"
        );
        let j = of(&input(PrState::Open, None));
        assert_eq!(j.in_queue_since_ms, None, "not read: not known");
    }

    /// Cut lists: a stage the rest may hold is not known; an open draft
    /// with no events was opened as one and is a draft until now; no
    /// approving review is "none" (no GitHub approval), never "not
    /// approved".
    #[test]
    fn what_the_read_does_not_hold_is_not_known() {
        let facts =
            |items: Vec<Item>, total: u64, approvals_total: u64, draft: bool| JourneyFacts {
                draft,
                items,
                items_total: total,
                approvals: vec![review("renovate", AuthorKind::Bot, "APPROVED", 2 * H)],
                approvals_total,
                merged_by: None,
            };
        let life = |f| Life {
            reviews: vec![review("renovate", AuthorKind::Bot, "COMMENTED", H)],
            reviews_total: 60,
            journey: Some(f),
            ..Life::default()
        };
        let cut = life(facts(vec![item(ItemKind::Queued, 3)], 101, 25, false));
        let j = of(&input(PrState::Open, Some(&cut)));
        assert_eq!(
            shape(&j)[1..5],
            [
                ("ready", "cut", None, None),
                ("first_review", "cut", None, None),
                ("approved", "cut", None, None),
                ("queued", "cut", None, None),
            ]
        );
        assert_eq!((j.drafts, j.queue_entries, j.removals), (None, None, None));
        // A cut timeline may hold a dismissed approval: no note either.
        assert_eq!((j.bot_review_at_ms, j.bot_approval_at_ms), (Some(H), None));
        // Every event read, but 25 approvals of which gic holds one (a
        // bot's): a person's may be in the rest.
        let approvals_cut = life(facts(vec![], 0, 25, false));
        let j = of(&input(PrState::Open, Some(&approvals_cut)));
        assert_eq!(j.stage(Kind::Approved).state, State::Unknown(Why::Cut));
        assert_eq!(j.bot_approval_at_ms, Some(2 * H));

        let draft = life(facts(vec![], 0, 1, true));
        let j = of(&input(PrState::Open, Some(&draft)));
        assert_eq!(j.stage(Kind::Ready).state, State::None, "still a draft");
        assert_eq!(
            j.stage(Kind::Approved).state,
            State::None,
            "no GitHub approval"
        );
        assert_eq!(j.stage(Kind::Queued).state, State::None);
        assert_eq!(
            j.drafts,
            Some(Drafts {
                opened_as_draft: true,
                back_to_draft: 0,
                draft_ms: 100 * H,
                draft_now: true,
            })
        );
    }

    fn landed_row(at: i64) -> crate::landed::LandedRow {
        use crate::landed::{PrLink, RevertLink};
        crate::landed::LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "o/r".into(),
            oid: "a".repeat(40),
            headline: "h".into(),
            author_login: None,
            landed_at_ms: at,
            kind: "pr_merge".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::Pr(1),
            ci: Ci::Unknown,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: RevertLink::None,
            revert: crate::landed::RevertState::None,
            retention: crate::ci::Retention::of(90),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        }
    }

    /// CI on the default branch and the release come from the landing;
    /// without one, it says why.
    #[test]
    fn ci_and_release_come_from_the_landing() {
        let life = Life {
            merged_at_ms: Some(10 * H),
            journey: Some(JourneyFacts::default()),
            ..Life::default()
        };
        let landing = |commits, branch: &str, synced| PrLanding {
            commits,
            branch: Some(branch.into()),
            synced,
            ..Default::default()
        };
        let mut i = input(PrState::Merged, Some(&life));
        let mut away = landing(vec![], "trunk", true);
        away.whole = Some((9 * H, 11 * H));
        i.landing = Some(&away);
        let j = of(&i);
        assert_eq!(j.stage(Kind::CiOnBase).state, State::NotOnDefaultBranch);
        assert_eq!(j.stage(Kind::Release).state, State::NotOnDefaultBranch);
        // #1016: the base's name alone does not say so. cli/cli's `master`
        // became `trunk`; a stack's layer lands through its top
        // (ratatui#2872). Merged before what Landed holds, after its last
        // read, or in the last minute before it: not known.
        for whole in [
            None,
            Some((10 * H + 1, 20 * H)),
            Some((0, 10 * H - 1)),
            Some((0, 10 * H + 59_999)),
        ] {
            let mut l = landing(vec![], "trunk", true);
            l.whole = whole;
            let mut i = input(PrState::Merged, Some(&life));
            i.landing = Some(&l);
            for stage in [Kind::CiOnBase, Kind::Release] {
                assert_eq!(
                    of(&i).stage(stage).state,
                    State::Unknown(Why::NotLanded),
                    "{whole:?}"
                );
            }
        }
        // The census gives the merge time where no detail does.
        let mut census = input(PrState::Merged, None);
        census.landing = Some(&away);
        assert_eq!(
            of(&census).stage(Kind::Release).state,
            State::Unknown(Why::NotLanded)
        );
        census.merged_at_ms = Some(10 * H);
        assert_eq!(
            of(&census).stage(Kind::Release).state,
            State::NotOnDefaultBranch
        );
        let unsynced = landing(vec![], "main", false);
        i.landing = Some(&unsynced);
        assert_eq!(
            of(&i).stage(Kind::CiOnBase).state,
            State::Unknown(Why::NotSynced)
        );
        let missing = landing(vec![], "main", true);
        i.landing = Some(&missing);
        assert_eq!(
            of(&i).stage(Kind::Release).state,
            State::Unknown(Why::NotLanded)
        );

        let mut tip = landed_row(10 * H);
        tip.ci = Ci::Pass;
        tip.timing = CiTiming {
            took_ms: Some(H),
            queued_ms: None,
            ended_at_ms: Some(11 * H),
            failed_at_ms: None,
            actions: Actions::Green,
        };
        tip.release = Release::Tag {
            name: "v1.2.0".into(),
            prerelease: false,
        };
        tip.released_after_ms = Some(30 * H);
        let landed = landing(vec![tip.clone()], "main", true);
        i.landing = Some(&landed);
        let j = of(&i);
        assert_eq!(
            shape(&j)[5..],
            [
                ("merged", "done", Some(10), Some("opened")),
                ("ci_on_base", "done", Some(11), Some("merged")),
                ("release", "done", Some(40), Some("merged")),
            ]
        );
        assert_eq!(
            (j.ci, j.release),
            (Some(Ci::Pass), Some(("v1.2.0".into(), false)))
        );
        assert_eq!(j.ci_no_time, None);
        // Closed, and a push landed it: no merge, so no wait from one.
        let j = of(&Input {
            state: PrState::Closed,
            landing: Some(&landed),
            ..input(PrState::Closed, Some(&life))
        });
        assert_eq!(
            shape(&j)[5..],
            [
                ("merged", "none", None, None),
                ("ci_on_base", "done", Some(11), None),
                ("release", "done", Some(40), None),
            ]
        );
        assert_eq!(j.merged_by, None);

        // Done with no Actions time: why, also in JSON (re-check of #711, C).
        // Past the host's retention it has none, as its row (D).
        let timed = tip.clone();
        for (timing, days, key, words) in [
            (Actions::ReRun, None, "rerun", "re-run"),
            (Actions::Cancelled, None, "cancelled", "cancelled"),
            (Actions::Green, Some(1), "expired", "runs may be deleted"),
        ] {
            tip.timing = CiTiming {
                actions: timing,
                ..Default::default()
            };
            if timing == Actions::Green {
                tip.timing = timed.timing;
            }
            tip.retention = crate::ci::Retention {
                days,
                at_least: None,
            };
            let landed = landing(vec![tip.clone()], "main", true);
            let mut i = input(PrState::Merged, Some(&life));
            i.landing = Some(&landed);
            let j = of(&i);
            assert_eq!(shape(&j)[6], ("ci_on_base", "done", None, None), "{key}");
            let why = j.ci_no_time.unwrap();
            assert_eq!((why.key, why.words), (key, Some(words)));
        }
        tip = timed;

        // A tag has no publish time; CI that runs is not done yet.
        tip.released_after_ms = None;
        tip.ci = Ci::Running;
        tip.timing = CiTiming {
            actions: Actions::Running,
            ..Default::default()
        };
        let landed = landing(vec![tip.clone()], "main", true);
        i.landing = Some(&landed);
        let j = of(&i);
        assert_eq!(
            shape(&j)[6..],
            [
                ("ci_on_base", "none", None, None),
                ("release", "done", None, None),
            ]
        );
        // #870: CI that waits, or has not finished, is not done either.
        let not_finished = [Ci::Waiting, Ci::Pending].map(|ci| {
            let mut t = tip.clone();
            t.ci = ci;
            (ci, landing(vec![t], "main", true))
        });
        for (ci, landed) in &not_finished {
            i.landing = Some(landed);
            let j = of(&i);
            assert_eq!(shape(&j)[6], ("ci_on_base", "none", None, None), "{ci:?}");
            assert_eq!(j.ci, Some(*ci));
        }
        // No runs on a landing older than the repo keeps CI history: the
        // runs may be gone, so not known, never "none" (NEX-75).
        tip.ci = Ci::NoRuns;
        let landed = landing(vec![tip.clone()], "main", true);
        i.landing = Some(&landed);
        assert_eq!(of(&i).stage(Kind::CiOnBase).state, State::None, "in reach");
        let mut late = Input {
            now_ms: 10 * H + 91 * 24 * H,
            ..i
        };
        late.landing = Some(&landed);
        let j = of(&late);
        assert_eq!(
            (j.stage(Kind::CiOnBase).state, j.ci),
            (State::Unknown(Why::LandedUnknown), Some(Ci::Unknown))
        );
        tip.ci = Ci::Unknown;
        tip.release = Release::NoReleases;
        let landed = landing(vec![tip], "main", true);
        i.landing = Some(&landed);
        let j = of(&i);
        assert_eq!(
            j.stage(Kind::CiOnBase).state,
            State::Unknown(Why::LandedUnknown)
        );
        assert_eq!(j.stage(Kind::Release).state, State::NoReleases);
    }

    /// #945: only a stable release ends the journey, as the standing says
    /// (#904). In rc.1 only, the release stage waits, and rc.1 is a stop
    /// on the way. Then v2.0.0 holds it: done at the stable release's own
    /// time. A repo that has only ever published prereleases ends at its
    /// first one. A revert after rc.1, before any stable release: not
    /// released. Each time the stage is done exactly when the standing
    /// ends.
    #[test]
    fn only_a_stable_release_ends_the_journey() {
        use crate::landed::{LandedRow, RevertState, Stable};
        use crate::standing::Prerelease;
        let life = Life {
            merged_at_ms: Some(10 * H),
            journey: Some(JourneyFacts::default()),
            ..Life::default()
        };
        let of_tip = |tip: &LandedRow| {
            let landing = PrLanding {
                commits: vec![tip.clone()],
                branch: Some("main".into()),
                synced: true,
                read_ms: Some(50 * H),
                ..Default::default()
            };
            let mut i = input(PrState::Merged, Some(&life));
            i.landing = Some(&landing);
            (of(&i), crate::standing::of_landing(&landing, 100 * H))
        };
        let stable = |release: Release, revert: RevertState, after: Option<i64>, only: bool| {
            Some(Box::new(Stable {
                release,
                revert,
                released_after_ms: after,
                only_prereleases: only,
            }))
        };
        let rc = |only: bool| Prerelease {
            name: "v2.0.0-rc.1".into(),
            at_ms: Some(30 * H),
            only,
        };
        let v2 = Release::Tag {
            name: "v2.0.0".into(),
            prerelease: false,
        };
        // rc.1 holds it, published 20 h after it landed.
        let mut tip = landed_row(10 * H);
        tip.ci = Ci::Pass;
        tip.release = Release::Tag {
            name: "v2.0.0-rc.1".into(),
            prerelease: true,
        };
        tip.released_after_ms = Some(20 * H);
        let release_of = |j: &Journey| {
            let s = j.stage(Kind::Release);
            (s.state, s.at_ms)
        };

        // In rc.1 only: on the way.
        tip.stable = stable(Release::NotYet, RevertState::None, None, false);
        let (j, s) = of_tip(&tip);
        assert_eq!(release_of(&j), (State::None, None));
        assert_eq!((j.release, j.prerelease), (None, Some(rc(false))));
        assert_eq!(
            (s.stage, s.ended(), s.prerelease),
            (crate::standing::Stage::Prereleased, false, Some(rc(false)))
        );

        // Then v2.0.0, 50 h after it landed: done at its time, from the
        // merge; rc.1 is the stop it made.
        tip.stable = stable(v2.clone(), RevertState::None, Some(50 * H), false);
        let (j, s) = of_tip(&tip);
        assert_eq!(release_of(&j), (State::Done, Some(60 * H)));
        assert_eq!(j.stage(Kind::Release).wait.map(|w| w.ms), Some(50 * H));
        assert_eq!(
            (j.release, j.prerelease),
            (Some(("v2.0.0".into(), false)), Some(rc(false)))
        );
        assert_eq!(
            (s.stage, s.ended(), s.release.as_deref(), s.since_ms),
            (
                crate::standing::Stage::Released,
                true,
                Some("v2.0.0"),
                Some(60 * H)
            )
        );

        // A repo that has only ever published prereleases: rc.1 is its
        // end, the release itself, and no stop on the way (review of #947,
        // as the issue's journey). The standing says `released`, marked
        // (pre) (#949).
        tip.stable = stable(Release::NotYet, RevertState::None, None, true);
        let (j, s) = of_tip(&tip);
        assert_eq!(release_of(&j), (State::Done, Some(30 * H)));
        assert_eq!(
            (j.release, j.prerelease),
            (Some(("v2.0.0-rc.1".into(), true)), None)
        );
        assert_eq!(
            (s.stage, s.ended(), s.release.as_deref(), s.since_ms),
            (
                crate::standing::Stage::Released,
                true,
                Some("v2.0.0-rc.1"),
                Some(30 * H)
            )
        );
        assert_eq!((s.pre_release(), s.prerelease), (true, Some(rc(true))));

        // Reverted after rc.1, before any stable release: v2.0.0 holds the
        // revert too. Not released; rc.1 held it on the way.
        tip.revert = RevertState::AfterRelease;
        tip.reverted_by = RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(7),
        };
        tip.stable = stable(v2, RevertState::Reverted, None, false);
        let (j, s) = of_tip(&tip);
        assert_eq!(release_of(&j), (State::Reverted, None));
        assert_eq!((j.release, j.prerelease), (None, Some(rc(false))));
        assert_eq!(
            (s.stage, s.ended()),
            (crate::standing::Stage::Prereleased, false)
        );
    }

    /// Review of #947: the PR's journey and an issue's ship join the two
    /// placements by one rule (`landed::any_ships`). In a prerelease, no
    /// stable release yet, and a commit above it not read: not released,
    /// on the way; that commit cannot release it. Reverted before any
    /// stable release, and whether a prerelease held it first is not
    /// known: not known, never "reverted".
    #[test]
    fn the_journey_and_an_issue_place_a_change_alike() {
        use crate::issues::{ShipUnknown, ship_placement};
        use crate::landed::{LandedRow, Placed, RevertState, Stable};
        let life = Life {
            merged_at_ms: Some(10 * H),
            journey: Some(JourneyFacts::default()),
            ..Life::default()
        };
        let rc = Release::Tag {
            name: "v2.0.0-rc.1".into(),
            prerelease: true,
        };
        let by = RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(7),
        };
        // A landed row, and the same two placements as an issue's fix.
        let row = |release: &Release, revert, link: &RevertLink, stable: (Release, RevertState)| {
            let mut tip = landed_row(10 * H);
            tip.ci = Ci::Pass;
            tip.release = release.clone();
            tip.revert = revert;
            tip.reverted_by = link.clone();
            tip.released_after_ms = matches!(release, Release::Tag { .. }).then_some(20 * H);
            tip.stable = Some(Box::new(Stable {
                release: stable.0.clone(),
                revert: stable.1,
                released_after_ms: None,
                only_prereleases: false,
            }));
            let any = Placed {
                release: release.clone(),
                revert,
                by: link.clone(),
            };
            let stable = Placed {
                release: stable.0,
                revert: stable.1,
                by: link.clone(),
            };
            (tip, ship_placement(any, Some(stable)).0)
        };
        let journey = |tip: &LandedRow| {
            let landing = PrLanding {
                commits: vec![tip.clone()],
                branch: Some("main".into()),
                synced: true,
                read_ms: Some(50 * H),
                ..Default::default()
            };
            let mut i = input(PrState::Merged, Some(&life));
            i.landing = Some(&landing);
            let j = of(&i);
            (j.stage(Kind::Release).state, j.release, j.prerelease)
        };

        // In rc.1; among the stable releases, the unread commit above it
        // makes a revert not known.
        let (tip, issue) = row(
            &rc,
            RevertState::None,
            &RevertLink::Unknown,
            (Release::NotYet, RevertState::NotKnown),
        );
        assert_eq!(issue, Placement::Release(rc.clone()));
        assert_eq!(tip.ship_placement().0, issue);
        let (state, release, prerelease) = journey(&tip);
        assert_eq!((state, release), (State::None, None));
        assert_eq!(prerelease.map(|p| p.name), Some("v2.0.0-rc.1".into()));

        // Reverted before any stable release; whether a release held it
        // before the revert is not known.
        let (tip, issue) = row(
            &Release::Unknown,
            RevertState::ReleaseNotKnown,
            &by,
            (Release::NotYet, RevertState::Reverted),
        );
        assert_eq!(issue, Placement::RevertReleaseNotKnown);
        assert_eq!(tip.ship_placement().0, issue);
        let (state, release, prerelease) = journey(&tip);
        assert_eq!(
            (state, release, prerelease),
            (
                State::Unknown(Why::Ship(ShipUnknown::RevertReleaseNotKnown)),
                None,
                None
            )
        );
    }

    fn approvals(approvals: Vec<ReviewRecord>, items: Vec<Item>) -> Life {
        Life {
            merged_at_ms: Some(50 * H),
            journey: Some(JourneyFacts {
                items_total: items.len() as u64,
                items,
                approvals_total: approvals.len() as u64,
                approvals,
                ..JourneyFacts::default()
            }),
            ..Life::default()
        }
    }

    fn dismissed(previous: &str, review: Option<ReviewRecord>, h: i64) -> Item {
        item(
            ItemKind::Dismissed {
                previous: Some(previous.into()),
                review,
            },
            h,
        )
    }

    /// A later push dismissed the first approval: GitHub then gives it the
    /// state `DISMISSED`, and only its dismissal event holds it. It is
    /// still the first approval; a PR merged on a dismissed approval alone
    /// was approved. A dismissed change request is no approval.
    #[test]
    fn a_dismissed_approval_still_counts() {
        let first = review("lena-s", AuthorKind::User, "APPROVED", 5 * H);
        let life = approvals(
            vec![review("ana", AuthorKind::User, "APPROVED", 20 * H)],
            vec![
                dismissed(
                    "CHANGES_REQUESTED",
                    Some(review("mk", AuthorKind::User, "CHANGES_REQUESTED", 2 * H)),
                    3 * H,
                ),
                dismissed("APPROVED", Some(first.clone()), 8 * H),
            ],
        );
        let j = of(&input(PrState::Merged, Some(&life)));
        assert_eq!(
            (j.stage(Kind::Approved).state, j.stage(Kind::Approved).at_ms),
            (State::Done, Some(5 * H))
        );
        let only = approvals(vec![], vec![dismissed("APPROVED", Some(first), 8 * H)]);
        let j = of(&input(PrState::Merged, Some(&only)));
        assert_eq!(
            (j.stage(Kind::Approved).state, j.stage(Kind::Approved).at_ms),
            (State::Done, Some(5 * H)),
            "approved, then dismissed: not \"no GitHub approval\""
        );
        // GitHub gave no review: who approved and when are not known.
        let lost = approvals(vec![], vec![dismissed("APPROVED", None, 8 * H)]);
        let j = of(&input(PrState::Merged, Some(&lost)));
        assert_eq!(j.stage(Kind::Approved).state, State::Unknown(Why::NoTime));
    }

    /// One rule for the first review and the first approval
    /// (`life::first_of`): the author's own never counts, but every
    /// deleted account is `ghost`, so a deleted author excludes no one.
    #[test]
    fn a_ghost_author_excludes_no_approval() {
        let by_ghost = review("ghost", AuthorKind::User, "APPROVED", 4 * H);
        let mut life = approvals(vec![by_ghost.clone()], vec![]);
        life.reviews = vec![by_ghost];
        life.reviews_total = 1;
        let mut i = input(PrState::Merged, Some(&life));
        i.author = Some("ghost");
        let j = of(&i);
        assert_eq!(j.stage(Kind::FirstReview).at_ms, Some(4 * H));
        assert_eq!(j.stage(Kind::Approved).at_ms, Some(4 * H));
        i.author = Some("sam-k");
        let mut own = approvals(
            vec![review("sam-k", AuthorKind::User, "APPROVED", 4 * H)],
            vec![],
        );
        own.reviews = own.journey.as_ref().unwrap().approvals.clone();
        own.reviews_total = 1;
        i.life = Some(&own);
        let j = of(&i);
        assert_eq!(j.stage(Kind::FirstReview).state, State::None);
        assert_eq!(j.stage(Kind::Approved).state, State::None);
    }
}
