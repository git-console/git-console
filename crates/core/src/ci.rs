//! How long a host keeps CI history, and what an empty answer means then
//! (NEX-75). From 2026-10-01 GitHub deletes checks, runs and statuses
//! older than a repo's retention (default 90 days; any repo, public or
//! private, can set down to 1 day). After that, "no checks" for an old
//! commit is not a fact: the history may be gone. gic says "unknown".

/// A day, in ms.
pub const DAY_MS: i64 = 86_400_000;

/// A repo's retention as far as gic knows it. The default: not read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Retention {
    /// The setting, read from the host; `None` when it could not be read.
    pub days: Option<u32>,
    /// What a run that old proves where the setting cannot be read: the
    /// host keeps the repo's CI history for at least these days.
    pub at_least: Option<u32>,
}

impl Retention {
    /// The ages that a run is looked for at, in days, the best proof
    /// first: most open PRs' heads are younger than the first, and every
    /// landing (`landed::REACH`) is younger than the second.
    pub const PROOFS: [u32; 2] = [89, 31];

    /// The setting is `days`.
    pub const fn of(days: u32) -> Self {
        Self {
            days: Some(days),
            at_least: None,
        }
    }

    /// The setting cannot be read, and a run is `days` old.
    pub const fn at_least(days: u32) -> Self {
        Self {
            days: None,
            at_least: Some(days),
        }
    }

    /// The days to trust an empty answer for. Nothing known: 1, the
    /// minimum a repo can set (NEX-104). A non-member cannot read a public
    /// repo's setting, and 90 is its maximum, not a floor.
    pub fn days(self) -> u32 {
        self.days.or(self.at_least).unwrap_or(1)
    }

    /// No CI data for something created at `at_ms` may be deleted data.
    /// An unknown time may be old.
    pub fn may_have_expired(self, at_ms: Option<i64>, now_ms: i64) -> bool {
        at_ms.is_none_or(|at| now_ms.saturating_sub(at) >= i64::from(self.days()) * DAY_MS)
    }
}

/// A PR head's CI as the views show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiNow {
    /// The host's rollup; `None`: no checks.
    Known(Option<gic_proto::CiState>),
    Unknown(Why),
}

/// CI that has not finished, in the words of `ci:` (#876). Running and
/// waiting come only from what gic read: a check run's own status, or
/// the workflows that wait for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfinished {
    /// A check run's own status is `IN_PROGRESS`.
    Running,
    /// Each check that has not finished is a run whose own status says
    /// it waits to start; or GitHub's rollup is `EXPECTED`, as where
    /// workflows wait for a maintainer's approval (NEX-89).
    Waiting,
    /// GitHub's rollup is `PENDING`, and no run status says whether its
    /// checks run or wait. On neither side of `ci:running` and
    /// `ci:waiting`.
    Pending,
}

impl Unfinished {
    /// The word of `ci:`, and of the views.
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Pending => "pending",
        }
    }
}

/// The head's CI that has not finished (#876), from the CI a view shows
/// (`ci`) and what the head's stored checks say (`runs`,
/// `PrDetailsView::runs`). `None`: CI finished, or is not known.
pub fn unfinished(ci: CiNow, runs: Option<crate::checks::Runs>) -> Option<Unfinished> {
    use crate::checks::Runs;
    use gic_proto::CiState;
    match ci {
        CiNow::Known(Some(CiState::Expected)) => Some(Unfinished::Waiting),
        CiNow::Known(Some(CiState::Pending)) => Some(match runs {
            Some(Runs::Running) => Unfinished::Running,
            Some(Runs::Waiting) => Unfinished::Waiting,
            None => Unfinished::Pending,
        }),
        _ => None,
    }
}

/// A PR head's CI as its row in the cache holds it: what `at` needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadCi {
    /// The host's rollup; `None` with `known`: no checks.
    pub state: Option<gic_proto::CiState>,
    /// The last answer said what the head's CI is.
    pub known: bool,
    /// Workflows that wait for approval on the head; `None`: not read for
    /// it, or not countable.
    pub waiting: Option<u64>,
    /// Why `waiting` does not say whether workflows wait (#658).
    pub waiting_not_known: Option<Why>,
    pub head_at_ms: Option<i64>,
    pub retention: Retention,
}

impl HeadCi {
    /// The head's CI as of `now_ms` (NEX-75): no checks on a head older
    /// than the repo keeps CI history is unknown, not "none".
    /// Workflows that wait for approval make "passing" or "no checks"
    /// "expected": their checks never ran (NEX-89). With no answer about
    /// them for this head, passing and "no checks" are unknown (#658).
    pub fn at(&self, now_ms: i64) -> CiNow {
        use gic_proto::CiState;
        match self.state {
            _ if !self.known => CiNow::Unknown(Why::NotRead),
            Some(CiState::Success) | None if self.waits() => CiNow::Known(Some(CiState::Expected)),
            Some(CiState::Success) | None if self.waiting_not_known.is_some() => {
                CiNow::Unknown(self.waiting_not_known.unwrap_or(Why::NotChecked))
            }
            Some(s) => CiNow::Known(Some(s)),
            None if self.retention.may_have_expired(self.head_at_ms, now_ms) => {
                CiNow::Unknown(Why::MayHaveExpired)
            }
            None => CiNow::Known(None),
        }
    }

