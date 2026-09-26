//! What landed on the default branch (NEX-50): the commits each push or
//! merge put there, with their PR and the CI that ran on them.
//!
//! Research: `docs/research/engineering/20-flow-market-and-inbox.md`.
//! - The landing time is the activity event's time (NEX-48), never the
//!   commit date. The commits of one landing are the first-parent chain
//!   from the event's `after` back to its `before`.
//! - CI comes from the Actions runs list, `push` and `merge_group` only:
//!   check suites also carry issue and comment workflows (a tip commit on
//!   cli/cli had 160). A commit without runs has "no runs", which is not
//!   "no CI": other CI apps are not read.
//! - What is not known reads unknown: a PR list that stopped early, a
//!   runs list that does not reach back to the landing.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::events::EventRecord;

/// Landings are mapped this far back (and `:landed` shows at most this).
pub const REACH: Duration = Duration::from_secs(30 * 24 * 3600);

/// History pages (100 commits each) read in one sync of one repo.
pub const MAX_HISTORY_PAGES: usize = 10;

/// The event kinds that move a default branch.
pub const LANDING_KINDS: [&str; 4] = ["push", "pr_merge", "merge_queue_merge", "force_push"];

/// A commit of the default branch's history, as the host reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainCommit {
    pub oid: String,
    /// The first parent; `None` for a root commit.
    pub parent: Option<String>,
    pub headline: String,
    pub author_login: Option<String>,
}

/// One page of the default branch's history, newest first. It holds
/// every ancestor, not only first parents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainHistory {
    /// The branch name, for example `main`.
    pub branch: String,
    pub tip: String,
    pub commits: Vec<MainCommit>,
    /// The cursor of the next, older page.
    pub next: Option<String>,
}

/// A merged PR and the commit its merge put on the base branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPr {
    pub number: u64,
    pub merge_oid: String,
}

/// Merged PRs into the default branch, newest updated first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPrs {
    pub prs: Vec<MergedPr>,
    /// The list holds every PR merged since the time asked for.
    pub complete: bool,
}

/// What the host says about one commit's PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrLink {
    Pr(u64),
    /// No PR is associated: a direct push.
    None,
    Unknown,
}

/// One GitHub Actions run, as the host reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    pub run_id: u64,
    pub workflow_id: u64,
    pub name: String,
    /// `push` or `merge_group`.
    pub event: String,
    pub head_sha: String,
    /// `queued`, `in_progress`, `completed`, … verbatim.
    pub status: String,
    pub conclusion: Option<String>,
    pub attempt: u32,
    pub created_at_ms: i64,
}

/// One page of the runs list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunsPage {
    NotModified,
    Page {
        runs: Vec<WorkflowRun>,
        /// Fewer runs than a full page: this was the last one.
        last: bool,
        etag: Option<String>,
    },
}

/// The CI state of one landed commit, over its `push` and `merge_group`
/// workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ci {
    Pass,
    Fail,
    Running,
    Cancelled,
    /// The runs list reaches back to the landing and holds no run.
    NoRuns,
    Unknown,
}

impl Ci {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Running => "running",
            Self::Cancelled => "cancelled",
            Self::NoRuns => "no runs",
            Self::Unknown => "unknown",
        }
    }
}

/// The state of a commit from its runs. Each workflow counts once, by its
/// newest run; `complete`: the runs list reaches back to the landing.
pub fn ci_of(runs: &[&WorkflowRun], complete: bool) -> Ci {
    let mut newest: HashMap<u64, &WorkflowRun> = HashMap::new();
    for r in runs {
        let e = newest.entry(r.workflow_id).or_insert(r);
        if (r.created_at_ms, r.run_id, r.attempt) > (e.created_at_ms, e.run_id, e.attempt) {
            *e = r;
        }
    }
    if newest.is_empty() {
        return if complete { Ci::NoRuns } else { Ci::Unknown };
    }
    let failed = |r: &&WorkflowRun| {
        matches!(
            r.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure")
        )
    };
    let runs: Vec<&WorkflowRun> = newest.into_values().collect();
    if runs.iter().any(failed) {
        Ci::Fail
    } else if runs.iter().any(|r| r.status != "completed") {
        Ci::Running
    } else if runs
        .iter()
        .any(|r| r.conclusion.as_deref() == Some("cancelled"))
    {
        Ci::Cancelled
    } else if runs.iter().all(|r| {
        matches!(
            r.conclusion.as_deref(),
            Some("success" | "neutral" | "skipped")
        )
    }) {
        Ci::Pass
    } else {
        // A conclusion we do not know, such as `action_required` or
        // `stale`: say so rather than guess.
        Ci::Unknown
    }
}

