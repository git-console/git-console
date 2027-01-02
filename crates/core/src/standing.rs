//! Where a change stands (NEX-438, ADR 0036, `docs/specs/follow.md`): the
//! one answer that every view, the JSON, the alerts and the log read.
//! `of` is a pure function of stored facts: no SQL and no clock.

use gic_proto::{CiState, Mergeable, PrState, ReviewDecision};

use crate::cache::{PrDetailView, PrSummary, PrView};
use crate::checks::{self, Outcome};
use crate::ci::CiNow;
use crate::journey;
use crate::landed::{Ci, LandedRow, Placement, PrLanding, PrLink, Release, RevertLink, Rollup};
use crate::merge::{self, AutoMerge, Blocker, Verdict};
use crate::review::ReviewNow;

/// A change's stage and whether it is on its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub stage: Stage,
    pub track: Track,
    /// How CI on its commit on the default branch ended. It has a meaning
    /// from `Unreleased` on; before, it is `NotKnown`.
    pub ci: MainCi,
    /// Why `ci` is `NotKnown` once the change merged into the default
    /// branch (#900, #907). `None`: `ci` is known, or the change did not
    /// merge there (`Stage::has_main_ci`).
    pub ci_unknown: Option<CiUnknown>,
    /// On its path or not known: when it came to this stage. Off it: since
    /// when its off fact holds, where a stored fact says so (the queue
    /// removal, the end of the first failing check of the head, the
    /// landing that turned main red), else `None`: a view never shows the
    /// stage's start after the off words. `None`: not known.
    pub since_ms: Option<i64>,
    /// When the oldest fact this rests on was read from the host. `None`:
    /// not read.
    pub as_of_ms: Option<i64>,
    /// A fact is older than its view's stale limit: this is the last
    /// standing, as of this time, with its track and reason. It never
    /// alerts. `None`: not old. It is decided when the facts are read;
    /// a view that draws later asks `old_at` (#899).
    pub old_ms: Option<i64>,
    /// When the first fact passes its view's stale limit: from then on
    /// the standing is old. `None`: no fact was read.
    pub old_after_ms: Option<i64>,
    /// The release that holds it, `released` only: the first stable one;
    /// in a repo that has only ever published prereleases, its first
    /// prerelease (#949), which `prerelease` names with `only`.
    pub release: Option<String>,
    /// The first prerelease that holds it, before any stable one (#904):
    /// at `prereleased`, and at `released` when one came first or when it
    /// is the release of a repo of prereleases only (`only`, #949).
    /// `None`: none, or not known.
    pub prerelease: Option<Prerelease>,
    /// How it is at `queue`: in the merge queue, or with auto-merge on
    /// (#758). `None` at every other stage.
    pub via: Option<Via>,
}

/// The word a person reads for a stage's code (`Stage::as_str`): the code
/// is a contract, the word is not. The first stage holds the review and
/// the PR's own CI, so its word is "PR" (NEX-449).
pub fn stage_word(code: &str) -> &str {
    if code == Stage::Review.as_str() {
        "PR"
    } else {
        code
    }
}

impl Standing {
    /// `old_ms` as of `now_ms` (#899): a view that draws after the read
    /// asks this, so facts that passed their limit since look old with
    /// no new read. The one rule of old, also for `old_ms`.
    pub fn old_at(&self, now_ms: i64) -> Option<i64> {
        let passed = self.old_after_ms.is_some_and(|at| now_ms > at);
        self.old_ms.or(self.as_of_ms.filter(|_| passed))
    }

    /// This standing, resting also on a read at `at_ms` that is old after
    /// `limit_ms` (#900: an issue's closing PRs, which say which PR is
    /// its fix): its `as_of_ms` is the older of the two, and it is old
    /// from the first limit that passes.
    pub fn resting_on(mut self, at_ms: i64, limit_ms: i64, now_ms: i64) -> Self {
        self.as_of_ms = self.as_of_ms.map(|as_of| as_of.min(at_ms));
        let after = at_ms.saturating_add(limit_ms);
        self.old_after_ms = Some(self.old_after_ms.map_or(after, |a| a.min(after)));
        self.old_ms = None;
        self.old_ms = self.old_at(now_ms);
        self
    }

    /// The change's path ends here: an end stage. The prerelease of a
    /// repo that has only ever published prereleases is one: `released`
    /// (#904, #949).
    pub fn ended(&self) -> bool {
        self.stage.ended()
    }

    /// Its release is a prerelease: the end in a repo that has only ever
    /// published prereleases (#949). Released, marked (pre).
    pub fn pre_release(&self) -> bool {
        self.stage == Stage::Released && self.prerelease.as_ref().is_some_and(|p| p.only)
    }
}

/// A prerelease that holds a change (#904): a stop on the way. Only a
/// stable release ends the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prerelease {
    /// Its tag (host text).
    pub name: String,
    /// When it was published. `None`: a tag, which has no publish time,
    /// or not known.
    pub at_ms: Option<i64>,
    /// Its repo has only ever published prereleases: the path ends here,
    /// and the stage is `Released` with this as its release (#949).
    pub only: bool,
}

/// How a change is at `queue` (#758). The JSON stage is `queue` for both;
/// the words differ: a repo with auto-merge can have no merge queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Via {
    MergeQueue,
    AutoMerge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Open, a draft.
    Draft,
    /// Open, not approved or not mergeable yet.
    Review,
    /// In the merge queue, or auto-merge is on.
    Queue,
    /// Merged; CI on its commit has not settled.
    MainCi,
    /// Merged, CI settled, no release holds it.
    Unreleased,
    /// A prerelease holds it, and no stable release does yet (#904): on
    /// the way. In a repo that has only ever published prereleases the
    /// prerelease is its end: `Released`, marked (pre) (#949).
    Prereleased,
    /// Merged, CI settled, and the repo makes no releases: a complete read
    /// of its tags found none (end). A first release later makes it
    /// `Released`.
    Landed,
    /// A stable release holds it, or, in a repo that has only ever
    /// published prereleases, a prerelease does (#949) (end).
    Released,
    /// Closed without a merge (end).
    Closed,
    /// Merged into a branch that is not the default (end).
    MergedElsewhere,
}

impl Stage {
    pub const ALL: [Self; 10] = [
        Self::Draft,
        Self::Review,
        Self::Queue,
        Self::MainCi,
        Self::Unreleased,
        Self::Prereleased,
        Self::Landed,
        Self::Released,
        Self::Closed,
        Self::MergedElsewhere,
    ];

    /// It merged into the default branch: `Standing::ci` has a meaning
    /// or a reason (`ci_unknown`) from here on.
    pub fn has_main_ci(self) -> bool {
        matches!(
            self,
            Self::MainCi | Self::Unreleased | Self::Prereleased | Self::Landed | Self::Released
        )
    }

    /// The change's path ends here: `Standing::ended`, which every reader
    /// of an end reads, says the same.
    pub fn ended(self) -> bool {
        match self {
            Self::Released | Self::Landed | Self::Closed | Self::MergedElsewhere => true,
            Self::Draft
            | Self::Review
            | Self::Queue
            | Self::MainCi
            | Self::Unreleased
            | Self::Prereleased => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Review => "review",
            Self::Queue => "queue",
            Self::MainCi => "main_ci",
            Self::Unreleased => "unreleased",
            Self::Prereleased => "prereleased",
            Self::Landed => "landed",
            Self::Released => "released",
            Self::Closed => "closed",
            Self::MergedElsewhere => "merged_elsewhere",
        }
    }
}

/// Why CI on main is not known for a merged change (#900, #907): a
/// machine reason beside `MainCi::NotKnown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CiUnknown {
    /// Only cancelled runs or checks: no failure (founder, 2026-11-30
    /// (#900)), and no pass.
    Cancelled,
    /// It runs, waits or is queued.
    NotSettled,
    /// "No run" on a commit older than its repo keeps CI history
    /// (NEX-75): the runs can be gone.
    Expired,
    /// gic has not read all of it: its landing, its runs, its rollup or
    /// its failed checks.
    NotRead,
}

impl CiUnknown {
    pub const ALL: [Self; 4] = [
        Self::Cancelled,
        Self::NotSettled,
        Self::Expired,
        Self::NotRead,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::NotSettled => "not_settled",
            Self::Expired => "expired",
            Self::NotRead => "not_read",
        }
    }
}

/// How CI on main ended for a change. Never a default: what was not read,
/// or is gone, is `NotKnown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MainCi {
    Passed,
    Failed,
    /// The host says that the commit has no check and no run.
    NoChecks,
    /// Not read, not settled when the release came, or its history is gone.
    NotKnown,
}

impl MainCi {
    pub const ALL: [Self; 4] = [Self::Passed, Self::Failed, Self::NoChecks, Self::NotKnown];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NoChecks => "no_checks",
            Self::NotKnown => "not_known",
        }
    }
}

/// On its path, off it, or not known. Off needs a stored fact; unknown
/// never alerts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Track {
    On,
    Off(Off),
    Unknown(Unknown),
}

/// Why a change is off its path. The texts are the host's: clean them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Off {
    /// By the PR with this number, when it is known.
    Reverted(Option<u64>),
    /// CI of its commit failed, and the branch was green before.
    MainRedSince,
    /// CI of its commit failed; the state before is not known.
    MainFailing,
    /// With GitHub's reason, when it gave one.
    LeftQueue(Option<String>),
    /// This many checks fail on the head. `None`: not all of them are
    /// stored, or the detail is not of this head.
    ChecksFail(Option<u64>),
    ChangesRequested,
    Conflict,
    /// Auto-merge is on, and this holds it.
    Blocked(Blocker),
}

impl Off {
    /// The `why`, as a fixed code.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Reverted(_) => "reverted",
            Self::MainRedSince => "main_red_since",
            Self::MainFailing => "main_failing",
            Self::LeftQueue(_) => "left_queue",
            Self::ChecksFail(_) => "checks_fail",
            Self::ChangesRequested => "changes_requested",
            Self::Conflict => "conflict",
            Self::Blocked(_) => "blocked",
        }
    }
}

/// Why the track is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    NotRead,
    /// As the journey says.
    NotSynced,
    NotLanded,
    Cut,
    /// Hidden from this token.
    Hidden,
    ReleaseNotKnown,
    /// Released; whether a commit reverted it later is not known.
    RevertNotKnown,
    /// Its CI on main was read and is not known: it can have expired, or
    /// its runs were not read whole.
    CiNotKnown,
    /// As the journey says: a force push dropped its commit from the
    /// default branch (#902).
    Rewritten,
}

impl Unknown {
    /// The `why`, as a fixed code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRead => journey::Why::NotRead.as_str(),
            Self::NotSynced => journey::Why::NotSynced.as_str(),
            Self::NotLanded => journey::Why::NotLanded.as_str(),
            Self::Cut => journey::Why::Cut.as_str(),
            Self::Hidden => "hidden",
            Self::ReleaseNotKnown => "release_not_known",
            Self::RevertNotKnown => "revert_not_known",
            Self::CiNotKnown => "ci_not_known",
            Self::Rewritten => journey::Why::Rewritten.as_str(),
        }
    }
}

/// How a change is followed (`docs/specs/follow.md`, section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Follow {
    /// Mine: followed by itself.
    Auto,
    Chosen,
    Muted,
}