    fn waits(&self) -> bool {
        self.waiting.is_some_and(|n| n > 0)
    }
}

/// The CI of a PR that an issue links (#714), from GitHub's rollup at the
/// links' read (`None`: not known) and the PR's own `row`, when its CI was
/// read at or after that, or its approval check of the head the links
/// name (#766). The newer read decides. A rollup with no such check for
/// workflows that wait for approval is never "passing" or "no checks".
pub fn linked(
    rollup: Option<Option<gic_proto::CiState>>,
    row: Option<&HeadCi>,
    now_ms: i64,
) -> CiNow {
    if let Some(row) = row.filter(|r| r.known) {
        return row.at(now_ms);
    }
    match rollup {
        None => CiNow::Unknown(Why::NotRead),
        Some(Some(gic_proto::CiState::Success) | None) => CiNow::Unknown(Why::NotChecked),
        Some(Some(s)) => CiNow::Known(Some(s)),
    }
}

/// Why CI is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The last answer did not say (not for the head, or a value gic does
    /// not know).
    NotRead,
    /// No checks, but the head is older than the repo keeps CI history.
    MayHaveExpired,
    /// The rollup says passing or no checks, and gic did not read the
    /// workflows that wait for approval on this head yet (#658).
    NotChecked,
    /// As `NotChecked`, but the read could not count them (more check
    /// suites than one page).
    NotCounted,
}

impl Why {
    /// The words after "unknown".
    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "the host's answer did not say",
            Self::MayHaveExpired => "CI history may have expired",
            Self::NotChecked => "workflows that wait for approval not checked yet",
            Self::NotCounted => "workflows that wait for approval could not be counted",
        }
    }

    /// The code in the JSON records.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::MayHaveExpired => "may_have_expired",
            Self::NotChecked => "not_checked",
            Self::NotCounted => "not_counted",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000_000;

    #[test]
    fn an_empty_answer_is_trusted_only_within_the_retention() {
        let unread = Retention::default();
        let one = Retention::of(1);
        let read = Retention::of(30);
        assert_eq!((unread.days(), one.days(), read.days()), (1, 1, 30));
        // Unread, public or private: only the minimum is sure (NEX-104).
        assert!(!unread.may_have_expired(Some(NOW - DAY_MS + 1), NOW));
        assert!(unread.may_have_expired(Some(NOW - DAY_MS), NOW));
        assert!(unread.may_have_expired(Some(NOW - 2 * DAY_MS), NOW));
        assert!(one.may_have_expired(Some(NOW - 2 * DAY_MS), NOW));
        assert!(!read.may_have_expired(Some(NOW - 29 * DAY_MS), NOW));
        assert!(read.may_have_expired(Some(NOW - 30 * DAY_MS), NOW));
        assert!(
            read.may_have_expired(None, NOW),
            "an unknown time may be old"
        );
    }
}

/// The part of a finished job's log that was read (NEX-31): the whole log,
/// or its last bytes when it is larger than the window. The text is host
/// text: clean it before it is drawn or printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLog {
    pub bytes: Vec<u8>,
    /// The whole log's size.
    pub total: u64,
    /// Where `bytes` start in the whole log: 0 when it is all there.
    pub start: u64,
}

/// `:ci` alone (NEX-31, NEX-162): what is red in my work, from the cache,
/// whatever section is on screen (founder, NEX-87: "it depends on where
/// I open it from"). Three parts: my open PRs whose CI fails, runs or
/// waits for approval (`:next`'s author search); the default branches of
/// my world that are red now (`:landed`); my PRs in a merge queue. What
/// is not known is counted, never shown as passing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiBoard {
    /// My PRs: failing, then running, then waiting for approval; within
    /// each, the newest update first.
    pub mine: Vec<BoardRow>,
    /// The author search's last sync; `None`: never synced.
    pub mine_sync: Option<crate::cache::SyncStatus>,
    /// My open PRs in it, and those whose CI is not known.
    pub mine_total: usize,
    pub mine_unknown: usize,
    /// Default branches whose newest settled CI fails, red the longest
    /// first.
    pub red: Vec<BranchRow>,
    /// Default branches whose newest settled CI passed only on a retry
    /// that gic saw: green now, with evidence of a failure first.
    pub retried: Vec<BranchRow>,
    /// Repos of my world with a landed sync, and those whose default
    /// branch has no settled CI in its newest landings.
    pub branches: usize,
    pub branches_unknown: usize,
    /// Of those not known, the branches with no landing in reach whose
    /// tip a quiet landed sync read (#908): why their CI is not known.
    pub quiet: Vec<QuietBranch>,
    /// The stalest landed sync of my world; `None` if a repo never synced.
    pub landed_synced_at_ms: Option<i64>,
    /// Each synced repo's last successful landed sync, by `owner/name`:
    /// how old a branch's row is (NEX-403). `None`: it never had one.
    pub branch_synced_at_ms: std::collections::HashMap<String, Option<i64>>,
    /// Repos of my world whose last landed sync failed, and repos never
    /// synced, as the landed feed counts them (NEX-406): their default
    /// branch's state may be old or missing.
    pub failing_repos: usize,
    pub unsynced_repos: usize,
    /// My PRs in a merge queue, by repo and position.
    pub queue: Vec<QueueRow>,
    /// Repos of my world the TUI's scope hides (NEX-321), whose branches
    /// are not on the board. Set by the session.
    pub outside: usize,
    /// My open PRs the scope hides, by their repo or their author, not on the board nor in its counts.
    pub mine_outside: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRow {
    pub pr: crate::cache::PrSummary,
    pub ci: gic_proto::CiState,
    /// The last detail read: its checks name what fails.
    pub detail: Option<crate::cache::PrDetailView>,
}

