//! Is this CI failure mine? (NEX-386, doc 59 §4). For each failed job of
//! a PR: the same job on the tip of the PR's base branch now, and the
//! pushes between the PR's last green run of the job and its first red
//! one.
//!
//! The model is GitLab's test report: a failure is new, also fails on
//! the target branch, or has no comparison (no target data). Here the
//! base is `red` (also fails there), `green` (fails only in the PR),
//! `running`, `not_run` (the base ran no such job: no comparison) or
//! `unknown`. `not_run` is common (rust-lang/rust names its PR jobs
//! apart; kubernetes reports no check on `master`) and is never green.
//!
//! A job is the same on two commits when its key is the same: the
//! Actions workflow and job name, another app's check name, or a
//! status's context. The event is not in the key: a PR runs
//! `pull_request`, the base `push` or `merge_group`. Two apps can name
//! a check alike: when both sides know the app, the apps must be equal
//! (`Key::same_job`, NEX-396).

use std::collections::{HashMap, HashSet};

use crate::agent::Failed;
use crate::cache::{CheckKind, CheckRecord};
use crate::landed::{CommitContexts, RollupContext};
use crate::xray::{CommitList, Versions};

/// Base commits looked at for a job that still runs on the tip, the tip
/// too (founder default, 2026-11-14).
pub const LOOK_BACK: usize = 5;
/// PR version heads whose contexts are read at most: two queries of 5
/// commits, 2 points (doc 59).
pub const MAX_HEADS: usize = 10;

/// A check's name across commits. Compare two keys with `same_job`:
/// a key with no app matches a key with one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// A check run: its Actions workflow (`None` for another app's
    /// check), the database ID of its app (`None`: not known, NEX-396)
    /// and its name. A matrix job's name holds its values.
    Run {
        workflow: Option<String>,
        app: Option<u64>,
        name: String,
    },
    /// A commit status, by its context.
    Status(String),
}

impl Key {
    pub fn of_check(c: &CheckRecord) -> Self {
        match c.kind {
            CheckKind::Run => Self::Run {
                workflow: c.workflow.clone(),
                app: c.app_id,
                name: c.name.clone(),
            },
            CheckKind::Status => Self::Status(c.name.clone()),
        }
    }

    fn of_context(c: &RollupContext) -> Self {
        match c {
            RollupContext::Run {
                name,
                workflow,
                app_id,
                ..
            } => Self::Run {
                workflow: workflow.clone(),
                app: *app_id,
                name: name.clone(),
            },
            RollupContext::Status { context, .. } => Self::Status(context.clone()),
        }
    }

    /// Whether two keys name the same job. When both know their app, the
    /// apps must be equal: two apps can report a check of one name
    /// (NEX-396). A key with no app (a check stored before gic read
    /// apps, or one GitHub gave no app) matches by workflow and name, as
    /// before.
    pub fn same_job(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Run {
                    workflow: w1,
                    app: a1,
                    name: n1,
                },
                Self::Run {
                    workflow: w2,
                    app: a2,
                    name: n2,
                },
            ) => w1 == w2 && n1 == n2 && (a1.is_none() || a2.is_none() || a1 == a2),
            (Self::Status(a), Self::Status(b)) => a == b,
            _ => false,
        }
    }

    /// Both keys name their app, and it is the same one.
    fn same_app(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Run { app: Some(a), .. }, Self::Run { app: Some(b), .. }) if a == b
        )
    }
}

/// The runs of `key` among `runs` (by `same_job`). When some of them are
/// of the key's own app, only those: a run with no app is a private app's
/// or one stored before gic read apps, and it must not hide the newer
/// result of the same app (review of #629). Else every run of the name.
fn of_job<'a, T>(runs: &'a [T], key: &Key, key_of: impl Fn(&T) -> Key) -> Vec<&'a T> {
    let all: Vec<(&T, Key)> = runs
        .iter()
        .map(|r| (r, key_of(r)))
        .filter(|(_, k)| k.same_job(key))
        .collect();
    let by_app = all.iter().any(|(_, k)| k.same_app(key));
    all.into_iter()
        .filter(|(_, k)| !by_app || k.same_app(key))
        .map(|(r, _)| r)
        .collect()
}

/// How one run of a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Red,
    Green,
    /// Not finished.
    Running,
    /// Finished with no verdict: cancelled, skipped, stale, or waiting
    /// for an approval.
    NoResult,
}