/// The stored facts of a PR that its standing rests on, with no rule of
/// their own: each is read by the function that the views read it by.
pub struct Facts<'a> {
    pub summary: &'a PrSummary,
    pub detail: Option<&'a PrDetailView>,
    /// `None`: it did not land, or not read.
    pub landing: Option<&'a PrLanding>,
    /// When it merged, where no detail says so (the Shipped census).
    pub merged_at_ms: Option<i64>,
    pub now_ms: i64,
}

/// How old a fact may be before its standing is old: what the lists, the
/// landed views and, for a detail, a row that nobody has open allow.
pub const LIST_OLD_MS: i64 = 2 * crate::session::schedule::FOCUSED.as_millis() as i64;
pub const LANDED_OLD_MS: i64 = 2 * crate::alert::EVERY.as_millis() as i64;
pub const DETAIL_OLD_MS: i64 = 60 * 60 * 1000;
/// The releases read's limit (review of #923): a sync reads releases at
/// most every `TAGS_EVERY`, so a read that ended well can be that much
/// older than the landed read.
pub const RELEASES_OLD_MS: i64 = LANDED_OLD_MS + crate::landed::TAGS_EVERY.as_millis() as i64;
/// The limit of a followed issue's closing PRs (#900): the world sync
/// reads them again `events::FOLLOW_ISSUE_EVERY_MS` after their last
/// read, so a read is old after twice that, as a list's is after twice
/// its period.
pub const FIXES_OLD_MS: i64 = 2 * crate::events::FOLLOW_ISSUE_EVERY_MS;

/// The limit of a fact that stays true once read.
const NEVER_OLD: i64 = i64::MAX;

/// When the facts that an answer rests on were read, and how old each may be.
#[derive(Default)]
struct Ages(Vec<(Option<i64>, i64)>);

impl Ages {
    fn list(mut self, at: Option<i64>) -> Self {
        self.0.push((at, LIST_OLD_MS));
        self
    }
    fn detail(mut self, at: Option<i64>) -> Self {
        self.0.push((at, DETAIL_OLD_MS));
        self
    }
    fn landed(mut self, at: Option<i64>) -> Self {
        self.0.push((at, LANDED_OLD_MS));
        self
    }
    fn releases(mut self, at: Option<i64>) -> Self {
        self.0.push((at, RELEASES_OLD_MS));
        self
    }
    /// A fact that stays true once read.
    fn kept(mut self, at: i64) -> Self {
        self.0.push((Some(at), NEVER_OLD));
        self
    }
    /// The oldest read; `None`: one was not read.
    fn as_of_ms(&self) -> Option<i64> {
        (self.0.iter().map(|(at, _)| *at).collect::<Option<Vec<_>>>())?
            .into_iter()
            .min()
    }
    /// When the first read passes its limit; `None`: none was read.
    fn old_after_ms(&self) -> Option<i64> {
        (self.0.iter())
            .filter(|(_, limit)| *limit != NEVER_OLD)
            .filter_map(|(at, limit)| Some(at.as_ref()? + limit))
            .min()
    }
}

impl PrView {
    /// With its standing as of `now_ms`, from the facts read with it: the
    /// cache fills it in the read of the PR.
    pub fn with_standing(mut self, now_ms: i64) -> Self {
        self.standing = Some(of_view(&self, now_ms));
        self
    }
}

/// The standing of a stored PR (`docs/specs/follow.md`, section 1).
pub fn of_view(pr: &PrView, now_ms: i64) -> Standing {
    of(&Facts {
        summary: &pr.summary,
        detail: pr.detail.as_ref(),
        landing: pr.landing.as_ref(),
        merged_at_ms: None,
        now_ms,
    })
}

pub fn of(f: &Facts<'_>) -> Standing {
    let journey = journey::of(&journey::Input {
        created_at_ms: f.summary.created_at_ms,
        state: f.summary.state,
        author: f.summary.author_login.as_deref(),
        life: f.detail.and_then(|d| d.life.as_ref()),
        landing: f.landing,
        base: (f.summary.details.as_ref()).and_then(|d| d.base_ref.as_deref()),
        merged_at_ms: f.merged_at_ms,
        now_ms: f.now_ms,
    });
    let end = End::default();
    let (stage, track, ages, end) = match f.summary.state {
        PrState::Open => {
            let (stage, track, ages, since_ms, via) = open(f, &journey);
            let via = via.filter(|_| stage == Stage::Queue);
            (
                stage,
                track,
                ages,
                End {
                    since_ms,
                    via,
                    ..end
                },
            )
        }
        // Landed by a push, and closed: on as a merged one.
        PrState::Closed if journey::landed(PrState::Closed, f.landing) => {
            let at = (f.landing.and_then(|l| l.commits.first())).map(|tip| tip.landed_at_ms);
            merged(f.landing, f.now_ms, at, &journey)
        }
        PrState::Closed => {
            let since_ms = f.detail.and_then(|d| d.life.as_ref()?.closed_at_ms);
            // It can be opened again: its state is as old as its row.
            let ages = Ages::default().list(Some(f.summary.fetched_at_ms));
            (Stage::Closed, Track::On, ages, End { since_ms, ..end })
        }
        PrState::Merged => {
            let at = journey.stage(journey::Kind::Merged).at_ms;
            merged(f.landing, f.now_ms, at, &journey)
        }
    };
    standing(stage, track, &ages, end, f.now_ms)
}

/// The standing of a merged PR that only Landed knows (#897): no PR row,
/// so no detail and no review. Its landing says its CI on main, its
/// release, its reverts and its end, by `merged`'s rules; it ages as
/// any landing does (`old_ms` from the landing's read). Its merge time is
/// not known (no detail): `since_ms` is a release's, else none.
pub fn of_landing(landing: &PrLanding, now_ms: i64) -> Standing {
    let journey = journey::of(&journey::Input {
        // Not read: `merged` reads only the journey's merge, its CI on
        // the base and its reverts, none of which comes from it.
        created_at_ms: landing.commits.first().map_or(now_ms, |c| c.landed_at_ms),
        state: PrState::Merged,
        author: None,
        life: None,
        landing: Some(landing),
        base: None,
        merged_at_ms: None,
        now_ms,
    });
    let at = journey.stage(journey::Kind::Merged).at_ms;
    let (stage, track, ages, end) = merged(Some(landing), now_ms, at, &journey);
    standing(stage, track, &ages, end, now_ms)
}

/// A standing from its parts, as of `now_ms`.
fn standing(stage: Stage, track: Track, ages: &Ages, end: End, now_ms: i64) -> Standing {
    let mut s = Standing {
        stage,
        ci: end.ci,
        ci_unknown: end.ci_unknown.filter(|_| stage.has_main_ci()),
        since_ms: end.since_ms,
        as_of_ms: ages.as_of_ms(),
        old_ms: None,
        old_after_ms: ages.old_after_ms(),
        release: end.release,
        prerelease: end.prerelease,
        via: end.via,
        track,
    };
    s.old_ms = s.old_at(now_ms);
    s
}

/// What only some stages have.
struct End {
    ci: MainCi,
    ci_unknown: Option<CiUnknown>,
    since_ms: Option<i64>,
    release: Option<String>,
    prerelease: Option<Prerelease>,
    via: Option<Via>,
}

impl Default for End {
    fn default() -> Self {
        Self {
            ci: MainCi::NotKnown,
            // A change that did not merge has no reason: it is left out.
            ci_unknown: Some(CiUnknown::NotRead),
            since_ms: None,
            release: None,
            prerelease: None,
            via: None,
        }
    }
}