impl BoardRow {
    /// Its CI that has not finished, as the PR list says it (#876).
    pub fn unfinished(&self) -> Option<Unfinished> {
        let runs = self.pr.details.as_ref().and_then(|d| d.runs);
        unfinished(CiNow::Known(Some(self.ci)), runs)
    }
}

/// A default branch with no landing in reach (#908): its repo, and the
/// commit time of its tip as a quiet landed sync read it. Nothing landed
/// to judge its CI by: it stays not known, never passing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuietBranch {
    pub repo: String,
    pub tip_at_ms: i64,
}

/// A default branch on the board: its newest landed commit with settled
/// CI, and since when it is red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRow {
    pub tip: crate::landed::LandedRow,
    /// Newer landings whose CI runs or is not known yet.
    pub newer: usize,
    pub red_since: RedSince,
}

/// Since when a default branch is red, as far as the stored runs show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedSince {
    /// The first red commit after the last green run, and when it landed
    /// (`None`: its landing is not stored).
    Commit { oid: String, at_ms: Option<i64> },
    /// A red workflow has no green run stored since this time.
    NoGreenSince(Option<i64>),
    /// The commit is not on the stored history: not known.
    Unknown,
}

impl RedSince {
    /// Red the longest first; not known last.
    fn order(&self) -> (u8, i64) {
        match self {
            Self::NoGreenSince(at) => (0, at.unwrap_or(i64::MIN)),
            Self::Commit { at_ms, .. } => (1, at_ms.unwrap_or(i64::MAX)),
            Self::Unknown => (2, 0),
        }
    }
}

/// A default branch red now, as the top line's badge says it (NEX-292):
/// a row of `CiBoard::red`, in its order, without what the badge does
/// not show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedMain {
    pub repo: String,
    /// When its first red commit landed. `None`: the stored runs do not
    /// say how long, as when no green run is stored.
    pub since_ms: Option<i64>,
    /// This repo's last successful landed sync. `None`: it never had one.
    pub synced_at_ms: Option<i64>,
}

impl RedMain {
    pub fn of(b: &BranchRow, synced_at_ms: Option<i64>) -> Self {
        let since_ms = match b.red_since {
            RedSince::Commit { at_ms, .. } => at_ms,
            RedSince::NoGreenSince(_) | RedSince::Unknown => None,
        };
        Self {
            repo: b.tip.repo.clone(),
            since_ms,
            synced_at_ms,
        }
    }
}

/// The default branches of my world whose CI settled: the red ones, as
/// `branches` gives them, and the repos of the ones that pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mains {
    pub red: Vec<RedMain>,
    pub passing: Vec<String>,
    /// The last commit each repo's branch was red at: a read's own, and
    /// those of the reads before it (`next`).
    pub red_tips: std::collections::HashMap<String, String>,
}

impl Mains {
    /// A branch that passes in `self` is red in `now`, a later read
    /// (NEX-268). A branch `self` did not know, such as a repo's first
    /// read or one a scope hid, did not turn red. Nor did one that is red
    /// at the commit it was last red at: while that commit's CI runs
    /// again, the commit before it decides the branch, and can pass.
    pub fn turned_red(&self, now: &Self) -> bool {
        let again = |repo: &String| {
            let last = self.red_tips.get(repo);
            last.is_some() && last == now.red_tips.get(repo)
        };
        now.red
            .iter()
            .any(|r| self.passing.contains(&r.repo) && !again(&r.repo))
    }

    /// `now` follows this read. Whether a main turned red.
    pub fn next(&mut self, mut now: Self) -> bool {
        let turned = self.turned_red(&now);
        for (repo, oid) in std::mem::take(&mut self.red_tips) {
            now.red_tips.entry(repo).or_insert(oid);
        }
        *self = now;
        turned
    }
}

/// Whether the front-end needs `now` after it got `sent`. What it says
/// changed: always. Only the sync times moved: not at every sync, but
/// once a time it holds is `every_ms` old. It judges staleness from those
/// times, so a healthy sync must reach it before they pass the limit.
pub fn red_mains_news(sent: &[RedMain], now: &[RedMain], now_ms: i64, every_ms: i64) -> bool {
    let same = |a: &RedMain, b: &RedMain| a.repo == b.repo && a.since_ms == b.since_ms;
    let said = sent.len() == now.len() && sent.iter().zip(now).all(|(a, b)| same(a, b));
    let aged = sent
        .iter()
        .any(|r| r.synced_at_ms.is_none_or(|at| now_ms - at >= every_ms));
    !said || (aged && sent != now)
}