/// A check run's conclusion (`None`: not finished). Red as landed
/// counts it (rule 65), but a cancelled run says nothing about the code;
/// `SKIPPED` is not green (doc 59).
pub fn run_outcome(conclusion: Option<&str>) -> Outcome {
    match conclusion {
        None => Outcome::Running,
        Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE") => Outcome::Red,
        Some("SUCCESS" | "NEUTRAL") => Outcome::Green,
        Some(_) => Outcome::NoResult,
    }
}

/// A commit status's state.
pub fn status_outcome(state: &str) -> Outcome {
    match state {
        "FAILURE" | "ERROR" => Outcome::Red,
        "SUCCESS" => Outcome::Green,
        "PENDING" | "EXPECTED" => Outcome::Running,
        _ => Outcome::NoResult,
    }
}

/// How one context ended.
fn outcome_of(c: &RollupContext) -> Outcome {
    match c {
        RollupContext::Run { conclusion, .. } => run_outcome(conclusion.as_deref()),
        RollupContext::Status { state, .. } => status_outcome(state),
    }
}

/// The outcome of the newest run of `key` among a commit's contexts;
/// `None`: the commit has no such job. `event`: the event of the PR's
/// failed run. On the PR's own commits a workflow can run for `push` and
/// for `pull_request` (the merge with the base), and a green push run
/// must not hide a red one of the PR's event: runs of `event` come
/// first when the commit has any. The base passes `None`. Runs of the
/// key's own app come first too (`of_job`).
fn newest(contexts: &[RollupContext], key: &Key, event: Option<&str>) -> Option<Outcome> {
    let of_key = of_job(contexts, key, Key::of_context);
    let same_event = |c: &&RollupContext| matches!(c, RollupContext::Run { event: Some(e), .. } if Some(e.as_str()) == event);
    let prefer = event.is_some() && of_key.iter().any(same_event);
    let mut best: Option<(u64, Outcome)> = None;
    for c in of_key.into_iter().filter(|c| !prefer || same_event(c)) {
        let id = match c {
            RollupContext::Run { id, .. } => *id,
            RollupContext::Status { .. } => 0,
        };
        if best.is_none_or(|(b, _)| id >= b) {
            best = Some((id, outcome_of(c)));
        }
    }
    best.map(|(_, o)| o)
}

/// Whether a job missing from a commit may still come: Actions makes a
/// job's check run only when the job starts, so a `needs:` job or a
/// matrix built from another job's output is not there while its
/// workflow runs (microsoft/vscode, 2026-11-14: a running "Code OSS"
/// run held 26 jobs, the finished one 28). An Actions job may come while
/// a run of its workflow runs on the commit; when the commit holds no run
/// of its workflow, or the job is another app's check or a status, while
/// anything runs.
fn may_still_come(contexts: &[RollupContext], key: &Key) -> bool {
    let running = |c: &&RollupContext| outcome_of(c) == Outcome::Running;
    if let Key::Run {
        workflow: Some(w), ..
    } = key
    {
        let mut same = contexts
            .iter()
            .filter(|c| matches!(c, RollupContext::Run { workflow: Some(cw), .. } if cw == w))
            .peekable();
        if same.peek().is_some() {
            return same.any(|c| running(&c));
        }
    }
    contexts.iter().any(|c| running(&c))
}

/// The tip of a branch now, as the host gave it (NEX-386).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchTip {
    pub oid: String,
    /// Its committer time; `None`: the host gave none.
    pub committed_at_ms: Option<i64>,
    /// Its first parents, newest first: at most `LOOK_BACK - 1`.
    pub parents: Vec<String>,
    /// The contexts of its rollup; none when it has no rollup.
    pub contexts: Vec<RollupContext>,
    /// Every context was read: no page failed or was left out.
    pub complete: bool,
}

/// A failed job's state on the base tip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseState {
    Red,
    Green,
    Running,
    NotRun,
    Unknown,
}

impl BaseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Green => "green",
            Self::Running => "running",
            Self::NotRun => "not_run",
            Self::Unknown => "unknown",
        }
    }
}