/// One commit an event put on the default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub oid: String,
    pub event_key: String,
    pub landed_at_ms: i64,
    /// Its place in the event's chain: 0 is the event's `after`.
    pub position: u32,
}

/// What `landings` found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Mapped {
    pub landings: Vec<Landing>,
    /// Events whose commits are all mapped.
    pub done: Vec<String>,
    /// Events whose chain ran past the history read: read more.
    pub cut: Vec<String>,
    /// Events whose `after` is not on the branch (a later force push
    /// removed it) or that carry no commit.
    pub gone: Vec<String>,
}

/// The first-parent chain from `tip`, within `history`.
pub fn first_parents(tip: &str, history: &[MainCommit]) -> Vec<MainCommit> {
    let by: HashMap<&str, &MainCommit> = history.iter().map(|c| (c.oid.as_str(), c)).collect();
    let mut chain = Vec::new();
    let mut at = Some(tip);
    while let Some(oid) = at {
        let Some(c) = by.get(oid) else { break };
        chain.push((*c).clone());
        at = c.parent.as_deref();
    }
    chain
}

/// Assign the commits of `chain` (first parents from the tip) to the
/// events that landed them. `events` are default-branch events, newest
/// first. A force push lands only its `after`: which of its commits were
/// new is not known. `chain_complete`: the chain reaches the branch's
/// root, so a chain that ends is not cut.
pub fn landings(chain: &[MainCommit], events: &[EventRecord], chain_complete: bool) -> Mapped {
    let index: HashMap<&str, usize> = chain
        .iter()
        .enumerate()
        .map(|(i, c)| (c.oid.as_str(), i))
        .collect();
    let mut taken: HashSet<usize> = HashSet::new();
    let mut out = Mapped::default();
    for e in events {
        let after = e.after_oid.as_deref().filter(|a| !is_zero(a));
        let Some(&start) = after.and_then(|a| index.get(a)) else {
            if after.is_none() || chain_complete {
                out.gone.push(e.key.clone());
            } else {
                out.cut.push(e.key.clone());
            }
            continue;
        };
        let before = e.before_oid.as_deref().filter(|b| !is_zero(b));
        let mut i = start;
        let mut position = 0;
        let finished = loop {
            if i >= chain.len() {
                break chain_complete;
            }
            if Some(chain[i].oid.as_str()) == before || taken.contains(&i) {
                break true;
            }
            taken.insert(i);
            out.landings.push(Landing {
                oid: chain[i].oid.clone(),
                event_key: e.key.clone(),
                landed_at_ms: e.occurred_at_ms,
                position,
            });
            position += 1;
            if e.kind == "force_push" {
                break true;
            }
            i += 1;
        };
        if finished {
            out.done.push(e.key.clone());
        } else {
            out.cut.push(e.key.clone());
        }
    }
    out
}

/// Rows `:landed` shows at most.
pub const FEED_LIMIT: usize = 500;

/// The default window of `:landed`.
pub const DEFAULT_SINCE: Duration = Duration::from_secs(24 * 3600);

/// What `:landed` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub repo: Option<String>,
    /// At most `REACH`.
    pub since: Duration,
}

impl Filter {
    /// From the grammar's arguments.
    pub fn from_args(a: &crate::grammar::LandedArgs) -> Result<Self, String> {
        let since = match &a.since {
            None => DEFAULT_SINCE,
            Some(s) => match crate::events::Since::parse(s)? {
                crate::events::Since::Ago(d) if d <= REACH => d,
                crate::events::Since::Ago(_) => {
                    return Err(format!(
                        "`{s}` is too far back; :landed reaches {} days",
                        REACH.as_secs() / 86_400
                    ));
                }
                crate::events::Since::LastLooked => {
                    return Err("`last` works only in :activity; use 30m, 12h or 7d".into());
                }
            },
        };
        Ok(Self {
            repo: a.repo.clone(),
            since,
        })
    }
}