/// One of my PRs in a merge queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRow {
    pub pr: crate::cache::PrSummary,
    pub entry: crate::merge::QueueEntry,
    /// When the detail that read it was fetched.
    pub read_at_ms: i64,
}

/// Whether a PR's CI belongs on the board, and its group: failing, then
/// running, then waiting for approval.
pub fn board_rank(ci: CiNow) -> Option<(u8, gic_proto::CiState)> {
    use gic_proto::CiState::{Error, Expected, Failure, Pending};
    match ci {
        CiNow::Known(Some(s @ (Failure | Error))) => Some((0, s)),
        CiNow::Known(Some(s @ Pending)) => Some((1, s)),
        CiNow::Known(Some(s @ Expected)) => Some((2, s)),
        _ => None,
    }
}

/// Landed commits the board reads per repo, newest first.
pub const BRANCH_ROWS: usize = 20;

/// Landed commits it reads when none of the newest settles the branch
/// (#662): a busy branch can have more than `BRANCH_ROWS` commits whose CI
/// still runs, and is red or green all the same.
pub const BRANCH_ROWS_DEEP: usize = 200;

/// The board's PR parts from my open PRs (in the search's order, newest
/// update first) and their stored details.
pub fn mine(
    prs: Vec<crate::cache::PrSummary>,
    details: &std::collections::HashMap<gic_proto::PrId, crate::cache::PrDetailView>,
    now_ms: i64,
) -> (Vec<BoardRow>, usize, Vec<QueueRow>) {
    let mut unknown = 0;
    let mut ranked = Vec::new();
    let mut queue = Vec::new();
    for pr in prs {
        let detail = details.get(&pr.id);
        if let (crate::merge::Verdict::InQueue(entry), _) = crate::merge::of(&pr, detail) {
            queue.push(QueueRow {
                pr: pr.clone(),
                entry,
                read_at_ms: detail.map_or(0, |d| d.fetched_at_ms),
            });
        }
        let ci = pr.details.as_ref().map(|d| d.ci(now_ms));
        match ci.and_then(board_rank) {
            Some((rank, state)) => ranked.push((rank, state, pr)),
            None if matches!(ci, None | Some(CiNow::Unknown(_))) => unknown += 1,
            None => {}
        }
    }
    // Stable: within a group the search's order.
    ranked.sort_by_key(|r| r.0);
    let rows = ranked
        .into_iter()
        .map(|(_, ci, pr)| BoardRow {
            detail: details.get(&pr.id).cloned(),
            pr,
            ci,
        })
        .collect();
    queue.sort_by(|a, b| {
        a.pr.pr_ref
            .full_name
            .cmp(&b.pr.pr_ref.full_name)
            .then(a.entry.position.cmp(&b.entry.position))
    });
    (rows, unknown, queue)
}

/// A default branch's state from its newest landed commits (newest
/// first): its newest commit whose CI settled, as `:landed` and alerts
/// read it (`LandedRow::ci_at`). `None`: no settled CI, so not known.
/// Running, cancelled and "no runs" settle nothing: a commit without a
/// run is not green. A red tip whose every red is no longer current
/// (`RedWorkflow::lapsed`: stale, #907, or not named by a newer rollup,
/// #905) is not known either, never green (review of the #905/#907
/// plan); a red that is no longer current never says since when.
pub fn branch(rows: &[crate::landed::LandedRow], now_ms: i64) -> Option<BranchRow> {
    use crate::landed::Ci;
    let at = rows
        .iter()
        .position(|r| matches!(r.ci_at(now_ms), Ci::Pass | Ci::Fail))?;
    let tip = rows[at].clone();
    let current: Vec<&crate::landed::RedWorkflow> =
        tip.red.iter().filter(|w| !w.lapsed(now_ms)).collect();
    if !tip.red.is_empty() && current.is_empty() {
        return None;
    }
    let red_since = if current.iter().any(|w| w.last_green.is_none()) {
        RedSince::NoGreenSince(current.iter().filter_map(|w| w.runs_from_ms).min())
    } else {
        // The workflow red the longest decides. One with no stored start
        // may be the oldest: then how long is not known (NEX-292).
        current
            .iter()
            .map(|w| {
                (
                    w.first_red_at_ms.unwrap_or(i64::MIN),
                    w.red_since.clone().unwrap_or_else(|| tip.oid.clone()),
                    w.first_red_at_ms,
                )
            })
            .min()
            .map_or(RedSince::Unknown, |(_, oid, at_ms)| RedSince::Commit {
                oid,
                at_ms,
            })
    };
    Some(BranchRow {
        tip,
        newer: at,
        red_since,
    })
}

/// Each default branch by its repo: the commit that says it, and whether
/// that commit's CI failed.
pub type MainStates = std::collections::BTreeMap<String, (String, bool)>;