/// The state of `key` on `tip`. No such job is `not_run` only when the
/// tip's contexts were read whole, nothing that could still start it
/// runs there (`may_still_come`), and its CI history cannot have expired
/// (rule 25: an empty rollup for an old commit may be deleted history).
/// Else it is `unknown`, never `running`: the job may never start.
pub fn base_state(
    tip: &BranchTip,
    key: &Key,
    retention: crate::ci::Retention,
    now_ms: i64,
) -> BaseState {
    match newest(&tip.contexts, key, None) {
        Some(Outcome::Red) => BaseState::Red,
        Some(Outcome::Green) => BaseState::Green,
        Some(Outcome::Running) => BaseState::Running,
        Some(Outcome::NoResult) => BaseState::Unknown,
        None if !tip.complete || may_still_come(&tip.contexts, key) => BaseState::Unknown,
        None if tip.contexts.is_empty()
            && retention.may_have_expired(tip.committed_at_ms, now_ms) =>
        {
            BaseState::Unknown
        }
        None => BaseState::NotRun,
    }
}

/// The newest finished run of a job that still runs on the tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// `Red` or `Green`.
    pub state: BaseState,
    pub oid: String,
    /// First-parent commits below the tip: 1 to `LOOK_BACK - 1`.
    pub behind: usize,
}

/// The newest red or green run of `key` on the tip's first parents
/// (`parents`, newest first), from their contexts as read. A parent the
/// answer left out (a contexts page failed) may hold a newer run than
/// the ones below it: the walk stops there. `Err(n)`: commit `n` below
/// the tip was not read.
pub fn finished(
    parents: &[String],
    read: &[(String, Vec<RollupContext>)],
    key: &Key,
) -> std::result::Result<Option<Finished>, usize> {
    for (i, oid) in parents.iter().enumerate() {
        let Some((_, contexts)) = read.iter().find(|(o, _)| o == oid) else {
            return Err(i + 1);
        };
        let state = match newest(contexts, key, None) {
            Some(Outcome::Red) => BaseState::Red,
            Some(Outcome::Green) => BaseState::Green,
            _ => continue,
        };
        return Ok(Some(Finished {
            state,
            oid: oid.clone(),
            behind: i + 1,
        }));
    }
    Ok(None)
}

/// A failed job on the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub state: BaseState,
    /// The tip read; `None`: not read.
    pub oid: Option<String>,
    /// When the read started; `None`: not read.
    pub read_at_ms: Option<i64>,
    /// Only with `Running`: the newest finished run below the tip.
    pub finished: Option<Finished>,
    /// Why the state is unknown, or why the commits below a running tip
    /// were not read.
    pub error: Option<Failed>,
}

impl Base {
    fn failed(error: Failed, read_at_ms: Option<i64>) -> Self {
        Self {
            state: BaseState::Unknown,
            oid: None,
            read_at_ms,
            finished: None,
            error: Some(error),
        }
    }
}

/// One push of the PR: a version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Push {
    /// `None`: a group of commits whose push boundaries are not known.
    pub version: Option<u32>,
    /// `None`: GitHub collected the head after a force push.
    pub head: Option<String>,
    pub pushed_at_ms: Option<i64>,
}

/// The pushes between the PR's last green run of a job and its first red
/// one (a blamelist, rule 21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    /// `None`: no green run in the versions walked.
    pub last_green: Option<Push>,
    /// The oldest red push after `last_green`; `None` when the versions
    /// could not be read.
    pub first_red: Option<Push>,
    /// Pushes after `last_green` and before `first_red`: none has a
    /// result (cancelled, skipped, not run, collected, or no run found).
    pub between: Vec<Push>,
    /// Every push from `last_green` (or the PR's first version) to the
    /// head is listed, and each listed push was looked at.
    pub complete: bool,
    pub error: Option<Failed>,
}

impl Range {
    fn failed(error: Failed) -> Self {
        Self {
            last_green: None,
            first_red: None,
            between: Vec::new(),
            complete: false,
            error: Some(error),
        }
    }
}

/// One finished check run on a PR head, from `check_history`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRun {
    pub head: String,
    pub run_id: u64,
    pub name: String,
    pub workflow: Option<String>,
    /// The app's database ID; `None`: not known (NEX-396).
    pub app_id: Option<u64>,
    pub conclusion: String,
}