/// One landed commit, as `:landed` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedRow {
    pub repo: String,
    pub oid: String,
    pub headline: String,
    pub author_login: Option<String>,
    /// The landing event: its time, kind and who did it.
    pub landed_at_ms: i64,
    pub kind: String,
    pub actor_login: Option<String>,
    /// Its place in its landing: 0 is the tip the event put there.
    pub position: u32,
    pub pr: PrLink,
    pub ci: Ci,
    /// The workflows whose newest run failed, by name.
    pub failed: Vec<String>,
}

/// What `:landed` shows, and how far to trust it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    /// Newest landing first, then by place in the landing.
    pub rows: Vec<LandedRow>,
    /// Landed commits that match, which can exceed `rows.len()`.
    pub total: u64,
    /// The window's start.
    pub since_ms: i64,
    /// Repos with a landed sync, and those whose last try failed.
    pub repos: u64,
    pub failing: u64,
    /// Repos of my world with no landed sync yet.
    pub unsynced: u64,
    /// The stalest repo's last successful landed sync.
    pub synced_at_ms: Option<i64>,
    /// The event store is complete from here on, over the same repos.
    pub complete_since_ms: Option<i64>,
    /// Landing events in the window not mapped yet, too deep to map, or
    /// whose commits left the branch.
    pub pending: u64,
    pub unreached: u64,
    pub gone: u64,
    /// Why the last sync of my world stopped or left repos out, if it did
    /// (NEX-52). Filled in by the session, not the cache.
    pub problem: Option<String>,
}

/// Runs-list pages read per event kind in one sync.
pub const MAX_RUN_PAGES: u32 = 5;

/// A landed commit, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedCommit {
    pub oid: String,
    pub event_key: String,
    pub position: u32,
    pub headline: String,
    pub author_login: Option<String>,
    pub pr: PrLink,
}

/// What an event's mapping ended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventState {
    Done,
    /// Its commit is not on the branch any more.
    Gone,
    /// Its commits lie deeper than the history read.
    Unreached,
}

impl EventState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Gone => "gone",
            Self::Unreached => "unreached",
        }
    }
}

/// Where one repo's landed data stands, and what it still needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedWork {
    pub node_id: String,
    /// The default branch, once known.
    pub branch: Option<String>,
    pub push_etag: Option<String>,
    pub queue_etag: Option<String>,
    pub push_since_ms: Option<i64>,
    pub queue_since_ms: Option<i64>,
    /// Landing events in reach not mapped yet, newest first: on the
    /// default branch once it is known, on any ref before.
    pub unmapped: Vec<EventRecord>,
    /// Commits landed in reach: their CI may still change.
    pub active: bool,
}

/// One repo's landed sync, to store in one transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoLanded {
    pub repo_db_id: u64,
    pub branch: Option<String>,
    pub commits: Vec<LandedCommit>,
    pub events: Vec<(String, EventState)>,
    pub runs: Vec<WorkflowRun>,
    /// `None`: the list was not read, or answered 304; keep what is stored.
    pub push: Option<RunsRead>,
    pub queue: Option<RunsRead>,
}

/// One runs list, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunsRead {
    pub etag: Option<String>,
    /// The stored runs hold every run created from here on.
    pub since_ms: Option<i64>,
}

/// The UTC day of `ms` as `YYYY-MM-DD`, and its first millisecond.
pub fn utc_day(ms: i64) -> (String, i64) {
    let days = ms.div_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (format!("{y:04}-{m:02}-{d:02}"), days * 86_400_000)
}