/// The default branches now, for the badge and the alert (#662): one read,
/// so both say the same.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllMains {
    /// Those red, red the longest first, with their repo's ID.
    pub red: Vec<(u64, RedMain)>,
    pub states: MainStates,
    /// The ID of each repo in `states`.
    pub ids: std::collections::BTreeMap<String, u64>,
}

impl AllMains {
    /// The repos of `scope` alone, for the badge: the alert reads more
    /// than the scope holds, and a branch outside it never turns the badge
    /// red (NEX-268).
    pub fn scoped(&self, scope: &std::collections::HashSet<u64>) -> Mains {
        let within = |repo: &String| self.ids.get(repo).is_some_and(|id| scope.contains(id));
        let (mut passing, mut red_tips) = (Vec::new(), std::collections::HashMap::new());
        for (repo, (oid, red)) in self.states.iter().filter(|(r, _)| within(r)) {
            if *red {
                red_tips.insert(repo.clone(), oid.clone());
            } else {
                passing.push(repo.clone());
            }
        }
        Mains {
            red: self
                .red
                .iter()
                .filter(|(id, _)| scope.contains(id))
                .map(|(_, r)| r.clone())
                .collect(),
            passing,
            red_tips,
        }
    }
}

/// Whether each repo's default branch is red (#662), by `branch`: the one
/// rule of the badge, `:ci` and the alert. `repos`: each repo's newest
/// landed commits, newest first. A repo with no settled CI is left out.
pub fn main_states(repos: &[Vec<crate::landed::LandedRow>], now_ms: i64) -> MainStates {
    repos
        .iter()
        .filter_map(|rows| branch(rows, now_ms))
        .map(|b| {
            let red = b.tip.ci_at(now_ms) == crate::landed::Ci::Fail;
            (b.tip.repo, (b.tip.oid, red))
        })
        .collect()
}

/// Whether an older row than `rows` can settle the branch (`branch`):
/// `rows` is a whole first read, none of them settles it, and the CI of one
/// runs or was cancelled. A repo without CI has none to find, and one whose
/// CI is not known (a failed sync, old rows) stays so at any depth.
pub fn read_deeper(rows: &[crate::landed::LandedRow], now_ms: i64) -> bool {
    use crate::landed::Ci;
    rows.len() == BRANCH_ROWS
        && rows
            .iter()
            .all(|r| !matches!(r.ci_at(now_ms), Ci::Pass | Ci::Fail))
        && rows
            .iter()
            .any(|r| r.ci_at(now_ms).not_finished() || r.ci_at(now_ms) == Ci::Cancelled)
}

/// The board's branch parts: red branches, branches that passed on a
/// retry, and how many repos had no settled CI.
pub fn branches(
    repos: Vec<Vec<crate::landed::LandedRow>>,
    now_ms: i64,
) -> (Vec<BranchRow>, Vec<BranchRow>, usize) {
    use crate::landed::Ci;
    let mut red = Vec::new();
    let mut retried = Vec::new();
    let mut unknown = 0;
    for rows in repos {
        match branch(&rows, now_ms) {
            None => unknown += 1,
            Some(b) if b.tip.ci_at(now_ms) == Ci::Fail => red.push(b),
            Some(b) if !b.tip.passed_on_retry.is_empty() => retried.push(b),
            Some(_) => {}
        }
    }
    red.sort_by(|a, b| {
        a.red_since
            .order()
            .cmp(&b.red_since.order())
            .then(a.tip.repo.cmp(&b.tip.repo))
    });
    retried.sort_by(|a, b| a.tip.repo.cmp(&b.tip.repo));
    (red, retried, unknown)
}

/// NEX-162: the `:ci` board's parts, from stored facts only.
#[cfg(test)]
mod board_tests {
    use super::*;
    use crate::cache::{PrDetailView, PrDetailsView, PrSummary};
    use crate::landed::{Ci, LandedRow, PrLink, RedWorkflow, Release, RevertLink};
    use gic_proto::{CiState, Host, PrId, PrRef, PrState};
    use std::collections::HashMap;

    const NOW: i64 = 1_790_000_000_000;
    const HOUR: i64 = 3_600_000;

    /// #662: the alert's read holds more than the scope. A branch outside
    /// the scope turns red in the same read: the badge does not pulse. One
    /// within the scope does.
    #[test]
    fn a_branch_outside_the_scope_never_turns_the_badge_red() {
        let read = |inside: bool, outside: bool| {
            let red = |id: u64, repo: &str, on: bool| {
                on.then(|| {
                    let r = RedMain {
                        repo: repo.into(),
                        since_ms: None,
                        synced_at_ms: Some(NOW),
                    };
                    (id, r)
                })
            };
            AllMains {
                red: [red(1, "org/in", inside), red(2, "org/out", outside)]
                    .into_iter()
                    .flatten()
                    .collect(),
                states: [("org/in", inside), ("org/out", outside)]
                    .map(|(r, red)| (r.to_owned(), (format!("{r}{red}"), red)))
                    .into(),
                ids: [("org/in".to_owned(), 1), ("org/out".to_owned(), 2)].into(),
            }
            .scoped(&[1].into())
        };
        let mut seen = Mains::default();
        assert!(!seen.next(read(false, false)));
        let outside = read(false, true);
        assert_eq!(outside.passing, ["org/in"]);
        assert!(outside.red.is_empty() && outside.red_tips.is_empty());
        assert!(!seen.next(outside), "outside the scope");
        assert!(seen.next(read(true, true)), "within the scope");
    }

