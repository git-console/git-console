//! PR versions (NEX-233): a PR's commits grouped by push, with the
//! review given on each version and the CI of its head.
//!
//! Founder decisions (2026-10-24): each push is a version; its commits
//! sit under it. Only push facts set a boundary: a force push from the
//! PR's timeline (`before` → `after`), a push or force push stored from
//! the repo's activity for a branch in the base repo (only inside the
//! window the event store holds whole), and the PR's head. Review
//! commits, CI and commit dates are markers, never boundaries.
//!
//! A version gets a number only when its commits are known exactly: a
//! force push (it sets the whole branch), a push whose `before` is
//! known, or the opened state when the store reaches back past the PR's
//! creation. The state a first force push replaced is v1 too (founder,
//! from the live check on ratatui#1997): a fork's normal pushes leave no
//! trace, so the numbers count the states that push facts name. Other
//! listed commits form unnumbered groups ("after v3 · 7 commits · push
//! boundaries not known"). A version whose commits GitHub no longer
//! lists says so ("replaced by a force push"), and one whose commit
//! GitHub collected says that ("collected after a force push"); neither
//! is ever "no change".
//!
//! `derive` is a pure function; the cache read calls it, off the UI loop.

use std::collections::HashMap;
use std::ops::Range;

use super::CommitList;

/// Timeline events of the kinds gic asks for, per read (one page).
pub const TIMELINE_PAGE: u64 = 100;

/// Reviews per read: the newest 100.
pub const REVIEW_PAGE: u64 = 100;

/// GitHub's CI rollup of a commit (`statusCheckRollup.state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CiState {
    Success,
    Failure,
    Pending,
    Error,
    Expected,
}

impl CiState {
    /// GitHub's word. A word gic does not know is `None`: not known.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "SUCCESS" => Self::Success,
            "FAILURE" => Self::Failure,
            "PENDING" => Self::Pending,
            "ERROR" => Self::Error,
            "EXPECTED" => Self::Expected,
            _ => return None,
        })
    }

    /// GitHub's word, as stored.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "SUCCESS",
            Self::Failure => "FAILURE",
            Self::Pending => "PENDING",
            Self::Error => "ERROR",
            Self::Expected => "EXPECTED",
        }
    }

    /// The word the records print.
    pub fn word(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Pending => "pending",
            Self::Error => "error",
            Self::Expected => "expected",
        }
    }
}

/// What the commit list read tells about one commit besides its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFacts {
    /// `None`: GitHub has no rollup for it (no CI known).
    pub ci: Option<CiState>,
    pub parent_count: u64,
    /// `None`: a root commit.
    pub first_parent: Option<String>,
}

/// A timeline event kind gic reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    HeadForcePush,
    BaseChange,
    BaseForcePush,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HeadForcePush => "head_force_push",
            Self::BaseChange => "base_change",
            Self::BaseForcePush => "base_force_push",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "head_force_push" => Self::HeadForcePush,
            "base_change" => Self::BaseChange,
            "base_force_push" => Self::BaseForcePush,
            _ => return None,
        })
    }
}

/// One event of the PR's timeline. Oids and CI only for force pushes;
/// `None`: GitHub gave none (collected after a force push). Branch names
/// only for a base change (NEX-401); `None`: not known (stored before
/// gic read them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEvent {
    /// GitHub's node ID.
    pub id: String,
    pub kind: EventKind,
    pub at_ms: i64,
    /// Host text.
    pub actor: Option<String>,
    pub before: Option<String>,
    /// Host text.
    pub before_headline: Option<String>,
    pub before_ci: Option<CiState>,
    pub after: Option<String>,
    pub after_ci: Option<CiState>,
    /// The base branch before and after a base change (GitHub's
    /// `previousRefName`, `currentRefName`). Host text.
    pub from_ref: Option<String>,
    pub to_ref: Option<String>,
    /// A base change GitHub made itself when the old base branch merged
    /// (`AutomaticBaseChangeSucceededEvent`, NEX-428); `false` for one
    /// made by hand (`BaseRefChangedEvent`) and for every other kind.
    pub automatic: bool,
}

/// A submitted review's state. Drafts (`PENDING`) are not given yet and
/// are left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

impl ReviewState {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "APPROVED" => Self::Approved,
            "CHANGES_REQUESTED" => Self::ChangesRequested,
            "COMMENTED" => Self::Commented,
            "DISMISSED" => Self::Dismissed,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "APPROVED",
            Self::ChangesRequested => "CHANGES_REQUESTED",
            Self::Commented => "COMMENTED",
            Self::Dismissed => "DISMISSED",
        }
    }

    /// The word the records print.
    pub fn word(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::Commented => "commented",
            Self::Dismissed => "dismissed",
        }
    }
}

/// One review of the PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: String,
    /// Host text; `None`: GitHub gave no account. A deleted account is
    /// GitHub's `ghost` user (NEX-237).
    pub author: Option<String>,
    pub state: ReviewState,
    pub submitted_at_ms: Option<i64>,
    /// The commit it was given on; `None`: GitHub collected it.
    pub commit: Option<String>,
}

/// What the first page of the commit list read tells about versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub base_oid: String,
    /// The base branch's name at the read (`baseRefName`), host text
    /// (NEX-427). `None`: not known (GitHub gave none, or the read was
    /// stored before gic asked).
    pub base_ref: Option<String>,
    /// When the PR was opened.
    pub opened_at_ms: i64,
    /// Oldest first.
    pub events: Vec<TimelineEvent>,
    /// Events GitHub listed, and its count. Fewer listed: cut.
    pub events_listed: u64,
    pub events_total: u64,
    /// Oldest first, drafts left out.
    pub reviews: Vec<Review>,
    /// Reviews GitHub listed (drafts too), and its count.
    pub reviews_listed: u64,
    pub reviews_total: u64,
}

impl Facts {
    pub fn force_pushes(&self) -> usize {
        self.events
            .iter()
            .filter(|e| e.kind == EventKind::HeadForcePush)
            .count()
    }
}