/// What is known of the jobs on the PR's version heads.
#[derive(Debug, Default)]
pub struct Heads {
    /// The stored runs on each head: (job, run ID, outcome). A job's
    /// newest matching run counts (`Key::same_job`). `check_history`
    /// keeps no event, so a job that runs for more than one event on the
    /// PR's head (`push` and `pull_request`) is not taken from it: its
    /// heads are read.
    stored: HashMap<String, Vec<(Key, u64, Outcome)>>,
    /// The contexts of the heads read now.
    read: HashMap<String, Vec<RollupContext>>,
    /// Heads asked for that the answer left out.
    missing: HashSet<String>,
}

impl Heads {
    /// `mixed`: the jobs that ran for more than one event on the PR's
    /// head (`mixed_events`).
    pub fn new(runs: &[StoredRun], mixed: &HashSet<Key>) -> Self {
        let mut out = Self::default();
        for r in runs {
            let key = Key::Run {
                workflow: r.workflow.clone(),
                app: r.app_id,
                name: r.name.clone(),
            };
            if mixed.iter().any(|m| m.same_job(&key)) {
                continue;
            }
            let outcome = run_outcome(Some(&r.conclusion));
            out.stored
                .entry(r.head.clone())
                .or_default()
                .push((key, r.run_id, outcome));
        }
        out
    }

    /// Add the contexts read for `asked`.
    pub fn add_read(&mut self, asked: &[String], read: CommitContexts) {
        for (oid, contexts) in read {
            self.read.insert(oid, contexts);
        }
        for oid in asked {
            if !self.read.contains_key(oid) {
                self.missing.insert(oid.clone());
            }
        }
    }

    /// The outcome of the newest stored run of `key` on `head`; runs of
    /// the key's own app come first (`of_job`).
    fn stored(&self, head: &str, key: &Key) -> Option<Outcome> {
        of_job(self.stored.get(head)?, key, |(k, _, _)| k.clone())
            .into_iter()
            .max_by_key(|(_, id, _)| *id)
            .map(|(_, _, o)| *o)
    }
}

/// What a walk learns of one version head.
enum Seen {
    Red,
    Green,
    /// Looked at: no verdict. `exact`: the answer was whole.
    NoResult {
        exact: bool,
    },
    /// Not looked at: past the bound.
    NotRead,
}

fn seen(heads: &Heads, head: Option<&str>, key: &Key, event: Option<&str>) -> Seen {
    let Some(head) = head else {
        return Seen::NoResult { exact: true };
    };
    let outcome = match heads.stored(head, key) {
        Some(o) => Some(o),
        None => match heads.read.get(head) {
            Some(contexts) => newest(contexts, key, event).or(Some(Outcome::NoResult)),
            None if heads.missing.contains(head) => return Seen::NoResult { exact: false },
            None => None,
        },
    };
    match outcome {
        Some(Outcome::Red) => Seen::Red,
        Some(Outcome::Green) => Seen::Green,
        Some(Outcome::Running | Outcome::NoResult) => Seen::NoResult { exact: true },
        None => Seen::NotRead,
    }
}

/// The heads whose contexts must be read, newest first, at most
/// `MAX_HEADS`: for each key, the heads below the PR's head with no
/// stored run of it, down to its newest stored green run.
pub fn heads_to_read(versions: &Versions, keys: &[Key], heads: &Heads) -> Vec<String> {
    let vs = &versions.versions;
    let mut wanted: Vec<(usize, String)> = Vec::new();
    for key in keys {
        for i in (0..vs.len().saturating_sub(1)).rev() {
            let Some(head) = vs[i].head.as_deref() else {
                continue;
            };
            match heads.stored(head, key) {
                Some(Outcome::Green) => break,
                Some(_) => {}
                None => {
                    if !wanted.iter().any(|(_, h)| h == head) {
                        wanted.push((i, head.to_owned()));
                    }
                }
            }
        }
    }
    wanted.sort_by_key(|w| std::cmp::Reverse(w.0));
    wanted.into_iter().take(MAX_HEADS).map(|(_, h)| h).collect()
}

fn push(v: &crate::xray::versions::Version) -> Push {
    Push {
        version: v.number,
        head: v.head.clone(),
        pushed_at_ms: v.pushed_at_ms,
    }
}

/// The jobs of the PR's head checks that ran for more than one event.
pub fn mixed_events(checks: &[CheckRecord]) -> HashSet<Key> {
    let mut events: HashMap<Key, HashSet<&str>> = HashMap::new();
    for c in checks {
        if let Some(e) = c.event.as_deref() {
            events.entry(Key::of_check(c)).or_default().insert(e);
        }
    }
    events
        .into_iter()
        .filter(|(_, e)| e.len() > 1)
        .map(|(k, _)| k)
        .collect()
}