    /// NEX-268: a re-run of the red commit. While it runs, the commit
    /// before decides and the branch reads passing; that it fails again is
    /// no news. Another commit's failure is.
    #[test]
    fn a_re_run_of_the_red_commit_does_not_turn_main_red_again() {
        let red = |oid: &str| Mains {
            red: vec![RedMain {
                repo: "org/app".into(),
                since_ms: None,
                synced_at_ms: Some(NOW),
            }],
            passing: vec![],
            red_tips: [("org/app".to_owned(), oid.to_owned())].into(),
        };
        let green = || Mains {
            passing: vec!["org/app".into()],
            ..Mains::default()
        };
        let mut seen = Mains::default();
        assert!(!seen.next(green()));
        assert!(seen.next(red("c2")), "it turned red");
        assert!(!seen.next(green()), "c2 runs again");
        assert!(!seen.next(red("c2")), "and fails again");
        assert!(!seen.next(green()));
        assert!(!seen.next(green()), "more reads while it runs");
        assert!(!seen.next(red("c2")));
        assert!(!seen.next(red("c3")), "red all along");
        assert!(!seen.next(green()));
        assert!(seen.next(red("c4")), "another commit");
        // Red in the cache at the start, then the re-run.
        let mut seen = Mains::default();
        assert!(!seen.next(red("c2")));
        assert!(!seen.next(green()));
        assert!(!seen.next(red("c2")));
    }

    fn pr(repo: &str, number: u64, ci: Option<CiState>, known: bool) -> PrSummary {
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
            title: format!("PR {number}"),
            author_login: Some("me".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 1,
            updated_at_ms: NOW - number as i64,
            fetched_at_ms: NOW,
            details: Some(PrDetailsView {
                runs: None,
                stack: None,
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: ci,
                head_sha: Some(format!("{number:040}")),
                fetched_at_ms: NOW,
                ci_known: known,
                ci_at_ms: NOW,
                waiting: None,
                waiting_not_known: None,
                asked_at_ms: None,
                since: None,
                links: None,
                head_at_ms: Some(NOW),
                retention: Retention::default(),
                review_known: true,
                opinions: None,
                size: None,
                mergeable: None,
                areas: None,
                auto_merge: None,
            }),
            seen_ms: None,
        }
    }