/// A push to the PR's branch from the repo's activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushKind {
    Push,
    ForcePush,
    Created,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchPush {
    pub at_ms: i64,
    pub kind: PushKind,
    /// `None`: a new branch (all zeros).
    pub before: Option<String>,
    pub after: String,
    /// Host text.
    pub actor: Option<String>,
}

/// The pushes stored for the PR's branch (a branch in the base repo),
/// oldest first, all from `covered_from_ms` on: the event store holds
/// every event from then until `covered_to_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchEvents {
    pub covered_from_ms: i64,
    /// The last good sync of the repo's events: the store is whole only
    /// up to then.
    pub covered_to_ms: i64,
    pub pushes: Vec<BranchPush>,
}

/// My latest review of the PR, as the PR's detail stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MyReview {
    NotKnown,
    NoReview,
    At { oid: String, at_ms: i64 },
}

/// How a version came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The PR was opened with it.
    Opened,
    Push,
    ForcePush,
    /// Not known: an unnumbered group, or the state a first force push
    /// replaced.
    NotKnown,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Push => "push",
            Self::ForcePush => "force_push",
            Self::NotKnown => "not_known",
        }
    }
}

/// A version's commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Commits {
    /// Positions in the commit list.
    Listed(Range<usize>),
    /// GitHub no longer lists them: a force push replaced them.
    NotListed,
    /// GitHub collected its head commit after a force push.
    Collected,
}

/// One version, or an unnumbered group of commits whose push
/// boundaries are not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// `None`: an unnumbered group.
    pub number: Option<u32>,
    /// An unnumbered group: the number of the last version before it.
    pub after: Option<u32>,
    pub how: How,
    /// Its head commit; `None`: collected.
    pub head: Option<String>,
    /// A replaced head's first message line (host text), when GitHub
    /// gave it.
    pub headline: Option<String>,
    pub pushed_at_ms: Option<i64>,
    /// When a later push is known to have replaced it directly: the
    /// next push's `before` is its head, or the event store holds every
    /// push in between. `None`: not known.
    pub ended_at_ms: Option<i64>,
    /// Host text.
    pub pusher: Option<String>,
    pub commits: Commits,
    /// Its head's CI; `None`: no CI known.
    pub ci: Option<CiState>,
    /// The reviews given on it, by place in `Facts::reviews`.
    pub reviews: Vec<usize>,
    /// Every review given on it is listed.
    pub reviews_complete: bool,
    /// It holds commits pushed after my latest review; `None`: not known.
    pub new: Option<bool>,
    /// It holds the commit of my latest review.
    pub mine: bool,
}

impl Version {
    /// GitHub no longer lists its commits.
    pub fn replaced(&self) -> bool {
        !matches!(self.commits, Commits::Listed(_))
    }

    /// The listed positions, if any.
    pub fn range(&self) -> Option<Range<usize>> {
        match &self.commits {
            Commits::Listed(r) => Some(r.clone()),
            _ => None,
        }
    }
}

/// How much of the PR's history the versions know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundaries {
    /// Every listed commit is in a numbered version.
    Known,
    PartlyKnown,
    /// No version is numbered.
    NotKnown,
}

impl Boundaries {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::PartlyKnown => "partly_known",
            Self::NotKnown => "not_known",
        }
    }
}

/// A PR's versions, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub versions: Vec<Version>,
    pub boundaries: Boundaries,
    pub force_pushes: usize,
    /// Reviews on commits gic cannot place, by place in `Facts::reviews`.
    pub unplaced_reviews: Vec<usize>,
    /// What the versions were built from.
    pub facts: Facts,
}

/// A state the branch had: its tip and how it came to be.
#[derive(Debug, Clone)]
struct State {
    /// `None`: collected.
    tip: Option<String>,
    how: How,
    at: Option<i64>,
    /// When the next push replaced it, when that is known.
    ended: Option<i64>,
    pusher: Option<String>,
    /// Its listed commits are exactly its own.
    exact: bool,
    headline: Option<String>,
    /// The tip's CI as the timeline gave it (replaced tips).
    ci: Option<CiState>,
}

/// A push fact, from the timeline or the activity.
#[derive(Debug, Clone)]
struct Fact {
    at: i64,
    force: bool,
    before: Before,
    /// `None`: collected.
    after: Option<String>,
    actor: Option<String>,
    before_headline: Option<String>,
    before_ci: Option<CiState>,
    after_ci: Option<CiState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Before {
    Known(String),
    /// GitHub collected it.
    Collected,
    /// A new branch.
    None,
}

fn zeros(oid: &str) -> bool {
    oid.bytes().all(|b| b == b'0')
}

impl Versions {
    /// The version a numbered version `v` is compared with in the tree
    /// (NEX-346): the numbered version before it, when both have a head.
    pub fn previous(&self, v: usize) -> Option<usize> {
        let this = self.versions.get(v)?;
        this.number?;
        this.head.as_ref()?;
        (0..v)
            .rev()
            .find(|&p| self.versions[p].number.is_some() && self.versions[p].head.is_some())
    }

    /// Build the versions of `list` (NEX-233). `branch`: the stored
    /// pushes of the PR's branch, when it is in the base repo and the
    /// event store holds its history; `mine`: my latest review.
    pub fn derive(
        list: &CommitList,
        facts: &Facts,
        branch: Option<&BranchEvents>,
        mine: &MyReview,
    ) -> Self {
        let pos: HashMap<&str, usize> = list
            .commits
            .iter()
            .enumerate()
            .map(|(i, c)| (c.oid.as_str(), i))
            .collect();
        let versions = match states(list, facts, branch, &pos) {
            Some(states) => place(list, &states, &pos),
            None => None,
        }
        .unwrap_or_else(|| not_known(list));
        let mut out = Self {
            boundaries: Boundaries::NotKnown,
            force_pushes: facts.force_pushes(),
            unplaced_reviews: Vec::new(),
            versions,
            facts: facts.clone(),
        };
        out.boundaries = match (
            out.versions.iter().any(|v| v.number.is_some()),
            out.versions.iter().any(|v| v.number.is_none()),
        ) {
            (true, false) => Boundaries::Known,
            (true, true) => Boundaries::PartlyKnown,
            (false, _) => Boundaries::NotKnown,
        };
        out.place_reviews(list, &pos);
        out.mark_new(&pos, mine);
        out
    }