/// Sync what landed in one repo: map new landing events to commits, find
/// their PRs, and read the Actions runs on the branch. Nothing is stored
/// on an error; the caller records the failure.
pub async fn sync_repo<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    now_ms: i64,
) -> crate::Result<RepoLanded> {
    let from = now_ms - REACH.as_millis() as i64;
    let work = cache.landed_work(repo_db_id, from).await?;
    let on = |branch: &str| {
        let r = format!("refs/heads/{branch}");
        work.unmapped
            .iter()
            .filter(|e| e.git_ref == r)
            .cloned()
            .collect::<Vec<_>>()
    };
    let needs_history = match &work.branch {
        Some(b) => !on(b).is_empty(),
        None => !work.unmapped.is_empty(),
    };
    let mut out = RepoLanded {
        repo_db_id,
        branch: work.branch.clone(),
        commits: Vec::new(),
        events: Vec::new(),
        runs: Vec::new(),
        push: None,
        queue: None,
    };
    // Nothing landed in reach: record the sync, so the view knows this
    // repo is read and not waiting.
    if !needs_history && !work.active {
        return Ok(out);
    }
    if needs_history {
        let mut page = provider.main_history(&work.node_id, None).await?;
        let (branch, tip) = (page.branch.clone(), page.tip.clone());
        let events = on(&branch);
        let mut history = std::mem::take(&mut page.commits);
        let mut pages = 1;
        let mapped = loop {
            let chain = first_parents(&tip, &history);
            let m = landings(&chain, &events, page.next.is_none());
            let Some(next) = page.next.clone().filter(|_| !m.cut.is_empty()) else {
                break (m, chain);
            };
            if pages == MAX_HISTORY_PAGES {
                break (m, chain);
            }
            page = provider.main_history(&work.node_id, Some(next)).await?;
            if page.tip != tip {
                return Err(crate::Error::Host {
                    host: cache.account().host.to_string(),
                    message: "the default branch moved during the sync; trying again later".into(),
                });
            }
            history.append(&mut page.commits);
            pages += 1;
        };
        let (m, chain) = mapped;
        let by: HashMap<&str, &MainCommit> = chain.iter().map(|c| (c.oid.as_str(), c)).collect();
        let cut: HashSet<&str> = m.cut.iter().map(String::as_str).collect();
        let landed: Vec<&Landing> = m
            .landings
            .iter()
            .filter(|l| !cut.contains(l.event_key.as_str()))
            .collect();
        let prs = if landed.is_empty() {
            HashMap::new()
        } else {
            let oldest = landed
                .iter()
                .map(|l| l.landed_at_ms)
                .min()
                .unwrap_or(now_ms);
            let since = oldest - crate::events::OVERLAP.as_millis() as i64;
            pr_links(provider, &work.node_id, &branch, since, &landed).await?
        };
        for l in landed {
            let c = by[l.oid.as_str()];
            out.commits.push(LandedCommit {
                oid: l.oid.clone(),
                event_key: l.event_key.clone(),
                position: l.position,
                headline: c.headline.clone(),
                author_login: c.author_login.clone(),
                pr: prs.get(l.oid.as_str()).copied().unwrap_or(PrLink::Unknown),
            });
        }
        out.events
            .extend(m.done.into_iter().map(|k| (k, EventState::Done)));
        out.events
            .extend(m.gone.into_iter().map(|k| (k, EventState::Gone)));
        out.events
            .extend(m.cut.into_iter().map(|k| (k, EventState::Unreached)));
        out.branch = Some(branch);
    }
    if let Some(branch) = out.branch.clone()
        && (work.active || !out.commits.is_empty())
    {
        let (day, day_ms) = utc_day(from);
        for (event, etag) in [("push", &work.push_etag), ("merge_group", &work.queue_etag)] {
            let read = read_runs(provider, repo_db_id, event, &branch, &day, day_ms, etag).await?;
            if let Some((runs, read)) = read {
                out.runs.extend(runs);
                *(if event == "push" {
                    &mut out.push
                } else {
                    &mut out.queue
                }) = Some(read);
            }
        }
    }
    Ok(out)
}

