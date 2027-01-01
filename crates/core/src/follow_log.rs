//! The event log of what is followed (NEX-438, ADR 0036,
//! `docs/specs/follow.md`, section 3). A pass after each sync reads the
//! facts of each followed change from the cache and stores the ones no
//! pass found before: those are its events. Facts come from stored reads
//! only: a failed, partial or held fetch changes no fact, so it makes no
//! event. A fact that is not known makes none either.

use crate::cache::{PrDetailView, PrSummary};
use crate::landed::{PrLanding, RevertLink};
use crate::life::ItemKind;
use crate::standing::{MainCi, Off, Standing, Track};
use gic_proto::{CiState, PrState, ReviewDecision};

/// What happened to a change. The codes are the schema's (`change_events`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Opened,
    Ready,
    Approved,
    ChangesRequested,
    ChecksFailed,
    ChecksPassed,
    Queued,
    LeftQueue,
    Merged,
    Closed,
    MainPassed,
    MainFailed,
    Reverted,
    /// A prerelease holds it (#904): a stop on the way. Not alerted by
    /// default: only a stable release arrives (`Released`), or, in a repo
    /// that has only ever published prereleases, its prerelease (#949).
    Prereleased,
    Released,
}

impl Kind {
    pub const ALL: [Self; 15] = [
        Self::Opened,
        Self::Ready,
        Self::Approved,
        Self::ChangesRequested,
        Self::ChecksFailed,
        Self::ChecksPassed,
        Self::Queued,
        Self::LeftQueue,
        Self::Merged,
        Self::Closed,
        Self::MainPassed,
        Self::MainFailed,
        Self::Reverted,
        Self::Prereleased,
        Self::Released,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Ready => "ready",
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::ChecksFailed => "checks_failed",
            Self::ChecksPassed => "checks_passed",
            Self::Queued => "queued",
            Self::LeftQueue => "left_queue",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::MainPassed => "main_passed",
            Self::MainFailed => "main_failed",
            Self::Reverted => "reverted",
            Self::Prereleased => "prereleased",
            Self::Released => "released",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == text)
    }
}

/// One fact of a change: its kind and what it is about (the head oid, the
/// revert or tip oid, the tag, the host's event time, or the kind itself
/// for what happens once: a merge, a close), with the host's time when it
/// gave one. IDs, oids and tag names: never a title.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fact {
    pub kind: Kind,
    pub subject: String,
    pub host_ms: Option<i64>,
}

impl Fact {
    fn new(kind: Kind, subject: impl Into<String>, host_ms: Option<i64>) -> Option<Self> {
        let subject = subject.into();
        (!subject.is_empty()).then_some(Self {
            kind,
            subject,
            host_ms,
        })
    }
}

/// GitHub's review decision for a PR: the whole PR's, not a head's. The
/// log stores an event when it changes (`cache::write::follow_pass`), so
/// a push to an approved PR is no new approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approved,
    ChangesRequested,
    /// GitHub gives none (no review is required, or none is given yet).
    Neither,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::Neither => "neither",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Approved, Self::ChangesRequested, Self::Neither]
            .into_iter()
            .find(|d| d.as_str() == text)
    }

    /// The event when the decision becomes this one.
    pub fn kind(self) -> Option<Kind> {
        match self {
            Self::Approved => Some(Kind::Approved),
            Self::ChangesRequested => Some(Kind::ChangesRequested),
            Self::Neither => None,
        }
    }
}

/// A PR's review decision as stored, also after its end. `None`: not known.
pub fn decision(summary: &PrSummary) -> Option<Decision> {
    match summary.details.as_ref()?.review_now() {
        crate::review::ReviewNow::Decision(ReviewDecision::Approved) => Some(Decision::Approved),
        crate::review::ReviewNow::Decision(ReviewDecision::ChangesRequested) => {
            Some(Decision::ChangesRequested)
        }
        crate::review::ReviewNow::Decision(ReviewDecision::ReviewRequired)
        | crate::review::ReviewNow::NoDecision(_) => Some(Decision::Neither),
        crate::review::ReviewNow::Unknown => None,
    }
}