/// The range of `key` from the PR's versions, newest first. The newest
/// version is the head the job failed on: red by definition. `event`: the
/// event of the failed run. `cut`: the commit list or the push events the
/// versions come from were cut.
pub fn range(
    versions: &Versions,
    cut: bool,
    heads: &Heads,
    key: &Key,
    event: Option<&str>,
) -> Range {
    let vs = &versions.versions;
    let Some(head) = vs.last() else {
        return Range::failed(Failed {
            code: crate::ErrorCode::NotFound,
            message: "the PR has no versions".into(),
        });
    };
    let mut out = Range {
        last_green: None,
        first_red: Some(push(head)),
        between: Vec::new(),
        complete: !cut && head.number.is_some(),
        error: None,
    };
    let mut ended = vs.len() == 1;
    for (i, v) in vs.iter().enumerate().rev().skip(1) {
        if v.number.is_none() {
            // The group may hide pushes.
            out.complete = false;
        }
        match seen(heads, v.head.as_deref(), key, event) {
            Seen::Green => {
                out.last_green = Some(push(v));
                ended = true;
                break;
            }
            Seen::Red => {
                out.first_red = Some(push(v));
                out.between.clear();
            }
            Seen::NoResult { exact } => {
                out.complete &= exact;
                out.between.push(push(v));
            }
            Seen::NotRead => {
                out.complete = false;
                ended = true;
                break;
            }
        }
        ended = i == 0;
    }
    out.complete &= ended;
    // Oldest first, as versions are.
    out.between.reverse();
    out
}

/// What `ci failures` learned for each failed job, in their order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origins {
    pub base: Vec<Base>,
    pub ranges: Vec<Range>,
    /// The PR's commits were read in this run.
    pub commits_read: bool,
}

fn not_known(message: &str) -> Failed {
    Failed {
        code: crate::ErrorCode::NotFound,
        message: message.into(),
    }
}

fn warn(what: &str, e: &crate::Error) {
    tracing::warn!(code = e.code().as_str(), "{what}: {}", e.log_text());
}

/// Read the base tip and the push range of each failed check of `pr`
/// (`checks`, of its head). A host failure is told on each record; only
/// a cache failure is an error.
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    pr: &crate::cache::PrView,
    checks: &[CheckRecord],
    clock: crate::session::Clock,
) -> crate::Result<Origins> {
    let mut out = Origins::default();
    if checks.is_empty() {
        return Ok(out);
    }
    let keys: Vec<Key> = checks.iter().map(Key::of_check).collect();
    let details = pr.summary.details.as_ref();
    let repo = cache
        .repo_record(pr.summary.id.repo_db_id)
        .await?
        .ok_or_else(|| crate::Error::Internal("the PR's repo is not stored".into()))?;
    let stop;
    (out.base, stop) = read_base(provider, &repo.node_id, details, &keys, clock).await;
    // A rate limit or a refused token fails every next request too.
    if let Some(f) = stop {
        out.ranges = keys.iter().map(|_| Range::failed(f.clone())).collect();
        return Ok(out);
    }
    out.ranges = match read_versions(provider, cache, pr, &mut out.commits_read, clock).await? {
        Ok((versions, cut)) => {
            let head_oids: Vec<String> = versions
                .versions
                .iter()
                .filter_map(|v| v.head.clone())
                .collect();
            let runs = cache.check_runs(repo.db_id, head_oids).await?;
            let head_checks = pr.detail.as_ref().map_or(&[][..], |d| &d.checks[..]);
            let mut heads = Heads::new(&runs, &mixed_events(head_checks));
            let ask = heads_to_read(&versions, &keys, &heads);
            let failed = if ask.is_empty() {
                None
            } else {
                match provider.rollup_contexts(&repo.node_id, &ask).await {
                    Ok(read) => {
                        heads.add_read(&ask, read);
                        None
                    }
                    Err(e) => {
                        warn("contexts of the PR's versions", &e);
                        Some(Failed::from(&e))
                    }
                }
            };
            keys.iter()
                .zip(checks)
                .map(|(k, c)| {
                    let mut r = range(&versions, cut, &heads, k, c.event.as_deref());
                    if r.error.is_none() && !r.complete {
                        r.error.clone_from(&failed);
                    }
                    r
                })
                .collect()
        }
        Err(f) => keys.iter().map(|_| Range::failed(f.clone())).collect(),
    };
    Ok(out)
}