fn open(f: &Facts<'_>, j: &journey::Journey) -> (Stage, Track, Ages, Option<i64>, Option<Via>) {
    let s = f.summary;
    let row = s.details.as_ref();
    let head = row.and_then(|r| r.head_sha.as_deref());
    // The detail of this head: the facts of another are not this one's.
    let detail = (f.detail).filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head);
    // Auto-merge, as the newest read of this head saw it (#758, #928):
    // the list reads it too, so it ages with the list. Past the detail's
    // limit an on claims nothing (#900): the author can turn it off with
    // no push. An old off still counts, with its age, as other old facts
    // do (review of #923).
    let auto_read = merge::auto_merge(s, f.detail);
    let auto_at = auto_read.map(|(_, at)| at);
    let fresh = auto_at.is_some_and(|at| f.now_ms - at <= DETAIL_OLD_MS);
    let auto = match auto_read.map(|(auto, _)| auto) {
        Some(AutoMerge::On { .. }) if !fresh => AutoMerge::NotKnown,
        Some(auto) => auto,
        None => AutoMerge::NotKnown,
    };
    let auto_on = match auto {
        AutoMerge::On { enabled_at_ms } => Some(enabled_at_ms),
        AutoMerge::Off | AutoMerge::NotKnown => None,
    };
    let in_queue = j.in_queue_since_ms.flatten().filter(|_| detail.is_some());
    let stage = match () {
        _ if in_queue.is_some() => Stage::Queue,
        _ if auto_on.is_some() && !s.is_draft => Stage::Queue,
        _ if s.is_draft => Stage::Draft,
        _ => Stage::Review,
    };
    let via = match () {
        _ if in_queue.is_some() => Some(Via::MergeQueue),
        _ if auto_on.is_some() => Some(Via::AutoMerge),
        _ => None,
    };
    let since_ms = match stage {
        Stage::Queue => in_queue.or(auto_on.flatten()),
        Stage::Draft => drafted_at(s, f.detail),
        _ => match j.stage(journey::Kind::Ready) {
            journey::Stage {
                state: journey::State::Done,
                at_ms,
                ..
            } => *at_ms,
            journey::Stage {
                state: journey::State::None,
                ..
            } => Some(s.created_at_ms),
            _ => None,
        },
    };
    let detail_at = detail.map(|d| d.fetched_at_ms);
    // At `queue`, the stage and `via` come from the detail's queue entry
    // (#900), or from the read that saw auto-merge on (#928): every answer
    // rests on that read too, within the detail's limit.
    let list = || match (stage, via) {
        (Stage::Queue, Some(Via::AutoMerge)) => {
            Ages::default().list(Some(s.fetched_at_ms)).detail(auto_at)
        }
        (Stage::Queue, _) => Ages::default()
            .list(Some(s.fetched_at_ms))
            .detail(detail_at),
        _ => Ages::default().list(Some(s.fetched_at_ms)),
    };
    // Off: since when its own fact holds, where a stored fact says so.
    let off = |why, ages, since| (stage, Track::Off(why), ages, since, via);
    if let Some(left) = detail.and_then(|_| j.left_queue(true)) {
        return off(
            Off::LeftQueue(left.reason.clone()),
            list().detail(detail_at),
            Some(left.at_ms),
        );
    }
    if let Some(r) = row
        && !s.is_draft
        && let CiNow::Known(Some(CiState::Failure | CiState::Error)) = r.ci(f.now_ms)
    {
        // The count and its time come from a detail of this head that is
        // not old: an old one can count what failed hours ago.
        let counted = detail.filter(|d| f.now_ms - d.fetched_at_ms <= DETAIL_OLD_MS);
        let failed = counted.and_then(failing);
        let ages = list().list(Some(r.ci_at_ms));
        let ages = match failed {
            Some(_) => ages.detail(detail_at),
            None => ages,
        };
        return off(
            Off::ChecksFail(failed.map(|(n, _)| n)),
            ages,
            failed.and_then(|(_, at)| at),
        );
    }
    if let Some(r) = row
        && r.review_now() == ReviewNow::Decision(ReviewDecision::ChangesRequested)
    {
        return off(
            Off::ChangesRequested,
            list().list(Some(r.fetched_at_ms)),
            detail.and_then(|d| crate::next::changes_requested_ms(d, s)),
        );
    }
    let mergeable = merge::mergeable(s, f.detail);
    if let Some((Mergeable::Conflicting, at)) = mergeable {
        return off(Off::Conflict, list().list(Some(at)), None);
    }
    // Auto-merge is on, and GitHub holds it: a blocker that needs someone
    // to act. Checks that run or have not reported yet are its wait.
    // A draft's old detail can still say on: GitHub turns it off there.
    // GitHub's merge state and the blockers come from a detail of this
    // head that is not old: the list can say auto-merge is on while the
    // detail is hours old (#928), and its blockers can be gone. With no
    // such detail, whether GitHub holds it is not known.
    let judged = detail.filter(|d| f.now_ms - d.fetched_at_ms <= DETAIL_OLD_MS);
    let (verdict, blockers) = merge::of(s, judged);
    if let (Some(_), Some(r), false) = (auto_on, row, s.is_draft)
        && verdict == Verdict::Blocked
        && let Some(b) = blockers.iter().find(|b| holds(b))
    {
        let ages = list().list(Some(r.fetched_at_ms)).detail(detail_at);
        return off(Off::Blocked(b.clone()), ages, None);
    }
    let (Some(r), Some(_)) = (row, detail) else {
        return (
            stage,
            Track::Unknown(Unknown::NotRead),
            list(),
            since_ms,
            via,
        );
    };
    let unknown = |why, ages| (stage, Track::Unknown(why), ages, since_ms, via);
    // On the path: each of the facts above is known, and none holds. The
    // age is that of every fact it rests on.
    let ages = list().list(Some(r.fetched_at_ms)).detail(detail_at);
    match j.stage(journey::Kind::Queued).state {
        journey::State::Unknown(journey::Why::Cut) => return unknown(Unknown::Cut, ages),
        journey::State::Unknown(_) => return unknown(Unknown::NotRead, ages),
        _ => {}
    }
    let ci_known = matches!(r.ci(f.now_ms), CiNow::Known(_)) || s.is_draft;
    // GitHub's `UNKNOWN` is no answer: it still checks for conflicts.
    let Some((Mergeable::Mergeable, mergeable_at)) = mergeable else {
        return unknown(Unknown::NotRead, ages);
    };
    if !ci_known || matches!(r.review_now(), ReviewNow::Unknown) {
        return unknown(Unknown::NotRead, ages);
    }
    // Whether auto-merge is on, and with it on, whether GitHub holds it.
    let merge_known = match auto_on {
        // GitHub turns auto-merge off for a draft.
        _ if s.is_draft => true,
        _ if auto.not_known() => false,
        // Blocked with no reason gic can read is not known: the rules or
        // the checks can be hidden from this token, or not read whole.
        Some(_) => match verdict {
            Verdict::Ready | Verdict::InQueue(_) => true,
            Verdict::Blocked => !blockers.contains(&Blocker::Unexplained),
            Verdict::Unknown | Verdict::NotRead => false,
        },
        None => true,
    };
    if !merge_known {
        return unknown(Unknown::NotRead, ages);
    }
    let ages = ages.list(Some(mergeable_at));
    let ages = match s.is_draft {
        true => ages,
        false => ages.list(Some(r.ci_at_ms)),
    };
    (stage, Track::On, ages, since_ms, via)
}

/// Whether `of` reads the detail's checks or threads (#962). Only an
/// open PR's standing reads them, from a detail of its head: the count
/// of failing checks while the row's CI failed (`failing`), and GitHub's
/// merge verdict while auto-merge is on (`merge::of`). Where this is
/// false, `of` gives the same standing with a detail that holds no check
/// and no thread, and a read of many standings can leave them out
/// (`:next`'s issue rows). It reads neither itself, so it says the same
/// of such a detail. It may say true where `of` reads neither (an old
/// detail, a draft), never the other way: the tests ask it of each case.
pub fn reads_checks(f: &Facts<'_>) -> bool {
    let s = f.summary;
    let row = s.details.as_ref();
    let head = row.and_then(|r| r.head_sha.as_deref());
    let of_head = |d: &&PrDetailView| d.head_sha.is_some() && d.head_sha.as_deref() == head;
    if s.state != PrState::Open || f.detail.filter(of_head).is_none() {
        return false;
    }
    let failed = row.is_some_and(|r| {
        matches!(
            r.ci(f.now_ms),
            CiNow::Known(Some(CiState::Failure | CiState::Error))
        )
    });
    let auto_on = matches!(
        merge::auto_merge(s, f.detail),
        Some((AutoMerge::On { .. }, _))
    );
    failed || auto_on
}

/// A blocker that holds an auto-merge until someone acts: not a check
/// that runs or has not reported yet, here or in a layer below, which
/// auto-merge waits for, and not GitHub's "blocked" with no reason gic can
/// read (not known).
fn holds(b: &Blocker) -> bool {
    !matches!(
        b,
        Blocker::RequiredChecksPending(_)
            | Blocker::RequiredChecksMissing(_)
            | Blocker::LayerBelow {
                why: merge::LayerWhy::ChecksPending,
                ..
            }
            | Blocker::Unexplained
    )
}

/// When it last became a draft: opened as one, or turned back. `None`: the
/// detail's events are not read, or cut.
fn drafted_at(s: &PrSummary, detail: Option<&PrDetailView>) -> Option<i64> {
    let facts = detail?.life.as_ref()?.journey.as_ref()?;
    if facts.items_total > facts.items.len() as u64 {
        return None;
    }
    let back = (facts.items.iter())
        .filter(|i| i.kind == crate::life::ItemKind::Draft)
        .map(|i| i.at_ms)
        .max();
    // Opened as a draft: no "ready" came before the first event of it.
    let opened = (facts.items.iter())
        .find(|i| {
            matches!(
                i.kind,
                crate::life::ItemKind::Ready | crate::life::ItemKind::Draft
            )
        })
        .is_none_or(|i| i.kind == crate::life::ItemKind::Ready);
    back.or(opened.then_some(s.created_at_ms))
}

/// How many checks of the head fail, the newest run of each, and when the
/// first of them ended (`None`: one has no end time). `None`: not all of
/// them are stored, or none fails.
fn failing(d: &PrDetailView) -> Option<(u64, Option<i64>)> {
    if d.checks.len() as u64 != d.checks_total {
        return None;
    }
    let (newest, _) = checks::newest(&d.checks, d.events_known);
    let failed: Vec<_> = (newest.iter())
        .filter(|c| checks::outcome(c) == Outcome::Failed)
        .collect();
    let first = (failed.iter())
        .map(|c| c.completed_at_ms)
        .collect::<Option<Vec<_>>>()
        .and_then(|at| at.into_iter().min());
    (!failed.is_empty()).then_some((failed.len() as u64, first))
}