/// The PR of each landed commit: merged PRs matched on their merge
/// commit, then the host's association for the rest.
async fn pr_links<P: crate::provider::Provider>(
    provider: &P,
    node_id: &str,
    branch: &str,
    since_ms: i64,
    landed: &[&Landing],
) -> crate::Result<HashMap<String, PrLink>> {
    let merged = provider.merged_prs(node_id, branch, since_ms).await?;
    let by_merge: HashMap<&str, u64> = merged
        .prs
        .iter()
        .map(|p| (p.merge_oid.as_str(), p.number))
        .collect();
    let mut links = HashMap::new();
    let mut rest = Vec::new();
    for l in landed {
        match by_merge.get(l.oid.as_str()) {
            Some(n) => {
                links.insert(l.oid.clone(), PrLink::Pr(*n));
            }
            None => rest.push(l.oid.clone()),
        }
    }
    if !rest.is_empty() {
        for (oid, link) in provider.commit_prs(node_id, branch, &rest).await? {
            links.insert(oid, link);
        }
    }
    Ok(links)
}

/// Read one runs list back to `day`. `None`: unchanged (304).
async fn read_runs<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    event: &str,
    branch: &str,
    day: &str,
    day_ms: i64,
    etag: &Option<String>,
) -> crate::Result<Option<(Vec<WorkflowRun>, RunsRead)>> {
    let mut runs: Vec<WorkflowRun> = Vec::new();
    let mut first_etag = None;
    for page in 1..=MAX_RUN_PAGES {
        let tag = if page == 1 { etag.clone() } else { None };
        match provider
            .workflow_runs(repo_db_id, event, branch, day, page, tag)
            .await?
        {
            RunsPage::NotModified if page == 1 => return Ok(None),
            RunsPage::NotModified => {
                return Err(crate::Error::Internal(
                    "a later runs page answered 304".into(),
                ));
            }
            RunsPage::Page {
                runs: mut batch,
                last,
                etag,
            } => {
                if page == 1 {
                    first_etag = etag;
                }
                runs.append(&mut batch);
                if last {
                    return Ok(Some((
                        runs,
                        RunsRead {
                            etag: first_etag,
                            since_ms: Some(day_ms),
                        },
                    )));
                }
            }
        }
    }
    // The page cap came first: complete only from the oldest run read.
    let since = runs.iter().map(|r| r.created_at_ms).min();
    Ok(Some((
        runs,
        RunsRead {
            etag: first_etag,
            since_ms: since,
        },
    )))
}