/// The base of each key, and the failure that stops the next reads (a
/// rate limit or a refused token), if one came.
async fn read_base<P: crate::provider::Provider>(
    provider: &P,
    repo_node_id: &str,
    details: Option<&crate::cache::PrDetailsView>,
    keys: &[Key],
    clock: crate::session::Clock,
) -> (Vec<Base>, Option<Failed>) {
    let all = |b: Base| (keys.iter().map(|_| b.clone()).collect(), None);
    let Some((branch, retention)) = details.and_then(|d| Some((d.base_ref.clone()?, d.retention)))
    else {
        return all(Base::failed(
            not_known("the PR's base branch is not known"),
            None,
        ));
    };
    let read_at = clock();
    let tip = match provider.branch_tip(repo_node_id, &branch).await {
        Ok(Some(tip)) => tip,
        Ok(None) => {
            return all(Base::failed(
                not_known("the PR's base branch is not on the host"),
                Some(read_at),
            ));
        }
        Err(e) => {
            warn("the base tip", &e);
            let f = Failed::from(&e);
            let stop = e.stops_all().then(|| f.clone());
            return (all(Base::failed(f, Some(read_at))).0, stop);
        }
    };
    let now = clock();
    let states: Vec<BaseState> = keys
        .iter()
        .map(|k| base_state(&tip, k, retention, now))
        .collect();
    let below = if states.contains(&BaseState::Running) && !tip.parents.is_empty() {
        Some(provider.rollup_contexts(repo_node_id, &tip.parents).await)
    } else {
        None
    };
    let mut stop = None;
    if let Some(Err(e)) = &below {
        warn("the commits below the base tip", e);
        stop = e.stops_all().then(|| Failed::from(e));
    }
    let bases = keys
        .iter()
        .zip(states)
        .map(|(k, state)| {
            let (finished, error) = match (&below, state) {
                (Some(Ok(read)), BaseState::Running) => match finished(&tip.parents, read, k) {
                    Ok(f) => (f, None),
                    Err(n) => (
                        None,
                        Some(Failed {
                            code: crate::ErrorCode::Host,
                            message: format!(
                                "commit {n} below the base tip was not read: GitHub's answer left it out"
                            ),
                        }),
                    ),
                },
                (Some(Err(e)), BaseState::Running) => (None, Some(Failed::from(e))),
                _ => (None, None),
            };
            Base {
                state,
                oid: Some(tip.oid.clone()),
                read_at_ms: Some(read_at),
                finished,
                error,
            }
        })
        .collect();
    (bases, stop)
}

/// The PR's versions for its head now: the stored ones, else read now
/// (1 point per 100 commits). `Ok(Err(..))`: a host failure, told on
/// each record. The bool: the list or its push events were cut.
async fn read_versions<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    pr: &crate::cache::PrView,
    commits_read: &mut bool,
    clock: crate::session::Clock,
) -> crate::Result<std::result::Result<(Versions, bool), Failed>> {
    let id = &pr.summary.id;
    let Some(head) = pr.detail.as_ref().and_then(|d| d.head_sha.clone()) else {
        return Ok(Err(not_known("the PR's head is not known")));
    };
    let fits = |s: &crate::xray::Stored| {
        let list = s.commits.as_ref()?;
        let versions = s.versions.as_ref()?;
        (list.head_oid == head && versions.versions.last()?.head.as_deref() == Some(&head))
            .then(|| (versions.clone(), cut(list, versions)))
    };
    if let Some(found) = fits(&cache.xray(id.clone()).await?) {
        return Ok(Ok(found));
    }
    if let Err(e) = crate::xray::read_commits(provider, cache, id, &pr.node_id, clock).await {
        if e.code() == crate::ErrorCode::Cache {
            return Err(e);
        }
        warn("the PR's commits", &e);
        return Ok(Err(Failed::from(&e)));
    }
    *commits_read = true;
    Ok(fits(&cache.xray(id.clone()).await?)
        .ok_or_else(|| not_known("the PR's head moved while gic read its versions")))
}

fn cut(list: &CommitList, versions: &Versions) -> bool {
    let f = &versions.facts;
    !list.complete() || f.events_listed < f.events_total
}

#[cfg(test)]
mod tests;