    /// The version commit `oid` is in, by place in `versions`: a commit
    /// of `list` (the list the versions were built from), or a replaced
    /// head.
    pub fn version_of(&self, oid: &str, list: &CommitList) -> Option<usize> {
        match list.position(oid) {
            Some(p) => self
                .versions
                .iter()
                .position(|v| v.range().is_some_and(|r| r.contains(&p))),
            None => self
                .versions
                .iter()
                .position(|v| v.replaced() && v.head.as_deref() == Some(oid)),
        }
    }

    /// The version a commit is in: its listed position, or a replaced
    /// head.
    fn holding(&self, oid: &str, pos: &HashMap<&str, usize>) -> Option<usize> {
        match pos.get(oid) {
            Some(&p) => self
                .versions
                .iter()
                .position(|v| v.range().is_some_and(|r| r.contains(&p))),
            None => self
                .versions
                .iter()
                .position(|v| v.replaced() && v.head.as_deref() == Some(oid)),
        }
    }

    /// When each version started and ended, where both are known.
    fn spans(&self) -> Vec<(Option<i64>, Option<i64>)> {
        let n = self.versions.len();
        (0..n)
            .map(|i| {
                let start = self.versions[i].pushed_at_ms;
                let end = self.versions.get(i + 1).and_then(|v| v.pushed_at_ms);
                (start, end)
            })
            .collect()
    }

    fn place_reviews(&mut self, list: &CommitList, pos: &HashMap<&str, usize>) {
        let spans = self.spans();
        let last = self.versions.len().checked_sub(1);
        // The newest version holds the head: it lasts until the read.
        let head_version = last.filter(|&l| {
            self.versions[l].number.is_some()
                && self.versions[l]
                    .range()
                    .is_some_and(|r| r.end == list.commits.len())
                && list.complete()
        });
        for (r, review) in self.facts.reviews.iter().enumerate() {
            let at = match &review.commit {
                Some(oid) => self.holding(oid, pos),
                // By time only when both ends of the version are known.
                None => review.submitted_at_ms.and_then(|t| {
                    self.versions.iter().enumerate().position(|(i, v)| {
                        v.number.is_some()
                            && v.pushed_at_ms.is_some_and(|s| s <= t)
                            && match v.ended_at_ms {
                                Some(e) => t < e,
                                None => head_version == Some(i) && t <= list.fetched_at_ms,
                            }
                    })
                }),
            };
            match at {
                Some(v) => self.versions[v].reviews.push(r),
                None => self.unplaced_reviews.push(r),
            }
        }
        // Only the newest reviews are listed: a version that started
        // before the oldest of them may have more.
        let complete = self.facts.reviews_listed >= self.facts.reviews_total;
        let oldest = self
            .facts
            .reviews
            .iter()
            .filter_map(|r| r.submitted_at_ms)
            .min();
        for (v, (start, _)) in self.versions.iter_mut().zip(spans) {
            v.reviews_complete = complete || start.zip(oldest).is_some_and(|(s, o)| s > o);
        }
    }