/// The facts of a stored PR, by the rules its standing reads (`standing::of`
/// gives `standing` from the same facts): CI on main, a revert and a
/// release are the standing's own, so one rule says them. In kind order.
/// The review decision is not one: see [`decision`].
pub fn facts(
    summary: &PrSummary,
    detail: Option<&PrDetailView>,
    landing: Option<&PrLanding>,
    standing: &Standing,
    now_ms: i64,
) -> Vec<Fact> {
    let mut out: Vec<Fact> = Vec::new();
    let mut add = |f: Option<Fact>| out.extend(f);
    add(Fact::new(
        Kind::Opened,
        summary.created_at_ms.to_string(),
        Some(summary.created_at_ms),
    ));
    let row = summary.details.as_ref();
    let head = row.and_then(|r| r.head_sha.clone()).unwrap_or_default();
    let life = detail.and_then(|d| d.life.as_ref());
    if let Some(items) = life.and_then(|l| l.journey.as_ref()).map(|j| &j.items) {
        for item in items {
            let kind = match item.kind {
                ItemKind::Ready => Kind::Ready,
                ItemKind::Queued => Kind::Queued,
                ItemKind::Unqueued { .. } if item.kind.is_left_queue() => Kind::LeftQueue,
                // The queue merged it: `merged` says so.
                ItemKind::Unqueued { .. } | ItemKind::Draft | ItemKind::Dismissed { .. } => {
                    continue;
                }
            };
            add(Fact::new(kind, item.at_ms.to_string(), Some(item.at_ms)));
        }
    }
    if summary.state == PrState::Open
        && !summary.is_draft
        && let Some(r) = row
    {
        match r.ci(now_ms) {
            crate::ci::CiNow::Known(Some(CiState::Failure | CiState::Error)) => {
                add(Fact::new(Kind::ChecksFailed, head.clone(), None));
            }
            crate::ci::CiNow::Known(Some(CiState::Success)) => {
                add(Fact::new(Kind::ChecksPassed, head.clone(), None));
            }
            _ => {}
        }
    }
    // A PR merges once: one subject. Only with the host's time: a state
    // read (#661) knows the end and not when, and a later detail read
    // would date it; the log waits for that read, and a merge from before
    // the log began is then no news.
    let tip = landing.and_then(|l| l.commits.first());
    match summary.state {
        PrState::Merged => {
            let at = (life.and_then(|l| l.merged_at_ms)).or_else(|| tip.map(|t| t.landed_at_ms));
            if let Some(at) = at {
                add(Fact::new(Kind::Merged, Kind::Merged.as_str(), Some(at)));
            }
        }
        PrState::Closed => {
            if let Some(at) = life.and_then(|l| l.closed_at_ms) {
                add(Fact::new(Kind::Closed, Kind::Closed.as_str(), Some(at)));
            }
        }
        PrState::Open => {}
    }
    // What the standing says of main, a revert and a release.
    if let Some(tip) = tip {
        match standing.ci {
            MainCi::Passed => add(Fact::new(Kind::MainPassed, tip.oid.clone(), None)),
            MainCi::Failed => add(Fact::new(Kind::MainFailed, tip.oid.clone(), None)),
            MainCi::NoChecks | MainCi::NotKnown => {}
        }
        if let Track::Off(Off::Reverted(_)) = &standing.track
            && let RevertLink::Commit { oid, .. } = &tip.reverted_by
        {
            add(Fact::new(Kind::Reverted, oid.clone(), None));
        }
        // Its first prerelease, also once a stable release holds it: the
        // stop it made on the way (#904). In a repo of prereleases only it
        // is no stop: it is the release, told as `released` (#949).
        let only = (standing.prerelease.as_ref()).filter(|p| p.only);
        if let Some(p) = &standing.prerelease
            && !p.only
        {
            add(Fact::new(Kind::Prereleased, p.name.clone(), p.at_ms));
        }
        // Only a stable release arrives, or the prerelease of a repo that
        // publishes only prereleases.
        if let Some(tag) = &standing.release {
            let at = match only {
                Some(p) => p.at_ms,
                None => tip.stable_after_ms().map(|after| tip.landed_at_ms + after),
            };
            add(Fact::new(Kind::Released, tag.clone(), at));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A standing as the log keeps it: its stage, track and why, its releases
/// with the (pre) mark (#949), and the review decision the log last knew
/// (`None`: not known yet). `landing_known`: gic has read how it landed, so
/// a later fact of main is a change and not a first look
/// ([`Found::is_first_look`]).
pub fn standing_json(s: &Standing, decision: Option<Decision>, landing_known: bool) -> String {
    let (track, why) = match &s.track {
        Track::On => ("on", None),
        Track::Off(why) => ("off", Some(why.as_str())),
        Track::Unknown(why) => ("unknown", Some(why.as_str())),
    };
    serde_json::json!({
        "stage": s.stage.as_str(),
        "track": track,
        "why": why,
        "ci": s.ci.as_str(),
        "release": s.release,
        "prerelease": s.prerelease.as_ref().map(|p| &p.name),
        "only_prereleases": s.prerelease.as_ref().is_some_and(|p| p.only),
        "review": decision.map(Decision::as_str),
        "landing_known": landing_known,
    })
    .to_string()
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pass {
    /// Events stored that are news: not silent.
    pub events: u64,
    /// Facts stored silent: a first pass of a change (its baseline), or a
    /// host time before its log began.
    pub silent: u64,
}

/// The decision a stored [`standing_json`] holds. `None`: none known, or
/// no JSON.
pub fn stored_decision(json: Option<&str>) -> Option<Decision> {
    let v: serde_json::Value = serde_json::from_str(json?).ok()?;
    Decision::parse(v.get("review")?.as_str()?)
}

/// Whether gic had read how the change landed at a stored
/// [`standing_json`]. `true` too where it does not say: stored before
/// 2026-12-11.
pub fn stored_landing_known(json: Option<&str>) -> bool {
    let known = |text: &str| {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        v.get("landing_known")?.as_bool()
    };
    json.and_then(known).unwrap_or(true)
}

/// Whether CI on main was not known at a stored [`standing_json`]. `false`
/// where it does not say.
pub fn stored_ci_unknown(json: Option<&str>) -> bool {
    let ci = |text: &str| {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        Some(v.get("ci")?.as_str()? == MainCi::NotKnown.as_str())
    };
    json.and_then(ci).unwrap_or(false)
}

/// When a change landed, and when what main says of it came to be, by the
/// host's times. `None`: not stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Landing {
    pub landed_at_ms: i64,
    /// When the Actions runs of its commit ended.
    pub ci_ended_ms: Option<i64>,
    /// When the commit that reverts it landed.
    pub reverted_at_ms: Option<i64>,
}

impl Landing {
    pub fn of(landing: &PrLanding, now_ms: i64) -> Option<Self> {
        let tip = landing.commits.first()?;
        Some(Self {
            landed_at_ms: tip.landed_at_ms,
            ci_ended_ms: tip.timing_at(now_ms).ended_at_ms,
            reverted_at_ms: tip.reverted_at_ms,
        })
    }
}

/// What one read found of a followed change for the log: its facts and
/// review decision, of the PR they are about (the change itself, or an
/// issue's fix), with its standing.
#[derive(Debug, Clone)]
pub struct Found {
    pub pr: gic_proto::PrId,
    pub facts: Vec<Fact>,
    pub decision: Option<Decision>,
    /// The PR is open. A decision after the end is no news: the log keeps
    /// it in the standing, with no event.
    pub open: bool,
    pub standing: Standing,
    /// `None`: how it landed is not read, or it did not land.
    pub landing: Option<Landing>,
}

impl Found {
    /// Whether `fact` is old, though the log sees it now for the first
    /// time. CI on main and a revert carry no host time of their own, so a
    /// change followed after its merge would tell them as news once its
    /// repo is read (the Follow soak, 2026-12-11). It is old when the change
    /// landed before its log began, and
    /// - how it landed was not read at the pass before (`landing_new`), and
    ///   nothing dates the fact later; or
    /// - CI on main was not known at the pass before (`ci_was_unknown`),
    ///   and its Actions runs ended before the log began: gic read late
    ///   what had ended (the second soak, 2026-12-19: jj-vcs/jj#10924's CI
    ///   ended 19 minutes before the follow).
    pub fn is_first_look(
        &self,
        fact: &Fact,
        began_ms: i64,
        landing_new: bool,
        ci_was_unknown: bool,
    ) -> bool {
        let Some(l) = self.landing.filter(|l| l.landed_at_ms < began_ms) else {
            return false;
        };
        let before = |at: Option<i64>| at.is_none_or(|at| at < began_ms);
        match fact.kind {
            Kind::MainPassed | Kind::MainFailed if landing_new => before(l.ci_ended_ms),
            Kind::MainPassed | Kind::MainFailed => {
                ci_was_unknown && l.ci_ended_ms.is_some_and(|at| at < began_ms)
            }
            Kind::Reverted => landing_new && before(l.reverted_at_ms),
            _ => false,
        }
    }
}

/// How far back a read with no cursor goes (`gic next --following`,
/// review of the plan): the news of the last 24 hours.
pub const NEWS_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// One event of the log that can alert (`cache::write::take_log_news`):
/// never a silent one. Whether it does is `alert::of_log`'s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    /// The followed change.
    pub change: crate::follows::Key,
    /// The PR it is about: the change, or an issue's fix.
    pub pr: gic_proto::PrId,
    pub kind: Kind,
}

/// One event of the log, as a reader gets it: news only, never a silent
/// one.
#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    /// Its place in the log, never reused while the log lives.
    pub seq: i64,
    /// The followed change.
    pub change: crate::follows::Key,
    /// The PR it is about: the change, or an issue's fix.
    pub pr: gic_proto::PrId,
    /// That PR's repo, `owner/name` as stored (host text). `None`: the
    /// repo is not stored.
    pub repo: Option<String>,
    pub kind: Kind,
    pub subject: String,
    pub host_ms: Option<i64>,
    pub seen_ms: i64,
    /// The change's last standing as the log keeps it (`standing_json`).
    /// `None`: none stored.
    pub standing: Option<StoredStanding>,
    /// When a pass last found the change with that standing: the standing
    /// is as old as that (review of the plan).
    pub standing_read_ms: i64,
    /// The last pass found it followed; `false`: unfollowed or muted
    /// since, or past the read cap.
    pub followed: bool,
}

/// A standing as the log stores it ([`standing_json`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct StoredStanding {
    pub stage: String,
    pub track: String,
    pub why: Option<String>,
    pub ci: String,
    pub release: Option<String>,
    /// The first prerelease that holds it (#904). `None`: none, or stored
    /// before #904.
    #[serde(default)]
    pub prerelease: Option<String>,
    /// The repo has only ever published prereleases: a `released` stage
    /// is that prerelease, released, marked (pre) (#949). `false`: not so,
    /// or stored before #949 (no `released` standing was a prerelease
    /// then).
    #[serde(default)]
    pub only_prereleases: bool,
    pub review: Option<String>,
}

/// A page of the log for a reader.
#[derive(Debug, Clone, PartialEq)]
pub struct LogPage {
    /// The log's ID (`meta.change_log_id`), part of a cursor. `None`: no
    /// pass has run in this cache, so there is no log yet.
    pub log_id: Option<String>,
    pub rows: Vec<Logged>,
    /// More news after the last row.
    pub more: bool,
    /// The sequence the next page starts after: the last row's, or the
    /// newest event's (silent ones too) when no more news matches.
    pub next: i64,
    /// The highest sequence the prune removed: a cursor below it may miss
    /// events.
    pub gone: i64,
    /// When the last pass ended. `None`: no pass has run.
    pub passed_ms: Option<i64>,
}