fn is_zero(oid: &str) -> bool {
    oid.bytes().all(|b| b == b'0')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(oid: &str, parent: Option<&str>) -> MainCommit {
        MainCommit {
            oid: oid.into(),
            parent: parent.map(str::to_owned),
            headline: format!("commit {oid}"),
            author_login: None,
        }
    }

    fn ev(key: &str, kind: &str, before: &str, after: &str, at: i64) -> EventRecord {
        EventRecord {
            key: key.into(),
            repo_db_id: 1,
            kind: kind.into(),
            git_ref: "refs/heads/main".into(),
            before_oid: Some(before.into()),
            after_oid: Some(after.into()),
            actor_login: None,
            actor_db_id: None,
            occurred_at: String::new(),
            occurred_at_ms: at,
        }
    }

    /// A merge commit's second parent (the PR branch) is not on the
    /// first-parent chain.
    #[test]
    fn utc_days() {
        assert_eq!(utc_day(0), ("1970-01-01".into(), 0));
        // 2026-09-25T17:36:04Z
        assert_eq!(
            utc_day(1_790_357_764_000),
            ("2026-09-25".into(), 1_790_294_400_000)
        );
        assert_eq!(utc_day(951_782_400_000).0, "2000-02-29");
    }

    #[test]
    fn the_chain_follows_first_parents_only() {
        let history = [
            c("m", Some("b")),
            c("side", Some("a")),
            c("b", Some("a")),
            c("a", None),
        ];
        let oids: Vec<String> = first_parents("m", &history)
            .into_iter()
            .map(|c| c.oid)
            .collect();
        assert_eq!(oids, ["m", "b", "a"]);
    }

    /// A push of two commits lands both; a merge lands one; a merge whose
    /// before is not read yet is cut; an event whose commit left the
    /// branch is gone.
    #[test]
    fn each_event_lands_its_commits() {
        let chain = first_parents(
            "e",
            &[
                c("e", Some("d")),
                c("d", Some("c")),
                c("c", Some("b")),
                c("b", Some("a")),
            ],
        );
        let events = [
            ev("activity:4", "pr_merge", "d", "e", 40),
            ev("activity:3", "push", "b", "d", 30),
            ev("activity:2", "push", "x", "zz", 20),
            ev("activity:1", "pr_merge", "a0", "b", 10),
        ];
        let m = landings(&chain, &events, false);
        let got: Vec<(&str, &str, i64, u32)> = m
            .landings
            .iter()
            .map(|l| {
                (
                    l.oid.as_str(),
                    l.event_key.as_str(),
                    l.landed_at_ms,
                    l.position,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("e", "activity:4", 40, 0),
                ("d", "activity:3", 30, 0),
                ("c", "activity:3", 30, 1),
                ("b", "activity:1", 10, 0),
            ]
        );
        assert_eq!(m.done, ["activity:4", "activity:3"]);
        // `zz` may be further down, and `a0` was not read: both are cut.
        assert_eq!(m.cut, ["activity:2", "activity:1"]);
        assert!(m.gone.is_empty());

        // With the whole history read, a missing commit is gone and a
        // chain that ends is done.
        let m = landings(&chain, &events, true);
        assert_eq!(m.gone, ["activity:2"]);
        assert_eq!(m.done, ["activity:4", "activity:3", "activity:1"]);
    }

    /// A force push lands only its `after`. A branch creation (zero
    /// before) lands its chain; a deletion (zero after) lands nothing.
    #[test]
    fn a_force_push_lands_one_commit_and_zero_oids_mean_none() {
        let chain = first_parents("f", &[c("f", Some("g")), c("g", Some("h")), c("h", None)]);
        let zero = "0".repeat(40);
        let m = landings(
            &chain,
            &[
                ev("activity:9", "force_push", "old", "f", 90),
                ev("activity:8", "push", &zero, "g", 80),
                ev("activity:7", "push", "g", &zero, 70),
                // An older event over commits already landed lands nothing
                // again: each commit has one landing.
                ev("activity:6", "push", "x", "h", 60),
            ],
            true,
        );
        let got: Vec<(&str, &str)> = m
            .landings
            .iter()
            .map(|l| (l.oid.as_str(), l.event_key.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("f", "activity:9"),
                ("g", "activity:8"),
                ("h", "activity:8")
            ]
        );
        assert_eq!(m.gone, ["activity:7"]);
        assert_eq!(m.done, ["activity:9", "activity:8", "activity:6"]);
    }

    fn run(workflow: u64, id: u64, status: &str, conclusion: Option<&str>) -> WorkflowRun {
        WorkflowRun {
            run_id: id,
            workflow_id: workflow,
            name: format!("w{workflow}"),
            event: "push".into(),
            head_sha: "e".into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            attempt: 1,
            created_at_ms: id as i64,
        }
    }

    /// Each workflow counts by its newest run: a failure fixed by a later
    /// run passes. No runs is known only when the list reaches back.
    #[test]
    fn ci_is_the_newest_run_of_each_workflow() {
        let s = Some("success");
        let pass = run(1, 1, "completed", s);
        let fail = run(2, 2, "completed", Some("failure"));
        let fixed = run(2, 3, "completed", s);
        let busy = run(3, 4, "in_progress", None);
        let cancelled = run(3, 5, "completed", Some("cancelled"));
        let odd = run(4, 6, "completed", Some("action_required"));
        assert_eq!(ci_of(&[&pass], true), Ci::Pass);
        assert_eq!(ci_of(&[&pass, &fail], true), Ci::Fail);
        assert_eq!(ci_of(&[&pass, &fixed, &fail], true), Ci::Pass);
        assert_eq!(ci_of(&[&pass, &busy], true), Ci::Running);
        assert_eq!(ci_of(&[&fail, &busy], true), Ci::Fail);
        assert_eq!(ci_of(&[&pass, &cancelled], true), Ci::Cancelled);
        assert_eq!(ci_of(&[&pass, &odd], true), Ci::Unknown);
        assert_eq!(ci_of(&[], true), Ci::NoRuns);
        assert_eq!(ci_of(&[], false), Ci::Unknown);
        // A re-run keeps the run ID; the later attempt wins.
        let mut again = fail.clone();
        again.attempt = 2;
        again.conclusion = s.map(str::to_owned);
        assert_eq!(ci_of(&[&fail, &again], true), Ci::Pass);
    }
}