    fn queued(head: &str, position: u32) -> PrDetailView {
        PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            fetched_at_ms: NOW - 5,
            pr_updated_at_ms: None,
            checks_at_ms: NOW - 5,
            head_sha: Some(head.into()),
            checks: vec![],
            checks_total: 0,
            check_medians: Vec::new(),
            run_again: Vec::new(),
            events_known: true,
            merge: Some(crate::merge::MergeFacts {
                auto_merge: Default::default(),
                state: Some("UNKNOWN".into()),
                mergeable: None,
                queue: Some(crate::merge::QueueEntry {
                    position,
                    state: "AWAITING_CHECKS".into(),
                    eta_secs: Some(600),
                }),
                rules: None,
                below: None,
            }),
            reviews: vec![],
            opinions: None,
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            stack_layers: None,
            conversation: None,
            life: None,
        }
    }

    /// My PRs: failing, then running, then waiting for approval, each in
    /// the search's order. Unknown CI is counted, never listed, never
    /// green; passing CI is not on the board.
    #[test]
    fn my_prs_group_failing_running_waiting_and_count_unknown() {
        let mut expired = pr("o/a", 5, None, true);
        expired.details.as_mut().unwrap().head_at_ms = Some(NOW - 10 * DAY_MS);
        let mut bare = pr("o/a", 7, None, true);
        bare.details = None;
        // The search's order: a waiting PR before a running one.
        let prs = vec![
            pr("o/a", 3, Some(CiState::Expected), true),
            pr("o/a", 1, Some(CiState::Pending), true),
            pr("o/a", 2, Some(CiState::Failure), true),
            pr("o/a", 4, Some(CiState::Success), true),
            expired,
            pr("o/a", 6, Some(CiState::Error), true),
            bare,
            pr("o/a", 8, Some(CiState::Failure), false),
        ];
        let (rows, unknown, queue) = mine(prs, &HashMap::new(), NOW);
        let got: Vec<(u64, CiState)> = rows.iter().map(|r| (r.pr.id.number, r.ci)).collect();
        assert_eq!(
            got,
            [
                (2, CiState::Failure),
                (6, CiState::Error),
                (1, CiState::Pending),
                (3, CiState::Expected),
            ]
        );
        assert_eq!(unknown, 3, "expired history, no details, not read");
        assert!(queue.is_empty());
    }

    /// A PR in a merge queue shows its position, by repo and position.
    /// A queue entry read for an older head is not this head's.
    #[test]
    fn my_queued_prs_show_their_position() {
        let a = pr("o/b", 1, Some(CiState::Success), true);
        let b = pr("o/a", 2, Some(CiState::Success), true);
        let c = pr("o/a", 3, Some(CiState::Success), true);
        let old = pr("o/a", 4, Some(CiState::Success), true);
        let details: HashMap<_, _> = [
            (a.id.clone(), queued(&format!("{:040}", 1), 1)),
            (b.id.clone(), queued(&format!("{:040}", 2), 4)),
            (c.id.clone(), queued(&format!("{:040}", 3), 2)),
            (old.id.clone(), queued(&"f".repeat(40), 1)),
        ]
        .into();
        let (_, _, queue) = mine(vec![a, b, c, old], &details, NOW);
        let got: Vec<(String, u64, u32)> = queue
            .iter()
            .map(|q| {
                (
                    q.pr.pr_ref.full_name.clone(),
                    q.pr.id.number,
                    q.entry.position,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("o/a".to_owned(), 3, 2),
                ("o/a".to_owned(), 2, 4),
                ("o/b".to_owned(), 1, 1)
            ]
        );
        assert_eq!(queue[0].read_at_ms, NOW - 5);
    }

    fn landed(repo: &str, oid: char, at: i64, ci: Ci) -> LandedRow {
        LandedRow {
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
            repo: repo.into(),
            oid: oid.to_string().repeat(40),
            headline: "h".into(),
            author_login: None,
            landed_at_ms: at,
            kind: "pr_merge".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::Pr(1),
            ci,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: RevertLink::None,
            revert: crate::landed::RevertState::None,
            retention: Retention::of(90),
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

    fn red(name: &str, since: Option<char>, green: bool, at: Option<i64>) -> RedWorkflow {
        RedWorkflow {
            name: name.into(),
            red_since: since.map(|c| c.to_string().repeat(40)),
            last_green: green.then(|| "0".repeat(40)),
            green_before: false,
            runs_from_ms: Some(NOW - 30 * DAY_MS),
            changes: vec![],
            changes_total: 0,
            green_again: None,
            green_on_retry: None,
            still_red: false,
            first_red_at_ms: at,
            last_run_ms: None,
            no_run_after: None,
            not_named_after: None,
        }
    }

    /// A branch is red when its newest settled CI fails, red since the
    /// first red commit of the workflow red the longest; with no green
    /// run stored, since at least the runs' reach. Running and unknown CI
    /// settle nothing; a branch with none settled is not known, never
    /// green. A green tip that passed on a retry gic saw is apart.
    #[test]
    fn red_branches_say_since_when_and_unknown_is_never_green() {
        let mut tip = landed("o/app", 'b', NOW - HOUR, Ci::Fail);
        tip.red = vec![
            red("Lint", None, true, Some(NOW - HOUR)),
            red("Tests", Some('a'), true, Some(NOW - 3 * HOUR)),
        ];
        let app = vec![landed("o/app", 'c', NOW, Ci::Running), tip];
        let mut lost = landed("o/lib", 'd', NOW - 2 * HOUR, Ci::Fail);
        lost.red = vec![red("Build", None, false, None)];
        let mut retried = landed("o/web", 'e', NOW - HOUR, Ci::Pass);
        retried.passed_on_retry = vec!["Tests".into()];
        let green = vec![landed("o/api", 'f', NOW, Ci::Pass)];
        // Old commits without runs: deleted history, not green.
        let unknown = vec![
            landed("o/old", '1', NOW - 100 * DAY_MS, Ci::NoRuns),
            landed("o/old", '2', NOW - 101 * DAY_MS, Ci::Unknown),
        ];
        let off_chain = vec![landed("o/zed", '3', NOW, Ci::Fail)];
        // One workflow's start is stored and one's is not: the other may
        // be the older, so a known time must not say how long.
        let mut mixed = landed("o/mix", '4', NOW - HOUR, Ci::Fail);
        mixed.red = vec![
            red("Lint", Some('4'), true, Some(NOW - HOUR)),
            red("Tests", Some('5'), true, None),
        ];
        let (reds, retries, not_known) = branches(
            vec![
                app,
                vec![lost],
                vec![retried],
                green,
                unknown,
                off_chain,
                vec![mixed],
            ],
            NOW,
        );
        let got: Vec<(&str, usize, &RedSince)> = reds
            .iter()
            .map(|b| (b.tip.repo.as_str(), b.newer, &b.red_since))
            .collect();
        assert_eq!(
            got,
            [
                ("o/lib", 0, &RedSince::NoGreenSince(Some(NOW - 30 * DAY_MS))),
                (
                    "o/app",
                    1,
                    &RedSince::Commit {
                        oid: "a".repeat(40),
                        at_ms: Some(NOW - 3 * HOUR)
                    }
                ),
                (
                    "o/mix",
                    0,
                    &RedSince::Commit {
                        oid: "5".repeat(40),
                        at_ms: None
                    }
                ),
                ("o/zed", 0, &RedSince::Unknown),
            ]
        );
        assert_eq!(
            retries
                .iter()
                .map(|b| b.tip.repo.as_str())
                .collect::<Vec<_>>(),
            ["o/web"]
        );
        assert_eq!(not_known, 1, "o/old has no settled CI");
        // NEX-292: the top line says how long only from a stored time of
        // the first red commit: no green run stored is no "how long".
        let badge: Vec<RedMain> = reds.iter().map(|b| RedMain::of(b, Some(NOW))).collect();
        let shown: Vec<(&str, Option<i64>)> = badge
            .iter()
            .map(|r| (r.repo.as_str(), r.since_ms))
            .collect();
        assert_eq!(
            shown,
            [
                ("o/lib", None),
                ("o/app", Some(NOW - 3 * HOUR)),
                ("o/mix", None),
                ("o/zed", None),
            ]
        );
    }

    /// A partial first sync can store red facts without a successful sync time.
    #[test]
    fn a_red_branchs_first_successful_sync_reaches_the_badge() {
        let unknown = RedMain {
            repo: "o/a".into(),
            since_ms: None,
            synced_at_ms: None,
        };
        let known = RedMain {
            synced_at_ms: Some(NOW),
            ..unknown.clone()
        };
        assert!(!red_mains_news(
            std::slice::from_ref(&unknown),
            std::slice::from_ref(&unknown),
            NOW,
            30_000
        ));
        assert!(red_mains_news(&[unknown], &[known], NOW, 30_000));
    }

    /// #662: per repo, the newest landed commit with settled CI decides;
    /// a repo with none is left out.
    #[test]
    fn the_newest_settled_landing_decides() {
        let repos = [
            // Newest first: o/a runs, then failed; o/b passed, then failed.
            vec![
                landed("o/a", 'b', NOW, Ci::Running),
                landed("o/a", 'a', NOW - HOUR, Ci::Fail),
            ],
            vec![
                landed("o/b", 'b', NOW, Ci::Pass),
                landed("o/b", 'a', NOW - HOUR, Ci::Fail),
            ],
            vec![landed("o/c", 'a', NOW, Ci::Unknown)],
            vec![],
        ];
        let red = repos[0][1].oid.clone();
        let green = repos[1][0].oid.clone();
        let want = [
            ("o/a".to_owned(), (red, true)),
            ("o/b".to_owned(), (green, false)),
        ];
        assert_eq!(main_states(&repos, NOW), want.into());
    }

    /// Review of #707: the deeper read is for a branch whose newest commits
    /// run or were cancelled; CI that is not known, or no CI, stays so at
    /// any depth.
    #[test]
    fn only_running_or_cancelled_ci_reads_deeper() {
        let rows = |ci: Ci, n: usize| vec![landed("o/a", 'a', NOW, ci); n];
        for (ci, deeper) in [
            (Ci::Running, true),
            // #870: CI that waits, or has not finished, still runs on.
            (Ci::Waiting, true),
            (Ci::Pending, true),
            (Ci::Cancelled, true),
            (Ci::Unknown, false),
            (Ci::NoRuns, false),
            (Ci::Pass, false),
        ] {
            assert_eq!(read_deeper(&rows(ci, BRANCH_ROWS), NOW), deeper, "{ci:?}");
        }
        assert!(!read_deeper(&rows(Ci::Running, BRANCH_ROWS - 1), NOW));
        let mut mixed = rows(Ci::Unknown, BRANCH_ROWS - 1);
        mixed.extend(rows(Ci::Running, 1));
        assert!(read_deeper(&mixed, NOW));
    }

    /// NEX-292: what the badge says goes out at once. A newer sync time
    /// alone goes out only once the held time is old, so a sync every
    /// 15 s is no update every 15 s, and the held time never reaches the
    /// stale limit. A repo that fails has no newer time: nothing goes out.
    #[test]
    fn red_mains_go_out_when_they_change_or_their_time_gets_old() {
        const EVERY: i64 = 30_000;
        let main = |repo: &str, since, synced| RedMain {
            repo: repo.into(),
            since_ms: since,
            synced_at_ms: synced,
        };
        let sent = [main("o/a", Some(1), Some(NOW))];
        let news = |now: &[RedMain], at| red_mains_news(&sent, now, at, EVERY);
        assert!(!news(&sent, NOW + 90_000), "a failing repo: no newer time");
        let later = [main("o/a", Some(1), Some(NOW + 15_000))];
        assert!(!news(&later, NOW + 15_000), "the time is not old yet");
        assert!(news(&later, NOW + EVERY), "the held time is old");
        assert!(news(&[], NOW), "green again");
        assert!(
            news(&[main("o/b", Some(1), Some(NOW))], NOW),
            "another repo"
        );
        assert!(news(&[main("o/a", None, Some(NOW))], NOW), "another time");
        assert!(news(&[sent[0].clone(), sent[0].clone()], NOW), "one more");
        assert!(!red_mains_news(&[], &[], NOW, EVERY), "still none");
    }
}