/// A PR that `journey::landed`, at `merged_at` (`None`: not known).
fn merged(
    landing: Option<&PrLanding>,
    now_ms: i64,
    merged_at: Option<i64>,
    j: &journey::Journey,
) -> (Stage, Track, Ages, End) {
    let end = End {
        since_ms: merged_at,
        ..End::default()
    };
    let read = landing.and_then(|l| l.read_ms);
    let ages = || Ages::default().landed(read);
    let unknown = |why, ages| (Stage::MainCi, Track::Unknown(why), ages, End::default());
    let Some(landing) = landing else {
        return unknown(Unknown::NotRead, Ages::default().landed(None));
    };
    use journey::State;
    let Some(tip) = landing.commits.first() else {
        let why = match j.stage(journey::Kind::CiOnBase).state {
            State::NotOnDefaultBranch => {
                // A merge does not move: what says so cannot go old.
                let ages = Ages::default().landed(read);
                return (Stage::MergedElsewhere, Track::On, ages, end);
            }
            // A release holds it, as the host said (#42): its CI on main
            // and a later revert are not read.
            _ if let Some(f) = (landing.first_release.as_ref())
                .filter(|_| j.release.is_some() || j.prerelease.is_some()) =>
            {
                let ages = Ages::default();
                let (stage, ages, since_ms) = match &j.release {
                    // It keeps the commits it holds: never old.
                    Some(_) => {
                        let at = j.stage(journey::Kind::Release).at_ms;
                        (Stage::Released, ages.kept(f.read_at_ms), at)
                    }
                    None => {
                        let at = j.prerelease.as_ref().and_then(|p| p.at_ms);
                        (Stage::Prereleased, ages.releases(Some(f.read_at_ms)), at)
                    }
                };
                let only = (j.release.as_ref())
                    .filter(|(_, pre)| *pre)
                    .map(|(name, _)| Prerelease {
                        name: name.clone(),
                        at_ms: since_ms,
                        only: true,
                    });
                let end = End {
                    since_ms,
                    release: j.release.as_ref().map(|(name, _)| name.clone()),
                    prerelease: only.or_else(|| j.prerelease.clone()),
                    ..End::default()
                };
                return (stage, Track::Unknown(Unknown::RevertNotKnown), ages, end);
            }
            State::Unknown(journey::Why::NotSynced) => Unknown::NotSynced,
            State::Unknown(journey::Why::NotLanded) => Unknown::NotLanded,
            _ => Unknown::NotRead,
        };
        return unknown(why, ages());
    };
    // Landed commits that no landed sync read whole: an old copy's.
    if read.is_none() {
        return unknown(Unknown::NotSynced, ages());
    }
    // The branch lost its commit (#902): its CI and its release are of a
    // commit the branch no longer holds. Never off, never "not released".
    if tip.rewritten {
        return unknown(Unknown::Rewritten, ages());
    }
    let now = match tip.ci_at(now_ms) {
        // "No run" alone is not settled: another app's check can exist, or
        // run still. Only GitHub's rollup says that there is none.
        Ci::NoRuns if landing.rollup != Rollup::NoChecks => Ci::Unknown,
        ci => ci,
    };
    let ci = match now {
        Ci::Pass => MainCi::Passed,
        Ci::Fail => MainCi::Failed,
        Ci::NoRuns => MainCi::NoChecks,
        Ci::Running | Ci::Waiting | Ci::Pending | Ci::Cancelled | Ci::Unknown => MainCi::NotKnown,
    };
    let ci_unknown = match now {
        Ci::Pass | Ci::Fail | Ci::NoRuns => None,
        Ci::Cancelled => Some(CiUnknown::Cancelled),
        Ci::Running | Ci::Waiting | Ci::Pending => Some(CiUnknown::NotSettled),
        // `ci_at`: "no runs" past the repo's CI history (NEX-75).
        Ci::Unknown if tip.ci == Ci::NoRuns && tip.ci_at(now_ms) == Ci::Unknown => {
            Some(CiUnknown::Expired)
        }
        Ci::Unknown => Some(CiUnknown::NotRead),
    };
    // Its first release of any kind, and its first stable one (#904):
    // each by the same rules of placement and reverts.
    let placement = tip.placement();
    let stable = tip.stable_placement();
    // A release is known, and at most what came after is not.
    let named = |placement: &Placement, release: &Release| match (placement, release) {
        (
            Placement::Release(Release::Tag { .. }) | Placement::RevertNotKnown,
            Release::Tag { name, prerelease },
        ) => Some((name.clone(), *prerelease)),
        _ => None,
    };
    // A prerelease that came before every stable one.
    let prerelease = tip.first_prerelease().map(|(name, at_ms)| Prerelease {
        name: name.to_owned(),
        at_ms,
        only: tip.only_prereleases(),
    });
    // In a repo that has only ever published prereleases, the prerelease
    // is its release (#904): released, marked (pre) (#949). The journey
    // ends there too (#945).
    let only = prerelease.as_ref().filter(|p| p.only);
    let release = (named(&stable, &tip.stable_release()).map(|(name, _)| name))
        .or_else(|| only.map(|p| p.name.clone()));
    let settled = !(now.not_finished() || now == Ci::Unknown);
    let stage = match (&placement, &release, &prerelease) {
        (_, Some(_), _) => Stage::Released,
        (_, None, Some(_)) => Stage::Prereleased,
        (Placement::Release(Release::NoReleases), _, _) if settled => Stage::Landed,
        _ if settled => Stage::Unreleased,
        _ => Stage::MainCi,
    };
    let end = End {
        // Not settled, `ci` is not known by its own rule.
        ci,
        ci_unknown,
        since_ms: match stage {
            Stage::Released => match only {
                Some(p) => p.at_ms,
                None => tip.stable_after_ms().map(|after| tip.landed_at_ms + after),
            },
            Stage::Prereleased => prerelease.as_ref().and_then(|p| p.at_ms),
            _ => merged_at,
        },
        release,
        prerelease,
        via: None,
    };
    // A release of either kind came: what fails on main after it is no
    // off, and a revert after it leaves the change in it.
    let shipped = end.release.is_some() || end.prerelease.is_some();
    let in_release = |p: &Placement| {
        matches!(
            p,
            Placement::Reverted | Placement::Release(Release::Tag { .. })
        )
    };
    let track = match () {
        _ if (in_release(&placement) || in_release(&stable)) && j.reverted_by.is_some() => {
            let by = match j.reverted_by.as_ref().map(|(_, pr)| *pr) {
                Some(PrLink::Pr(n)) => Some(n),
                _ => None,
            };
            Track::Off(Off::Reverted(by))
        }
        // Its own failure stays `ci: failed`; a red that is no longer
        // current does not keep it off (#905, #907, review of the
        // #905/#907 plan).
        // With no failed check read by name (rule 120), a later commit
        // cannot be seen to clear it.
        _ if now == Ci::Fail && !shipped && (lapsed(tip, now_ms) || tip.names_not_read()) => {
            Track::Unknown(Unknown::CiNotKnown)
        }
        _ if now == Ci::Fail && !shipped && !green_again(tip) => {
            Track::Off(match tip.turned_main_red(now_ms) {
                true => Off::MainRedSince,
                false => Off::MainFailing,
            })
        }
        // An end, and whether a commit reverted it later is not known.
        _ if (shipped || stage == Stage::Landed)
            && (placement == Placement::RevertNotKnown
                || stable == Placement::RevertNotKnown
                || j.reverted_by_unknown) =>
        {
            Track::Unknown(Unknown::RevertNotKnown)
        }
        // A revert is known, and what came of it is not. With a stable
        // release known, what a prerelease before it holds is no question.
        _ if stable.unknown().is_some()
            || (end.release.is_none() && placement.unknown().is_some()) =>
        {
            Track::Unknown(Unknown::ReleaseNotKnown)
        }
        _ if now == Ci::Unknown && !shipped => Track::Unknown(match landing.rollup {
            Rollup::NotRead => Unknown::NotRead,
            _ => Unknown::CiNotKnown,
        }),
        _ => Track::On,
    };
    // "Not released" and "makes no releases" rest on the releases read
    // too, which can fail while the landed sync ends well (#900). A
    // release that is not known claims neither.
    let claims_release = matches!(stage, Stage::Unreleased | Stage::Landed)
        && matches!(
            placement,
            Placement::Release(Release::NotYet | Release::NoReleases)
        );
    let ages = || match claims_release {
        true => ages().releases(landing.releases_read_ms),
        false => ages(),
    };
    let since_ms = match &track {
        // Red here: since it landed, as the words say.
        Track::Off(Off::MainRedSince) => Some(tip.landed_at_ms),
        // The landing of the commit that reverts it, of the one it names.
        Track::Off(Off::Reverted(_)) => (landing.commits.iter())
            .find(|c| matches!(c.reverted_by, RevertLink::Commit { .. }))
            .and_then(|c| c.reverted_at_ms),
        // The end of its first failing run, as `checks_fail` counts
        //. A check outside Actions that failed too has no stored
        // time, and could be the first.
        Track::Off(Off::MainFailing) if tip.failed_checks.is_empty() => {
            tip.timing_at(now_ms).failed_at_ms
        }
        Track::Off(_) => None,
        _ => end.since_ms,
    };
    (stage, track, ages(), End { since_ms, ..end })
}

/// Each workflow that failed on it passed on a later commit.
fn green_again(tip: &LandedRow) -> bool {
    !tip.red.is_empty()
        && tip
            .red
            .iter()
            .all(|w| w.green_again.is_some() && !w.still_red)
}