    fn mark_new(&mut self, pos: &HashMap<&str, usize>, mine: &MyReview) {
        let (oid, at) = match mine {
            MyReview::NotKnown => return,
            MyReview::NoReview => {
                for v in &mut self.versions {
                    v.new = Some(false);
                }
                return;
            }
            MyReview::At { oid, at_ms } => (oid.as_str(), *at_ms),
        };
        if let Some(g) = self.holding(oid, pos) {
            // Inside an unnumbered group, the commits after mine are new.
            let tail = pos
                .get(oid)
                .is_some_and(|&p| self.versions[g].range().is_some_and(|r| p + 1 < r.end));
            for (i, v) in self.versions.iter_mut().enumerate() {
                v.new = Some(i > g || (i == g && tail));
            }
            self.versions[g].mine = true;
            return;
        }
        // My commit is not served: compare push times with my review's.
        let spans = self.spans();
        for (v, (start, end)) in self.versions.iter_mut().zip(spans) {
            v.new = match (start, end) {
                (Some(s), _) if s > at => Some(true),
                (_, Some(e)) if e <= at => Some(false),
                _ => None,
            };
        }
    }
}

/// The states the branch had, oldest first; `None`: the history does not
/// fit together (a cut timeline, commits out of order).
fn states(
    list: &CommitList,
    facts: &Facts,
    branch: Option<&BranchEvents>,
    pos: &HashMap<&str, usize>,
) -> Option<Vec<State>> {
    if facts.events_listed < facts.events_total {
        return None;
    }
    // Each listed parent comes before its child.
    for (i, c) in list.commits.iter().enumerate() {
        let parent = c.facts.as_ref().and_then(|f| f.first_parent.as_deref());
        if parent.and_then(|p| pos.get(p)).is_some_and(|&j| j >= i) {
            return None;
        }
    }
    let opened = facts.opened_at_ms;
    let mut timeline: Vec<Fact> = facts
        .events
        .iter()
        .filter(|e| e.kind == EventKind::HeadForcePush)
        .map(|e| Fact {
            at: e.at_ms,
            force: true,
            before: e.before.clone().map_or(Before::Collected, Before::Known),
            after: e.after.clone(),
            actor: e.actor.clone(),
            before_headline: e.before_headline.clone(),
            before_ci: e.before_ci,
            after_ci: e.after_ci,
        })
        .collect();
    // The branch's tip when the PR was opened, from the store.
    let mut opened_tip = None;
    let mut covered = false;
    if let Some(b) = branch {
        covered = b.covered_from_ms <= opened;
        opened_tip = b
            .pushes
            .iter()
            .rev()
            .find(|p| p.at_ms <= opened && !zeros(&p.after))
            .map(|p| p.after.clone());
        let mut pushes: Vec<Fact> = b
            .pushes
            .iter()
            .filter(|p| p.at_ms > opened && p.at_ms <= list.fetched_at_ms)
            // The timeline holds every force push (a cut one makes the
            // history not known above): an activity force push is one of
            // them, also when the timeline's `after` was collected.
            .filter(|p| p.kind == PushKind::Push && !zeros(&p.after))
            .map(|p| Fact {
                at: p.at_ms,
                force: false,
                before: match &p.before {
                    Some(b) if !zeros(b) => Before::Known(b.clone()),
                    _ => Before::None,
                },
                after: Some(p.after.clone()),
                actor: p.actor.clone(),
                before_headline: None,
                before_ci: None,
                after_ci: None,
            })
            .collect();
        // A push after the last one that reached the head is not the
        // PR's (the PR was closed, or the list is older).
        if let Some(last) = pushes
            .iter()
            .chain(&timeline)
            .filter(|f| f.after.as_deref() == Some(list.head_oid.as_str()))
            .map(|f| f.at)
            .max()
        {
            pushes.retain(|f| f.at <= last);
        }
        timeline.extend(pushes);
    }
    // Stable: the timeline's own order holds within one time.
    timeline.sort_by_key(|f| f.at);
    let mut states: Vec<State> = Vec::new();
    // The opened state.
    let first = timeline.first();
    // The store is whole only up to its last good sync: the opening is
    // covered when the window also reaches the first push.
    let covered_to = branch.map_or(i64::MIN, |b| b.covered_to_ms);
    let covered = covered && first.is_none_or(|f| f.at <= covered_to);
    let opened_state = match (&opened_tip, first) {
        (Some(tip), _) => Some(State {
            tip: Some(tip.clone()),
            how: How::Opened,
            at: Some(opened),
            ended: None,
            pusher: None,
            exact: true,
            headline: None,
            ci: None,
        }),
        (None, Some(f)) => {
            let tip = match &f.before {
                Before::Known(b) => Some(Some(b.clone())),
                Before::Collected => Some(None),
                Before::None => None,
            };
            tip.map(|tip| State {
                tip,
                how: if covered { How::Opened } else { How::NotKnown },
                at: covered.then_some(opened),
                ended: None,
                pusher: None,
                exact: covered || f.force,
                headline: f.before_headline.clone(),
                ci: f.before_ci,
            })
        }
        (None, None) => None,
    };
    states.extend(opened_state);
    // From this time on the store holds every push of the branch.
    let whole_from = branch.map(|b| b.covered_from_ms);
    // The store holds every push between `start` and the push at `end`.
    let whole = |start: Option<i64>, end: i64| {
        whole_from.zip(start).is_some_and(|(w, at)| w <= at) && end <= covered_to
    };
    for f in &timeline {
        // A collected tip with every push since in the store: it is the
        // next push's `before` (the re-review of #274).
        if let Before::Known(b) = &f.before
            && let Some(last) = states.last_mut()
            && last.tip.is_none()
            && whole(last.at, f.at)
        {
            last.tip = Some(b.clone());
        }
        let prev = states.last().and_then(|s| s.tip.as_deref());
        if let Before::Known(b) = &f.before
            && prev != Some(b.as_str())
        {
            // Pushes gic does not know led to `before`.
            states.push(State {
                tip: Some(b.clone()),
                how: How::NotKnown,
                at: None,
                ended: Some(f.at),
                pusher: None,
                exact: false,
                headline: f.before_headline.clone(),
                ci: f.before_ci,
            });
        }
        // The state before this push ended with it when the push names
        // it, or when the store holds every push since it began.
        if let Some(last) = states.last_mut()
            && last.ended.is_none()
        {
            let named =
                matches!(&f.before, Before::Known(b) if last.tip.as_deref() == Some(b.as_str()));
            if named || whole(last.at, f.at) {
                last.ended = Some(f.at);
            }
        }
        states.push(State {
            tip: f.after.clone(),
            how: if f.force { How::ForcePush } else { How::Push },
            at: Some(f.at),
            ended: None,
            pusher: f.actor.clone(),
            exact: f.force || matches!(f.before, Before::Known(_)),
            headline: None,
            ci: f.after_ci,
        });
    }
    // A tip that is not listed: replaced by a later force push, or past
    // the 250 commits GitHub lists.
    let mut kept = Vec::with_capacity(states.len());
    for (i, s) in states.iter().enumerate() {
        let listed = s.tip.as_deref().is_some_and(|t| pos.contains_key(t));
        // In a cut list a tip may be past the cut: only a force push that
        // names it as its `before` says it was replaced.
        let replaced = if list.complete() {
            states[i + 1..].iter().any(|n| n.how == How::ForcePush)
        } else {
            facts.events.iter().any(|e| {
                e.kind == EventKind::HeadForcePush && e.before.is_some() && e.before == s.tip
            })
        };
        if listed || s.tip.is_none() || replaced {
            kept.push(s.clone());
        } else if list.complete() {
            // Not listed, and no force push replaced it.
            return None;
        }
        // Else past the cut: not placed.
    }
    // A replaced head's message and CI, from any force push that names
    // it: the one that replaced it, or the one that pushed it.
    for s in &mut kept {
        let Some(tip) = s.tip.as_deref() else {
            continue;
        };
        for e in facts
            .events
            .iter()
            .filter(|e| e.kind == EventKind::HeadForcePush)
        {
            if e.before.as_deref() == Some(tip) {
                s.headline = s.headline.take().or_else(|| e.before_headline.clone());
                s.ci = s.ci.or(e.before_ci);
            }
            if e.after.as_deref() == Some(tip) {
                s.ci = s.ci.or(e.after_ci);
            }
        }
    }
    Some(kept)
}

/// The versions of `states`: listed ones by their place, replaced ones
/// in between, and the listed commits no exact version holds as
/// unnumbered groups. `None`: listed tips out of order.
fn place(list: &CommitList, states: &[State], pos: &HashMap<&str, usize>) -> Option<Vec<Version>> {
    let ci_of = |p: usize| list.commits[p].facts.as_ref().and_then(|f| f.ci);
    let mut out = Vec::new();
    let mut next = 0usize;
    let mut number = 0u32;
    for s in states {
        let listed = s.tip.as_deref().and_then(|t| pos.get(t)).copied();
        let commits = match (listed, &s.tip) {
            (Some(p), _) => {
                if p < next {
                    return None;
                }
                Commits::Listed(next..p + 1)
            }
            (None, Some(_)) => Commits::NotListed,
            (None, None) => Commits::Collected,
        };
        if let Some(p) = listed {
            next = p + 1;
        }
        let numbered = s.exact;
        if numbered {
            number += 1;
        }
        out.push(Version {
            number: numbered.then_some(number),
            after: (!numbered && number > 0).then_some(number),
            how: if numbered { s.how } else { How::NotKnown },
            head: s.tip.clone(),
            headline: s.headline.clone(),
            pushed_at_ms: s.at,
            ended_at_ms: s.ended,
            pusher: s.pusher.clone(),
            commits,
            ci: listed.map_or(s.ci, ci_of),
            reviews: Vec::new(),
            reviews_complete: false,
            new: None,
            mine: false,
        });
    }
    if next < list.commits.len() {
        out.push(group(
            list,
            next..list.commits.len(),
            (number > 0).then_some(number),
        ));
    }
    // Each range must be its tip's first-parent line down to the tip
    // before it: else a merged side branch put commits where no place
    // can tell which push brought them.
    // Only numbered ranges claim their commits: a group claims nothing.
    if !out
        .iter()
        .filter(|v| v.number.is_some())
        .filter_map(Version::range)
        .all(|r| first_parent_line(list, pos, &r))
    {
        return None;
    }
    Some(out)
}

/// The range is exactly the first-parent line from its last commit down
/// to the commit before it (or out of the list, for a range from 0).
fn first_parent_line(list: &CommitList, pos: &HashMap<&str, usize>, r: &Range<usize>) -> bool {
    let mut cur = r.end - 1;
    let mut walked = 1;
    loop {
        let Some(f) = list.commits[cur].facts.as_ref() else {
            return false;
        };
        match f.first_parent.as_deref().and_then(|p| pos.get(p)).copied() {
            Some(j) if r.start > 0 && j == r.start - 1 => break,
            Some(j) if r.contains(&j) && j < cur => {
                cur = j;
                walked += 1;
            }
            None if r.start == 0 => break,
            _ => return false,
        }
    }
    walked == r.len()
}

/// An unnumbered group of listed commits.
fn group(list: &CommitList, range: Range<usize>, after: Option<u32>) -> Version {
    let last = range.end - 1;
    Version {
        number: None,
        after,
        how: How::NotKnown,
        head: Some(list.commits[last].oid.clone()),
        headline: None,
        pushed_at_ms: None,
        ended_at_ms: None,
        pusher: None,
        ci: list.commits[last].facts.as_ref().and_then(|f| f.ci),
        commits: Commits::Listed(range),
        reviews: Vec::new(),
        reviews_complete: false,
        new: None,
        mine: false,
    }
}

/// The whole list as one group: its push boundaries are not known.
fn not_known(list: &CommitList) -> Vec<Version> {
    if list.commits.is_empty() {
        return Vec::new();
    }
    vec![group(list, 0..list.commits.len(), None)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::Commit;

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// Commits `cs`, each the child of the one before.
    fn list(cs: &[char], total: u64) -> CommitList {
        let commits: Vec<Commit> = cs
            .iter()
            .enumerate()
            .map(|(i, c)| Commit {
                oid: oid(*c),
                headline: format!("commit {c}"),
                author_name: None,
                author_login: None,
                authored_at_ms: None,
                committed_at_ms: 1,
                additions: 0,
                deletions: 0,
                changed_files: None,
                facts: Some(CommitFacts {
                    ci: None,
                    parent_count: 1,
                    first_parent: Some(if i == 0 { oid('0') } else { oid(cs[i - 1]) }),
                }),
            })
            .collect();
        CommitList {
            head_oid: commits.last().map(|c| c.oid.clone()).unwrap_or_default(),
            commits,
            total,
            fetched_at_ms: 10_000,
            versions: None,
        }
    }

    fn facts(events: Vec<TimelineEvent>, reviews: Vec<Review>) -> Facts {
        Facts {
            base_oid: oid('0'),
            base_ref: None,
            opened_at_ms: 100,
            events_listed: events.len() as u64,
            events_total: events.len() as u64,
            events,
            reviews_listed: reviews.len() as u64,
            reviews_total: reviews.len() as u64,
            reviews,
        }
    }

    fn force(at: i64, before: Option<char>, after: Option<char>) -> TimelineEvent {
        TimelineEvent {
            id: format!("HRFPE_{at}"),
            kind: EventKind::HeadForcePush,
            at_ms: at,
            actor: Some("lena".into()),
            before: before.map(oid),
            before_headline: before.map(|c| format!("old {c}")),
            before_ci: None,
            after: after.map(oid),
            after_ci: None,
            from_ref: None,
            to_ref: None,
            automatic: false,
        }
    }

    fn push(at: i64, kind: PushKind, before: Option<char>, after: char) -> BranchPush {
        BranchPush {
            at_ms: at,
            kind,
            before: before.map(oid),
            after: oid(after),
            actor: Some("sam".into()),
        }
    }

    fn review(at: i64, commit: Option<char>) -> Review {
        Review {
            id: format!("PRR_{at}"),
            author: Some("ann".into()),
            state: ReviewState::Approved,
            submitted_at_ms: Some(at),
            commit: commit.map(oid),
        }
    }

    /// (number, after, how, head's first char, listed range or a word).
    type Shape = (Option<u32>, Option<u32>, How, char, String);

    fn shape(v: &Versions) -> Vec<Shape> {
        v.versions
            .iter()
            .map(|x| {
                (
                    x.number,
                    x.after,
                    x.how,
                    x.head.as_deref().map_or('-', |h| h.chars().next().unwrap()),
                    match &x.commits {
                        Commits::Listed(r) => format!("{}..{}", r.start, r.end),
                        Commits::NotListed => "not listed".into(),
                        Commits::Collected => "collected".into(),
                    },
                )
            })
            .collect()
    }

    /// A branch in the base repo, opened with three commits and never
    /// pushed again, while the store holds its history: one version.
    #[test]
    fn opened_with_n_commits_is_v1() {
        let l = list(&['a', 'b', 'c'], 3);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![push(90, PushKind::Created, None, 'c')],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(
            shape(&v),
            [(Some(1), None, How::Opened, 'c', "0..3".into())]
        );
        assert_eq!(v.boundaries, Boundaries::Known);
    }

    /// A fork with no force push: no push fact names a boundary, so the
    /// commits are one group, never "v1".
    #[test]
    fn a_fork_without_force_pushes_is_one_unknown_group() {
        let l = list(&['a', 'b'], 2);
        let v = Versions::derive(&l, &facts(vec![], vec![]), None, &MyReview::NotKnown);
        assert_eq!(shape(&v), [(None, None, How::NotKnown, 'b', "0..2".into())]);
        assert_eq!(v.boundaries, Boundaries::NotKnown);
        assert_eq!(v.versions[0].new, None, "my review is not known");
    }

    /// ratatui#1997's shape: v1 and v2 replaced by force pushes, v3 the
    /// first listed commit, then commits a fork pushed: one group.
    #[test]
    fn force_pushes_then_fork_pushes() {
        let l = list(&['d', 'e', 'f'], 3);
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, Some('9'), Some('d')),
            ],
            vec![review(250, Some('9')), review(400, Some('e'))],
        );
        let v = Versions::derive(&l, &f, None, &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::NotKnown, '1', "not listed".into()),
                (Some(2), None, How::ForcePush, '9', "not listed".into()),
                (Some(3), None, How::ForcePush, 'd', "0..1".into()),
                (None, Some(3), How::NotKnown, 'f', "1..3".into()),
            ]
        );
        assert_eq!(v.boundaries, Boundaries::PartlyKnown);
        assert_eq!(v.force_pushes, 2);
        assert_eq!(v.versions[1].reviews, [0], "on the replaced head");
        assert_eq!(v.versions[3].reviews, [1], "on a commit of the group");
        assert_eq!(v.versions[0].headline.as_deref(), Some("old 1"));
        // v2's message comes from the force push that replaced it.
        assert_eq!(v.versions[1].headline.as_deref(), Some("old 9"));
    }

    /// A force push whose commits GitHub collected: its own node, never
    /// "no change". A review on a collected commit is placed by time only
    /// inside a version whose start and end are known: a collected
    /// `before` may hide pushes, so only the head version, which lasts
    /// until the read, gets one here.
    #[test]
    fn collected_versions_and_reviews_by_time() {
        let l = list(&['a', 'b'], 2);
        let f = facts(
            vec![force(200, None, None), force(300, None, Some('b'))],
            vec![review(250, None), review(150, None), review(350, None)],
        );
        let v = Versions::derive(&l, &f, None, &MyReview::NotKnown);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::NotKnown, '-', "collected".into()),
                (Some(2), None, How::ForcePush, '-', "collected".into()),
                (Some(3), None, How::ForcePush, 'b', "0..2".into()),
            ]
        );
        // v2's end is not known; v1's start is not known; v3 holds the
        // head until the read.
        assert_eq!(v.unplaced_reviews, [0, 1]);
        assert_eq!(v.versions[2].reviews, [2]);
    }

    /// A base-repo branch: the store names the tip at opening and each
    /// push with its `before`; a force push the timeline holds is not
    /// counted twice.
    #[test]
    fn stored_pushes_set_boundaries_and_duplicates_drop() {
        let l = list(&['a', 'b', 'c', 'd'], 4);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'b'),
                push(200, PushKind::Push, Some('b'), 'c'),
                push(300, PushKind::ForcePush, Some('c'), 'd'),
            ],
        };
        let f = facts(vec![force(300, Some('c'), Some('d'))], vec![]);
        let v = Versions::derive(&l, &f, Some(&branch), &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'b', "0..2".into()),
                (Some(2), None, How::Push, 'c', "2..3".into()),
                (Some(3), None, How::ForcePush, 'd', "3..4".into()),
            ]
        );
        assert_eq!(v.versions[1].pusher.as_deref(), Some("sam"));
    }

    /// A push whose `before` is not the tip gic knew: pushes it cannot
    /// see led there, so the commits up to that `before` have no number;
    /// a replaced tip reached that way has none either. A push that made
    /// the branch anew says nothing about where its commits start.
    #[test]
    fn pushes_gic_cannot_see_leave_a_gap() {
        let l = list(&['a', 'b', 'c'], 3);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(200, PushKind::Push, Some('b'), 'c'),
            ],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "0..1".into()),
                (None, Some(1), How::NotKnown, 'b', "1..2".into()),
                (Some(2), None, How::Push, 'c', "2..3".into()),
            ]
        );
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, Some('8'), Some('a')),
            ],
            vec![],
        );
        let v = Versions::derive(&list(&['a'], 1), &f, None, &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::NotKnown, '1', "not listed".into()),
                (Some(2), None, How::ForcePush, '9', "not listed".into()),
                (None, Some(2), How::NotKnown, '8', "not listed".into()),
                (Some(3), None, How::ForcePush, 'a', "0..1".into()),
            ]
        );
        let anew = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(200, PushKind::Push, None, 'c'),
            ],
        };
        let v = Versions::derive(&l, &facts(vec![], vec![]), Some(&anew), &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "0..1".into()),
                (None, Some(1), How::NotKnown, 'c', "1..3".into()),
            ]
        );
    }

    /// A push to the branch after the PR's head was reached (a merged
    /// PR's branch pushed again), or after the list was read, is not the
    /// PR's: it changes no version.
    #[test]
    fn pushes_that_are_not_the_prs_are_left_out() {
        let l = list(&['a', 'b'], 2);
        let expect = [
            (Some(1), None, How::Opened, 'a', "0..1".to_owned()),
            (Some(2), None, How::Push, 'b', "1..2".to_owned()),
        ];
        for late in [300, 20_000] {
            let branch = BranchEvents {
                covered_from_ms: 0,
                covered_to_ms: i64::MAX,
                pushes: vec![
                    push(90, PushKind::Created, None, 'a'),
                    push(200, PushKind::Push, Some('a'), 'b'),
                    push(late, PushKind::Push, Some('b'), 'c'),
                ],
            };
            let v = Versions::derive(
                &l,
                &facts(vec![], vec![]),
                Some(&branch),
                &MyReview::NoReview,
            );
            assert_eq!(shape(&v), expect, "{late}");
        }
        // No push reached the head this list saw; one came after the read.
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(20_000, PushKind::Push, Some('b'), 'c'),
            ],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "0..1".into()),
                (None, Some(1), How::NotKnown, 'b', "1..2".into()),
            ]
        );
    }

    /// Review of PR #274, P1: a push that merged a side branch. The PR
    /// opened at a; the push brought f1 (off the side branch) and the
    /// merge m. GitHub lists [f1, a, m]: f1 sits before a, so no range of
    /// places can say which push brought it. The first-parent walk of
    /// each range finds that, and nothing gets a number.
    #[test]
    fn a_merged_side_branch_numbers_nothing() {
        let mut l = list(&['f', 'a', 'm'], 3);
        let parent = |l: &mut CommitList, i: usize, p: char, n: u64| {
            let f = l.commits[i].facts.as_mut().unwrap();
            f.first_parent = Some(oid(p));
            f.parent_count = n;
        };
        parent(&mut l, 0, '0', 1);
        parent(&mut l, 1, '0', 1);
        parent(&mut l, 2, 'a', 2);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(200, PushKind::Push, Some('a'), 'm'),
            ],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(shape(&v), [(None, None, How::NotKnown, 'm', "0..3".into())]);
    }

    /// P2: a review with no commit is placed by time only when its
    /// version's end is known: here a collected `before` may hide pushes
    /// after 9, so the review between the two force pushes is not placed.
    #[test]
    fn a_review_by_time_needs_a_known_end() {
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, None, Some('a')),
            ],
            vec![review(250, None)],
        );
        let v = Versions::derive(&list(&['a'], 1), &f, None, &MyReview::NotKnown);
        assert_eq!(v.unplaced_reviews, [0]);
        // With a known `before` the end is known.
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, Some('9'), Some('a')),
            ],
            vec![review(250, None)],
        );
        let v = Versions::derive(&list(&['a'], 1), &f, None, &MyReview::NotKnown);
        assert_eq!(v.versions[1].reviews, [0]);
    }

    /// P3: the timeline holds every force push; an activity force push
    /// is one of them even when the timeline's `after` was collected.
    #[test]
    fn an_activity_force_push_is_never_a_second_version() {
        let f = facts(
            vec![force(300, Some('a'), None), force(400, None, Some('c'))],
            vec![],
        );
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(300, PushKind::ForcePush, Some('a'), 'b'),
            ],
        };
        let v = Versions::derive(&list(&['c'], 1), &f, Some(&branch), &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "not listed".into()),
                (Some(2), None, How::ForcePush, '-', "collected".into()),
                (Some(3), None, How::ForcePush, 'c', "0..1".into()),
            ]
        );
    }

    /// P4: in a list GitHub cut, a tip that is not listed is "replaced"
    /// only when a force push names it as its `before`; else it may be
    /// past the cut, and is not placed.
    #[test]
    fn a_tip_past_a_cut_is_not_called_replaced() {
        let l = list(&['a', 'b'], 300);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(150, PushKind::Push, Some('a'), 'z'),
            ],
        };
        let f = facts(vec![force(200, Some('y'), Some('w'))], vec![]);
        let v = Versions::derive(&l, &f, Some(&branch), &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "0..1".into()),
                (None, Some(1), How::NotKnown, 'y', "not listed".into()),
                (None, Some(1), How::NotKnown, 'b', "1..2".into()),
            ]
        );
    }

    /// Re-review of #274, P1: a force push whose `after` GitHub
    /// collected, then a stored push d → e. The store holds every push
    /// since, so the collected tip was d: v2 is d, it ended with the push,
    /// and a review in it is placed by time. No "after v2" entry.
    #[test]
    fn a_collected_tip_is_the_next_pushs_before_when_the_store_is_whole() {
        let f = facts(
            vec![
                force(200, Some('a'), None),
                force(400, Some('e'), Some('f')),
            ],
            vec![review(250, None)],
        );
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(300, PushKind::Push, Some('d'), 'e'),
            ],
        };
        let v = Versions::derive(&list(&['f'], 1), &f, Some(&branch), &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "not listed".into()),
                (Some(2), None, How::ForcePush, 'd', "not listed".into()),
                (Some(3), None, How::Push, 'e', "not listed".into()),
                (Some(4), None, How::ForcePush, 'f', "0..1".into()),
            ]
        );
        assert_eq!(v.versions[1].reviews, [0]);
    }

    /// P2: the first-parent check holds for numbered versions only: a
    /// fork that merges its own side commit after v3 keeps v1 to v3.
    #[test]
    fn a_merge_in_the_last_group_keeps_the_versions() {
        let mut l = list(&['d', 'e', 's', 'm'], 4);
        let parent = |l: &mut CommitList, i: usize, p: char, n: u64| {
            let f = l.commits[i].facts.as_mut().unwrap();
            f.first_parent = Some(oid(p));
            f.parent_count = n;
        };
        parent(&mut l, 2, 'd', 1);
        parent(&mut l, 3, 'e', 2);
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, Some('9'), Some('d')),
            ],
            vec![],
        );
        let v = Versions::derive(&l, &f, None, &MyReview::NoReview);
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::NotKnown, '1', "not listed".into()),
                (Some(2), None, How::ForcePush, '9', "not listed".into()),
                (Some(3), None, How::ForcePush, 'd', "0..1".into()),
                (None, Some(3), How::NotKnown, 'm', "1..4".into()),
            ]
        );
    }

    /// P3: the store is whole only up to its last good sync: a push after
    /// it may hide others, so the version before it has no known end.
    #[test]
    fn the_store_is_whole_only_up_to_its_last_sync() {
        let f = facts(vec![force(400, None, Some('c'))], vec![review(350, None)]);
        let branch = |to: i64| BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: to,
            pushes: vec![push(90, PushKind::Created, None, 'a')],
        };
        let l = list(&['c'], 1);
        let v = Versions::derive(&l, &f, Some(&branch(i64::MAX)), &MyReview::NoReview);
        assert_eq!(v.versions[0].reviews, [0], "whole until the push");
        let v = Versions::derive(&l, &f, Some(&branch(300)), &MyReview::NoReview);
        assert_eq!(v.unplaced_reviews, [0], "the store ends before the push");
    }

    /// The store reaches back only past the first push: the commits
    /// before it are "opened · push boundaries not known".
    #[test]
    fn a_coverage_gap_leaves_the_start_unnumbered() {
        let l = list(&['a', 'b', 'c'], 3);
        let branch = BranchEvents {
            covered_from_ms: 150,
            covered_to_ms: i64::MAX,
            pushes: vec![push(200, PushKind::Push, Some('b'), 'c')],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(
            shape(&v),
            [
                (None, None, How::NotKnown, 'b', "0..2".into()),
                (Some(1), None, How::Push, 'c', "2..3".into()),
            ]
        );
    }

    /// Tips out of list order, a parent after its child, or a cut
    /// timeline: the whole lineage is not known.
    #[test]
    fn a_history_that_does_not_fit_is_not_known() {
        let l = list(&['a', 'b', 'c'], 3);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'c'),
                push(200, PushKind::Push, Some('c'), 'b'),
            ],
        };
        let one = [(None, None, How::NotKnown, 'c', "0..3".to_owned())];
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(shape(&v), one, "out of order");
        let mut bad = l.clone();
        bad.commits[0].facts.as_mut().unwrap().first_parent = Some(oid('c'));
        let v = Versions::derive(&bad, &facts(vec![], vec![]), None, &MyReview::NoReview);
        assert_eq!(shape(&v), one, "a parent after its child");
        let mut cut = facts(vec![force(200, Some('1'), Some('c'))], vec![]);
        cut.events_total = 101;
        let v = Versions::derive(&l, &cut, None, &MyReview::NoReview);
        assert_eq!(shape(&v), one, "a cut timeline");
        assert_eq!(v.boundaries, Boundaries::NotKnown);
    }

    /// A list GitHub cut at 250: a tip past it is not placed, and the
    /// listed commits after the last placed version are one group.
    #[test]
    fn tips_past_a_cut_list_are_not_placed() {
        let l = list(&['a', 'b'], 300);
        let branch = BranchEvents {
            covered_from_ms: 0,
            covered_to_ms: i64::MAX,
            pushes: vec![
                push(90, PushKind::Created, None, 'a'),
                push(200, PushKind::Push, Some('a'), 'z'),
            ],
        };
        let v = Versions::derive(
            &l,
            &facts(vec![], vec![]),
            Some(&branch),
            &MyReview::NoReview,
        );
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, How::Opened, 'a', "0..1".into()),
                (None, Some(1), How::NotKnown, 'b', "1..2".into()),
            ]
        );
    }

    /// New since my review: the versions after the one with my commit;
    /// a replaced or collected commit compares push times; no time is
    /// "may be new".
    #[test]
    fn new_since_my_review() {
        let l = list(&['d', 'e', 'f'], 3);
        let f = facts(
            vec![
                force(200, Some('1'), Some('9')),
                force(300, Some('9'), Some('d')),
            ],
            vec![],
        );
        let new = |mine: MyReview| {
            let v = Versions::derive(&l, &f, None, &mine);
            (
                v.versions.iter().map(|x| x.new).collect::<Vec<_>>(),
                v.versions.iter().map(|x| x.mine).collect::<Vec<_>>(),
            )
        };
        let (n, m) = new(MyReview::At {
            oid: oid('9'),
            at_ms: 250,
        });
        assert_eq!(n, [Some(false), Some(false), Some(true), Some(true)]);
        assert_eq!(m, [false, true, false, false]);
        // Mine inside the unnumbered group: it has newer commits.
        let (n, _) = new(MyReview::At {
            oid: oid('e'),
            at_ms: 400,
        });
        assert_eq!(n, [Some(false), Some(false), Some(false), Some(true)]);
        let (n, _) = new(MyReview::At {
            oid: oid('f'),
            at_ms: 400,
        });
        assert_eq!(n[3], Some(false));
        // A commit no version holds: by time.
        let (n, _) = new(MyReview::At {
            oid: oid('7'),
            at_ms: 250,
        });
        assert_eq!(n, [Some(false), None, Some(true), None]);
        let (n, _) = new(MyReview::NotKnown);
        assert!(n.iter().all(Option::is_none));
    }

    /// Only the newest 100 reviews: a version that started before the
    /// oldest of them may have more, never "none".
    #[test]
    fn reviews_older_than_the_listed_ones_are_not_known() {
        let l = list(&['a', 'b'], 2);
        let mut f = facts(
            vec![
                force(200, Some('1'), Some('a')),
                force(300, Some('a'), Some('b')),
            ],
            vec![review(250, Some('a'))],
        );
        f.reviews_total = 150;
        let v = Versions::derive(&l, &f, None, &MyReview::NoReview);
        let complete: Vec<bool> = v.versions.iter().map(|x| x.reviews_complete).collect();
        assert_eq!(complete, [false, false, true]);
    }
}