/// Each workflow or check that failed on it passed on a later commit or
/// is no longer current, and one is no longer current: stale (#907) or
/// not named by a newer rollup (#905). Where main stands is not known.
fn lapsed(tip: &LandedRow, now_ms: i64) -> bool {
    tip.red.iter().any(|w| w.lapsed(now_ms))
        && (tip.red.iter()).all(|w| w.green_again.is_some() || w.lapsed(now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::demo::world::{self, Time};
    use crate::life::{Item, ItemKind};

    const NOW: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;

    /// A PR of the demo's world, read a minute ago: real facts of each
    /// kind, which a case changes one at a time.
    fn view(number: u64) -> PrView {
        world::pr_view(Time::live(NOW - MIN), number)
    }

    /// `super::of_view`, which also asks `reads_checks` of each case
    /// (#962): where it says no, a detail with no check and no thread
    /// gives the same standing, and it says no of that detail too.
    fn of_view(pr: &PrView, now_ms: i64) -> Standing {
        let s = super::of_view(pr, now_ms);
        let read = Facts {
            merged_at_ms: None,
            summary: &pr.summary,
            detail: pr.detail.as_ref(),
            landing: pr.landing.as_ref(),
            now_ms,
        };
        if let Some(d) = pr.detail.as_ref()
            && !reads_checks(&read)
        {
            let mut bare = d.clone();
            (bare.checks, bare.threads) = (Vec::new(), Vec::new());
            bare.thread_commits.clear();
            let bare = Facts {
                detail: Some(&bare),
                ..read
            };
            assert!(!reads_checks(&bare), "it reads no check itself");
            assert_eq!(of(&bare), s, "the same with no check or thread");
        }
        s
    }

    fn says(v: &PrView) -> (Stage, String, MainCi) {
        let s = of_view(v, NOW);
        let track = match &s.track {
            Track::On => "on".to_owned(),
            Track::Off(Off::ChecksFail(n)) => match n {
                Some(n) => format!("off checks_fail {n}"),
                None => "off checks_fail ?".to_owned(),
            },
            Track::Off(Off::Reverted(Some(n))) => format!("off reverted #{n}"),
            Track::Off(Off::Blocked(b)) => format!("off blocked {}", b.code()),
            Track::Off(why) => format!("off {}", why.as_str()),
            Track::Unknown(why) => format!("unknown {}", why.as_str()),
        };
        (s.stage, track, s.ci)
    }

    fn tip(v: &mut PrView) -> &mut LandedRow {
        &mut v.landing.as_mut().unwrap().commits[0]
    }

    fn row(v: &mut PrView) -> &mut crate::cache::PrDetailsView {
        v.summary.details.as_mut().unwrap()
    }

    fn facts(v: &mut PrView) -> &mut merge::MergeFacts {
        v.detail.as_mut().unwrap().merge.as_mut().unwrap()
    }

    /// Auto-merge on since an hour, and CI of the head green (#758).
    fn auto_on(v: &mut PrView, state: &str) {
        row(v).ci_state = Some(CiState::Success);
        facts(v).auto_merge = AutoMerge::On {
            enabled_at_ms: Some(NOW - HOUR),
        };
        facts(v).state = Some(state.into());
    }

    fn items(v: &mut PrView) -> &mut Vec<Item> {
        let life = v.detail.as_mut().unwrap().life.as_mut().unwrap();
        &mut life.journey.as_mut().unwrap().items
    }

    /// NEX-449: only the first stage has another word than its code, and
    /// the code stays: it is in every JSON record.
    #[test]
    fn the_first_stage_reads_pr_and_its_code_stays() {
        assert_eq!(Stage::Review.as_str(), "review");
        assert_eq!(stage_word("review"), "PR");
        assert_eq!(stage_word("main_ci"), "main_ci");
        assert_eq!(stage_word("released"), "released");
    }

    /// Each stage and each reason, as `docs/specs/follow.md` section 1 says,
    /// from the stored facts; each case changes the facts of a PR of the
    /// demo's world.
    #[test]
    fn each_stage_and_reason_comes_from_its_fact() {
        use MainCi::{Failed, NoChecks, NotKnown, Passed};
        type Case = (
            &'static str,
            u64,
            fn(&mut PrView),
            Stage,
            &'static str,
            MainCi,
        );
        let cases: Vec<Case> = vec![
            // Open.
            (
                "checks fail",
                4812,
                |_| {},
                Stage::Review,
                "off checks_fail 1",
                NotKnown,
            ),
            (
                "checks error",
                4812,
                |v| row(v).ci_state = Some(CiState::Error),
                Stage::Review,
                "off checks_fail 1",
                NotKnown,
            ),
            (
                "the count of another head",
                4812,
                |v| row(v).head_sha = Some("f".repeat(40)),
                Stage::Review,
                "off checks_fail ?",
                NotKnown,
            ),
            (
                "the count of a cut list",
                4812,
                |v| v.detail.as_mut().unwrap().checks_total += 1,
                Stage::Review,
                "off checks_fail ?",
                NotKnown,
            ),
            (
                "review not read",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    (row(v).review_known, row(v).opinions) = (false, None);
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "queue events cut",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    let life = v.detail.as_mut().unwrap().life.as_mut().unwrap();
                    life.journey.as_mut().unwrap().items_total = 99;
                },
                Stage::Review,
                "unknown cut",
                NotKnown,
            ),
            (
                "a draft in the queue",
                4812,
                |v| {
                    v.summary.is_draft = true;
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                },
                Stage::Queue,
                "on",
                NotKnown,
            ),
            (
                "in the queue, by a detail of another head",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                    row(v).head_sha = Some("f".repeat(40));
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "it left the queue, by a detail of another head",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                    let reason = Some("CI_FAILED".into());
                    items(v).push(Item {
                        kind: ItemKind::Unqueued { reason },
                        at_ms: NOW - MIN,
                    });
                    row(v).head_sha = Some("f".repeat(40));
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "on its path",
                4812,
                |v| row(v).ci_state = Some(CiState::Success),
                Stage::Review,
                "on",
                NotKnown,
            ),
            (
                "a draft's checks are not its path",
                4812,
                |v| v.summary.is_draft = true,
                Stage::Draft,
                "on",
                NotKnown,
            ),
            (
                "changes requested",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).review_decision = Some(ReviewDecision::ChangesRequested);
                },
                Stage::Review,
                "off changes_requested",
                NotKnown,
            ),
            (
                "conflicts",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).mergeable = Some((Mergeable::Conflicting, NOW - MIN));
                },
                Stage::Review,
                "off conflict",
                NotKnown,
            ),
            (
                "mergeable not read",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).mergeable = None;
                    v.detail.as_mut().unwrap().merge = None;
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "GitHub still checks for conflicts",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).mergeable = Some((Mergeable::Unknown, NOW - MIN));
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "the count of an old detail",
                4812,
                |v| v.detail.as_mut().unwrap().fetched_at_ms = NOW - 2 * HOUR,
                Stage::Review,
                "off checks_fail ?",
                NotKnown,
            ),
            (
                "CI not read",
                4812,
                |v| row(v).ci_known = false,
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "no detail of this head",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).head_sha = Some("f".repeat(40));
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "in the queue",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                },
                Stage::Queue,
                "on",
                NotKnown,
            ),
            (
                "it left the queue",
                4812,
                |v| {
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                    let reason = Some("CI_FAILED".into());
                    items(v).push(Item {
                        kind: ItemKind::Unqueued { reason },
                        at_ms: NOW - MIN,
                    });
                },
                Stage::Review,
                "off left_queue",
                NotKnown,
            ),
            // Auto-merge (#758).
            (
                "auto-merge on, GitHub would merge it",
                4812,
                |v| auto_on(v, "CLEAN"),
                Stage::Queue,
                "on",
                NotKnown,
            ),
            (
                "auto-merge on, behind its base",
                4812,
                |v| auto_on(v, "BEHIND"),
                Stage::Queue,
                "off blocked behind_base",
                NotKnown,
            ),
            (
                "auto-merge on, a review required",
                4812,
                |v| {
                    auto_on(v, "BLOCKED");
                    for c in &mut v.detail.as_mut().unwrap().checks {
                        c.conclusion = Some("SUCCESS".into());
                    }
                    row(v).review_decision = Some(ReviewDecision::ReviewRequired);
                },
                Stage::Queue,
                "off blocked review_required",
                NotKnown,
            ),
            (
                "auto-merge on, its checks run",
                4812,
                |v| {
                    auto_on(v, "BLOCKED");
                    row(v).review_decision = Some(ReviewDecision::Approved);
                    v.detail.as_mut().unwrap().threads.clear();
                    v.detail.as_mut().unwrap().threads_total = 0;
                    for c in &mut v.detail.as_mut().unwrap().checks {
                        (c.status, c.conclusion) = (Some("IN_PROGRESS".into()), None);
                    }
                },
                Stage::Queue,
                "on",
                NotKnown,
            ),
            (
                "auto-merge on, its checks run, not all of them stored",
                4812,
                |v| {
                    auto_on(v, "BLOCKED");
                    row(v).review_decision = Some(ReviewDecision::Approved);
                    v.detail.as_mut().unwrap().threads.clear();
                    v.detail.as_mut().unwrap().threads_total = 0;
                    for c in &mut v.detail.as_mut().unwrap().checks {
                        (c.status, c.conclusion) = (Some("IN_PROGRESS".into()), None);
                    }
                    v.detail.as_mut().unwrap().checks_total += 1;
                },
                Stage::Queue,
                "unknown not_read",
                NotKnown,
            ),
            (
                "a draft, its old detail says auto-merge on",
                4812,
                |v| {
                    auto_on(v, "BEHIND");
                    v.summary.is_draft = true;
                },
                Stage::Draft,
                "on",
                NotKnown,
            ),
            (
                "auto-merge on, its checks fail",
                4812,
                |v| {
                    auto_on(v, "BLOCKED");
                    row(v).ci_state = Some(CiState::Failure);
                },
                Stage::Queue,
                "off checks_fail 1",
                NotKnown,
            ),
            (
                "auto-merge on, GitHub has not computed the merge state",
                4812,
                |v| auto_on(v, "UNKNOWN"),
                Stage::Queue,
                "unknown not_read",
                NotKnown,
            ),
            (
                "auto-merge on, by a detail of another head",
                4812,
                |v| {
                    auto_on(v, "BEHIND");
                    row(v).head_sha = Some("f".repeat(40));
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "auto-merge turned off",
                4812,
                |v| {
                    auto_on(v, "BEHIND");
                    facts(v).auto_merge = AutoMerge::Off;
                },
                Stage::Review,
                "on",
                NotKnown,
            ),
            (
                "auto-merge not known",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    facts(v).auto_merge = AutoMerge::NotKnown;
                },
                Stage::Review,
                "unknown not_read",
                NotKnown,
            ),
            (
                "a draft, auto-merge not known",
                4812,
                |v| {
                    v.summary.is_draft = true;
                    facts(v).auto_merge = AutoMerge::NotKnown;
                },
                Stage::Draft,
                "on",
                NotKnown,
            ),
            (
                "closed",
                4812,
                |v| v.summary.state = PrState::Closed,
                Stage::Closed,
                "on",
                NotKnown,
            ),
            // Merged.
            ("released", 9914, |_| {}, Stage::Released, "on", Passed),
            ("no releases", 316, |_| {}, Stage::Landed, "on", Passed),
            (
                "not released",
                9918,
                |_| {},
                Stage::Unreleased,
                "on",
                Passed,
            ),
            (
                "main red since it landed",
                4790,
                |_| {},
                Stage::Unreleased,
                "off main_red_since",
                Failed,
            ),
            (
                "main failing, red before it",
                4809,
                |_| {},
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "red with no green before",
                4790,
                |v| tip(v).red[0].last_green = None,
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "red here, passed later only on a re-run",
                4790,
                |v| {
                    let w = &mut tip(v).red[0];
                    (w.green_on_retry, w.still_red) = (Some("e".repeat(40)), false);
                },
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            // NEX-438: no newer run says it again yet.
            (
                "red here, its run is the newest",
                4790,
                |v| tip(v).red[0].still_red = false,
                Stage::Unreleased,
                "off main_red_since",
                Failed,
            ),
            // Review of #1004: a green run before it, and a landing in
            // between whose run was cancelled, runs or did not run; or the
            // branch was red by another workflow.
            (
                "red here, main before it not proven green",
                4790,
                |v| tip(v).red[0].green_before = false,
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "red here, and an older red beside it",
                4790,
                |v| {
                    let mut lint = tip(v).red[0].clone();
                    (lint.name, lint.red_since) = ("Lint".into(), Some("e".repeat(40)));
                    tip(v).red.push(lint);
                },
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "red here, and a red with no green run beside it",
                4790,
                |v| {
                    let mut lint = tip(v).red[0].clone();
                    (lint.name, lint.last_green) = ("Lint".into(), None);
                    tip(v).red.push(lint);
                },
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "failed, its red not read",
                4790,
                |v| tip(v).red.clear(),
                Stage::Unreleased,
                "off main_failing",
                Failed,
            ),
            (
                "no releases, CI runs",
                316,
                |v| tip(v).ci = Ci::Running,
                Stage::MainCi,
                "on",
                NotKnown,
            ),
            // #870: CI that waits has not finished either.
            (
                "no releases, CI waits",
                316,
                |v| tip(v).ci = Ci::Waiting,
                Stage::MainCi,
                "on",
                NotKnown,
            ),
            (
                "no run, history may be gone",
                9918,
                |v| {
                    tip(v).ci = Ci::NoRuns;
                    tip(v).retention = crate::ci::Retention::of(1);
                    tip(v).landed_at_ms = NOW - 3 * 24 * HOUR;
                },
                Stage::MainCi,
                "unknown ci_not_known",
                NotKnown,
            ),
            (
                "a released change, revert reverted",
                9914,
                |v| {
                    tip(v).revert = crate::landed::RevertState::RevertReverted;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::None,
                    };
                },
                Stage::Unreleased,
                "unknown release_not_known",
                Passed,
            ),
            (
                "revert not known, not released",
                9918,
                |v| {
                    tip(v).revert = crate::landed::RevertState::NotKnown;
                    tip(v).reverted_by = RevertLink::Unknown;
                },
                Stage::Unreleased,
                "unknown release_not_known",
                Passed,
            ),
            (
                "green again",
                4790,
                |v| {
                    for w in &mut tip(v).red {
                        (w.green_again, w.still_red) = (Some("e".repeat(40)), false);
                    }
                },
                Stage::Unreleased,
                "on",
                Failed,
            ),
            // #905 (review of the #905/#907 plan): its own failure stays
            // `failed`; a newer rollup does not name the check, so the
            // red is no longer current: not known, never on.
            (
                "red here, a newer rollup does not name it",
                4790,
                |v| tip(v).red[0].not_named_after = Some("e".repeat(40)),
                Stage::Unreleased,
                "unknown ci_not_known",
                Failed,
            ),
            // #907: its newest red is 8 days old, and a newer landing has
            // no run of it: stale.
            (
                "red here, stale",
                4790,
                |v| {
                    tip(v).red[0].last_run_ms = Some(NOW - 8 * 24 * HOUR);
                    tip(v).red[0].no_run_after = Some("e".repeat(40));
                },
                Stage::Unreleased,
                "unknown ci_not_known",
                Failed,
            ),
            (
                "a released change whose CI failed",
                9914,
                |v| tip(v).ci = Ci::Fail,
                Stage::Released,
                "on",
                Failed,
            ),
            (
                "CI runs",
                9918,
                |v| tip(v).ci = Ci::Running,
                Stage::MainCi,
                "on",
                NotKnown,
            ),
            (
                "CI not read",
                9918,
                |v| {
                    tip(v).ci = Ci::Unknown;
                    v.landing.as_mut().unwrap().rollup = Rollup::NotRead;
                },
                Stage::MainCi,
                "unknown not_read",
                NotKnown,
            ),
            (
                "CI not known",
                9918,
                |v| tip(v).ci = Ci::Unknown,
                Stage::MainCi,
                "unknown ci_not_known",
                NotKnown,
            ),
            (
                "cancelled",
                9918,
                |v| tip(v).ci = Ci::Cancelled,
                Stage::Unreleased,
                "on",
                NotKnown,
            ),
            (
                "no checks",
                9918,
                |v| {
                    tip(v).ci = Ci::NoRuns;
                    v.landing.as_mut().unwrap().rollup = Rollup::NoChecks;
                },
                Stage::Unreleased,
                "on",
                NoChecks,
            ),
            (
                "no run, rollup not read",
                9918,
                |v| {
                    tip(v).ci = Ci::NoRuns;
                    v.landing.as_mut().unwrap().rollup = Rollup::NotRead;
                },
                Stage::MainCi,
                "unknown not_read",
                NotKnown,
            ),
            (
                "no run, no releases, rollup not read",
                316,
                |v| {
                    tip(v).ci = Ci::NoRuns;
                    v.landing.as_mut().unwrap().rollup = Rollup::NotRead;
                },
                Stage::MainCi,
                "unknown not_read",
                NotKnown,
            ),
            (
                "no releases, revert not known",
                316,
                |v| {
                    tip(v).revert = crate::landed::RevertState::NotKnown;
                    tip(v).reverted_by = RevertLink::Unknown;
                },
                Stage::Landed,
                "unknown revert_not_known",
                Passed,
            ),
            (
                "landed commits that no sync read",
                9918,
                |v| {
                    let l = v.landing.as_mut().unwrap();
                    (l.synced, l.read_ms) = (false, None);
                },
                Stage::MainCi,
                "unknown not_synced",
                NotKnown,
            ),
            (
                "reverted",
                9918,
                |v| {
                    tip(v).revert = crate::landed::RevertState::Reverted;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::Pr(9930),
                    };
                },
                Stage::Unreleased,
                "off reverted #9930",
                Passed,
            ),
            (
                "reverted after its release",
                9914,
                |v| {
                    tip(v).revert = crate::landed::RevertState::AfterRelease;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::None,
                    };
                },
                Stage::Released,
                "off reverted",
                Passed,
            ),
            (
                "revert not known",
                9914,
                |v| {
                    tip(v).revert = crate::landed::RevertState::NotKnown;
                    tip(v).reverted_by = RevertLink::Unknown;
                },
                Stage::Released,
                "unknown revert_not_known",
                Passed,
            ),
            (
                "revert reverted",
                9918,
                |v| {
                    tip(v).revert = crate::landed::RevertState::RevertReverted;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::None,
                    };
                },
                Stage::Unreleased,
                "unknown release_not_known",
                Passed,
            ),
            (
                "release not placed",
                9918,
                |v| tip(v).release = Release::Unknown,
                Stage::Unreleased,
                "unknown release_not_known",
                Passed,
            ),
            (
                "not landed",
                9918,
                |v| v.landing.as_mut().unwrap().commits.clear(),
                Stage::MainCi,
                "unknown not_landed",
                NotKnown,
            ),
            (
                "not synced",
                9918,
                |v| {
                    let l = v.landing.as_mut().unwrap();
                    (l.commits, l.synced, l.read_ms) = (vec![], false, None);
                },
                Stage::MainCi,
                "unknown not_synced",
                NotKnown,
            ),
            (
                "merged into another branch",
                9918,
                |v| {
                    let l = v.landing.as_mut().unwrap();
                    l.commits.clear();
                    l.whole = Some((0, i64::MAX));
                    row(v).base_ref = Some("release-1".into());
                },
                Stage::MergedElsewhere,
                "on",
                NotKnown,
            ),
            (
                "no landing read",
                9918,
                |v| v.landing = None,
                Stage::MainCi,
                "unknown not_read",
                NotKnown,
            ),
        ];
        for (name, number, change, stage, track, ci) in cases {
            let mut v = view(number);
            change(&mut v);
            assert_eq!(says(&v), (stage, track.to_owned(), ci), "{name}");
        }
    }

    /// When it came to its stage, and how old the facts it rests on are:
    /// the oldest read of them; past its limit, old. Each fact alone.
    #[test]
    fn its_age_is_that_of_the_facts_it_rests_on() {
        type Case = (&'static str, u64, fn(&mut PrView), Option<i64>, bool);
        let a_min = NOW - MIN;
        let cases: Vec<Case> = vec![
            // On: every fact. The detail may be 1 hour old, a row 2 polls.
            (
                "all fresh",
                4812,
                |v| row(v).ci_state = Some(CiState::Success),
                Some(a_min),
                false,
            ),
            (
                "the detail 50 min",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    v.detail.as_mut().unwrap().fetched_at_ms = NOW - 50 * MIN;
                },
                Some(NOW - 50 * MIN),
                false,
            ),
            (
                "the detail 2 h",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    v.detail.as_mut().unwrap().fetched_at_ms = NOW - 2 * HOUR;
                },
                Some(NOW - 2 * HOUR),
                true,
            ),
            (
                "the row 10 min",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).fetched_at_ms = NOW - 10 * MIN;
                },
                Some(NOW - 10 * MIN),
                true,
            ),
            // Off: its own fact and the row, not the detail.
            (
                "checks fail, the detail 2 h",
                4812,
                |v| {
                    v.detail.as_mut().unwrap().fetched_at_ms = NOW - 2 * HOUR;
                },
                Some(a_min),
                false,
            ),
            (
                "checks fail, read 10 min ago",
                4812,
                |v| row(v).ci_at_ms = NOW - 10 * MIN,
                Some(NOW - 10 * MIN),
                true,
            ),
            (
                "checks fail, the detail 50 min",
                4812,
                |v| {
                    v.detail.as_mut().unwrap().fetched_at_ms = NOW - 50 * MIN;
                },
                Some(NOW - 50 * MIN),
                false,
            ),
            // On rests on the CI and the mergeable read too.
            (
                "on, CI read 10 min ago",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).ci_at_ms = NOW - 10 * MIN;
                },
                Some(NOW - 10 * MIN),
                true,
            ),
            (
                "on, mergeable read 10 min ago",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).mergeable = Some((Mergeable::Mergeable, NOW - 10 * MIN));
                },
                Some(NOW - 10 * MIN),
                true,
            ),
            (
                "closed, its row 10 min",
                4812,
                |v| {
                    v.summary.state = PrState::Closed;
                    v.summary.fetched_at_ms = NOW - 10 * MIN;
                },
                Some(NOW - 10 * MIN),
                true,
            ),
            // Merged: the landing's read.
            ("released", 9914, |_| {}, Some(a_min), false),
            (
                "released, read 1 h ago",
                9914,
                |v| v.landing.as_mut().unwrap().read_ms = Some(NOW - HOUR),
                Some(NOW - HOUR),
                true,
            ),
            (
                "released, never read",
                9914,
                |v| v.landing.as_mut().unwrap().read_ms = None,
                None,
                false,
            ),
        ];
        for (name, number, change, as_of, old) in cases {
            let mut v = view(number);
            change(&mut v);
            let s = of_view(&v, NOW);
            assert_eq!(
                (s.as_of_ms, s.old_ms.is_some()),
                (as_of, old),
                "{name}: {s:?}"
            );
        }
        // Since: the release's publish, else the merge.
        let mut v = view(9914);
        tip(&mut v).released_after_ms = Some(HOUR);
        let landed = tip(&mut v).landed_at_ms;
        assert_eq!(of_view(&v, NOW).since_ms, Some(landed + HOUR));
        let mut merged = view(9918);
        let life = merged.detail.as_mut().unwrap().life.as_mut().unwrap();
        life.merged_at_ms = Some(NOW - 2 * HOUR);
        assert_eq!(of_view(&merged, NOW).since_ms, Some(NOW - 2 * HOUR));
    }

    /// #900: at `queue`, the stage and `via` come from the detail of the
    /// head, so every answer there rests on its read. Auto-merge from a
    /// detail past its limit is not known: the author can turn it off
    /// with no push. Here a detail 3 days old said on, and the PR
    /// conflicts now.
    #[test]
    fn the_queue_rests_on_the_details_read() {
        let conflicts = |v: &mut PrView| {
            row(v).ci_state = Some(CiState::Success);
            row(v).mergeable = Some((Mergeable::Conflicting, NOW - MIN));
        };
        let mut v = view(4812);
        auto_on(&mut v, "CLEAN");
        conflicts(&mut v);
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 10 * MIN;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via, &s.track, s.as_of_ms),
            (
                Stage::Queue,
                Some(Via::AutoMerge),
                &Track::Off(Off::Conflict),
                Some(NOW - 10 * MIN)
            )
        );
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 72 * HOUR;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via, &s.track, s.old_ms),
            (Stage::Review, None, &Track::Off(Off::Conflict), None)
        );
        // In the merge queue by a detail 2 hours old: its age shows.
        let mut v = view(4812);
        conflicts(&mut v);
        items(&mut v).push(Item {
            kind: ItemKind::Queued,
            at_ms: NOW - 3 * HOUR,
        });
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 2 * HOUR;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via, &s.track, s.as_of_ms, s.old_ms),
            (
                Stage::Queue,
                Some(Via::MergeQueue),
                &Track::Off(Off::Conflict),
                Some(NOW - 2 * HOUR),
                Some(NOW - 2 * HOUR)
            )
        );
    }

    /// Review of #923: a detail past its limit that said auto-merge is
    /// off still counts, with its age, as other old facts do: details of
    /// followed PRs are read again rarely, and most would read "not
    /// known" an hour after their last open. One that said on claims
    /// nothing: not at `queue`, and auto-merge not known.
    #[test]
    fn an_old_detail_counts_off_but_not_on() {
        let mut v = view(4812);
        row(&mut v).ci_state = Some(CiState::Success);
        facts(&mut v).auto_merge = AutoMerge::Off;
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 10 * MIN;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, &s.track, s.old_ms),
            (Stage::Review, &Track::On, None)
        );
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 3 * HOUR;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, &s.track, s.old_ms),
            (Stage::Review, &Track::On, Some(NOW - 3 * HOUR))
        );
        auto_on(&mut v, "CLEAN");
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via, &s.track, s.old_ms),
            (
                Stage::Review,
                None,
                &Track::Unknown(Unknown::NotRead),
                Some(NOW - 3 * HOUR)
            )
        );
    }

    /// #928: the list reads auto-merge too, so it ages with the list. An
    /// on that a list read saw a minute ago keeps the PR at `queue` by
    /// auto-merge, also when the detail is past its limit. The newer read
    /// decides: a newer detail that says off wins over an older list read.
    #[test]
    fn an_on_the_list_read_keeps_the_queue_past_the_details_limit() {
        let mut v = view(4812);
        auto_on(&mut v, "CLEAN");
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 3 * HOUR;
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via),
            (Stage::Review, None),
            "the old detail alone"
        );
        let on = AutoMerge::On {
            enabled_at_ms: Some(NOW - HOUR),
        };
        row(&mut v).auto_merge = Some((on, NOW - MIN));
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.stage, s.via, s.since_ms),
            (Stage::Queue, Some(Via::AutoMerge), Some(NOW - HOUR))
        );
        // A newer detail decides, also when the list's on is fresh: the
        // list read two minutes ago, the detail one.
        row(&mut v).auto_merge = Some((on, NOW - 2 * MIN));
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - MIN;
        facts(&mut v).auto_merge = AutoMerge::Off;
        let s = of_view(&v, NOW);
        assert_eq!((s.stage, s.via), (Stage::Review, None), "a newer detail");
    }

    /// Review of #942: the list can say auto-merge is on while the detail
    /// of the head is hours old. Its blockers can be gone since: no
    /// `blocked` from them, and with no detail that is not old, whether
    /// GitHub holds the auto-merge is not known.
    #[test]
    fn an_old_details_blocker_does_not_hold_a_listed_auto_merge() {
        let mut v = view(4812);
        auto_on(&mut v, "BEHIND");
        let on = AutoMerge::On {
            enabled_at_ms: Some(NOW - HOUR),
        };
        row(&mut v).auto_merge = Some((on, NOW - MIN));
        assert_eq!(says(&v).1, "off blocked behind_base", "a detail not old");
        v.detail.as_mut().unwrap().fetched_at_ms = NOW - 3 * HOUR;
        let (stage, track, _) = says(&v);
        assert_eq!((stage, track.as_str()), (Stage::Queue, "unknown not_read"));
    }

    /// #900: "not released" and "this repo makes no releases" rest on
    /// the releases read, which can keep failing while the landed sync
    /// ends well. Its age is theirs; a release placed, or not known,
    /// claims neither.
    #[test]
    fn not_released_ages_with_the_releases_read() {
        let three_days = NOW - 72 * HOUR;
        for (number, stage, aged) in [
            (4790, Stage::Unreleased, true),
            (316, Stage::Landed, true),
            (9914, Stage::Released, false),
        ] {
            let mut v = view(number);
            if number == 4790 {
                for w in &mut tip(&mut v).red {
                    (w.green_again, w.still_red) = (Some("e".repeat(40)), false);
                }
            }
            v.landing.as_mut().unwrap().releases_read_ms = Some(three_days);
            let s = of_view(&v, NOW);
            assert_eq!(s.stage, stage, "#{number}");
            assert_eq!(
                (s.as_of_ms == Some(three_days), s.old_ms.is_some()),
                (aged, aged),
                "#{number}: {s:?}"
            );
            // Review of #923: a sync reads releases at most every 15
            // minutes, so a read that ended well is up to that much older
            // than the landed read: 28 minutes is not old; 40 minutes is.
            for (ago, old) in [(28 * MIN, false), (40 * MIN, true)] {
                v.landing.as_mut().unwrap().releases_read_ms = Some(NOW - ago);
                let s = of_view(&v, NOW);
                assert_eq!(s.old_ms.is_some(), aged && old, "#{number}, {ago}: {s:?}");
            }
        }
    }

    /// Auto-merge waits for checks; any other blocker holds it until
    /// someone acts (#758). In the queue by auto-merge, since it was
    /// turned on.
    #[test]
    fn auto_merge_waits_for_checks_and_is_held_by_the_rest() {
        let layer = Blocker::LayerBelow {
            position: 1,
            number: 2,
            why: merge::LayerWhy::ReviewRequired,
        };
        let names = || vec!["build".to_owned()];
        let all = [
            (Blocker::Draft, true),
            (Blocker::Conflicts, true),
            (Blocker::BehindBase, true),
            (Blocker::RequiredChecksFailing(names()), true),
            (Blocker::RequiredChecksMissing(names()), false),
            (Blocker::WorkflowsWaiting(1), true),
            (Blocker::RequiredChecksPending(names()), false),
            (Blocker::ChangesRequested, true),
            (Blocker::ReviewRequired(Some(1)), true),
            (Blocker::ThreadsUnresolved(1), true),
            (layer, true),
            (
                Blocker::LayerBelow {
                    position: 1,
                    number: 2,
                    why: merge::LayerWhy::ChecksPending,
                },
                false,
            ),
            (Blocker::Unexplained, false),
        ];
        for (b, held) in all {
            assert_eq!(holds(&b), held, "{}", b.code());
        }
        let mut v = view(4812);
        auto_on(&mut v, "CLEAN");
        let s = of_view(&v, NOW);
        assert_eq!(
            (s.since_ms, s.via),
            (Some(NOW - HOUR), Some(Via::AutoMerge))
        );
        // In the merge queue, and at no other stage, the other way.
        let mut v = view(4812);
        row(&mut v).ci_state = Some(CiState::Success);
        items(&mut v).push(Item {
            kind: ItemKind::Queued,
            at_ms: NOW - HOUR,
        });
        assert_eq!(of_view(&v, NOW).via, Some(Via::MergeQueue));
        let mut v = view(4812);
        auto_on(&mut v, "CLEAN");
        v.summary.is_draft = true;
        assert_eq!(of_view(&v, NOW).via, None, "a draft");
        assert_eq!(of_view(&view(9914), NOW).via, None, "released");
    }

    /// Off its path, the time is that of its off fact, where a stored fact
    /// says so; never the stage's start, which the words would misname.
    #[test]
    fn off_says_since_when_its_own_fact_holds() {
        type Case = (
            &'static str,
            u64,
            fn(&mut PrView),
            &'static str,
            fn(&PrView) -> Option<i64>,
        );
        let cases: Vec<Case> = vec![
            (
                "checks fail: the first failing check's end",
                4812,
                |v| {
                    for c in &mut v.detail.as_mut().unwrap().checks {
                        c.completed_at_ms = c.completed_at_ms.map(|_| NOW - 7 * MIN);
                    }
                },
                "checks_fail",
                |_| Some(NOW - 7 * MIN),
            ),
            (
                "checks fail, a failing check has no end time",
                4812,
                |v| {
                    for c in &mut v.detail.as_mut().unwrap().checks {
                        c.completed_at_ms = None;
                    }
                },
                "checks_fail",
                |_| None,
            ),
            (
                "checks fail, not counted",
                4812,
                |v| v.detail.as_mut().unwrap().checks_total += 1,
                "checks_fail",
                |_| None,
            ),
            (
                "left the queue: the removal",
                4812,
                |v| {
                    items(v).push(Item {
                        kind: ItemKind::Queued,
                        at_ms: NOW - HOUR,
                    });
                    items(v).push(Item {
                        kind: ItemKind::Unqueued { reason: None },
                        at_ms: NOW - 3 * MIN,
                    });
                },
                "left_queue",
                |_| Some(NOW - 3 * MIN),
            ),
            (
                "changes requested",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).review_decision = Some(ReviewDecision::ChangesRequested);
                },
                "changes_requested",
                |_| None,
            ),
            // The oldest request that stands; who was asked
            // again has the move.
            (
                "changes requested: the review",
                9935,
                |v| {
                    let d = v.detail.as_mut().unwrap();
                    let opinions = d.opinions.as_mut().unwrap();
                    let mut asked_again = opinions.reviews[0].clone();
                    asked_again.author_login = Some("again".into());
                    asked_again.submitted_at_ms = Some(NOW - 9 * HOUR);
                    opinions.reviews.push(asked_again);
                    opinions.total += 1;
                    d.requested_reviewers = vec!["Again".into()];
                    d.requested_total = 1;
                },
                "changes_requested",
                |_| Some(NOW - MIN - 3 * HOUR),
            ),
            (
                "changes requested: the PR moved since the detail",
                9935,
                |v| v.summary.updated_at_ms = NOW,
                "changes_requested",
                |_| None,
            ),
            (
                "conflicts",
                4812,
                |v| {
                    row(v).ci_state = Some(CiState::Success);
                    row(v).mergeable = Some((Mergeable::Conflicting, NOW - MIN));
                },
                "conflict",
                |_| None,
            ),
            (
                "main red since it landed: the landing",
                4790,
                |_| {},
                "main_red_since",
                |v| v.landing.as_ref().map(|l| l.commits[0].landed_at_ms),
            ),
            (
                "main failing: the first failing run's end",
                4809,
                |v| tip(v).timing.failed_at_ms = Some(NOW - 11 * MIN),
                "main_failing",
                |_| Some(NOW - 11 * MIN),
            ),
            (
                "main failing, run again: no time",
                4809,
                |v| {
                    tip(v).timing = crate::landed::CiTiming {
                        actions: crate::landed::Actions::ReRun,
                        ..Default::default()
                    };
                },
                "main_failing",
                |_| None,
            ),
            (
                "main failing, and a check outside Actions: it can be the first",
                4809,
                |v| {
                    tip(v).failed_checks = vec![crate::landed::FailedCheck {
                        name: "buildkite/main".into(),
                        failed: 1,
                    }];
                },
                "main_failing",
                |_| None,
            ),
            (
                "reverted after its release",
                9914,
                |v| {
                    tip(v).revert = crate::landed::RevertState::AfterRelease;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::Pr(9930),
                    };
                    tip(v).released_after_ms = Some(HOUR);
                },
                "reverted",
                |_| None,
            ),
            (
                "reverted: the landing of the commit that reverts it",
                9914,
                |v| {
                    tip(v).revert = crate::landed::RevertState::AfterRelease;
                    tip(v).reverted_by = RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: PrLink::Pr(9930),
                    };
                    tip(v).reverted_at_ms = Some(NOW - 9 * MIN);
                    tip(v).released_after_ms = Some(HOUR);
                },
                "reverted",
                |_| Some(NOW - 9 * MIN),
            ),
        ];
        for (name, number, change, why, since) in cases {
            let mut v = view(number);
            change(&mut v);
            let s = of_view(&v, NOW);
            let Track::Off(off) = &s.track else {
                panic!("{name}: {s:?}");
            };
            assert_eq!((off.as_str(), s.since_ms), (why, since(&v)), "{name}");
        }
    }

    /// Off needs a stored fact that holds; a fact not known, missing or
    /// old never gives `off`, `passed` or `no_checks` of its own (decision
    /// 2026-11-25). Each fact of each PR of the world in turn. An old fact
    /// keeps the last standing, with its age.
    #[test]
    fn nothing_unknown_is_off_and_old_keeps_the_last_standing() {
        type Change = (&'static str, fn(&mut PrView));
        let unknown: [Change; 10] = [
            ("no auto-merge read", |v| {
                for m in v.detail.iter_mut().flat_map(|d| d.merge.as_mut()) {
                    m.auto_merge = AutoMerge::NotKnown;
                }
            }),
            ("no row", |v| v.summary.details = None),
            ("no detail", |v| v.detail = None),
            ("no landing", |v| v.landing = None),
            ("no CI of the head", |v| {
                if let Some(r) = v.summary.details.as_mut() {
                    r.ci_known = false;
                }
            }),
            ("no review", |v| {
                if let Some(r) = v.summary.details.as_mut() {
                    (r.review_known, r.opinions) = (false, None);
                }
            }),
            ("no CI of main", |v| {
                if let Some(l) = v.landing.as_mut() {
                    l.rollup = Rollup::NotRead;
                    for c in &mut l.commits {
                        (c.ci, c.red) = (Ci::Unknown, vec![]);
                    }
                }
            }),
            ("no release", |v| {
                for c in v.landing.iter_mut().flat_map(|l| &mut l.commits) {
                    c.release = Release::Unknown;
                }
            }),
            ("no revert read", |v| {
                for c in v.landing.iter_mut().flat_map(|l| &mut l.commits) {
                    (c.revert, c.reverted_by) =
                        (crate::landed::RevertState::NotKnown, RevertLink::Unknown);
                }
            }),
            ("no landing read", |v| {
                if let Some(l) = v.landing.as_mut() {
                    (l.read_ms, l.synced) = (None, false);
                }
            }),
        ];
        // What each change leaves no fact for.
        let rests_on = |change: &str, why: &str| match change {
            "no row" => ["checks_fail", "changes_requested", "conflict"].contains(&why),
            "no detail" => ["left_queue", "blocked"].contains(&why),
            "no auto-merge read" => why == "blocked",
            "no landing" | "no CI of main" => {
                ["main_red_since", "main_failing", "reverted"].contains(&why)
                    && (change == "no landing" || why != "reverted")
            }
            "no CI of the head" => why == "checks_fail",
            "no review" => why == "changes_requested",
            "no revert read" => why == "reverted",
            _ => false,
        };
        // What on needs each change to leave: then it is not on. CI on
        // main is no fact of a released change's path.
        let on_needs = |change: &str, v: &PrView, fresh: &Standing| match v.summary.state {
            PrState::Open => match change {
                "no row" | "no detail" | "no review" => true,
                "no auto-merge read" => !v.summary.is_draft,
                "no CI of the head" => !v.summary.is_draft,
                _ => false,
            },
            PrState::Merged => match change {
                "no landing" | "no release" | "no revert read" | "no landing read" => true,
                "no CI of main" => fresh.stage != Stage::Released,
                _ => false,
            },
            PrState::Closed => false,
        };
        for number in [4812, 4815, 1204, 9918, 9914, 316, 4790, 4809, 4772] {
            let fresh = of_view(&view(number), NOW);
            for (name, change) in &unknown {
                let mut v = view(number);
                change(&mut v);
                let s = of_view(&v, NOW);
                if let Track::Off(why) = &s.track {
                    assert!(!rests_on(name, why.as_str()), "#{number}, {name}: {s:?}");
                }
                if on_needs(name, &v, &fresh) {
                    assert_ne!(s.track, Track::On, "#{number}, {name}: {s:?}");
                    assert!(
                        !s.stage.ended() || s.stage == fresh.stage,
                        "#{number}, {name}: an end of an unknown: {s:?}"
                    );
                }
                let tip = v.landing.as_ref().and_then(|l| l.commits.first());
                if s.ci == MainCi::Passed {
                    assert_eq!(
                        tip.map(|t| t.ci_at(NOW)),
                        Some(Ci::Pass),
                        "#{number}, {name}"
                    );
                }
                if s.ci == MainCi::NoChecks {
                    let rollup = v.landing.as_ref().map(|l| l.rollup);
                    assert_eq!(rollup, Some(Rollup::NoChecks), "#{number}, {name}");
                }
            }
            // Every fact read two hours ago: the same answer, marked old.
            let mut v = view(number);
            v.summary.fetched_at_ms -= 2 * HOUR;
            if let Some(r) = v.summary.details.as_mut() {
                (r.fetched_at_ms, r.ci_at_ms) = (r.fetched_at_ms - 2 * HOUR, r.ci_at_ms - 2 * HOUR);
                if let Some((m, at)) = r.mergeable.as_mut() {
                    let _ = m;
                    *at -= 2 * HOUR;
                }
            }
            if let Some(d) = v.detail.as_mut() {
                d.fetched_at_ms -= 2 * HOUR;
            }
            if let Some(l) = v.landing.as_mut() {
                l.read_ms = l.read_ms.map(|at| at - 2 * HOUR);
                l.releases_read_ms = l.releases_read_ms.map(|at| at - 2 * HOUR);
            }
            let old = of_view(&v, NOW);
            // #900: auto-merge on from a detail past its limit is not
            // known: not at `queue` by it, and never on. An old off still
            // counts (review of #923): the general case below.
            let auto_on = v.summary.state == PrState::Open
                && (v.detail.as_ref())
                    .and_then(|d| d.merge.as_ref())
                    .is_some_and(|m| matches!(m.auto_merge, AutoMerge::On { .. }));
            if auto_on && fresh.track == Track::On {
                let stage = match fresh.via {
                    Some(Via::AutoMerge) => Stage::Review,
                    _ => fresh.stage,
                };
                assert_eq!(
                    (old.stage, &old.track),
                    (stage, &Track::Unknown(Unknown::NotRead)),
                    "#{number}"
                );
                continue;
            }
            // The same why; a count from a detail past its limit goes.
            let why = |s: &Standing| match &s.track {
                Track::On => "on",
                Track::Off(why) => why.as_str(),
                Track::Unknown(why) => why.as_str(),
            };
            assert_eq!(
                (old.stage, why(&old)),
                (fresh.stage, why(&fresh)),
                "#{number}"
            );
            assert_eq!(old.old_ms, old.as_of_ms, "#{number}");
            assert!(
                old.old_ms.is_some_and(|at| at < NOW - HOUR),
                "#{number}: {old:?}"
            );
            assert_eq!(fresh.old_ms, None, "#{number}");
            // #899: asked later with no new read, a standing is as old as
            // a read then says: one rule, at read or at draw.
            for later in [NOW + MIN, NOW + 20 * MIN, NOW + 2 * HOUR, NOW + 72 * HOUR] {
                assert_eq!(
                    fresh.old_at(later),
                    of_view(&view(number), later).old_ms,
                    "#{number}, {}m later",
                    (later - NOW) / MIN
                );
            }
        }
    }

    /// The ends are the spec's.
    #[test]
    fn a_path_ends_at_three_stages() {
        let ends: Vec<_> = Stage::ALL.into_iter().filter(|s| s.ended()).collect();
        assert_eq!(
            ends,
            [
                Stage::Landed,
                Stage::Released,
                Stage::Closed,
                Stage::MergedElsewhere
            ]
        );
    }

    /// A closed PR that a push landed stands as if GitHub had merged it
    /// then, off track too, and the log tells its close, then its way on
    /// main. With no landing it is at its end.
    #[test]
    fn a_closed_pr_that_landed_stands_as_a_merged_one() {
        use crate::follow_log::{Kind, facts};
        let kinds = |v: &PrView, s: &Standing| -> Vec<Kind> {
            let found = facts(&v.summary, v.detail.as_ref(), v.landing.as_ref(), s, NOW);
            found.iter().map(|f| f.kind).collect()
        };
        for number in [9918, 9914, 316, 4790, 4809, 4772] {
            let mut v = view(number);
            let at = tip(&mut v).landed_at_ms;
            let life = v.detail.as_mut().unwrap().life.as_mut().unwrap();
            (life.merged_at_ms, life.closed_at_ms) = (Some(at), Some(at));
            let merged = of_view(&v, NOW);
            let mut told = kinds(&v, &merged);
            v.summary.state = PrState::Closed;
            (v.detail.as_mut().unwrap().life.as_mut().unwrap()).merged_at_ms = None;
            let s = of_view(&v, NOW);
            assert_eq!(s, merged, "#{number}");
            let merge = told.iter().position(|k| *k == Kind::Merged).unwrap();
            told[merge] = Kind::Closed;
            told.sort();
            assert_eq!(kinds(&v, &s), told, "#{number}");
            v.landing.as_mut().unwrap().commits.clear();
            assert_eq!(of_view(&v, NOW).stage, Stage::Closed, "#{number}");
        }
    }

    /// GitHub also removes a PR from the merge queue when the queue merges
    /// it, with the reason `merged` (zed-industries/zed#66919,
    /// 2026-12-11): the change log takes that for no `left_queue` (the
    /// Follow soak, NEX-438). A removal for another reason, or with none,
    /// is one, also on a PR that merged later.
    #[test]
    fn a_merge_by_the_queue_is_no_left_queue_in_the_log() {
        use crate::follow_log::{Kind, facts};
        let left = |reasons: &[Option<&str>]| {
            let mut v = view(4812);
            for (i, reason) in (0i64..).zip(reasons) {
                let at = NOW - HOUR + 2 * i * MIN;
                items(&mut v).push(Item {
                    kind: ItemKind::Queued,
                    at_ms: at,
                });
                items(&mut v).push(Item {
                    kind: ItemKind::Unqueued {
                        reason: reason.map(Into::into),
                    },
                    at_ms: at + MIN,
                });
            }
            let s = of_view(&v, NOW);
            let found = facts(&v.summary, v.detail.as_ref(), v.landing.as_ref(), &s, NOW);
            let of = |kind| found.iter().filter(|f| f.kind == kind).count();
            (of(Kind::Queued), of(Kind::LeftQueue))
        };
        assert_eq!(left(&[Some("merged")]), (1, 0));
        assert_eq!(left(&[Some("MERGED")]), (1, 0));
        assert_eq!(left(&[Some("failed_checks"), Some("merged")]), (2, 1));
        assert_eq!(left(&[None]), (1, 1));
    }

    /// The codes are the spec's: a view, the JSON and the log share them.
    #[test]
    fn the_codes_are_those_of_the_spec() {
        assert_eq!(
            Stage::ALL.map(Stage::as_str),
            [
                "draft",
                "review",
                "queue",
                "main_ci",
                "unreleased",
                "prereleased",
                "landed",
                "released",
                "closed",
                "merged_elsewhere"
            ]
        );
        assert_eq!(
            MainCi::ALL.map(MainCi::as_str),
            ["passed", "failed", "no_checks", "not_known"]
        );
        let off = [
            Off::Reverted(None),
            Off::MainRedSince,
            Off::MainFailing,
            Off::LeftQueue(None),
            Off::ChecksFail(Some(1)),
            Off::ChangesRequested,
            Off::Conflict,
            Off::Blocked(Blocker::Unexplained),
        ];
        assert_eq!(
            off.map(|why| why.as_str()),
            [
                "reverted",
                "main_red_since",
                "main_failing",
                "left_queue",
                "checks_fail",
                "changes_requested",
                "conflict",
                "blocked"
            ]
        );
        let unknown = [
            Unknown::NotRead,
            Unknown::NotSynced,
            Unknown::NotLanded,
            Unknown::Cut,
            Unknown::Hidden,
            Unknown::ReleaseNotKnown,
            Unknown::RevertNotKnown,
            Unknown::CiNotKnown,
        ];
        assert_eq!(
            unknown.map(Unknown::as_str),
            [
                "not_read",
                "not_synced",
                "not_landed",
                "cut",
                "hidden",
                "release_not_known",
                "revert_not_known",
                "ci_not_known"
            ]
        );
    }

    /// #900, #907 (review of the #905/#907 plan): why CI on main is not
    /// known, once the change merged into the default branch: `None`
    /// when `ci` is known; left out before (the record checks that).
    #[test]
    fn ci_unknown_says_why_ci_on_main_is_not_known() {
        let why = |f: fn(&mut PrView)| {
            let mut v = view(9918);
            f(&mut v);
            let s = of_view(&v, NOW);
            (s.ci, s.ci_unknown)
        };
        use MainCi::{NotKnown, Passed};
        assert_eq!(why(|_| {}), (Passed, None));
        assert_eq!(
            why(|v| tip(v).ci = Ci::Cancelled),
            (NotKnown, Some(CiUnknown::Cancelled))
        );
        assert_eq!(
            why(|v| tip(v).ci = Ci::Running),
            (NotKnown, Some(CiUnknown::NotSettled))
        );
        assert_eq!(
            why(|v| tip(v).ci = Ci::Unknown),
            (NotKnown, Some(CiUnknown::NotRead))
        );
        assert_eq!(
            why(|v| {
                tip(v).ci = Ci::NoRuns;
                tip(v).landed_at_ms = NOW - 500 * 24 * HOUR;
            }),
            (NotKnown, Some(CiUnknown::Expired))
        );
        assert_eq!(
            why(|v| v.landing = None),
            (NotKnown, Some(CiUnknown::NotRead))
        );
        // Open: no main CI yet, no reason.
        let s = of_view(&view(4812), NOW);
        assert_eq!((s.stage.has_main_ci(), s.ci_unknown), (false, None));
    }
}
