//! One session: what the front-end shows and when (NEX-11, NEX-15).
//!
//! The controller runs in a worker, never on the render path. It paints from
//! the cache first, then connects, then syncs on the schedule of ADR 0015.
//! Every result reaches the front-end as an [`Update`]; every sync success or
//! failure is recorded in the cache first, so the front-end reads freshness
//! from one place.
//!
//! Connecting and syncing run while the loop keeps serving commands, so
//! opening a PR never waits for the network.
//!
//! The schedule is shared through the cache: every process on the account
//! claims a sync slot before it syncs, and only one wins it. The backoff time
//! is stored there too, so a restart waits as well.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use gic_proto::PrId;
use tokio::sync::mpsc;

use crate::cache::{
    Cache, PrPreview, PrRecord, PrSummary, PrView, PrefetchRead, PrefetchWant, ScheduleState,
    SectionFetch, SectionView,
};
use crate::grammar::PrTarget;
use crate::history;
use crate::provider::{Provider, as_user};
use crate::review::{self, Write, WriteContext, WriteKind, WriteTarget};
use crate::{Error, ErrorCode, Result};

mod claims;
mod files;
mod issue_tabs;
mod issue_view;
pub mod mine;
pub mod schedule;
mod triage;

pub use issue_tabs::ISSUES_LIMIT;

use claims::Claim;
use schedule::Presence;

/// How many PRs a list shows at most. GitHub returns at most 1,000 per query.
pub const LIST_LIMIT: usize = 1_000;

/// The session's clock: UTC Unix milliseconds. Production passes
/// `time::now_ms`; tests pass a clock that follows tokio's paused time.
pub type Clock = fn() -> i64;

/// What a session is set up with.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// Every section, in order; at least one.
    pub sections: Vec<Section>,
    /// Where history files live; `None` keeps no history (tests).
    pub state_dir: Option<PathBuf>,
    /// Repos of my world beyond my sections' (`owner/name`, config).
    pub repos: Vec<String>,
    /// What alerts (NEX-132); none in tests unless asked.
    pub alerts: Vec<crate::alert::Kind>,
    /// Runs `:doctor` on the blocking pool (NEX-153). `None`: the
    /// command answers that doctor runs only in a shell.
    pub doctor: Option<crate::doctor::Runner>,
    /// The config file `:theme` writes (NEX-256). `None`: nothing is
    /// written (tests).
    pub config_file: Option<PathBuf>,
    /// The config's named scopes (NEX-321).
    pub scopes: Vec<crate::scope::Scope>,
    /// Warm two empty off-screen sections after the visible load.
    pub warm_sections: bool,
    /// The issues view's tabs (`[[issues.tabs]]`, NEX-422), in order.
    /// The Triage tab comes after them (NEX-424).
    pub issue_tabs: Vec<crate::issues::Tab>,
    /// `[issues.triage]` (NEX-424).
    pub triage: crate::triage::TriageConfig,
}

/// The first event sync waits this long after connecting, so the section
/// sync the user looks at goes first.
const EVENTS_AFTER_CONNECT: Duration = Duration::from_secs(20);
/// A failed base drift read of the open PR is read again in the
/// background after this (NEX-387); `r` reads it at once.
const DRIFT_RETRY: Duration = Duration::from_secs(300);

/// A saved section: a host query with a title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The normalized query text; also the cache key.
    pub key: String,
    pub title: String,
}

impl Section {
    /// A section from a title and a host search query. The key is the query
    /// normalized: whitespace collapsed, and `is:pr` added when the query
    /// does not say `is:pr` or `type:pr`. Without it the host's total would
    /// count issues too.
    pub fn new(title: &str, query: &str) -> Result<Self> {
        // A config can come from someone else (dotfiles): its titles reach
        // the terminal, the tabs and the JSON.
        let title = crate::text::clean_name(title);
        let title = title.trim();
        let words: Vec<&str> = query.split_whitespace().collect();
        if title.is_empty() {
            return Err(Error::Usage("a section needs a title".into()));
        }
        if words.is_empty() {
            return Err(Error::Usage(format!("section `{title}` needs a query")));
        }
        let is = |w: &&str, v: &str| w.eq_ignore_ascii_case(v);
        if words
            .iter()
            .any(|w| is(w, "is:issue") || is(w, "type:issue"))
        {
            return Err(Error::Usage(format!(
                "section `{title}` searches issues; sections list pull requests"
            )));
        }
        let is_pr = words.iter().any(|w| is(w, "is:pr") || is(w, "type:pr"));
        let mut key = if is_pr {
            String::new()
        } else {
            "is:pr ".to_owned()
        };
        key.push_str(&words.join(" "));
        Ok(Self {
            key,
            title: title.to_owned(),
        })
    }

    /// The query sent to the host: the key, plus `sort:updated-desc` when the
    /// user gave no sort. Best-match order can shift between pages; a fixed
    /// order keeps a multi-page fetch consistent. The key stays the same.
    /// The query lists open PRs only: a closed or merged PR cannot be in
    /// it (NEX-100).
    pub fn open_only(&self) -> bool {
        self.key
            .split_whitespace()
            .any(|w| w.eq_ignore_ascii_case("is:open") || w.eq_ignore_ascii_case("state:open"))
    }

    pub fn search_query(&self) -> String {
        let sorted = self
            .key
            .split_whitespace()
            .any(|w| w.len() > 5 && w.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("sort:")));
        if sorted {
            self.key.clone()
        } else {
            format!("{} sort:updated-desc", self.key)
        }
    }

    /// Pull requests that request my review (the M1 section).
    pub fn review_queue() -> Self {
        Self::new(
            "Needs my review",
            "is:pr is:open review-requested:@me archived:false",
        )
        .expect("a valid built-in section")
    }

    /// The old and the new title of a default section (NEX-451).
    const RENAMED: (&str, &str) = ("Failing checks", "My failing PRs");

    /// The place of the section with this title; case is ignored. The old
    /// title of a default section finds it too, so scripts keep working.
    pub fn named(sections: &[Self], title: &str) -> Option<usize> {
        let at = |title: &str| (sections.iter()).position(|s| s.title.eq_ignore_ascii_case(title));
        let title = title.trim();
        let (old, new) = Self::RENAMED;
        at(title).or_else(|| at(new).filter(|_| title.eq_ignore_ascii_case(old)))
    }

    /// The sections without a config (founder, 2026-09-25).
    pub fn defaults() -> Vec<Self> {
        [
            ("My PRs", "is:pr is:open author:@me archived:false"),
            (
                Self::RENAMED.1,
                "is:pr is:open author:@me status:failure archived:false",
            ),
            (
                "Involved",
                "is:pr is:open involves:@me -author:@me archived:false",
            ),
        ]
        .into_iter()
        .map(|(title, query)| Self::new(title, query).expect("a valid built-in section"))
        .fold(vec![Self::review_queue()], |mut all, s| {
            all.push(s);
            all
        })
    }
}

/// A host's wait in milliseconds, without overflow (NEX-52).
/// The client's longest rate-limit wait: a stored wait further ahead is
/// from before a backward clock step (NEX-91).
pub(crate) const MAX_WAIT_MS: i64 = 3_600_000;

pub(crate) fn wait_ms(secs: u64) -> i64 {
    i64::try_from(secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000)
}

/// The reads from the host that run now, or start at once (NEX-157).
/// Sections have `Update::Syncing`, and `:next` its own `syncing`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// The open PR's detail: the PR view and its checks.
    pub pr: Option<PrId>,
    /// My world's sync: the activity and landed feeds.
    pub feeds: bool,
    /// The session connects: it reads the token (gh can wait a minute
    /// for a locked keyring) and the account (NEX-182).
    pub connecting: bool,
}

/// A PR by its repo and number: how a landed or activity row knows it
/// (founder, 2026-11-05). The preview of such a row reads it by these.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrNumber {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
}

/// What the front-end should show next.
#[derive(Debug, Clone)]
pub enum Update {
    /// The account the session shows, as `login@host`. `previous` is set when
    /// it differs from the last session's account, so the UI can say so and
    /// drop everything it shows for the old account.
    Account {
        label: String,
        previous: Option<String>,
    },
    /// How many accounts of the shown account's host this machine has a
    /// cache for (NEX-441): with two, a command names its account. Sent
    /// after `Account`, only when there are two or more.
    AccountsOnHost(usize),
    /// A section with its freshness, read from the cache in one go.
    Section(SectionView),
    /// Every section's size, in the sections' order, for the list's tabs
    /// (NEX-405). Sent after each `Section`.
    SectionSizes(Vec<crate::cache::SectionSize>),
    /// A sync started (`true`) or ended (`false`).
    Syncing(bool),
    /// An issue tab as stored (NEX-422), by its key: after the view asks
    /// for it, and after each sync of it while it is on screen.
    IssueTab {
        key: String,
        view: Arc<crate::cache::IssueTabView>,
    },
    /// The cache could not read an issue tab: the view keeps what it shows
    /// and says why.
    IssueTabFailed {
        key: String,
        message: String,
    },
    /// Every issue tab's stored size, in the tabs' order (NEX-405 rules),
    /// sent after each `IssueTab`.
    IssueTabSizes(Vec<crate::cache::IssueTabSize>),
    /// The issue tab a sync reads now (its key), or none.
    IssueSyncing(Option<String>),
    /// What the issues view's preview reads of one issue, as stored
    /// (NEX-422). `None`: not in this account's cache.
    IssuePreview {
        id: gic_proto::IssueId,
        preview: Option<Arc<crate::cache::IssuePreview>>,
    },
    /// The cache could not read the issue the preview asked for.
    IssuePreviewFailed {
        id: gic_proto::IssueId,
        message: String,
    },
    /// The issue view's issue as stored (NEX-423), sent after each
    /// `OpenIssue` and after each read of it. `None`: not in this
    /// account's cache.
    IssuePage {
        target: crate::grammar::IssueTarget,
        page: Option<Arc<crate::cache::IssuePage>>,
    },
    /// A read of the issue view's issue (NEX-423): `reading` while the
    /// host read runs. `failed`: why the last read failed, the cache's or
    /// the host's; the stored page stays, with its age.
    IssueRead {
        target: crate::grammar::IssueTarget,
        reading: bool,
        failed: Option<String>,
    },
    /// The user's last visit of this issue's view before it opened now
    /// (NEX-423, as `PrOpened`): what came after it is marked new. `left`:
    /// the `LeftPr` and `LeftIssue` commands the session had taken then.
    IssueOpened {
        target: crate::grammar::IssueTarget,
        opened: Option<crate::seen::Opened>,
        left: u64,
    },
    /// The Triage tab as stored (NEX-424): after the view asks for it,
    /// after each repo its sync stores, and after each decision.
    TriageQueue(Arc<crate::triage::Queue>),
    /// The cache could not read the Triage tab: why.
    TriageFailed(String),
    /// A decision was staged on these issues: each with the decision it
    /// replaced, for undo.
    TriageStaged(Vec<crate::triage::StagedNow>),
    /// The saved replies for a decision's comment: the config's, then
    /// the viewer's on GitHub; `error`: why GitHub's were not read.
    TriageReplies {
        replies: Arc<Vec<crate::triage::Reply>>,
        error: Option<String>,
    },
    /// The send's prepare step (`w`): every staged issue read again.
    TriagePrepared(Arc<crate::triage::Batch>),
    /// The prepare step or a send could not start: why. Nothing was sent.
    TriageRefused(String),
    /// A batch's writes as sent so far, and whether it ended.
    TriageSent(Arc<crate::triage::Sent>),
    /// The issues an opened PR closes, as stored (NEX-422: the PR view's
    /// Fixes line), sent after its `Pr`.
    PrFixes {
        id: PrId,
        issues: Arc<Vec<crate::cache::ClosedIssue>>,
    },
    /// What the session reads from the host now (NEX-157), sent when it
    /// changes: a view says "updating" while a read for its data runs.
    Reading(Reading),
    /// One PR with its body, after the user opened it.
    Pr(Box<PrView>),
    /// The PR the user opened is not in this account's cache.
    PrMissing(PrId),
    /// The PR the list's preview asked for, as stored (NEX-254). `None`:
    /// it is not in this account's cache.
    Preview {
        id: PrId,
        pr: Option<Box<PrPreview>>,
    },
    /// The cache could not read the PR the preview asked for.
    PreviewFailed {
        id: PrId,
        message: String,
    },
    /// The PR a row's preview asked for by number (founder, 2026-11-05), as stored.
    /// `None`: it is not in this account's cache.
    PreviewNumber {
        pr: PrNumber,
        view: Option<Box<PrPreview>>,
    },
    /// The PR a row's preview asked for by number could not be read:
    /// from the cache, or from the host (`from_host`).
    PreviewNumberFailed {
        pr: PrNumber,
        message: String,
        from_host: bool,
    },
    /// An automatic selected-preview host read ended. Cache reads do
    /// not recover a failed host read unless complete newer facts arrive.
    PreviewRefresh {
        want: PrefetchWant,
        error: Option<String>,
    },
    /// Fetching this PR's detail failed. What the cache holds stays on
    /// screen with its age.
    DetailFailed {
        id: PrId,
        code: &'static str,
        message: String,
    },
    /// The account's command-bar history, newest first. Sent with each
    /// account the session shows.
    History(Vec<String>),
    /// The account's view choices (NEX-159). Sent with each account the
    /// session shows, before its first section.
    Prefs(crate::prefs::Prefs),
    /// The scope every view applies (NEX-321), sent after `Prefs`.
    Scope(crate::scope::Active),
    /// What the `:` bar completes values from (NEX-159), read from the
    /// cache after connect, a sync and new events, and sent when it
    /// changed.
    Values(std::sync::Arc<crate::complete::Values>),
    /// The paths the cache holds for the repo `RepoPaths` named
    /// (NEX-352), for `:xray path` completion.
    RepoPaths(std::sync::Arc<crate::complete::RepoPaths>),
    /// The PR a `Find` asked for, now in the cache.
    Found {
        target: PrTarget,
        pr: Box<PrSummary>,
    },
    /// A `Find` failed: not found, not visible, or the host failed.
    FindFailed {
        target: PrTarget,
        code: &'static str,
        message: String,
    },
    /// My world's activity (NEX-49), with when I last looked before now.
    Activity(Box<crate::events::Feed>),
    /// Reading the activity failed; `filter` names the request (NEX-149).
    ActivityFailed {
        filter: crate::events::Filter,
        message: String,
    },
    /// What landed in my world (NEX-50).
    Landed(Box<crate::landed::Feed>),
    /// Reading what landed failed; `filter` names the request (NEX-149).
    LandedFailed {
        filter: crate::landed::Filter,
        message: String,
    },
    /// `:ci` alone: the section's failing and running PRs (NEX-31).
    CiBoard(std::sync::Arc<crate::ci::CiBoard>),
    CiBoardFailed(String),
    /// The default branches of my world red now, red the longest first
    /// (NEX-292), when that changed: empty when none is. Every view's top
    /// line says it.
    RedMains(Vec<crate::ci::RedMain>),
    /// A default branch that passed at the last read is red now (NEX-268),
    /// after the `RedMains` that names it. Never at a first load.
    MainTurnedRed,
    /// The overlap map of my world's open PRs (NEX-173).
    Overlap(std::sync::Arc<crate::overlap::Map>),
    OverlapFailed(String),
    /// `:xray path` (NEX-234): the path as stored now. `reading`: a read
    /// from the host runs now.
    XrayPath {
        view: std::sync::Arc<crate::xray::path::View>,
        reading: bool,
    },
    /// Reading the path failed, from the cache or the host. What is
    /// stored stays.
    XrayPathFailed {
        ask: crate::xray::path::Ask,
        message: String,
    },
    /// New events, landed commits or runs arrived: an open activity or
    /// landed view may read again.
    EventsChanged,
    /// A PR's diff (NEX-29) with its rows built (NEX-109): the view only
    /// swaps them in. `current`: it is for the PR's head as last fetched;
    /// otherwise a newer one is on its way.
    Diff {
        id: PrId,
        diff: std::sync::Arc<crate::diff::rows::DiffRows>,
        current: bool,
    },
    /// The hunks of a PR's diff the user has seen (NEX-258), from the
    /// local state, by their `seen::hunk_hash`.
    DiffSeen {
        id: PrId,
        hunks: Vec<u64>,
    },
    /// The head of this PR's diff the user looked at before it opened now
    /// (NEX-299): `i` narrows to the change since it when there is no
    /// review of theirs. `None`: none kept.
    DiffLooked {
        id: PrId,
        looked: Option<crate::seen::Looked>,
    },
    /// The user's last visit of this PR's view before it opened now
    /// (NEX-315), sent after the stored PR: what came after it is marked
    /// new. `None`: none kept (a first visit, or no state directory), so
    /// nothing is marked. `left`: the `LeftPr` commands the session had
    /// taken then. A view opened after a later `LeftPr` waits for its
    /// own answer: an earlier open's answer is from before that save.
    PrOpened {
        id: PrId,
        opened: Option<crate::seen::Opened>,
        left: u64,
    },
    /// The change from head `from` to head `to` of a PR's diff (NEX-299,
    /// `i`): rows, or why it is not known.
    SinceDiff {
        id: PrId,
        from: String,
        to: String,
        since: std::sync::Arc<crate::xray::since::Since>,
    },
    /// The change from `from` to `to` could not be read: why.
    SinceDiffFailed {
        id: PrId,
        from: String,
        to: String,
        message: String,
    },
    /// Why a line of a PR's diff is there, as far as it was read (NEX-234
    /// part 2). It comes again as each part is read (`Origin::reading`).
    LineOrigin(Arc<crate::xray::line::Origin>),
    /// Fetching a diff failed; a stored one, if any, stays on screen.
    DiffFailed {
        id: PrId,
        message: String,
    },
    /// `:xray pr` (NEX-33): a PR's stored commits and the files read for
    /// them. `reading`: a read of its commits from the host runs now.
    /// `files_of`: the commit whose files this answers; `None`: it
    /// answers the open or the read of the commits.
    Xray {
        id: PrId,
        stored: std::sync::Arc<crate::xray::Stored>,
        reading: bool,
        files_of: Option<String>,
    },
    /// Reading a PR's commits (`oid` `None`) or one commit's files
    /// failed. What is stored stays.
    XrayFailed {
        id: PrId,
        oid: Option<String>,
        message: String,
    },
    /// Versions `a` (older) and `b` of PR `id` compared (NEX-233): the
    /// stored compare (`None`: not stored yet), whether a read of it
    /// runs, and whether gic counts its lines now. `slow`: files (by
    /// place) too slow to count in this run, never stored;
    /// `budget_reached`: counting stopped at its budget with files left.
    Compare {
        id: PrId,
        a: String,
        b: String,
        compare: Option<std::sync::Arc<crate::xray::compare::Compare>>,
        reading: bool,
        counting: bool,
        slow: Vec<usize>,
        budget_reached: bool,
    },
    /// Comparing (`counting` false) or counting lines failed. What is
    /// stored stays.
    CompareFailed {
        id: PrId,
        a: String,
        b: String,
        message: String,
        counting: bool,
    },
    /// The whole compare of versions `a` (older) and `b` of PR `id` as
    /// one diff (NEX-347), as one step of reading left it, built off the
    /// UI loop. More come while `whole.reading`.
    CompareDiff {
        id: PrId,
        a: String,
        b: String,
        whole: std::sync::Arc<crate::xray::compare_diff::WholeDiff>,
    },
    /// The syntax colour of one file of that diff, found after its rows.
    CompareColours {
        id: PrId,
        a: String,
        b: String,
        colours: std::sync::Arc<crate::xray::compare_diff::FileColours>,
    },
    /// The whole diff could not be read: why. Nothing was stored.
    CompareDiffFailed {
        id: PrId,
        a: String,
        b: String,
        message: String,
    },
    /// One commit of a PR as a diff (NEX-258, commit steps), with the PR's
    /// commits and its place among them.
    CommitDiff {
        id: PrId,
        steps: std::sync::Arc<Vec<crate::xray::commit_diff::Step>>,
        at: usize,
        /// The PR's commits as GitHub counts them.
        total: u64,
        diff: std::sync::Arc<crate::diff::rows::DiffRows>,
    },
    /// The commit (`None`: the first) could not be read: why.
    CommitDiffFailed {
        id: PrId,
        oid: Option<String>,
        message: String,
    },
    /// The viewer's Viewed marks on a PR's files (NEX-156): the stored
    /// ones when the diff opens, then a fresh read.
    Viewed {
        id: PrId,
        viewed: std::sync::Arc<crate::diff::ViewedFiles>,
    },
    /// Reading the Viewed marks failed; stored ones, if any, stay.
    /// The open PR's file list could not be read (NEX-173).
    FilesFailed {
        id: PrId,
        message: String,
    },
    ViewedFailed {
        id: PrId,
        message: String,
    },
    /// A finished job's log, laid out as rows off the UI loop (NEX-31).
    JobLog {
        job_id: u64,
        log: std::sync::Arc<crate::ci_log::LogRows>,
    },
    /// Reading a job's log failed. `not_ready`: the job still runs, so it
    /// has no log yet.
    JobLogFailed {
        job_id: u64,
        not_ready: bool,
        message: String,
    },
    /// A landing's stored runs (NEX-290), named by its repo and commit.
    LandingRuns(std::sync::Arc<crate::landed::LandingRuns>),
    /// Reading a landing's stored runs failed.
    LandingRunsFailed {
        repo: String,
        oid: String,
        message: String,
    },
    /// The jobs of a run's attempt (NEX-290), named by both, and whether
    /// the cache holds them now, or why not (NEX-304).
    RunJobs {
        repo: String,
        run_id: u64,
        attempt: u32,
        jobs: std::sync::Arc<Vec<crate::rerun::JobInfo>>,
        list: crate::rerun::JobList,
    },
    /// Reading the jobs of a run's attempt failed. Nothing is stored.
    RunJobsFailed {
        repo: String,
        run_id: u64,
        attempt: u32,
        message: String,
    },
    /// The PRs a search found (NEX-32), for the query sent as `seq`.
    Searched {
        seq: u64,
        found: std::sync::Arc<crate::search::Found>,
    },
    /// A search failed; `seq` names the query.
    SearchFailed {
        seq: u64,
        /// An `ErrorCode` name: `usage` is a query that does not parse.
        code: &'static str,
        message: String,
    },
    /// Where the diff's `/` query matched (NEX-296), for the search sent
    /// as `seq`; the error when the search failed.
    DiffSearched {
        seq: u64,
        found: std::result::Result<std::sync::Arc<crate::diff::find::Found>, String>,
    },
    /// `:next` (NEX-64): the queue, snoozed PRs apart. `syncing` while its
    /// searches sync; `problem` says why the last sync stopped.
    Next {
        shown: std::sync::Arc<crate::next::Shown>,
        syncing: bool,
        problem: Option<String>,
    },
    /// `:next` could not be read from the cache: the view keeps what it
    /// shows and says why it did not change.
    NextFailed {
        problem: String,
    },
    /// What is followed (NEX-438). Until the first one nothing is known of
    /// it, and no view offers it.
    Followed(std::sync::Arc<crate::followed::FollowedView>),
    /// The Shipped tab (NEX-440): the stored census, whatever its window
    /// (`None`: none stored), the window asked for in days, `syncing`
    /// while its read from the host runs, and why the last read failed.
    Shipped {
        census: Option<std::sync::Arc<crate::shipped::Stored>>,
        days: u32,
        syncing: bool,
        problem: Option<String>,
    },
    /// Viewed marks ready to confirm (NEX-297).
    ViewedPrepared(Box<crate::viewed::Plan>),
    /// Viewed marks that did not reach the host: the PR moved, the read
    /// before them failed, not prepared, or another write runs. Nothing
    /// was sent.
    ViewedRefused {
        pr: PrId,
        message: String,
    },
    /// Viewed marks were sent: what became of each. `refresh_failed`:
    /// reading the marks after it failed, so those on screen are from
    /// before.
    ViewedSent {
        pr: PrId,
        sent: crate::viewed::Sent,
        refresh_failed: Option<String>,
    },
    /// A re-run ready to confirm (NEX-31, ADR 0024).
    RerunPrepared(Box<crate::rerun::RerunPlan>),
    /// A re-run that did not reach the host: refused before asking, not
    /// prepared, or another write runs. Nothing was sent.
    RerunRefused {
        pr: PrId,
        message: String,
    },
    /// A re-run was sent. `refresh_failed`: reading the PR again after it
    /// failed, so its checks on screen are from before.
    Rerun {
        pr: PrId,
        outcome: crate::rerun::RerunOutcome,
        refresh_failed: Option<String>,
    },
    /// Syntax colour for files of the stored diff for `head_oid` (NEX-72):
    /// per file, the colours of its hunk lines in order. A file left out
    /// stays plain (no known language, binary, too large).
    Colours {
        id: PrId,
        head_oid: String,
        files: Vec<(String, Vec<crate::syntax::LineColours>)>,
    },
    /// Reading the files for syntax colour failed: the diff stays plain.
    ColoursFailed {
        id: PrId,
        message: String,
    },
    /// The text of a file of the stored diff for `head_oid` (NEX-206).
    Context {
        id: PrId,
        head_oid: String,
        path: String,
        text: Arc<crate::diff::FileText>,
    },
    /// Reading a file's text failed: no more lines show around its hunks.
    ContextFailed {
        id: PrId,
        path: String,
        message: String,
    },
    /// A newer gic was released (NEX-191): the header's words for it,
    /// built from version numbers, never from the release's text.
    NewVersion {
        text: String,
    },
    /// What the header says about the config at start (NEX-245): keys
    /// this gic does not know (`warning`), or, once, that custom
    /// sections replace the defaults. Built by `config::Loaded`.
    ConfigNotice {
        text: String,
        warning: bool,
    },
    /// The cache on screen was emptied and built again as it opened
    /// (NEX-431): its lists stay empty until the next read.
    CacheRebuilt(crate::cache::Rebuilt),
    /// The browser is starting on this page (NEX-70).
    Browsing {
        url: String,
    },
    /// The page did not open: why, with the URL when there is one.
    BrowseFailed {
        message: String,
    },
    /// `text` was copied (NEX-84). `Copied::Terminal`: not yet; the TUI
    /// sends it to the terminal (OSC 52).
    Copied {
        text: String,
        how: crate::clip::Copied,
    },
    /// Nothing was copied: why.
    CopyFailed {
        message: String,
    },
    /// `[ui] theme`, `background` or `transparent` were written to the
    /// config file (NEX-256): the keys `saved` names.
    ThemeSaved {
        saved: crate::config::ThemeSettings,
        path: PathBuf,
    },
    /// The theme was not written: why. The file is as it was.
    ThemeNotSaved {
        message: String,
    },
    /// A state file (view choices, history, looks, visits, seen marks)
    /// was not saved (#788): why. The status line says it.
    NotSaved {
        message: String,
    },
    /// `*` was saved (NEX-438): the choice it left on `key` (`None`:
    /// none), and whether the change is mine (followed by itself).
    FollowChanged {
        key: crate::follows::Key,
        how: Option<crate::follows::How>,
        mine: bool,
    },
    /// Something needs the user, who is away (NEX-132): the TUI rings the
    /// terminal. gic's own words and refs only.
    Alert {
        text: String,
    },
    /// Doctor ran (NEX-153).
    Doctor(Arc<crate::doctor::Shown>),
    /// Doctor could not run: why.
    DoctorFailed(String),
    /// A write is ready to confirm: what it depends on, read just now.
    Prepared {
        target: WriteTarget,
        kind: WriteKind,
        context: Box<WriteContext>,
    },
    /// A write went through. The PR was fetched again and `Pr` came
    /// before this, unless `refresh_failed` says why not (NEX-105): then
    /// the PR on screen is from before the write.
    Written {
        target: WriteTarget,
        kind: WriteKind,
        refresh_failed: Option<String>,
    },
    /// A write was refused or failed. `unknown`: the answer never came,
    /// so the host may have applied it. A sent write fetches the PR again;
    /// `refresh_failed` says why that failed. `None` also when nothing
    /// was sent.
    WriteFailed {
        target: WriteTarget,
        kind: WriteKind,
        message: String,
        unknown: bool,
        refresh_failed: Option<String>,
    },
    /// The session cannot reach the account: no token, the host refused it,
    /// or the network is down. Cached data, if any, stays on screen with its
    /// age.
    Blocked {
        code: &'static str,
        message: String,
        remediation: Option<String>,
        /// A read of the cache failed, not the connection: the session can
        /// be connected, and another view's read can work. A connect that
        /// cannot open the cache is none, though its code is `cache` too.
        cache_read: bool,
    },
}

impl Update {
    /// The variant's name, for the slow-step log (NEX-116). No host text.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Account { .. } => "Account",
            Self::AccountsOnHost(_) => "AccountsOnHost",
            Self::Section(_) => "Section",
            Self::SectionSizes(_) => "SectionSizes",
            Self::Syncing(_) => "Syncing",
            Self::IssueTab { .. } => "IssueTab",
            Self::IssueTabFailed { .. } => "IssueTabFailed",
            Self::IssueTabSizes(_) => "IssueTabSizes",
            Self::IssueSyncing(_) => "IssueSyncing",
            Self::IssuePreview { .. } => "IssuePreview",
            Self::IssuePreviewFailed { .. } => "IssuePreviewFailed",
            Self::IssuePage { .. } => "IssuePage",
            Self::IssueRead { .. } => "IssueRead",
            Self::IssueOpened { .. } => "IssueOpened",
            Self::PrFixes { .. } => "PrFixes",
            Self::TriageQueue(_) => "TriageQueue",
            Self::TriageFailed(_) => "TriageFailed",
            Self::TriageStaged(_) => "TriageStaged",
            Self::TriageReplies { .. } => "TriageReplies",
            Self::TriagePrepared(_) => "TriagePrepared",
            Self::TriageRefused(_) => "TriageRefused",
            Self::TriageSent(_) => "TriageSent",
            Self::Reading(_) => "Reading",
            Self::Pr(_) => "Pr",
            Self::PrMissing(_) => "PrMissing",
            Self::Preview { .. } => "Preview",
            Self::PreviewFailed { .. } => "PreviewFailed",
            Self::PreviewRefresh { .. } => "PreviewRefresh",
            Self::PreviewNumber { .. } => "PreviewNumber",
            Self::PreviewNumberFailed { .. } => "PreviewNumberFailed",
            Self::DetailFailed { .. } => "DetailFailed",
            Self::History(_) => "History",
            Self::Prefs(_) => "Prefs",
            Self::Scope(_) => "Scope",
            Self::Values(_) => "Values",
            Self::RepoPaths(_) => "RepoPaths",
            Self::Found { .. } => "Found",
            Self::FindFailed { .. } => "FindFailed",
            Self::Activity(_) => "Activity",
            Self::ActivityFailed { .. } => "ActivityFailed",
            Self::Landed(_) => "Landed",
            Self::LandedFailed { .. } => "LandedFailed",
            Self::CiBoard(_) => "CiBoard",
            Self::CiBoardFailed(_) => "CiBoardFailed",
            Self::RedMains(_) => "RedMains",
            Self::MainTurnedRed => "MainTurnedRed",
            Self::Overlap(_) => "Overlap",
            Self::OverlapFailed(_) => "OverlapFailed",
            Self::XrayPath { .. } => "XrayPath",
            Self::XrayPathFailed { .. } => "XrayPathFailed",
            Self::EventsChanged => "EventsChanged",
            Self::Diff { .. } => "Diff",
            Self::DiffSeen { .. } => "DiffSeen",
            Self::DiffLooked { .. } => "DiffLooked",
            Self::PrOpened { .. } => "PrOpened",
            Self::SinceDiff { .. } => "SinceDiff",
            Self::SinceDiffFailed { .. } => "SinceDiffFailed",
            Self::LineOrigin(_) => "LineOrigin",
            Self::DiffFailed { .. } => "DiffFailed",
            Self::Xray { .. } => "Xray",
            Self::XrayFailed { .. } => "XrayFailed",
            Self::Compare { .. } => "Compare",
            Self::CompareFailed { .. } => "CompareFailed",
            Self::CompareDiff { .. } => "CompareDiff",
            Self::CompareDiffFailed { .. } => "CompareDiffFailed",
            Self::CommitDiff { .. } => "CommitDiff",
            Self::CommitDiffFailed { .. } => "CommitDiffFailed",
            Self::CompareColours { .. } => "CompareColours",
            Self::Viewed { .. } => "Viewed",
            Self::ViewedFailed { .. } => "ViewedFailed",
            Self::FilesFailed { .. } => "FilesFailed",
            Self::JobLog { .. } => "JobLog",
            Self::Searched { .. } => "Searched",
            Self::SearchFailed { .. } => "SearchFailed",
            Self::DiffSearched { .. } => "DiffSearched",
            Self::Next { .. } => "Next",
            Self::NextFailed { .. } => "NextFailed",
            Self::Followed(_) => "Followed",
            Self::Shipped { .. } => "Shipped",
            Self::JobLogFailed { .. } => "JobLogFailed",
            Self::LandingRuns(_) => "LandingRuns",
            Self::LandingRunsFailed { .. } => "LandingRunsFailed",
            Self::RunJobs { .. } => "RunJobs",
            Self::RunJobsFailed { .. } => "RunJobsFailed",
            Self::ViewedPrepared(_) => "ViewedPrepared",
            Self::ViewedRefused { .. } => "ViewedRefused",
            Self::ViewedSent { .. } => "ViewedSent",
            Self::RerunPrepared(_) => "RerunPrepared",
            Self::RerunRefused { .. } => "RerunRefused",
            Self::Rerun { .. } => "Rerun",
            Self::Colours { .. } => "Colours",
            Self::ColoursFailed { .. } => "ColoursFailed",
            Self::Context { .. } => "Context",
            Self::ContextFailed { .. } => "ContextFailed",
            Self::NewVersion { .. } => "NewVersion",
            Self::ConfigNotice { .. } => "ConfigNotice",
            Self::CacheRebuilt(_) => "CacheRebuilt",
            Self::Browsing { .. } => "Browsing",
            Self::BrowseFailed { .. } => "BrowseFailed",
            Self::Copied { .. } => "Copied",
            Self::CopyFailed { .. } => "CopyFailed",
            Self::ThemeSaved { .. } => "ThemeSaved",
            Self::ThemeNotSaved { .. } => "ThemeNotSaved",
            Self::NotSaved { .. } => "NotSaved",
            Self::FollowChanged { .. } => "FollowChanged",
            Self::Alert { .. } => "Alert",
            Self::Doctor(_) => "Doctor",
            Self::DoctorFailed(_) => "DoctorFailed",
            Self::Prepared { .. } => "Prepared",
            Self::Written { .. } => "Written",
            Self::WriteFailed { .. } => "WriteFailed",
            Self::Blocked { .. } => "Blocked",
        }
    }

    fn blocked(err: &Error) -> Self {
        Self::Blocked {
            code: err.code().as_str(),
            message: err.to_string(),
            remediation: match err {
                // The session waits and connects by itself; the error's own
                // advice is a command's.
                Error::RateLimited { .. } => Some("gic connects again when the limit ends.".into()),
                _ => err.remediation(),
            },
            cache_read: false,
        }
    }

    /// A read of the cache failed (`cache_read`).
    fn read_failed(err: &Error) -> Self {
        Self::Blocked {
            code: err.code().as_str(),
            message: err.to_string(),
            remediation: err.remediation(),
            cache_read: true,
        }
    }
}

/// What `y` and `Y` copy (NEX-84, founder 2026-10-01). `y` opens a menu
/// of these; `Y` copies the ref (NEX-158). The text is `web::copy_text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyWhat {
    /// The page's URL.
    Url,
    /// The URL of the place in a diff (`web::Page::InDiff`): its file, and
    /// its line when one is known.
    Place,
    /// Its ref, `owner/name#123` or `owner/name@<oid>`.
    Label,
    /// A PR's number, `#123`.
    Number,
    /// `gh pr checkout 123 -R owner/name`.
    Checkout,
    /// `gic agent-context '<the PR's URL>'`: the command, never host text
    /// (founder, 2026-11-24). With the account as `login@host`, when a
    /// second one of the host is on this machine.
    AgentContext(Option<String>),
    /// A PR's title, as the view shows it: host text, cleaned when copied.
    Title(String),
    /// A PR's head branch name (NEX-170): host text, copied only when it
    /// passes `web::checked_branch`, never changed.
    Branch(String),
    /// Text a view built to share (NEX-440: the Shipped tab's md, counts
    /// and links built by gic, host text escaped): copied as it is.
    Text(String),
}

/// What the front-end asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Sync the section now (or connect again, if connecting failed).
    Refresh,
    /// Sync every section, the one on screen first (`r` in the overlap
    /// map, founder 2026-11-02, NEX-278): the map reads them all.
    SyncSections,
    /// Sync what the CI board shows (`r` there, founder 2026-11-02,
    /// NEX-278): `:next`'s searches (my PRs) and my world's events (the
    /// default branches).
    SyncBoard,
    /// Load one PR with its body; keep its detail fresh while it is open.
    Open(PrId),
    /// Read my world's events and landings again and replace them, one
    /// repo at a time (NEX-92). `Some`: only this repo (`owner/name`).
    /// The feeds say how it went.
    Resync(Option<String>),
    /// The PRs the view on top would open next (NEX-94): on the list the
    /// selected row, the 5 below it and the top 5 of the section; landed
    /// and activity name theirs by repo and number (NEX-381). Their
    /// detail is fetched in the background when it is older than their
    /// list row, or, for a PR named by number, when the cache does not
    /// hold it. An active selected preview also refreshes after 30 seconds.
    /// Replaces the last such list.
    Prefetch(Vec<PrefetchWant>),
    /// Show the section at this index (in the order the session got them).
    Show(usize),
    /// The user left the PR view: stop refreshing its detail.
    Close,
    /// The terminal gained (`true`) or lost focus.
    Focus(bool),
    /// The user pressed a key. The front-end sends this at most every few
    /// seconds; it only keeps the idle timer honest.
    Active,
    /// Find a PR: in the cache, else on the host (which stores it in the
    /// cache). Answered with `Found` or `FindFailed`. A newer `Find`
    /// replaces one still running.
    Find(PrTarget),
    /// Add a command-bar line to this account's history.
    Remember(String),
    /// The PR list hides drafts (`true`) or shows them: save it for the
    /// account on screen (NEX-159).
    HideDrafts(bool),
    /// The user chose this scope (`None`: no scope): save it for the
    /// account on screen (NEX-321). The front-end applies it itself.
    Scope(Option<crate::scope::Saved>),
    /// The diff wraps long lines (`true`) or cuts them: save it for the
    /// account on screen (NEX-177).
    DiffWrap(bool),
    /// The TUI shows the grid of keys where it fits (`true`) or one line
    /// of them: save it for the account on screen (NEX-253, NEX-450).
    LargeHeader(bool),
    /// This start showed the line that says where to begin, or the user
    /// found the queue or the help (`found`): count it for the account on
    /// screen (NEX-452).
    StartLine { found: bool },
    /// The PR list hides its preview pane (`true`) or shows it where it
    /// fits: save it for the account on screen (NEX-254).
    HidePreview(bool),
    /// The diff hides its files pane (`true`) or shows it where it fits:
    /// save it for the account on screen (NEX-258).
    HideDiffFiles(bool),
    /// The diff hides changes that only touch whitespace (`true`): save
    /// it for the account on screen (NEX-258).
    DiffHideSpace(bool),
    /// Read one PR from the cache for the list's preview pane (NEX-254).
    /// Nothing is read from the host. Answered with `Preview` or
    /// `PreviewFailed`; a prefetch of that PR that ends later sends it
    /// again.
    Preview(PrId),
    /// Read one PR by repo and number from the cache for a row's
    /// preview (founder, 2026-11-05: landed, activity). Nothing is read from the
    /// host. Answered with `PreviewNumber` or `PreviewNumberFailed`. It
    /// replaces a waiting preview read, and a waiting `FetchPreview` of
    /// another PR.
    PreviewNumber(PrNumber),
    /// Read a commit's stored runs for a row's preview (founder, 2026-11-05: a row
    /// with no PR). Answered with `LandingRuns` or `LandingRunsFailed`,
    /// as `LandingRuns` is. It replaces a waiting preview read.
    PreviewCommit { repo: String, oid: String },
    /// Read one PR from the host, in the user's lane, and store it: a
    /// preview's PR that the cache does not hold, after the row stayed
    /// selected (founder, 2026-11-05). Answered with `PreviewNumber` or
    /// `PreviewNumberFailed`. One read runs at a time; a newer one
    /// waits, and replaces one that waits.
    FetchPreview(PrNumber),
    /// The PR list sorts the section with this key so (NEX-159): save it
    /// for the account on screen. The list sorts in memory; nothing is
    /// read again.
    Sort {
        section: String,
        order: crate::sort::Order,
    },
    /// Read my world's activity. Reading is not looking: the feed sends
    /// `Looked` when the user leaves it (NEX-158).
    Activity {
        filter: crate::events::Filter,
        /// The looks the view opened with; `None`: load my last looks.
        pinned: Option<Option<crate::events::Looks>>,
    },
    /// The user left the activity feed: move each repo's mark to its
    /// cursor (`Feed::looked`), at "now" (NEX-336). Cursors of another
    /// cache (rebuilt, or another account) are not saved.
    Looked {
        marks: Vec<(u64, i64)>,
        cache_id: String,
    },
    /// Read my world's events now (`r` in the activity or landed view).
    SyncEvents,
    /// Read this repo (`owner/name`) too: the user asked a feed for it by
    /// name, and gic does not read it. It joins my world as a repo of
    /// `[changes] repos` does, for `events::STAY`.
    ReadRepo(String),
    /// The feed now on screen (Activity or Landed, and the repo it asks
    /// for), or `None` when no feed is (NEX-337). The world sync reads
    /// that repo first.
    FeedOnScreen(Option<crate::events::OnScreen>),
    /// Read what landed in my world (NEX-50). Reading is not looking, as
    /// in activity: the view sends `LandedLooked` when the user leaves it
    /// (NEX-380).
    Landed {
        filter: crate::landed::Filter,
        /// The looks the view opened with; `None`: load my last looks.
        pinned: Option<Option<crate::events::Looks>>,
    },
    /// The user left Landed: move each repo's mark to its mapping cursor
    /// (`landed::Feed::looked`), at "now" (NEX-380), as `Looked` does.
    LandedLooked {
        marks: Vec<(u64, i64)>,
        cache_id: String,
    },
    /// Read the board of failing and running PRs of the section on screen
    /// from the cache (NEX-31). Answered with `CiBoard` or `CiBoardFailed`.
    CiBoard,
    /// The overlap map from the cache, of every repo or one `owner/name`
    /// (NEX-173). Answered with `Overlap` or `OverlapFailed`.
    Overlap(Option<String>),
    /// `:xray path` (NEX-234): send the path as stored, then read it from
    /// the host in the user lane when it is not read, older than
    /// `xray::path::FRESH_MS`, or `refresh` (`r`) asks. One read at a
    /// time; one for another path replaces it. Answered with `XrayPath`
    /// or `XrayPathFailed`.
    XrayPath {
        ask: crate::xray::path::Ask,
        refresh: bool,
    },
    /// Show a PR's diff: the stored one at once, then a fetch if it is not
    /// for the PR's current head. Answered with `Diff` or `DiffFailed`.
    OpenDiff(PrId),
    /// Put the diff's files in `order` (`O`, NEX-258), save it for the
    /// account on screen, and send the stored diff of `id` (the diff on
    /// top) again in it. Answered with `Diff` or `DiffFailed`.
    DiffOrder {
        id: PrId,
        order: crate::diff::order::Order,
    },
    /// `:xray pr` (NEX-33): open the PR as `Open` does, send its stored
    /// commits and files, then read its commits from the host, in the
    /// user lane, when the stored list is not for its head or older than
    /// 30 s. `refresh` (`r`): read them, and the PR's detail, now.
    /// Answered with `Xray` or `XrayFailed`.
    Xray { id: PrId, refresh: bool },
    /// Read the files of commit `oid` of PR `id` (NEX-33), in the user
    /// lane, one commit at a time in the order asked. Answered with
    /// `Xray` or `XrayFailed`.
    CommitFiles { id: PrId, oid: String },
    /// The tree of PR `id` left the screen (NEX-33): a fresh detail no
    /// longer reads its commits again.
    XrayLeft(PrId),
    /// Compare versions `a` (older) and `b` of PR `id` by their heads
    /// (NEX-233): send the stored compare, then read it in the user lane
    /// when it is not stored or `refresh` (`r`) asks; then count its
    /// lines from blobs in the background lane, when gic counts them.
    /// One compare read at a time; a newer one replaces it. Answered
    /// with `Compare` or `CompareFailed`.
    Compare {
        id: PrId,
        a: String,
        b: String,
        refresh: bool,
    },
    /// The compare of PR `id` left the screen (NEX-233): its counting
    /// stops.
    CompareLeft(PrId),
    /// The whole compare of versions `a` (older) and `b` of PR `id` as one
    /// diff (NEX-347): `paths` in the compare's order, read from their
    /// stored compare one at a time from `first` on (an index into
    /// `paths`), the first in the user lane, the rest in the background
    /// lane. Blobs from the cache, else from the host. Stores nothing.
    /// One at a time; a newer one replaces it, and `DiffLeft` of its PR
    /// stops it. Answered with `CompareDiff` after each step, then
    /// `CompareColours` per file, or `CompareDiffFailed`.
    CompareDiff {
        id: PrId,
        a: String,
        b: String,
        paths: Vec<String>,
        first: usize,
    },
    /// The user moved to file `file` (an index into its `paths`) of the
    /// whole compare of versions `a` and `b` of PR `id`, not read yet
    /// (NEX-370): read it next, in the user lane, then the files after
    /// it, then those before it. The step in flight ends first.
    /// No answer of its own: the next `CompareDiff` step has the file.
    CompareDiffAt {
        id: PrId,
        a: String,
        b: String,
        file: usize,
    },
    /// One commit of a PR as a diff (NEX-258, commit steps; `None`: the
    /// first that is not a merge). Answered with `CommitDiff` or
    /// `CommitDiffFailed`.
    CommitDiff { id: PrId, oid: Option<String> },
    /// The change from head `from` to head `to` of PR `id`, in the diff's
    /// order (NEX-299, `i`): the versions compare (stored, else read in
    /// the user lane), then GitHub's patches. One scope read at a time: it
    /// replaces a commit read still running, and a commit read replaces
    /// it. Answered with `SinceDiff` or `SinceDiffFailed`.
    SinceDiff { id: PrId, from: String, to: String },
    /// Why a line of a PR's diff is there (NEX-234 part 2): its blame, the
    /// commit's PR and that PR's threads, read in the user lane. A newer
    /// one replaces one still running. Answered with `LineOrigin`, once
    /// per part.
    LineOrigin(Box<crate::xray::line::Ask>),
    /// The card of a line of this PR's diff closed: its read stops
    /// (NEX-234 part 2).
    LineLeft(PrId),
    /// Prepare sending Viewed marks (NEX-297): read the PR's head.
    /// Answered with `ViewedPrepared` or `ViewedRefused`.
    PrepareViewed(Box<crate::viewed::Plan>),
    /// Send prepared Viewed marks, once, then read the marks. Answered
    /// with `Viewed` (the marks read) and `ViewedSent`, or
    /// `ViewedRefused`.
    SendViewed(Box<crate::viewed::Plan>),
    /// Prepare re-running the failed jobs of the run this job belongs to
    /// (NEX-31, ADR 0024): read the run and its jobs. Answered with
    /// `RerunPrepared` or `RerunRefused`.
    PrepareRerun { pr: PrId, job_id: u64 },
    /// Send a prepared re-run, once. Answered with `Rerun`.
    Rerun(Box<crate::rerun::RerunPlan>),
    /// Read a finished job's log (NEX-31): `repo` is `owner/name`, the job
    /// a check run's database ID. Not stored. Answered with `JobLog` or
    /// `JobLogFailed`; a newer request replaces one still running.
    JobLog { repo: String, job_id: u64 },
    /// The stored runs of one landing (NEX-290): only the cache, never
    /// the host. Answered with `LandingRuns` or `LandingRunsFailed`.
    LandingRuns { repo: String, oid: String },
    /// Read the jobs of one attempt of a run from the host (NEX-290), and
    /// store the failed ones when they are final (NEX-304). `open`: the
    /// user waits for them, in the user's lane; else the view reads ahead,
    /// in the background. Answered with `RunJobs` or `RunJobsFailed`; a
    /// newer request replaces one still running.
    RunJobs {
        repo: String,
        run_id: u64,
        attempt: u32,
        open: bool,
    },
    /// `:next` (NEX-64): send the queue as stored; then, when `sync` or a
    /// built-in search is due for a focused refresh, sync the searches
    /// and my PRs' details, and send it again. Answered with `Next`.
    Next { sync: bool },
    /// The Shipped tab (NEX-440) shows the census of `days`: send it as
    /// stored, then read it from the host when `sync` (`r`) or when the
    /// cache holds no census of that window, and send it again.
    /// Answered with `Shipped`.
    Shipped { days: u32, sync: bool },
    /// The issues view shows tab `tab` (NEX-422): send it as stored, then
    /// sync it when `sync` (`r`) or when it is due, and while it stays on
    /// screen. Answered with `IssueTab` and `IssueTabSizes`.
    IssueTab { tab: usize, sync: bool },
    /// The issues view left the screen: its tabs stop syncing on their
    /// own.
    IssuesLeft,
    /// Read one issue from the cache for the issues view's preview
    /// (NEX-422). Nothing is read from the host. Answered with
    /// `IssuePreview` or `IssuePreviewFailed`.
    IssuePreview(gic_proto::IssueId),
    /// The issue view shows issue `target` (NEX-423): send it as stored
    /// and the last visit, then read it from the host when `refresh`
    /// (`r`), when the cache does not hold it, or when its detail is older
    /// than a focused poll, and again each poll while it stays on screen.
    /// Answered with `IssuePage`, `IssueRead` and `IssueOpened`, each for
    /// `target`.
    OpenIssue {
        target: crate::grammar::IssueTarget,
        refresh: bool,
    },
    /// The user leaves issue `id`'s view (NEX-423, as `LeftPr`): keep the
    /// visit in the local state. `data_ms`: when the newest detail the
    /// view showed was read. Sent only when the view drew a detail long
    /// enough; `IssueLeft` stops the reads.
    LeftIssue {
        id: gic_proto::IssueId,
        data_ms: i64,
    },
    /// The issue view of `target` left the stack (NEX-423): its reads
    /// stop. Sent on every leave, also when the cache never held the
    /// issue or the view drew nothing.
    IssueLeft { target: crate::grammar::IssueTarget },
    /// Stage a triage decision on issues (NEX-424): nothing goes to
    /// GitHub. Answered with `TriageStaged` and `TriageQueue`.
    TriageStage { items: Vec<crate::triage::Stage> },
    /// Take back the staged decisions of these issues and restore the
    /// ones they replaced (undo). Answered with `TriageQueue`.
    TriageUnstage {
        items: Vec<(gic_proto::IssueId, Option<crate::triage::Staged>)>,
    },
    /// Snooze issues of the Triage tab until a time, each at its
    /// activity (`triage::activity`). Answered with `TriageQueue`.
    TriageSnooze {
        items: Vec<(gic_proto::IssueId, i64, String)>,
    },
    /// "Needs info" was sent on an issue (rule 2's local state).
    TriageAsked(gic_proto::IssueId),
    /// The saved replies: the config's and the viewer's on GitHub (read
    /// once a session). Answered with `TriageReplies`.
    TriageReplies,
    /// `w`: read every staged issue again (ADR 0019's prepare step);
    /// `only`: the issue view's issue alone, the others not read (review
    /// of #611). Answered with `TriagePrepared` or `TriageRefused`.
    TriagePrepare { only: Option<gic_proto::IssueId> },
    /// `y` in the send dialog: send the prepared batch once, one write at
    /// a time, without the issues in `held` (changed since decided, not
    /// kept). Answered with `TriageSent` after each issue, then the
    /// queue.
    TriageSend {
        batch: Arc<crate::triage::Batch>,
        held: Vec<gic_proto::IssueId>,
    },
    /// `*` on a change (NEX-438): core decides against the follow file
    /// (`follows::toggle`) and whether the change is mine (the cache's
    /// author). Answered with `FollowChanged` or `NotSaved`, then
    /// `Followed`.
    Follow { key: crate::follows::Key },
    /// Snooze a PR in `:next` at `fingerprint` (`next::fingerprint`), or
    /// wake it with `None`. Answered with `Next`.
    Snooze {
        id: PrId,
        fingerprint: Option<String>,
    },
    /// Snooze an issue of `:next`'s YOUR ISSUES at `fingerprint`
    /// (`next::IssueRow::fingerprint`), or wake it with `None` (NEX-426).
    /// Answered with `Next`.
    SnoozeIssue {
        id: gic_proto::IssueId,
        fingerprint: Option<String>,
    },
    /// Search the cached PRs (NEX-32). Only the cache, never the host.
    /// Answered with `Searched` or `SearchFailed` carrying `seq`; a newer
    /// search replaces one still running, so the newest query wins.
    Search { seq: u64, query: String },
    /// The paths the cache holds for a repo (NEX-352): what `:xray path`
    /// completes. Only the cache. Answered with `RepoPaths` naming the
    /// repo; a newer ask replaces one still running. A failed read is
    /// logged and not answered: completion is a convenience.
    RepoPaths { repo: String },
    /// The diff's `/` (NEX-296): where `query` matches in `rows` and in
    /// its `threads`, found on a blocking thread. Answered with
    /// `DiffSearched` carrying `seq`; a newer search replaces one still
    /// running.
    DiffSearch {
        seq: u64,
        rows: std::sync::Arc<crate::diff::rows::DiffRows>,
        threads: std::sync::Arc<Vec<crate::diff::find::Thread>>,
        query: String,
    },
    /// Colour these files of the PR's stored diff (NEX-72): read their
    /// text (stored, else from the host), then colour it in a worker.
    /// Answered with `Colours` or `ColoursFailed`. `paths` are on screen:
    /// the user waits, so they go in the user lane. `ahead` are the
    /// next files, read in the background lane after them (NEX-156).
    Colour {
        id: PrId,
        paths: Vec<String>,
        ahead: Vec<String>,
    },
    /// The text of one file of the PR's stored diff, at the head, for the
    /// lines around its hunks (NEX-206): stored, else from the host, in the
    /// user lane. `colour`: the screen shows syntax colour. Answered with
    /// `Context` or `ContextFailed`; a newer one replaces one still
    /// running.
    Context {
        id: PrId,
        path: String,
        colour: bool,
    },
    /// Hunks of a PR's diff the user has now seen (NEX-258): saved in the
    /// local state, never sent to the host. `head` and `shown`: the PR
    /// diff's head and all its hunks, so a save drops only the hunks a
    /// push replaced, and keeps another window's marks (`seen::put`).
    SeenHunks {
        id: PrId,
        head: String,
        shown: Vec<u64>,
        hunks: Vec<u64>,
    },
    /// The user leaves PR `id`'s view (NEX-315): keep the visit in the
    /// local state, never sent to the host. `data_ms`: `seen::data_of`
    /// the newest detail the view showed; `head`: the head it showed.
    LeftPr {
        id: PrId,
        data_ms: i64,
        head: Option<String>,
    },
    /// The PR's diff left the screen (NEX-169): its colour jobs, queued
    /// and running, wait for nobody, and would hold the user lane. None
    /// sends colours after this (#980); the view asks again for what never
    /// came when it is back.
    DiffLeft(PrId),
    /// Open a page of the account's host in the browser (NEX-70).
    /// Answered with `Browsing`, then `BrowseFailed` if it did not open.
    Browse(crate::web::Page),
    /// Copy a page's URL or label (NEX-84). Answered with `Copied` or
    /// `CopyFailed`.
    Copy {
        page: crate::web::Page,
        what: CopyWhat,
    },
    /// Read what a write depends on; answered with `Prepared` or
    /// `WriteFailed`. Nothing is written.
    Prepare {
        target: WriteTarget,
        kind: WriteKind,
    },
    /// Send a confirmed write, once. Only after a `Prepare` of the same
    /// write on the same account, and never while another write runs.
    Write(Box<Write>),
    /// Run doctor with these flags (NEX-153), on the blocking pool.
    /// Answered with `Doctor` or `DoctorFailed`.
    Doctor(crate::grammar::DoctorArgs),
    /// Copy text gic built, such as the doctor report (NEX-153).
    /// Answered with `Copied` or `CopyFailed`.
    CopyText(String),
    /// Write the `[ui]` keys it names (`theme`, `background`,
    /// `transparent`) to the config file in one write, keeping the rest
    /// of it (`:theme`, NEX-256). Answered with `ThemeSaved` or
    /// `ThemeNotSaved`.
    SaveTheme(crate::config::ThemeSettings),
}

/// A provider with its account's cache, ready to sync.
pub struct Connected<P> {
    pub provider: P,
    pub cache: Cache,
    /// `login@host`.
    pub label: String,
}

impl<P> Connected<P> {
    /// Whether this connect is for the account of `cache`: the same host
    /// and user. Each account has its own cache file. A connect after a
    /// refused token goes on only for the same account (NEX-76, #665).
    pub fn same_account(&self, cache: &Cache) -> bool {
        self.cache.path() == cache.path()
    }
}

/// The host refused the token itself (HTTP 401). The token may have
/// changed since connect (`gh auth refresh`, a token that expires): gh
/// can have a new one (#665). An organization that keeps its data from a
/// working token is no such refusal: a new token changes nothing there.
pub(crate) fn token_refused(e: &Error) -> bool {
    matches!(e, Error::Auth { .. }) && !e.is_org_denial()
}

/// What a refused write says while the loop connects again (#665).
const TOKEN_READ_AGAIN: &str = "gic reads the token again";

/// A failed sync and what it means for the schedule.
#[derive(Debug)]
pub struct Failure {
    pub error: Error,
    /// How long to wait before the next try. `None`: waiting does not help
    /// (the token is missing or refused); only `r` tries again.
    pub retry_in: Option<Duration>,
    /// The list was read and stored; a read after it (waiting workflows,
    /// unseen members) stopped with a rate limit or a refused token
    /// (NEX-143). The list keeps its own freshness.
    pub listed: bool,
}

const HOUR: Duration = Duration::from_secs(3600);

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// A failure the view shows: log it too, so a bug report holds it
/// (NEX-212). The log gets `log_text`, which keeps host messages out;
/// `Internal` and `Cache` messages are logged whole, so they must hold
/// no host text. The view gets the whole message.
/// The Shipped tab's read of the stored census (NEX-440), off the loop.
fn shipped_stored<'a, P: 'a>(cache: Cache, days: u32, sync: bool, clock: Clock) -> Pending<'a, P> {
    Box::pin(async move {
        let read = cache.census(clock()).await;
        Done::ShippedStored(cache, days, sync, read)
    })
}

fn logged(what: &str, e: &Error) -> String {
    tracing::warn!(code = e.code().as_str(), "{what}: {}", e.log_text());
    e.to_string()
}

/// The sections whose rows the prune keeps: the configured ones and
/// `:next`'s built-in searches (NEX-64).
pub fn kept_sections(configured: &[String]) -> Vec<String> {
    let mut keep = configured.to_vec();
    keep.extend(crate::next::keys());
    keep.sort();
    keep.dedup();
    keep
}

/// Fetch one section and record the result, success or failure. On failure
/// the cache also gets the earliest time of the next try, so a restart or
/// another process waits too. `configured`: every configured section's
/// key, for the daily prune; `:next`'s built-in searches are added. `failures` counts the failures just before
/// this attempt.
pub async fn sync_section<P: Provider>(
    provider: &P,
    cache: &Cache,
    section: &Section,
    configured: &[String],
    clock: Clock,
    failures: u32,
) -> std::result::Result<(), Failure> {
    sync_section_showing(provider, cache, section, configured, clock, failures, None).await
}

/// `sync_section` that stores and sends each search page as it comes
/// (NEX-169, NEX-220), and the stored rows as soon as the search is
/// stored, before the waiting-workflow reads (NEX-154). Those reads start
/// while the search runs, and each shows its rows as it ends (NEX-310).
async fn sync_section_showing<P: Provider>(
    provider: &P,
    cache: &Cache,
    section: &Section,
    configured: &[String],
    clock: Clock,
    failures: u32,
    rows: Option<&Early<'_>>,
) -> std::result::Result<(), Failure> {
    let started_ms = clock();
    let fail = |error: Error| {
        let retry_in = schedule::backoff(&error, failures + 1, schedule::random_unit());
        Failure {
            error,
            retry_in,
            listed: false,
        }
    };
    let query = section.search_query();
    let mut approvals = Approvals::new();
    let found = match rows {
        Some(rows) => {
            search_showing(
                provider,
                cache,
                &section.key,
                &query,
                started_ms,
                clock,
                rows,
                &mut approvals,
            )
            .await
        }
        None => provider.search_prs(&query).await,
    };
    match found {
        Ok(found) => {
            if rows.is_none() {
                store_pages(cache, &section.key, started_ms, &found.prs).await;
            }
            let (complete, read_all) = (found.complete, found.read_all);
            cache
                .record_section_fetch(SectionFetch {
                    section_key: section.key.clone(),
                    started_ms,
                    finished_ms: clock(),
                    complete: found.complete,
                    total: found.total,
                    prs: found.prs,
                    hidden: found.hidden,
                    read_all: found.read_all,
                })
                .await
                .map_err(|e| {
                    logged("cannot store the sync", &e);
                    fail(e)
                })?;
            // Workflows that wait for approval (NEX-89). A failure keeps
            // the rows and the sync, but the section says why (NEX-104):
            // the rows not read stay "not checked". A rate limit holds the
            // next sync, as it does after a failed search.
            // The first heads only; the rest after the section's other
            // reads, which must not wait for minutes (#658).
            let due = cache.waiting_due(section.key.clone(), 1, clock()).await;
            if let Some(rows) =
                rows.filter(|r| r.on_screen() && due.is_ok_and(|due| !due.is_empty()))
            {
                show_rows(cache, &section.key, rows).await;
            }
            approvals
                .check(provider, cache, &section.key, clock, rows, WAITING_MAX)
                .await;
            // Keep the successful list and secondary error above, but
            // return the typed refusal so callers stop later sections too.
            if let Err(error) = approvals.record(cache, &section.key, clock).await {
                return Err(Failure {
                    listed: true,
                    ..fail(error)
                });
            }
            // The changed files of PRs with a new head or base (NEX-173),
            // in the background lane like the sync. A failure keeps the
            // stored lists; the overlap map says why.
            let files_error = match read_files(provider, cache, &section.key, clock).await {
                Ok(()) => None,
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read changed files: {}",
                        e.log_text()
                    );
                    hold_on_rate_limit(cache, &section.key, &e, clock).await;
                    Some(e)
                }
            };
            if let Err(e) = cache
                .record_files_error(
                    section.key.clone(),
                    files_error.as_ref().map(Error::to_string),
                )
                .await
            {
                tracing::warn!("cannot store the file-list outcome: {}", e.log_text());
            }
            if let Some(error) = files_error.filter(Error::stops_all) {
                return Err(Failure {
                    listed: true,
                    ..fail(error)
                });
            }
            // When my review was asked (NEX-261), for `:next`'s WAITING ON
            // YOU. A failure keeps the stored times and the sync, and
            // `:next` says why; the rows then show no wait for a PR not
            // read since its update, never an old one. A rate limit or a
            // refused token stops the sync, as after the other reads.
            if section.key == crate::next::Source::ReviewRequested.section().key {
                let asks = read_asks(provider, cache, &section.key, clock).await;
                if let Err(e) = &asks {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read review requests: {}",
                        e.log_text()
                    );
                    hold_on_rate_limit(cache, &section.key, e, clock).await;
                }
                if let Err(e) = cache
                    .record_asks_error(
                        section.key.clone(),
                        asks.as_ref().err().map(Error::to_string),
                    )
                    .await
                {
                    tracing::warn!("cannot store the review-request outcome: {}", e.log_text());
                }
                if let Err(e) = asks
                    && e.stops_all()
                {
                    return Err(Failure {
                        listed: true,
                        ..fail(e)
                    });
                }
            }
            // What changed since my latest review (NEX-261), for `:next`'s
            // WAITING ON ME: in the two searches whose rows I may have
            // reviewed. As for request times, a failure keeps what is
            // stored; a row then shows nothing for a head not read, never
            // an old count.
            if [
                crate::next::Source::ReviewRequested,
                crate::next::Source::Reviewed,
            ]
            .iter()
            .any(|s| s.section().key == section.key)
            {
                let since = read_since(provider, cache, &section.key, clock).await;
                if let Err(e) = &since {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read changes since your reviews: {}",
                        e.log_text()
                    );
                    hold_on_rate_limit(cache, &section.key, e, clock).await;
                }
                if let Err(e) = cache
                    .record_since_error(
                        section.key.clone(),
                        since.as_ref().err().map(Error::to_string),
                    )
                    .await
                {
                    tracing::warn!("cannot store the since-review outcome: {}", e.log_text());
                }
                if let Err(e) = since
                    && e.stops_all()
                {
                    return Err(Failure {
                        listed: true,
                        ..fail(e)
                    });
                }
            }
            // The issues `:next`'s rows close and the open PRs that close
            // each (NEX-261), for its duplicates: in the three searches.
            // As above, a failure keeps what is stored; a row then shows
            // no group until it is read for its update.
            if crate::next::Source::ALL
                .iter()
                .any(|s| s.section().key == section.key)
            {
                let links = read_links(provider, cache, &section.key, clock).await;
                if let Err(e) = &links {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read issue links: {}",
                        e.log_text()
                    );
                    hold_on_rate_limit(cache, &section.key, e, clock).await;
                }
                if let Err(e) = cache
                    .record_links_error(
                        section.key.clone(),
                        links.as_ref().err().map(Error::to_string),
                    )
                    .await
                {
                    tracing::warn!("cannot store the issue-links outcome: {}", e.log_text());
                }
                if let Err(e) = links
                    && e.stops_all()
                {
                    return Err(Failure {
                        listed: true,
                        ..fail(e)
                    });
                }
            }
            // An incomplete walk prunes nothing (rule 6). In a section of
            // open PRs, the members it did not see are read one by one:
            // a closed, merged or gone PR leaves now (NEX-100). A walk
            // that read every page missed only the PRs organizations hide
            // from the token: every unseen member the token can read left
            // the search, and the hidden ones stay (NEX-140). A failure
            // keeps them; they show as not seen (NEX-91).
            if !complete && (read_all || section.open_only()) {
                let dropped =
                    drop_unseen(provider, cache, &section.key, started_ms, read_all, clock);
                match dropped.await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(left = n, "unseen PRs left an incomplete section"),
                    Err(e) => {
                        tracing::warn!(
                            code = e.code().as_str(),
                            "cannot read the unseen PRs' states: {}",
                            e.log_text()
                        );
                        hold_on_rate_limit(cache, &section.key, &e, clock).await;
                        if e.stops_all() {
                            return Err(Failure {
                                listed: true,
                                ..fail(e)
                            });
                        }
                    }
                }
            }
            // The PRs that left every section (#661), here or in another
            // sync. A failure keeps the rows and does not fail the sync.
            match read_left_states(provider, cache, clock).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(changed = n, "PRs outside every section changed state"),
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read the states of PRs outside every section: {}",
                        e.log_text()
                    );
                    hold_on_rate_limit(cache, &section.key, &e, clock).await;
                    if e.stops_all() {
                        return Err(Failure {
                            listed: true,
                            ..fail(e)
                        });
                    }
                }
            }
            // Retention, once a day, after a good sync (NEX-53). A failure
            // here keeps the rows; it does not fail the sync. `:next`'s
            // built-in searches are sections too (NEX-64).
            match cache.prune_if_due(clock(), kept_sections(configured)).await {
                Ok(Some(n)) => tracing::info!(deleted = n, "pruned the cache"),
                Ok(None) => {}
                Err(e) => tracing::warn!("cannot prune the cache: {}", e.log_text()),
            }
            // The other heads whose CI needs the check (#658), last: no
            // other read of the sync waits for them.
            // Not while a round of `R` is left: the next section waits.
            if rows.is_none_or(|r| !r.round) {
                approvals
                    .check(provider, cache, &section.key, clock, rows, CHECKS_MAX)
                    .await;
            }
            if approvals.failed.is_some()
                && let Err(error) = approvals.record(cache, &section.key, clock).await
            {
                return Err(Failure {
                    listed: true,
                    ..fail(error)
                });
            }
            Ok(())
        }
        Err(err) => {
            tracing::warn!(
                code = err.code().as_str(),
                "sync of `{}` failed: {}",
                section.title,
                err.log_text()
            );
            // A rate limit binds the account, not this search (NEX-128).
            hold_on_rate_limit(cache, &section.key, &err, clock).await;
            let failure = fail(err);
            let next_allowed_ms = failure.retry_in.map(|d| clock() + ms(d));
            cache
                .record_section_failure(
                    section.key.clone(),
                    started_ms,
                    &failure.error,
                    next_allowed_ms,
                )
                .await
                .map_err(|e| {
                    logged("cannot store the failed sync", &e);
                    fail(e)
                })?;
            Err(failure)
        }
    }
}

/// When the host's rate limit holds a section: its stored wait, while
/// it lasts, unless that wait is a backoff after another failure (NEX-128).
/// A rate limit on any section holds them all (`hold_on_rate_limit`).
pub fn rate_hold(status: &crate::cache::SyncStatus, now_ms: i64) -> Option<i64> {
    let until = status.next_allowed_at_ms.filter(|t| *t > now_ms)?;
    match &status.last_error {
        Some(e) if e.code != ErrorCode::RateLimited.as_str() => None,
        _ => Some(until),
    }
}

/// A rate limit binds the whole account: hold every section's next sync,
/// in the cache, so other processes wait too (NEX-52, NEX-104).
async fn hold_on_rate_limit(cache: &Cache, section_key: &str, e: &Error, clock: Clock) {
    if let Error::RateLimited {
        retry_after_secs, ..
    } = e
    {
        let until = clock().saturating_add(wait_ms(*retry_after_secs));
        if let Err(e) = cache.hold_sections(section_key.to_owned(), until).await {
            tracing::warn!("cannot store the rate-limit wait: {}", e.log_text());
        }
    }
}

/// A sync claim is renewed this long before it runs out, while the sync
/// still runs (NEX-149). A 705-PR section took 134 s; a section's claim
/// is 54 to 60 s.
const RENEW_BEFORE_MS: i64 = 20_000;

/// Unseen members one incomplete sync reads at most (NEX-100): 2 points.
const UNSEEN_MAX: usize = 200;

/// Read the states of the members an incomplete sync did not see, and
/// take out those that are closed, merged or gone. After a walk that read
/// every page (`read_all`), take out every one the host answered for: only
/// a PR an organization hides from the token gets no answer (NEX-140).
/// The states it read are stored too (#661). Returns how many left.
async fn drop_unseen<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    started_ms: i64,
    read_all: bool,
    clock: Clock,
) -> Result<usize> {
    let unseen = cache
        .unseen_members(section_key.to_owned(), started_ms, UNSEEN_MAX)
        .await?;
    // Each answer is stored as it comes: a later failure keeps it.
    let mut left = 0;
    for ids in unseen.chunks(STATES_MAX) {
        let read_ms = clock();
        let answers = provider.pr_states(ids).await?;
        let asked = next_asks(ids, &answers, read_ms);
        let (mut gone, mut states) = (Vec::new(), Vec::new());
        for (id, state) in answers {
            if read_all || state != Some(gic_proto::PrState::Open) {
                gone.push(id.clone());
            }
            states.extend(state.map(|s| (id, s)));
        }
        let key = section_key.to_owned();
        left += cache
            .drop_members(key, gone, started_ms, states, asked, read_ms)
            .await?;
    }
    Ok(left)
}

/// PRs that left their sections, one read at most (#661): 1 point.
const STATES_MAX: usize = 100;
/// The claim of that read: two processes never ask at once. It stays to
/// its end after a failure and after a full read, so that neither repeats
/// with each section's sync.
const STATES_CLAIM_MS: i64 = 60_000;
/// An open PR that left its sections is asked for again after this, and
/// so is one with no answer: an organization hides it.
const STATE_AGAIN_MS: i64 = 15 * 60_000;
/// The same for a closed PR, which can be opened again, and for one the
/// host no longer returns.
pub(crate) const STATE_ENDED_MS: i64 = 24 * 60 * 60_000;
/// The same after a read that failed: the batch must not keep the rest
/// from being asked.
const STATE_FAILED_MS: i64 = 5 * 60_000;

/// When each PR that a state read asked for is due again.
fn next_asks(
    asked: &[String],
    answers: &[(String, Option<gic_proto::PrState>)],
    read_ms: i64,
) -> Vec<(String, i64)> {
    use gic_proto::PrState;
    let answers: std::collections::HashMap<&str, Option<PrState>> = answers
        .iter()
        .map(|(id, state)| (id.as_str(), *state))
        .collect();
    asked
        .iter()
        .map(|id| {
            let wait = match answers.get(id.as_str()) {
                Some(Some(PrState::Open)) | None => STATE_AGAIN_MS,
                Some(None | Some(PrState::Closed | PrState::Merged)) => STATE_ENDED_MS,
            };
            (id.clone(), read_ms + wait)
        })
        .collect()
}

/// Read the states of the PRs that no section holds any more (#661): a PR
/// that merges leaves "My open PRs" and "Needs my review", and its row
/// would say "open" until someone opens it. One request; the states and
/// their read time are stored, nothing else (rule 88). No PR due: no
/// request. A failed read changes no state.
async fn read_left_states<P: Provider>(provider: &P, cache: &Cache, clock: Clock) -> Result<usize> {
    // On the reader first: most syncs find no PR due and write nothing.
    if cache.left_states_due(clock(), 1).await?.is_empty()
        || crate::events::rate_limit_held(cache, clock)
            .await?
            .is_some()
    {
        return Ok(0);
    }
    let read_ms = clock();
    let until = read_ms + STATES_CLAIM_MS;
    let due = cache.claim_left_states(read_ms, until, STATES_MAX).await?;
    if due.is_empty() {
        return Ok(0);
    }
    let answers = match provider.pr_states(&due).await {
        Ok(answers) => answers,
        Err(e) => {
            // A rate limit or a refused token is not the batch's.
            if !e.stops_all() {
                let next = |id: String| (id, read_ms + STATE_FAILED_MS);
                let asked = due.into_iter().map(next).collect();
                cache.record_left_states(asked, Vec::new(), read_ms).await?;
            }
            return Err(e);
        }
    };
    let asked = next_asks(&due, &answers, read_ms);
    let states = answers
        .into_iter()
        .filter_map(|(id, state)| Some((id, state?)))
        .collect();
    let changed = cache.record_left_states(asked, states, read_ms).await?;
    if due.len() < STATES_MAX {
        cache.release_scope("states".to_owned(), until).await?;
    }
    Ok(changed)
}

/// File lists one sync reads at most (NEX-173): 4 queries of
/// `files::BATCH`. A section with more PRs due reads the rest next time.
const FILES_MAX: usize = 200;

/// Read the changed files of the section's open PRs whose stored list is
/// not for their head and base (NEX-173). Each batch is stored as it
/// comes; a failed batch keeps what is stored.
async fn read_files<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    clock: Clock,
) -> Result<()> {
    let due = cache.files_due(section_key.to_owned(), FILES_MAX).await?;
    for chunk in due.chunks(crate::files::BATCH) {
        let started = clock();
        let lists = provider.pr_files(chunk, started).await?;
        cache.record_pr_files(lists).await?;
    }
    Ok(())
}

/// Read a PR's Viewed marks and its whole file list, and store both in
/// one transaction (NEX-156, NEX-173, #931). A list the pages did not
/// give whole is left as stored. `sent`: the paths whose marks the user
/// just sent; a stored mark of one that the read does not give is no
/// longer known.
pub(crate) async fn read_viewed_and_files<P: Provider>(
    provider: &P,
    cache: &Cache,
    id: &PrId,
    clock: Clock,
    sent: Vec<String>,
) -> Result<()> {
    let pr = cache
        .pr_handle(id.clone())
        .await?
        .ok_or_else(|| Error::Internal("the PR is not in the cache".into()))?;
    let started = clock();
    let (viewed, files) = provider
        .viewed_files(&pr.pr_ref.full_name, id.number, started)
        .await?;
    cache
        .record_pr_viewed_and_files(id.clone(), started, viewed, files, sent)
        .await
}

/// The open PR wants its whole file list (NEX-173): it is open, its head
/// and base are known, and no list for them is stored, or a cut one that
/// a read of every page could make longer.
pub(crate) fn files_wanted(pr: &PrView) -> bool {
    let list = pr.files.as_ref().map(|l| (l.files.len() as u64, l.total));
    files_wanted_of(&pr.summary, list)
}

/// `files_wanted` from the summary and the stored list's length and
/// total (`Cache::pr_file_count`, #932). A list is cut when it holds
/// fewer files than GitHub counts (`FileList::complete`).
pub(crate) fn files_wanted_of(summary: &PrSummary, list: Option<(u64, u64)>) -> bool {
    let known = summary
        .details
        .as_ref()
        .is_some_and(|d| d.head_sha.is_some() && d.base_ref.is_some());
    summary.state == gic_proto::PrState::Open
        && known
        && list.is_none_or(|(listed, total)| listed < total && listed < crate::files::MAX_FILES)
}

/// PRs whose review requests one sync reads at most (NEX-261).
const ASKS_MAX: usize = 60;
/// PRs per review-request query: `provider::review_asks` takes 25. The
/// events cost no points over the list (cli/cli, 2026-11-01), but they
/// made a page of 25 PRs about 1.5 s slower: they come in a query of
/// their own, only for this section.
const ASKS_CHUNK: usize = 25;
/// A stored request time is read again after this, even with no update:
/// GitHub may not count a new request as one.
const ASKS_STALE: Duration = Duration::from_secs(3600);

/// Read when my review was asked for the section's open PRs that are due
/// (NEX-261). Each chunk is stored as it comes; a failed one keeps what
/// is stored, and the rows show no wait for a PR not read since its
/// update.
async fn read_asks<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    clock: Clock,
) -> Result<()> {
    let due = cache
        .asks_due(section_key.to_owned(), ASKS_MAX, clock(), ms(ASKS_STALE))
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    // The teams I am in (NEX-273): a request through one of them is mine.
    // 1 point (founder's account, 2026-11-02). A rate limit or a refused
    // token stops the read; another failure leaves them not known, and
    // the one-team rule stands.
    let teams = match provider.my_teams(cache.login()).await {
        Ok(teams) => teams,
        Err(e) if e.stops_all() => return Err(e),
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "cannot read your teams: {}",
                e.log_text()
            );
            None
        }
    };
    for chunk in due.chunks(ASKS_CHUNK) {
        let started = clock();
        let ids: Vec<String> = chunk.iter().map(|(node, _)| node.clone()).collect();
        let reads = provider.review_asks(&ids).await?;
        let reads = reads
            .into_iter()
            .filter_map(|r| {
                let updated = chunk.iter().find(|(node, _)| *node == r.node_id)?.1;
                Some((r, updated))
            })
            .collect();
        cache.record_asks(started, teams.clone(), reads).await?;
    }
    Ok(())
}

/// PRs whose changes since my review one sync reads at most (NEX-261),
/// in chunks of 25: about 1 point each (founder's account, 2026-11-02).
const SINCE_MAX: usize = 60;
const SINCE_CHUNK: usize = 25;

/// Read what changed since my latest review of the section's open PRs
/// that are due (NEX-261). Each chunk is stored as it comes, in one
/// transaction; a failed one keeps what is stored.
async fn read_since<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    clock: Clock,
) -> Result<()> {
    let due = cache
        .since_due(section_key.to_owned(), SINCE_MAX, clock())
        .await?;
    for chunk in due.chunks(SINCE_CHUNK) {
        let started = clock();
        let ids: Vec<String> = chunk.iter().map(|(node, _)| node.clone()).collect();
        let reads = provider
            .since_my_reviews(&ids)
            .await?
            .into_iter()
            .filter_map(|r| {
                let updated = chunk.iter().find(|(node, _)| *node == r.node_id)?.1;
                Some((r, updated))
            })
            .collect();
        cache.record_since(started, reads).await?;
    }
    Ok(())
}

/// PRs whose issue links one sync reads at most (NEX-261), in chunks
/// of 25: 1 point each on cli/cli (2026-11-02). A PR not updated is read
/// again after `LINKS_FRESH_MS`: another PR can link its issue without a
/// change to it.
const LINKS_MAX: usize = 60;
const LINKS_CHUNK: usize = 25;
const LINKS_FRESH_MS: i64 = 30 * 60 * 1000;
/// PRs per rollup query (NEX-261).
const ROLLUPS_CHUNK: usize = 50;

/// Read the due rows' issue links, 25 a query, then the checks of the PRs
/// in a group (two open PRs or more on one issue). Each chunk is stored
/// whole, with its rollups, or not at all.
async fn read_links<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    clock: Clock,
) -> Result<()> {
    let due = cache
        .links_due(section_key.to_owned(), LINKS_MAX, clock(), LINKS_FRESH_MS)
        .await?;
    for chunk in due.chunks(LINKS_CHUNK) {
        let started = clock();
        let ids: Vec<String> = chunk.iter().map(|(node, _)| node.clone()).collect();
        let mut reads = provider.issue_links(&ids).await?;
        let mut grouped: Vec<String> = Vec::new();
        for r in &reads {
            for p in r.links.groups().flat_map(|i| &i.prs) {
                if !grouped.contains(&p.node_id) {
                    grouped.push(p.node_id.clone());
                }
            }
        }
        let mut rollups = std::collections::HashMap::new();
        for ids in grouped.chunks(ROLLUPS_CHUNK) {
            let read = provider.pr_rollups(ids).await?;
            rollups.extend(read.into_iter().map(|(id, ci, head)| (id, (ci, head))));
        }
        for r in &mut reads {
            for issue in &mut r.links.issues {
                for p in &mut issue.prs {
                    // The rollup and the head of one answer (#766).
                    let (ci, head) = rollups.get(&p.node_id).cloned().unwrap_or_default();
                    (p.ci, p.head_oid) = (ci, head);
                }
            }
        }
        let reads = reads
            .into_iter()
            .filter_map(|r| {
                let updated = chunk.iter().find(|(node, _)| *node == r.node_id)?.1;
                Some((r, updated))
            })
            .collect();
        cache.record_links(started, reads).await?;
    }
    Ok(())
}

/// Heads whose waiting workflows a sync reads (NEX-89) before its other
/// reads. Heads whose shown CI does not need the read are asked for only
/// up to this many.
const WAITING_MAX: usize = 60;
/// Heads one sync reads at most, all of them "not checked" past
/// `WAITING_MAX` (#658): 30 queries, 1 point and about 1.2 s each. The
/// next sync goes on.
const CHECKS_MAX: usize = 300;
/// PRs per query. Suites add to the list query what makes it time out
/// (HTTP 502 on pytorch), so they come in a query of their own. Each
/// suite's run count is a lookup: 20 zephyr PRs reached GitHub's resource
/// limits (NEX-99), 10 stay well under.
const WAITING_CHUNK: usize = 10;
/// Queries of one sync that go before other background requests, as the
/// first pages of its walk do (NEX-310): 30 heads, a screen.
const WAITING_FIRST: usize = 3;

/// PRs that one transaction of a whole list stores (#781), as a page of
/// the TUI's walk.
const STORE_PAGE: usize = 25;
/// How long the cache's write lock is free between two of them: other
/// processes look for it every 2 ms.
const STORE_GAP: Duration = Duration::from_millis(5);

/// Store the PRs of a whole list in pages before the list is stored whole,
/// as a walk does: 900 changed PRs in one transaction keep every other
/// write waiting for seconds. A page prunes nothing and marks nothing
/// synced (`record_section_page`); the last transaction finds the rows
/// stored, and only it says that the list is whole.
async fn store_pages(cache: &Cache, section_key: &str, started_ms: i64, prs: &[PrRecord]) {
    if prs.len() <= STORE_PAGE {
        return;
    }
    for page in prs.chunks(STORE_PAGE) {
        match cache
            .record_section_page(section_key.to_owned(), started_ms, page.to_vec())
            .await
        {
            Ok(true) => tokio::time::sleep(STORE_GAP).await,
            // A newer sync of the section is stored.
            Ok(false) => return,
            // The last transaction stores the rows, or says why not.
            Err(e) => {
                tracing::warn!("cannot store a page of a list: {}", e.log_text());
                return;
            }
        }
    }
}

/// PRs on the first search page of a section's sync (NEX-169): one
/// GraphQL point more per sync at most.
pub(crate) const FIRST_PAGE: u64 = 10;

/// Syncs that go on beside the slot (#63). The client's gate decides how
/// many requests are in flight, whatever their number.
const MAX_BESIDE: usize = 3;

/// Pages of a walk that go before other background requests: 10 + 25 +
/// 25 rows fill a screen. Later pages take turns (NEX-220 review: a
/// 28-page walk held prefetch, the world sync and `:next` for 134 s).
pub(crate) const WALK_FIRST_PAGES: usize = 3;

/// The search of a section on screen (NEX-169; every sync since NEX-220):
/// the user waits for its rows. Read a small first page, then store and
/// show each page as it comes, its heads "not checked" until their
/// waiting workflows are read (#658). The pages go before other background
/// requests (`provider::as_walk`). The whole result is stored after the walk, as
/// for any sync; a page never prunes and never marks the section synced,
/// so a walk that fails keeps the pages it stored and the sync state it
/// found.
///
/// The heads due are read while the search runs (NEX-310), one whole
/// query of heads at a time, so a sync sends no query more. The search's
/// end starts no new one: the rest go after the whole result is stored.
#[allow(clippy::too_many_arguments)]
async fn search_showing<P: Provider>(
    provider: &P,
    cache: &Cache,
    section_key: &str,
    query: &str,
    started_ms: i64,
    clock: Clock,
    rows: &Early<'_>,
    approvals: &mut Approvals,
) -> Result<crate::provider::SearchResult> {
    let (pages, mut came) = mpsc::unbounded_channel::<Vec<PrRecord>>();
    let (stored, mut due_again) = mpsc::unbounded_channel::<()>();
    let walked = std::sync::atomic::AtomicBool::new(false);
    let walk = crate::provider::Walk::new();
    let search = async {
        let count = std::sync::atomic::AtomicUsize::new(0);
        let each = |page: &[PrRecord]| {
            // A closed channel: nobody shows pages any more.
            let _ = pages.send(page.to_vec());
            let n = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n >= WALK_FIRST_PAGES || !rows.on_screen() {
                walk.end();
            }
        };
        let paging = crate::provider::Paging {
            first: Some(FIRST_PAGE),
            pages: None,
            each: Some(&each),
        };
        let result =
            crate::provider::as_walk(&walk, provider.search_prs_paged(query, paging)).await;
        walked.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(pages);
        result
    };
    let show = async {
        let stored = stored;
        while let Some(page) = came.recv().await {
            match cache
                .record_section_page(section_key.to_owned(), started_ms, page)
                .await
            {
                // The user left the section: its rows show when they come back.
                Ok(true) if !rows.on_screen() => {}
                Ok(true) => {
                    show_rows(cache, section_key, rows).await;
                    // A closed channel: the read of heads stopped.
                    let _ = stored.send(());
                }
                // A newer sync of the section is stored: its rows show.
                Ok(false) => {}
                // The whole result is stored after the walk.
                Err(e) => tracing::warn!("cannot store a search page: {}", e.log_text()),
            }
        }
    };
    let read = async {
        while due_again.recv().await.is_some() {
            while !walked.load(std::sync::atomic::Ordering::Relaxed) && rows.on_screen() {
                let chunk = approvals.next(cache, section_key, clock, CHECKS_MAX).await;
                // Whole queries only: the rest goes after the walk.
                let Some(chunk) = chunk.filter(|c| c.len() == WAITING_CHUNK) else {
                    break;
                };
                approvals
                    .read(provider, cache, section_key, clock, &chunk, Some(rows))
                    .await;
            }
        }
    };
    let (found, (), ()) = tokio::join!(search, show, read);
    found
}

/// The approval checks of one sync (NEX-89, NEX-310): the heads asked
/// for, whatever the host answered, so none is asked for twice, and the
/// first failure.
struct Approvals {
    asked: std::collections::HashSet<String>,
    walk: crate::provider::Walk,
    reads: usize,
    failed: Option<Error>,
    /// The heads with no answer before were asked for again.
    again: bool,
    /// PRs asked alone that the host stopped as too slow.
    timeouts: usize,
    /// A read worked, or none is due: an older failure is over.
    clears: bool,
    /// What the section's status says of the failures so far.
    said: Option<String>,
    /// A failure that every next read would meet too ends the checks.
    stopped: bool,
    /// What stopped them is a rate limit the cache holds already.
    held: bool,
}

impl Approvals {
    fn new() -> Self {
        Self {
            asked: std::collections::HashSet::new(),
            // Not `Walk::default()`: that one does not go first.
            walk: crate::provider::Walk::new(),
            reads: 0,
            failed: None,
            again: false,
            timeouts: 0,
            clears: false,
            said: None,
            stopped: false,
            held: false,
        }
    }

    fn fail(&mut self, e: Error, stop: bool) {
        // What stops them is why, whatever failed before.
        if stop || self.failed.is_none() {
            self.failed = Some(e);
        }
        self.stopped |= stop;
    }

    /// The next heads to ask for, at most one query, as the cache says
    /// now (another process may have checked some): those this sync did
    /// not ask for, until it asked for `limit`. `None`: none, or a rate
    /// limit that any process stored holds, or the cache failed.
    async fn next(
        &mut self,
        cache: &Cache,
        section_key: &str,
        clock: Clock,
        limit: usize,
    ) -> Option<Vec<crate::cache::WaitingDue>> {
        if self.stopped {
            return None;
        }
        match crate::events::rate_limit_held(cache, clock).await {
            Ok(None) => {}
            Ok(Some(e)) => {
                self.held = true;
                self.fail(e, true);
                return None;
            }
            Err(e) => {
                self.fail(e, true);
                return None;
            }
        }
        match cache
            .waiting_due(section_key.to_owned(), LIST_LIMIT, clock())
            .await
        {
            Ok(due) => {
                // A head this process got no answer for goes last, one
                // query of them in a sync: it must not keep the others
                // back, nor the halves of a slow query (#658 review).
                self.clears |= due.is_empty();
                let (mut again, fresh): (Vec<_>, Vec<_>) = due
                    .into_iter()
                    .filter(|d| !self.asked.contains(&d.node_id))
                    .partition(|d| cache.unanswered_at(d).is_some());
                let take = |due: Vec<crate::cache::WaitingDue>| -> Vec<_> {
                    let mut asked = self.asked.len();
                    due.into_iter()
                        .take_while(|d| {
                            asked += 1;
                            asked
                                <= if d.hides {
                                    limit
                                } else {
                                    limit.min(WAITING_MAX)
                                }
                        })
                        .take(WAITING_CHUNK)
                        .collect()
                };
                let mut chunk = take(fresh);
                if chunk.is_empty() && !self.again {
                    again.sort_by_key(|d| cache.unanswered_at(d));
                    chunk = take(again);
                }
                (!chunk.is_empty()).then_some(chunk)
            }
            Err(e) => {
                self.fail(e, true);
                None
            }
        }
    }

    /// One query: read and store the heads of `chunk`, then show the
    /// section, when it is on screen. Its first queries go before other
    /// background requests, as the first pages of its walk do. A failure
    /// of this query alone leaves its heads, and the next ones are read.
    async fn read<P: Provider>(
        &mut self,
        provider: &P,
        cache: &Cache,
        section_key: &str,
        clock: Clock,
        chunk: &[crate::cache::WaitingDue],
        rows: Option<&Early<'_>>,
    ) {
        if self.reads >= WAITING_FIRST || rows.is_none_or(|r| !r.on_screen()) {
            self.walk.end();
        }
        self.reads += 1;
        self.again |= chunk.iter().any(|d| cache.unanswered_at(d).is_some());
        let nodes: Vec<String> = chunk.iter().map(|d| d.node_id.clone()).collect();
        self.asked.extend(nodes.iter().cloned());
        let started = clock();
        let read = async {
            let got =
                crate::provider::as_walk(&self.walk, provider.waiting_workflows(&nodes)).await?;
            let answered: Vec<String> = got.reads.iter().map(|r| r.node_id.clone()).collect();
            cache.note_answers(chunk, &answered, started);
            cache.record_waiting(started, got.reads).await?;
            let uncounted: Vec<_> = chunk
                .iter()
                .filter(|d| got.uncounted.contains(&d.node_id))
                .map(|d| (d.node_id.clone(), d.head_sha.clone()))
                .collect();
            if !uncounted.is_empty() {
                cache.record_waiting_uncounted(started, uncounted).await?;
            }
            Ok::<_, Error>(got.timeouts)
        };
        match read.await {
            Ok(timeouts) => {
                self.clears = true;
                for e in timeouts {
                    self.timeouts += 1;
                    if self.timeouts == crate::provider::WAITING_TIMEOUTS {
                        tracing::warn!("the approval checks end: {}", e.log_text());
                        self.fail(e, true);
                    }
                }
                if let Some(rows) = rows.filter(|r| r.on_screen()) {
                    show_rows(cache, section_key, rows).await;
                }
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "cannot read waiting workflows: {}",
                    e.log_text()
                );
                let stop = crate::provider::stops_batch(&e);
                if !stop {
                    cache.note_answers(chunk, &[], started);
                }
                self.fail(e, stop);
            }
        }
    }

    /// Read the workflows that wait for approval on the section's heads
    /// that are due (NEX-89), one query at a time, until the sync asked
    /// for `limit` heads: GitHub's rollup says "passing" while their
    /// checks never ran. The rest wait for the next sync. A failed query
    /// keeps what is stored. Once the user wants the sync slot (a
    /// section, `r`), it ends after the query that runs (#658).
    async fn check<P: Provider>(
        &mut self,
        provider: &P,
        cache: &Cache,
        section_key: &str,
        clock: Clock,
        rows: Option<&Early<'_>>,
        limit: usize,
    ) {
        while rows.is_none_or(|r| !r.wanted()) {
            let Some(chunk) = self.next(cache, section_key, clock, limit).await else {
                return;
            };
            self.read(provider, cache, section_key, clock, &chunk, rows)
                .await;
        }
    }

    /// Store why the checks failed, for the section's status, and the hold
    /// of a rate limit they met. `Err`: the sync stops here.
    async fn record(&mut self, cache: &Cache, section_key: &str, clock: Clock) -> Result<()> {
        let failed = self.failed.take();
        if let Some(e) = &failed
            && (self.stopped || self.said.is_none())
        {
            self.said = Some(e.to_string());
        }
        if (self.said.is_some() || self.clears)
            && let Err(e) = cache
                .record_waiting_error(section_key.to_owned(), self.said.clone())
                .await
        {
            tracing::warn!(
                "cannot store the waiting-workflow outcome: {}",
                e.log_text()
            );
        }
        let Some(e) = failed else {
            return Ok(());
        };
        // A limit that the cache gave is not stored again: each store
        // would move its end.
        if !self.held {
            hold_on_rate_limit(cache, section_key, &e, clock).await;
        }
        if e.stops_all() { Err(e) } else { Ok(()) }
    }
}

/// Where a sync sends its rows before it ends (NEX-154, NEX-169): the
/// session's updates, only while its section is on screen (NEX-27). Its
/// pages are stored either way.
struct Early<'a> {
    updates: &'a mpsc::Sender<Update>,
    /// The index of the section on screen now.
    screen: &'a std::sync::atomic::AtomicUsize,
    /// The index of the section this sync reads.
    section: usize,
    /// The user wants the sync slot since the sync started.
    wanted: &'a std::sync::atomic::AtomicBool,
    /// Sections of a round of `R` are left after this one.
    round: bool,
}

impl Early<'_> {
    fn wanted(&self) -> bool {
        self.wanted.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn on_screen(&self) -> bool {
        self.screen.load(std::sync::atomic::Ordering::Relaxed) == self.section
    }
}

/// Send the section as stored (NEX-154): a head with no answer about its
/// waiting workflows says "not checked" there (#658). A failed cache read
/// sends nothing; a later update still comes.
async fn show_rows(cache: &Cache, section_key: &str, rows: &Early<'_>) {
    match cache.section(section_key.to_owned(), LIST_LIMIT).await {
        Ok(view) => {
            // A closed channel: the session is gone, and so is its screen.
            let _ = rows.updates.send(Update::Section(view)).await;
        }
        Err(e) => tracing::warn!("cannot read the section to show it early: {}", e.log_text()),
    }
}

/// The PR's own stored closing links for its last update (NEX-261), for
/// its Fixes line (NEX-422).
fn pr_links(pr: &crate::cache::PrView) -> Option<crate::links::Links> {
    pr.summary
        .details
        .as_ref()
        .and_then(|d| d.links.as_ref())
        .map(|(l, _)| l.clone())
}

/// See `Session::limit_met`.
fn limit(backoff: &mut Option<i64>, failed_sync: &mut Option<(i64, i64)>, until: i64) {
    *backoff = Some(backoff.map_or(until, |b| b.max(until)));
    *failed_sync = None;
}

/// The schedule other processes share for the section with `key`. `None`
/// when the cache cannot be read (NEX-107).
async fn shared_of(cache: &Cache, key: String, clock: Clock) -> Option<ScheduleState> {
    match cache.schedule_state(key).await {
        Ok(state) => Some(sane(state, clock())),
        Err(e) => {
            tracing::warn!("cannot read the sync schedule: {}", e.log_text());
            None
        }
    }
}

/// No sync of a section before this time: this process's `backoff`, or a
/// stored wait. The backoff of `failed_sync` (its end, and when the sync
/// failed) counts no more once a good sync of the section started later.
fn allowed(
    backoff: Option<i64>,
    failed_sync: Option<(i64, i64)>,
    shared: &ScheduleState,
) -> Option<i64> {
    let own = backoff.filter(|until| {
        !failed_sync.is_some_and(|(end, failed)| {
            end == *until && shared.last_synced_at_ms.is_some_and(|at| at > failed)
        })
    });
    match (own, shared.next_allowed_at_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// How often the session looks at the cache after a failure, or while
/// a wait holds (#760): as often as the feeds poll. A debug build takes
/// `GIC_DEBUG_READ_AGAIN_MS` while the user is here, so a test of a
/// recovery need not wait 15 s for each look (#939).
fn read_again(presence: Presence) -> Option<Duration> {
    if let Some(every) = debug_read_again()
        && presence == Presence::Here
    {
        return Some(every);
    }
    crate::events::interval(presence)
}

/// `GIC_DEBUG_READ_AGAIN_MS`, in a debug build only. `watch mine` takes
/// it for each of its waits too (#670).
fn debug_read_again() -> Option<Duration> {
    #[cfg(debug_assertions)]
    {
        static SET: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
        *SET.get_or_init(|| {
            std::env::var("GIC_DEBUG_READ_AGAIN_MS")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .map(Duration::from_millis)
        })
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The shared schedule without times from before a backward clock step
/// (NEX-91): a last attempt, a claim or a wait further ahead than any real
/// one can be would hold every sync until the clock catches up.
fn sane(mut s: ScheduleState, now: i64) -> ScheduleState {
    let step = crate::time::CLOCK_STEP_MS;
    let at_most = |t: Option<i64>, ahead: Duration| t.filter(|t| *t <= now + ms(ahead) + step);
    let stepped = s.last_attempt_at_ms.is_some_and(|t| t > now + step);
    // A claim is at most one interval ahead; a stored wait at most the
    // client's longest (one hour).
    s.last_attempt_at_ms = at_most(s.last_attempt_at_ms, Duration::ZERO);
    s.last_synced_at_ms = at_most(s.last_synced_at_ms, Duration::ZERO);
    s.next_due_at_ms = at_most(s.next_due_at_ms, schedule::AWAY);
    s.next_allowed_at_ms = at_most(
        s.next_allowed_at_ms,
        Duration::from_millis(MAX_WAIT_MS as u64),
    );
    if stepped {
        tracing::warn!("the clock stepped back: stored sync times are ignored");
    }
    s
}

/// Waits before a PR whose read failed with a host error that is not
/// known to be its own (an unexpected answer, a query GitHub stopped) is
/// read again: then 5 min, then 30 min (NEX-400).
const PREFETCH_RETRY: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
];

/// A wish whose PR read failed for that PR alone (NEX-400).
#[derive(Debug, Clone)]
struct FailedPrefetch {
    job: Prefetching,
    /// `None`: not again while the wishes name it (the PR is missing,
    /// refused with HTTP 4xx, or its organization keeps it from the
    /// token). Else when it may be read again.
    retry_at: Option<i64>,
    /// Failed reads so far: the next wait grows with them.
    tries: usize,
}

impl FailedPrefetch {
    /// It holds `want` back at `now`.
    fn holds(&self, want: &PrefetchWant, now: i64) -> bool {
        self.job.serves(want) && self.retry_at.is_none_or(|at| at > now)
    }
}

/// The PR a prefetch reads (NEX-94): the wish it serves, and the stored
/// PR's ID; `None` while a PR not stored is read by number (NEX-381).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Prefetching {
    want: PrefetchWant,
    id: Option<PrId>,
}

impl Prefetching {
    /// Whether another wish names this PR, including repository case.
    fn serves(&self, want: &PrefetchWant) -> bool {
        self.want == *want
            || match want {
                PrefetchWant::Id(id) => self.reads(id),
                PrefetchWant::Number { repo, number } => self.reads_number(repo, *number),
            }
    }

    /// It reads `id`.
    fn reads(&self, id: &PrId) -> bool {
        self.id.as_ref() == Some(id)
    }

    /// It reads the PR `full_name` and `number` name (any case, as
    /// `find_pr` resolves them).
    fn reads_number(&self, full_name: &str, number: u64) -> bool {
        matches!(&self.want, PrefetchWant::Number { repo, number: n }
            if *n == number && repo.eq_ignore_ascii_case(full_name))
    }
}

/// What a preview pane shows: a PR by ID (the list), a PR by repo and
/// number, or a commit with no PR (landed and activity).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Previewing {
    Id(PrId),
    Number(PrNumber),
    Commit { repo: String, oid: String },
}

/// What the cache said for a `Previewing`.
enum PreviewRead {
    Pr(Option<Box<PrPreview>>),
    Runs(Box<crate::landed::LandingRuns>),
}

/// Fetch and store a PR. Each caller then reads the stored facts it uses.
pub(crate) async fn fetch_by_number<P: Provider>(
    provider: &P,
    cache: &Cache,
    clock: Clock,
    full_name: &str,
    number: u64,
) -> Result<PrId> {
    crate::events::not_held(cache, clock).await?;
    let started = clock();
    let detail = provider.pr_by_number(full_name, number).await?;
    let id = PrId {
        host: cache.account().host.clone(),
        repo_db_id: detail.pr.repo.db_id,
        number: detail.pr.number,
    };
    let now_named = detail.pr.repo.full_name.clone();
    cache.record_pr_detail(started, detail).await?;
    if !now_named.eq_ignore_ascii_case(full_name) {
        cache
            .record_old_name(full_name.to_owned(), id.repo_db_id, started)
            .await?;
    }
    Ok(id)
}

/// An issue tab's claim: its cache, its scope, and until when it holds
/// (0: no claim yet).
type IssueClaim = (Cache, String, Arc<std::sync::atomic::AtomicI64>);

/// Work that runs while the loop serves commands.
type Pending<'a, P> = Pin<Box<dyn Future<Output = Done<P>> + Send + 'a>>;

/// The first of `all` to end, by its place.
async fn first_of<P>(all: &mut [(usize, Pending<'_, P>)]) -> (usize, Done<P>) {
    std::future::poll_fn(|cx| {
        for (at, (_, one)) in all.iter_mut().enumerate() {
            if let std::task::Poll::Ready(done) = one.as_mut().poll(cx) {
                return std::task::Poll::Ready((at, done));
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// The colour jobs of a whole compare's diff (NEX-347), in read order:
/// its PR, heads, path, job and where its rows start.
type CompareColours = std::collections::VecDeque<(
    PrId,
    String,
    String,
    String,
    crate::xray::version_diff::ColourJob,
    usize,
)>;

/// The next colour job of a whole compare's diff, as a pending answer.
fn next_compare_colour<'a, P: 'a>(queue: &mut CompareColours) -> Option<Pending<'a, P>> {
    let (id, a, b, path, job, start) = queue.pop_front()?;
    Some(Box::pin(async move {
        let result = job.run_async().await;
        Done::CompareColoured(id, a, b, path, start, result)
    }))
}

/// Local state used by a pending prefetch lookup. A result can start a
/// host read only while this state still matches the session.
#[derive(Debug, PartialEq, Eq)]
struct PrefetchContext {
    cache: PathBuf,
    wanted: Vec<PrefetchWant>,
    preview: Option<Previewing>,
    open: Option<PrId>,
    busy: Option<PrId>,
    finding: Option<PrNumber>,
    preview_fetching: Option<PrNumber>,
}

enum Done<P> {
    Connected(Result<Connected<P>>),
    /// The stored census read for the Shipped tab (NEX-440): the cache it
    /// was read from, the window asked, whether to read it from the host
    /// next, and what the read gave.
    ShippedStored(Cache, u32, bool, Result<Option<crate::shipped::Stored>>),
    /// The census read from the host and stored (NEX-440).
    ShippedSynced(Cache, u32, Result<()>),
    /// An issue tab's sync (NEX-422): the cache it wrote to, the tab's
    /// index, and what it did.
    IssuesSynced(
        PathBuf,
        usize,
        std::result::Result<crate::issues::Synced, Failure>,
    ),
    /// A read of the issue view's issue (NEX-423): the cache it wrote to,
    /// the issue asked, and what it did; a failure says whether the
    /// issue's links failed after its detail was stored.
    IssueRead(
        PathBuf,
        crate::grammar::IssueTarget,
        std::result::Result<(), (Error, bool)>,
    ),
    Warmed(String, Result<()>),
    /// The Triage tab's send (NEX-424): the prepare step's read for the
    /// cache it read, and the batch as sent.
    TriagePrepared(PathBuf, Result<crate::triage::send::Prepared>),
    TriageSent(PathBuf, crate::triage::Sent),
    /// What the shared schedule answered a section's sync (NEX-188).
    SlotAnswered(SlotAsk, SlotAnswer),
    /// A section's sync, by the section's index.
    Synced(usize, std::result::Result<(), Failure>),
    /// The PR, the cache it was written to, and the result.
    Detail(PrId, std::path::PathBuf, Result<()>),
    /// A stored rate limit held the detail read (NEX-371), and the turn a
    /// read the user asked for keeps.
    DetailHeld(PrId, std::path::PathBuf, Error, Option<u64>),
    /// A resync (NEX-92): the cache it wrote to, and each repo's outcome
    /// (the error's text when it failed).
    Resynced(
        PathBuf,
        Result<Vec<(String, std::result::Result<(), String>)>>,
    ),
    /// A prefetch (NEX-94): what it read, the cache it was written to,
    /// and each PR's result with its stable ID.
    Prefetched(
        Vec<Prefetching>,
        std::path::PathBuf,
        Result<Vec<Result<PrId>>>,
    ),
    PrefetchPlanned(PrefetchContext, Result<crate::cache::PrefetchPlan>),
    /// A `Find` that went to the host, the cache it wrote to, and the PR.
    Found(PrTarget, std::path::PathBuf, Box<Result<PrSummary>>),
    /// The claim on the world sync (NEX-188): when the sync after it is
    /// due, whether it is ours, and the rate limit that holds the account
    /// now, if one does.
    EventsClaimed(i64, Result<bool>, Option<Error>),
    /// An event sync of my world, and the cache it wrote to.
    Events(PathBuf, Result<crate::events::WorldSync>),
    /// A diff fetch, and the cache of the account it wrote to.
    Diffed(PrId, PathBuf, Result<(crate::diff::rows::DiffRows, bool)>),
    /// The open PR's diff, fetched ahead (NEX-217), and the cache of the
    /// account it wrote to.
    DiffAhead(PathBuf, Result<()>),
    /// A PR's commits read (NEX-33), and the cache it wrote to.
    XrayRead(PrId, PathBuf, Result<()>),
    /// A path read (NEX-234), and the cache it wrote to.
    PathRead(
        crate::xray::path::Ask,
        PathBuf,
        Result<crate::xray::path::Outcome>,
    ),
    /// One commit's files read (NEX-33), and the cache it wrote to.
    CommitFilesRead(PrId, String, PathBuf, Result<()>),
    /// A compare of two versions read (NEX-233): the PR, both heads, and
    /// the cache it wrote to.
    Compared(PrId, String, String, PathBuf, Result<()>),
    /// One step of counting a compare's lines (NEX-233).
    Counted(
        PrId,
        String,
        String,
        PathBuf,
        Result<crate::xray::compare::Counted>,
    ),
    /// A step of a whole compare's diff (NEX-347): the read, the cache
    /// of the account it read, and the diff as it stands.
    CompareDiffStep(
        Box<crate::xray::compare_diff::Job>,
        PathBuf,
        Result<crate::xray::compare_diff::WholeDiff>,
    ),
    /// A commit's diff (NEX-258): the PR, the commit asked for, the cache
    /// of the account it read.
    /// A part of a line's origin was read, or failed (NEX-234 part 2).
    LineRead(PathBuf, Box<crate::xray::line::Origin>, Option<Error>),
    CommitDiffed(
        PrId,
        Option<String>,
        PathBuf,
        Result<crate::xray::commit_diff::CommitDiff>,
    ),
    /// The change since a head (NEX-299): the PR, the two heads, the
    /// cache of the account it read.
    SinceDiffed(
        PrId,
        String,
        String,
        PathBuf,
        Result<crate::xray::since::Since>,
    ),
    /// A file's colours in a whole compare's diff (NEX-347), for its
    /// PR, heads and path, and where its rows start in its own diff.
    CompareColoured(
        PrId,
        String,
        String,
        String,
        usize,
        Result<crate::xray::version_diff::Colours>,
    ),
    /// Syntax colour, and the cache of the account it read.
    Coloured(PrId, PathBuf, Result<Coloured>),
    /// A read of Viewed marks, and the cache of the account it wrote to.
    ViewedRead(PrId, PathBuf, Result<crate::diff::ViewedFiles>),
    /// The open PR's whole file list, read for its areas (NEX-173).
    FilesRead(PrId, PathBuf, Result<()>),
    /// A job's log, laid out as rows.
    Logged(u64, Result<crate::ci_log::LogRows>),
    /// A run's jobs read (NEX-290): the repo, the run, and the result.
    Jobs(
        String,
        u64,
        u32,
        Result<(
            std::sync::Arc<Vec<crate::rerun::JobInfo>>,
            crate::rerun::JobList,
        )>,
    ),
    /// A file's text for the lines around its hunks (NEX-206).
    Context(PrId, String, Result<(String, crate::diff::FileText)>),
    /// A search, and the cache of the account it read.
    Searched(u64, PathBuf, Result<crate::search::Found>),
    /// The repo asked for, the cache read, and its paths (NEX-352).
    RepoPaths(String, PathBuf, Result<Option<(Vec<String>, bool)>>),
    /// The open PR's base drift read (NEX-387), and the cache it wrote.
    DriftRead(PrId, PathBuf, Result<crate::drift::Outcome>),
    /// The open PR's first release (#42), and the cache it wrote.
    FirstReleaseRead(PrId, PathBuf, Result<()>),
    /// The review wait read of the open PR's repo (#891), and the cache
    /// it wrote.
    ReviewWaitRead(PrId, PathBuf, Result<crate::review_wait::Outcome>),
    /// The diff's `/` (NEX-296), for the search sent as its number.
    DiffSearched(u64, std::result::Result<crate::diff::find::Found, String>),
    /// A cached preview and the account/scopes it was read with.
    Previewed(Previewing, Cache, Result<PreviewRead>),
    CiBoardRead(Cache, crate::scope::Active, Result<crate::ci::CiBoard>),
    LandingRunsRead(String, String, Cache, Result<crate::landed::LandingRuns>),
    /// A preview's PR read from the host, and the cache it wrote to.
    PreviewFetched(PrNumber, PathBuf, Result<Box<PrPreview>>),
    /// `:next`'s sync, the cache of the account it wrote, and whether it
    /// read details (an asked sync, not the alert round).
    NextSynced(PathBuf, bool, Result<()>),
    /// Viewed marks prepared: why they are not sent, if so; and the cache
    /// of the account they are for.
    ViewedPrepared(Box<crate::viewed::Plan>, PathBuf, Result<Option<String>>),
    /// Viewed marks sent, and the marks as read after it; `None`: none
    /// went out, so none were read.
    ViewedSent(
        Box<crate::viewed::Plan>,
        PathBuf,
        crate::viewed::Sent,
        Option<Result<crate::diff::ViewedFiles>>,
    ),
    /// A re-run prepared, and the cache of the account it read for.
    RerunPrepared(PrId, PathBuf, Result<crate::rerun::RerunPlan>),
    /// A re-run sent: what happened, and whether reading the PR again worked.
    Rerun(
        Box<crate::rerun::RerunPlan>,
        crate::rerun::RerunOutcome,
        /// The host refused the token.
        bool,
        Result<()>,
    ),
    /// A prepare, and the cache of the account it read for.
    /// With the PR as read again for a merge (NEX-167).
    Prepared(
        WriteTarget,
        WriteKind,
        PathBuf,
        Result<WriteContext>,
        Option<Box<crate::cache::PrView>>,
    ),
    /// A write, the result, and whether fetching the PR again worked.
    Written(Box<Write>, Result<()>, Result<()>),
}

/// A section's sync that asks for its slot of the shared schedule.
#[derive(Clone, Copy)]
struct SlotAsk {
    /// The section, by its index.
    index: usize,
    /// The user asked (`r`): it skips the interval and any claim, never
    /// the backoff.
    manual: bool,
    /// It follows another section's sync in a round (`SyncSections`).
    follows: bool,
}

enum SlotAnswer {
    /// The slot is ours, since when and until when, and the schedule as
    /// it was before.
    Won {
        now: i64,
        until: i64,
        shared: ScheduleState,
    },
    /// Not due after all, a wait holds, or another process has the slot.
    Held,
    /// The cache did not say.
    Failed,
}

/// The colours of some files of one stored diff.
struct Coloured {
    head_oid: String,
    files: Vec<(String, Vec<crate::syntax::LineColours>)>,
}

/// Read the text `paths` of the stored diff need, stored blobs first and
/// the rest from the host (stored before use), then colour them in a
/// blocking worker. A failed read changes nothing in the cache.
async fn colour_files<P: Provider + Send + Sync>(
    provider: Option<Arc<P>>,
    cache: &Cache,
    id: &PrId,
    paths: Vec<String>,
    clock: Clock,
) -> Result<Coloured> {
    use crate::diff::{Blob, needs_text, parse_patch};
    let started = clock();
    let diff = cache
        .get_pr_diff(id.clone())
        .await?
        .ok_or_else(|| Error::Internal("no stored diff to colour".into()))?;
    // Each asked file with its hunks and the blob it needs, if any.
    let files: Vec<(String, Vec<crate::diff::Hunk>, Option<String>)> = diff
        .files
        .into_iter()
        .filter(|f| paths.contains(&f.path))
        .filter_map(|f| {
            let hunks = parse_patch(f.patch.as_deref()?).ok()?;
            let oid = if needs_text(&hunks) {
                // A file with no blob named stays plain.
                Some(f.blob_oid?)
            } else {
                None
            };
            Some((f.path, hunks, oid))
        })
        .collect();
    let mut oids: Vec<String> = files.iter().filter_map(|(_, _, o)| o.clone()).collect();
    oids.sort();
    oids.dedup();
    let mut blobs: std::collections::HashMap<String, Blob> =
        cache.get_blobs(oids.clone()).await?.into_iter().collect();
    let missing: Vec<String> = oids
        .into_iter()
        .filter(|o| !blobs.contains_key(o))
        .collect();
    if !missing.is_empty() {
        let provider =
            provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
        let pr = cache
            .pr_handle(id.clone())
            .await?
            .ok_or_else(|| Error::Internal("the PR is not in the cache".into()))?;
        crate::events::not_held(cache, clock).await?;
        let read: Vec<(String, Blob)> = provider
            .blobs(&pr.pr_ref.full_name, &missing)
            .await?
            .into_iter()
            .filter_map(|(oid, blob)| Some((oid, blob?)))
            .collect();
        cache.record_blobs(started, read.clone()).await?;
        blobs.extend(read);
    }
    let head_oid = diff.head_oid;
    let files = crate::xray::version_diff::colour_in_background(move |wanted| {
        // One file took all its time: a PR with 100 such files must not
        // keep the colours of the others.
        let slow = std::cell::Cell::new(false);
        files
            .into_iter()
            .take_while(|_| wanted() && !slow.get())
            .filter_map(|(path, hunks, oid)| {
                let text = match oid.map(|o| blobs.get(&o)) {
                    None => None,
                    Some(Some(Blob::Text(t))) => Some(t.as_str()),
                    // Binary, too large, or not on the host: plain.
                    Some(_) => return None,
                };
                let began = std::time::Instant::now();
                let coloured = crate::syntax::colour_file_while(&path, &hunks, text, wanted);
                slow.set(began.elapsed() >= crate::syntax::COLOUR_MAX);
                match coloured {
                    Ok(colours) => colours.map(|c| (path, c)),
                    Err(_) => {
                        // Never expected: the host's text does not match
                        // its own diff. The file stays plain. The message
                        // can quote the file: log fixed words (NEX-212).
                        tracing::warn!("no syntax colour for a file");
                        None
                    }
                }
            })
            .collect()
    })
    .await?;
    Ok(Coloured { head_oid, files })
}

/// The jobs of one attempt of a run from the host, stored when they are
/// final (NEX-304). A list read while the run runs can lack jobs, also
/// when a sync ends the run before it comes.
async fn run_jobs<P: Provider>(
    provider: &P,
    cache: Option<Cache>,
    repo: &str,
    run_id: u64,
    attempt: u32,
) -> Result<(Arc<Vec<crate::rerun::JobInfo>>, crate::rerun::JobList)> {
    use crate::rerun::JobList;
    let held = async || match &cache {
        Some(c) => c.run_attempt(repo.to_owned(), run_id).await,
        None => Ok(None),
    };
    let ended = held().await? == Some((attempt, true));
    let jobs = Arc::new(provider.run_jobs(repo, run_id, attempt).await?);
    if let Some(c) = cache.as_ref().filter(|_| ended)
        && c.record_run_jobs(repo.to_owned(), run_id, attempt, jobs.clone())
            .await?
    {
        return Ok((jobs, JobList::Final));
    }
    let list = match held().await? {
        Some((now, _)) if now != attempt => JobList::OtherAttempt,
        Some((_, false)) => JobList::Running,
        _ => JobList::NotFinal,
    };
    Ok((jobs, list))
}

/// The text of `path` at the head of the stored diff of `id` (NEX-206),
/// split, cleaned and coloured in a blocking worker. A stored blob is read
/// from the cache; else from the host, then stored. A removed file has no
/// text at the head; a binary or too large one has none to show.
async fn context_text<P: Provider + Send + Sync>(
    provider: Option<Arc<P>>,
    cache: &Cache,
    id: &PrId,
    path: &str,
    colour: bool,
    clock: Clock,
) -> Result<(String, crate::diff::FileText)> {
    use crate::diff::{Blob, FileStatus};
    let diff = cache
        .get_pr_diff(id.clone())
        .await?
        .ok_or_else(|| Error::Internal("no stored diff".into()))?;
    let file = diff
        .files
        .iter()
        .find(|f| f.path == path)
        .ok_or_else(|| Error::Internal("the file is not in the stored diff".into()))?;
    if file.status == FileStatus::Removed {
        return Err(Error::Usage(
            "a removed file has no lines at the head".into(),
        ));
    }
    let oid = file
        .blob_oid
        .clone()
        .ok_or_else(|| Error::Usage("GitHub names no text for this file".into()))?;
    let stored = cache.get_blobs(vec![oid.clone()]).await?;
    let blob = match stored.into_iter().find(|(o, _)| *o == oid) {
        Some((_, blob)) => blob,
        None => {
            let provider =
                provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
            let pr = cache
                .pr_handle(id.clone())
                .await?
                .ok_or_else(|| Error::Internal("the PR is not in the cache".into()))?;
            crate::events::not_held(cache, clock).await?;
            let started = clock();
            let read: Vec<(String, Blob)> = provider
                .blobs(&pr.pr_ref.full_name, std::slice::from_ref(&oid))
                .await?
                .into_iter()
                .filter_map(|(o, b)| Some((o, b?)))
                .collect();
            cache.record_blobs(started, read.clone()).await?;
            read.into_iter()
                .find(|(o, _)| *o == oid)
                .map(|(_, b)| b)
                .ok_or_else(|| Error::NotFound {
                    what: "the file's text".into(),
                })?
        }
    };
    let text = match blob {
        Blob::Text(t) => t,
        Blob::Binary => return Err(Error::Usage("a binary file has no lines to show".into())),
        Blob::TooLarge => {
            return Err(Error::Usage(
                "the file is too large for GitHub to send as text".into(),
            ));
        }
    };
    let path = path.to_owned();
    let lines =
        tokio::task::spawn_blocking(move || crate::diff::FileText::new(&path, &text, colour))
            .await
            .map_err(|e| Error::stopped("the text worker", &e))?;
    Ok((diff.head_oid, lines))
}

/// The stored diff is for the PR's head and base (NEX-60): a retargeted
/// PR's files change although its head does not. An unknown base checks
/// the head only. A diff stored before NEX-72 names no blobs: it is fetched
/// again once, for syntax colour.
pub(crate) fn diff_current(
    details: Option<&crate::cache::PrDetailsView>,
    diff: &crate::diff::PrDiff,
) -> bool {
    let head = details.and_then(|d| d.head_sha.as_deref());
    let base = details.and_then(|d| d.base_ref.as_ref());
    head == Some(diff.head_oid.as_str())
        && base.is_none_or(|b| diff.base_ref.as_ref() == Some(b))
        && diff.blob_oids_known
}

/// The open PR's diff is fetched ahead only when its files fit one page
/// of the host's file list (NEX-217): one request more, not thirty.
const DIFF_AHEAD_FILES: u64 = 100;

/// Lay a diff out as rows in a blocking worker (NEX-109): a big diff takes
/// longer than a frame. The UI loop must not do it, and an async worker
/// must not block on it.
/// The files go in `order` (NEX-258).
async fn rows_of(
    diff: crate::diff::PrDiff,
    order: crate::diff::order::Order,
) -> Result<crate::diff::rows::DiffRows> {
    tokio::task::spawn_blocking(move || crate::diff::rows::DiffRows::ordered(diff, order))
        .await
        .map_err(|e| Error::stopped("the diff worker", &e))
}

/// Prefetches in any hour at most (founder, NEX-94): 1 GraphQL point each,
/// about 6% of the account's 5,000.
pub const PREFETCH_PER_HOUR: usize = 300;

/// A prefetch that found nothing to fetch, or failed, looks again after
/// this. A section sync also looks again at once.
const PREFETCH_RECHECK: Duration = Duration::from_secs(60);

/// How long the wanted rows must hold still before a prefetch starts
/// (report 52). A held key moves every 30 to 50 ms, so it reads nothing
/// until the cursor stops; a row the cursor rests on reads after this.
/// Hover intent in browsers sits at 50 to 200 ms (instant.page 65 ms,
/// Chrome's moderate eagerness 200 ms).
const PREFETCH_DWELL: Duration = Duration::from_millis(150);

/// A commit list older than this is fetched again when opened.
const COMMITS_ON_OPEN: Duration = Duration::from_secs(30);

/// A repo the user asked a feed for by name (`Command::ReadRepo`).
struct AskedRepo {
    name: String,
    /// The world sync that runs reads it.
    reading: bool,
    /// GitHub did not find it, or this account cannot see it.
    gone: bool,
}

struct Session<P> {
    /// Every section, in order; `visible` is the one on screen.
    sections: Vec<Section>,
    /// The issues view's tabs and their schedule (NEX-422).
    issue_tabs: issue_tabs::IssueTabs,
    /// The issue the issue view shows, and when it reads next (NEX-423).
    issue_view: Option<issue_view::OnScreen>,
    /// The Triage tab's config and its saved replies (NEX-424).
    triage: triage::Triage,
    warm_enabled: bool,
    warm_account: Option<PathBuf>,
    warm_queue: std::collections::VecDeque<Section>,
    visible: usize,
    /// `visible` for a sync that runs: it shows rows early only while its
    /// section is on screen (NEX-27).
    screen: Arc<std::sync::atomic::AtomicUsize>,
    /// The user asked for another sync since the running one started: it
    /// ends its approval checks (#658).
    slot_wanted: Arc<std::sync::atomic::AtomicBool>,
    /// A log's pass is queued or runs (review of #866): a burst of
    /// `send_followed` costs one pass, not one each.
    log_pass: Arc<std::sync::atomic::AtomicBool>,
    /// The newest read of what is followed (#865, 4): one still queued
    /// behind a newer one reads nothing.
    followed_latest: Latest,
    updates: mpsc::Sender<Update>,
    clock: Clock,
    provider: Option<Arc<P>>,
    /// The cache on screen: the preload until connected, then the account's.
    shown: Option<(Cache, String)>,
    /// Consecutive failures (connect or sync).
    failures: u32,
    /// No automatic tries: the token is missing or was refused.
    blocked: bool,
    /// No try before this time (this process's backoff).
    backoff_until_ms: Option<i64>,
    /// No connect before this time, not for `r` either: the last one met a
    /// rate limit, and each try asks the host for the viewer.
    connect_held_ms: Option<i64>,
    /// The backoff of a failed sync that was no rate limit (#760): its end,
    /// and when the sync failed. A good sync of a section that started
    /// later, by any process, ends it for that section (`allowed`), while
    /// `backoff_until_ms` is this end. `None` once a rate limit is met.
    failed_sync: Option<(i64, i64)>,
    /// Start of this process's last sync, per section key.
    last_attempt_ms: std::collections::HashMap<String, i64>,
    /// Start of the last sync `r` asked for.
    last_manual_ms: Option<i64>,
    /// `r` was pressed and not yet answered.
    refresh_wanted: bool,
    /// The other sections a `SyncSections` asked for. They wait for the
    /// sync of the section on screen to start; an `r` dropped before it
    /// starts drops them too (review of #377).
    round: Vec<usize>,
    /// Sections to sync next, in order, one after the other: the round
    /// whose first sync started.
    others_wanted: Vec<usize>,
    /// A refused token was read from gh again since the last good sync
    /// (NEX-76): a second refusal blocks. Every refusal goes through
    /// `reread_token` (#665).
    token_reread: bool,
    /// A refused detail read, or a refused prefetch, asked for that
    /// re-read and runs again after it (#665). Refused again, it says so
    /// and asks no more, whatever the sync got: only its own good read
    /// allows the next ask.
    detail_again: bool,
    prefetch_again: bool,
    /// Drawn once per attempt, so the interval does not wander.
    jitter_unit: f64,
    focused: Option<bool>,
    last_active_ms: i64,
    /// The PR on screen: its ID and host node ID.
    open_pr: Option<(PrId, String)>,
    /// When its detail is due again.
    detail_next_ms: Option<i64>,
    /// The next detail fetch is one the user waits for: the PR was just
    /// opened, or `r` pressed, with the turn taken then (NEX-169).
    /// Scheduled refreshes are background (NEX-154).
    detail_user: Option<u64>,
    /// The turn of the diff the user asked for last: its Viewed marks
    /// are read with it (NEX-169).
    diff_turn: u64,
    /// The PR of that diff: a fetch of another diff that ends later reads
    /// no Viewed marks, so it never replaces this one's read.
    diff_pr: Option<PrId>,
    /// The diff on screen now (NEX-261): set when it opens, cleared when
    /// the user leaves it. Only its heads count as looked: a fetch that
    /// ends after the user left showed nothing.
    diff_shown: Option<PrId>,
    /// The order of the diff's files (`O`, NEX-258): the account's view
    /// choice, read with the others in `send_prefs`.
    diff_order: crate::diff::order::Order,
    /// The PR whose tree is on screen (NEX-33): a fresh detail with a new
    /// head reads its commits again.
    xray_pr: Option<PrId>,
    /// The compare on screen (NEX-233): the PR and both heads. Only its
    /// lines are counted.
    compare_shown: Option<(PrId, String, String)>,
    /// Blob text its counting read since it came on screen, and the
    /// files too slow to count in this run.
    count_bytes: u64,
    count_slow: std::collections::BTreeSet<usize>,
    /// The blames, merge bases and commits' PRs read in this run (NEX-234
    /// part 2).
    line_keep: Arc<crate::xray::line::Keep>,
    /// Detail fetches in a row that found the merge state still UNKNOWN
    /// (NEX-79).
    merge_unknown: u32,
    /// The `LeftPr` commands taken (NEX-315): each `PrOpened` says how
    /// many, so a view takes no answer from before its own open.
    left_count: u64,
    /// The PRs to prefetch (NEX-94), from the last `Prefetch`, and when
    /// that list last changed: a prefetch waits until it held still for
    /// `PREFETCH_DWELL`.
    prefetch_wanted: Vec<PrefetchWant>,
    prefetch_wanted_at: i64,
    /// The PRs the running prefetch reads.
    prefetching: Vec<Prefetching>,
    /// What the preview shows (NEX-254), from the last `Preview`,
    /// `PreviewNumber` or `PreviewCommit`.
    preview: Option<Previewing>,
    /// The preview's host read that runs, and the one that waits for it
    /// (founder, 2026-11-05).
    preview_fetching: Option<PrNumber>,
    preview_fetch_next: Option<PrNumber>,
    /// The preview's host read waits for the prefetch, which reads the
    /// same PR now (review of #550): its end answers the pane.
    preview_after_prefetch: Option<PrNumber>,
    /// When the next prefetch may look for work; `None` while one runs.
    prefetch_next_ms: Option<i64>,
    /// When each prefetch of the last hour started: the budget.
    prefetch_starts: std::collections::VecDeque<i64>,
    /// Wishes whose PR read failed for that PR alone (missing, refused,
    /// or kept from the token by its organization): passed over while
    /// the wishes still name them, so a dead PR is read once and the rows
    /// behind it are read (NEX-400). Another host error of one PR is read
    /// again after `PREFETCH_RETRY`.
    prefetch_failed: Vec<FailedPrefetch>,
    /// The claims of syncs that ask for their slot or run now. Given back
    /// if the session quits before they end (NEX-96).
    sync_claim: Option<Arc<Claim>>,
    /// The section whose sync runs in the slot (`pending`). `None`: no
    /// sync, a connect, or a claim still asked for.
    syncing: Option<usize>,
    /// Sections whose syncs run beside the slot, with their claims (#63):
    /// the user went to another section before their lists were read.
    beside: Vec<(usize, Arc<Claim>)>,
    /// A sync left the slot, and the view still says that it reads: the
    /// section on screen starts its own, or it is fresh.
    left_reading: bool,
    events_claim: Option<Arc<Claim>>,
    /// `events_claim` is asked for, and its sync does not run yet.
    events_claiming: bool,
    /// Writes of the shared schedule that nobody waits for (NEX-188), in
    /// the order the loop asked them (`queue_claim_write`). The session
    /// ends after them.
    claim_writes: tokio::task::JoinSet<()>,
    /// The claims of the running issue tab walks (NEX-422), by tab: the
    /// cache, the tab's scope and the walk's `Showing::claimed`. Given
    /// back when the session drops the walks or quits; kept when a walk
    /// ends.
    issue_claims: Vec<(usize, IssueClaim)>,
    /// Where history files live; `None` keeps no history (tests).
    state_dir: Option<PathBuf>,
    /// The config file `:theme` writes (NEX-256).
    config_file: Option<PathBuf>,
    /// One `:theme` write at a time, in the order they were asked: each
    /// reads, edits and writes the file, and two at once could lose a
    /// key (review of #422).
    theme_writes: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// The view choices and the history, the feeds' looks, and the seen
    /// file (#788): a queue each, so a read waits only for saves of its
    /// own file.
    choices: files::StateFiles,
    looks: files::StateFiles,
    seen: files::StateFiles,
    /// The snooze file's reads and saves (#815). It keeps its own lock
    /// for another gic (`snooze::update`).
    snoozes: files::StateFiles,
    /// The follow file's reads and saves (NEX-438), as the snoozes': a
    /// read never passes a save.
    follows: files::StateFiles,
    /// Answers that wait for a state file's read, and the cache they are
    /// of (#788): `answer_later`.
    later: std::collections::VecDeque<Later>,
    /// The last write prepared, for the account whose cache this is.
    prepared: Option<(WriteTarget, WriteKind, PathBuf)>,
    /// The last re-run prepared, for the account whose cache this is.
    rerun_prepared: Option<(crate::rerun::RerunPlan, PathBuf)>,
    /// The Viewed marks prepared last, and the cache of their account:
    /// only these may be sent (NEX-297).
    viewed_prepared: Option<(crate::viewed::Plan, PathBuf)>,
    /// Runs `:doctor` (NEX-153); `None` where the front-end has none.
    doctor: Option<crate::doctor::Runner>,
    /// Repos of my world beyond my sections' (NEX-48).
    world_repos: Vec<String>,
    /// Repos the user asked for by name in this run (`ReadRepo`).
    asked_repos: Vec<AskedRepo>,
    /// The config's named scopes (NEX-321).
    scopes: Vec<crate::scope::Scope>,
    /// The scope of the account on screen, as the front-end applies it:
    /// the feeds, the red badge and the alerts read my world under it.
    scope: crate::scope::Active,
    /// What alerts, when `:next`'s searches sync on their own for it, and
    /// what the last complete reads showed (NEX-132).
    alerts: Vec<crate::alert::Kind>,
    next_auto_ms: Option<i64>,
    alert_seen: crate::alert::Seen,
    /// A world sync ended, here or in another gic, and no pass of the log
    /// since took its news (NEX-438): the next one does, and lets
    /// `red_waits` go. Another pass, such as one after a section sync that
    /// ends in the middle of a world sync, takes nothing: it would alert a
    /// change apart from the branch it turned red. What came while gic was
    /// closed is in the log by the first one, and alerts as one line.
    log_due: Arc<std::sync::atomic::AtomicBool>,
    /// The branches that turned red at the last world sync: they wait for
    /// the log's pass after it, which can name the change (`alert::join`).
    red_waits: Vec<(crate::alert::Kind, String)>,
    /// Where a pass says that it ended, with the log's news.
    log_told: mpsc::UnboundedSender<LogTold>,
    /// What is followed, as last sent: what is off track is in `:next`
    /// (NEX-438).
    followed: Option<Arc<crate::followed::FollowedView>>,
    /// `:next` was asked for, so it is sent again when what is off track
    /// changed, and it did change.
    next_asked: bool,
    next_moved: bool,
    /// The red default branches the front-end last got (NEX-292).
    red_mains: Vec<crate::ci::RedMain>,
    /// The last read of them (NEX-268).
    mains: crate::ci::Mains,
    /// When `:next`'s last sync with details started, and whether one is
    /// wanted after the alert sync that runs (NEX-134).
    next_full_ms: Option<i64>,
    next_full_wanted: Option<crate::next::Details>,
    /// Until when a rate limit holds `:next`'s sync, as the last asked
    /// sync learned (NEX-350). `r` and a stale view ask the host for
    /// nothing meanwhile; the sync runs when it ends.
    next_held_ms: Option<i64>,
    /// When my world's events are due; `None` until connected.
    events_next_ms: Option<i64>,
    /// Start of this process's last world sync, for a catch-up on return.
    events_last_ms: Option<i64>,
    /// End of this process's last world sync that ended well: the feeds'
    /// STALE counts from it (NEX-338).
    events_ended_ms: Option<i64>,
    /// Why the last event sync stopped or left repos out (NEX-52).
    events_problem: Option<String>,
    /// When the last world sync stopped. Its `events_problem` holds until
    /// a repo's events are read after this (NEX-353).
    events_stopped_ms: Option<i64>,
    /// Another process held the world sync at the last tick (NEX-144).
    events_elsewhere: bool,
    /// When this process's last event-sync claim ends: the next world sync
    /// is due then, unless it moves that claim (NEX-162).
    events_until: Option<i64>,
    /// A rate limit holds the world sync until then.
    events_hold_ms: Option<i64>,
    /// A feed brought the world sync forward since this connect
    /// (NEX-185): it does so once.
    events_kicked: bool,
    /// Start of the last world sync `r` in a feed asked for (NEX-183).
    events_manual_ms: Option<i64>,
    /// The user asked for the next world sync (`r` in a feed): it claims
    /// even over this process's own claim (NEX-172).
    events_manual: bool,
    /// Told after each repo a world sync stored, so open feeds show it
    /// before the run ends (NEX-162).
    events_progress: Arc<tokio::sync::Notify>,
    /// The feed on screen, if any (NEX-337): the world sync reads the
    /// repo it asks for first.
    feed_screen: Arc<std::sync::Mutex<Option<crate::events::OnScreen>>>,
    /// The reads the front-end was last told about (NEX-157).
    reading: Reading,
    /// Why `:next`'s last sync stopped (NEX-64).
    next_problem: Option<String>,
    /// How the next connect opens the cache: `Refused` after another gic
    /// rebuilt it, until the user presses `r` (NEX-129).
    rebuild: crate::cache::Rebuild,
    /// A PR whose open met a cache another gic rebuilt: opened again
    /// after the connect (NEX-129).
    reopen: Option<PrId>,
    /// Why the last snooze or wake was not saved; cleared by the next
    /// one that is. The save sets it, off the loop (#815).
    /// With the snooze file it is of (`None`: no state directory): an
    /// old account's save never sets or clears the new one's (#815).
    snooze_problem: Arc<std::sync::Mutex<SnoozeProblem>>,
}

impl<P: Provider + Send + Sync> Session<P> {
    fn section(&self) -> &Section {
        &self.sections[self.visible]
    }

    /// Show another section: its cached rows at once; the schedule then
    /// syncs it if its data is older than one interval.
    async fn show(&mut self, index: usize) -> bool {
        if index >= self.sections.len() || index == self.visible {
            return true;
        }
        self.visible = index;
        self.screen
            .store(index, std::sync::atomic::Ordering::Relaxed);
        self.want_slot();
        // A pending `r` was for the section the user left.
        self.refresh_wanted = false;
        self.round.clear();
        self.show_section().await
    }

    /// The session can read the host: it connected, and the host did not
    /// refuse the account since. Else a read would only fail.
    fn reads_host(&self) -> bool {
        self.provider.is_some() && !self.blocked
    }

    fn want_slot(&self) {
        self.slot_wanted
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Why a command that needs the account's cache did nothing.
    fn no_account(&self) -> &'static str {
        if self.blocked {
            "not connected to the host"
        } else {
            "no account yet; try again in a moment"
        }
    }

    async fn send(&self, u: Update) -> bool {
        self.updates.send(u).await.is_ok()
    }

    /// Say that `cache`'s open rebuilt it, if it did (NEX-431): its lists
    /// stay empty until the next read. The preload says it at start, or
    /// the connect when it rebuilt the file.
    async fn send_rebuilt(&self, cache: &Cache) -> bool {
        match cache.rebuilt() {
            Some(why) => self.send(Update::CacheRebuilt(why)).await,
            None => true,
        }
    }

    async fn show_section(&self) -> bool {
        let Some((cache, _)) = &self.shown else {
            return true;
        };
        let shown = match cache.section(self.section().key.clone(), LIST_LIMIT).await {
            Ok(view) => self.send(Update::Section(view)).await,
            // Another gic rebuilt the cache: the loop connects again and
            // shows the new one (NEX-125).
            Err(Error::CacheReplaced) => return true,
            Err(e) => {
                logged("cannot read the section", &e);
                return self.send(Update::read_failed(&e)).await;
            }
        };
        shown && self.send_sizes().await
    }

    /// Each section's size for its tab (NEX-405), as stored now. Sent
    /// with the section on screen, and after a sync of any section.
    async fn send_sizes(&self) -> bool {
        let Some((cache, _)) = &self.shown else {
            return true;
        };
        let keys = self.sections.iter().map(|s| s.key.clone()).collect();
        match cache.section_sizes(keys, LIST_LIMIT).await {
            Ok(sizes) => self.send(Update::SectionSizes(sizes)).await,
            Err(Error::CacheReplaced) => true,
            // No size: the tabs say "not known", never an old count.
            Err(e) => {
                logged("cannot read the section sizes", &e);
                self.send(Update::SectionSizes(Vec::new())).await
            }
        }
    }

    /// Send a PR just read from the host and stored, then the section on
    /// screen as stored now (NEX-200): the read can change the PR's row
    /// (closed, ready, CI), and the list must not show the old one until
    /// the next sync.
    async fn show_fresh_pr(&self, pr: Box<crate::cache::PrView>) -> bool {
        let pr = match &self.shown {
            Some((cache, _)) => Box::new(cache.with_main_ci_history(*pr).await),
            None => pr,
        };
        // The open PR's Fixes line follows the read (NEX-422).
        let fixes = match (&self.shown, &self.open_pr) {
            (Some((cache, _)), Some((open, _))) if *open == pr.summary.id => {
                Some((cache.clone(), open.clone(), pr_links(&pr)))
            }
            _ => None,
        };
        self.send(Update::Pr(pr)).await
            && self.show_section().await
            && match fixes {
                Some((cache, id, links)) => self.send_pr_fixes(&cache, id, links).await,
                None => true,
            }
    }

    /// The schedule other processes share. `None` when the cache cannot
    /// be read (NEX-107): "no claim, no wait" would be a guess that could
    /// sync over another process's claim or a rate-limit wait.
    async fn shared(&self) -> Option<ScheduleState> {
        match &self.shown {
            Some((cache, _)) => shared_of(cache, self.section().key.clone(), self.clock).await,
            None => Some(ScheduleState::default()),
        }
    }

    fn presence(&self) -> Presence {
        let idle = Duration::from_millis(((self.clock)() - self.last_active_ms).max(0) as u64);
        schedule::presence(self.focused, idle)
    }

    /// No try before this time: this process's backoff, or another
    /// process's, from the cache. `None`: no wait.
    fn allowed_ms(&self, shared: &ScheduleState) -> Option<i64> {
        allowed(self.backoff_until_ms, self.failed_sync, shared)
    }

    /// When the next automatic try is due, or `None` while none is.
    fn due_ms(&self) -> Pin<Box<dyn Future<Output = Option<i64>> + Send>> {
        let blocked = self.blocked;
        let connected = self.provider.is_some();
        let backoff = self.backoff_until_ms;
        let failed_sync = self.failed_sync;
        let failing = self.failures > 0;
        let clock = self.clock;
        let interval = schedule::interval(self.presence());
        let look = read_again(self.presence());
        let key = self.section().key.clone();
        let ours = self.last_attempt_ms.get(&key).copied();
        let cache = self.shown.as_ref().map(|(c, _)| c.clone());
        let jitter = self.jitter_unit;
        Box::pin(async move {
            if blocked {
                return None;
            }
            if !connected {
                let now = clock();
                return Some(now.max(backoff.unwrap_or(now)));
            }
            let interval = interval?;
            let shared = match cache {
                Some(cache) => match cache.schedule_state(key).await {
                    Ok(shared) => sane(shared, clock()),
                    Err(e) => {
                        tracing::warn!("cannot read the sync schedule: {}", e.log_text());
                        return Some(clock() + ms(schedule::MANUAL_GAP));
                    }
                },
                None => ScheduleState::default(),
            };
            let last = match (shared.last_attempt_at_ms, ours) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            let due = match last {
                Some(at) => at + ms(schedule::jitter(interval, jitter).min(interval)),
                None => clock(),
            };
            let due = due.max(shared.next_due_at_ms.unwrap_or(due));
            // After a failure, and while a wait holds, look at the cache as
            // often as the feeds poll: another process can sync the section
            // well, which also ends the wait of a failure (#760). The look
            // shows what is stored and reads the cache only.
            let waits = allowed(backoff, failed_sync, &shared).unwrap_or(due);
            let look = look
                .filter(|_| failing || waits > due)
                .map_or(i64::MAX, |every| clock() + ms(every));
            Some(due.max(waits).min(look))
        })
    }

    /// Ask for the slot of section `index`, before its sync. The claim is
    /// a write and can wait behind a long one, so it runs beside the loop
    /// (NEX-188): `Done::SlotAnswered` says what came of it. An automatic
    /// sync also checks there that it is still due: presence or another
    /// process may have moved its time since the timer was set.
    fn ask_slot<'a>(&mut self, ask: SlotAsk) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        // A refused token asks for nothing until `r` connects again: a
        // round of `SyncSections` stops here too.
        if !self.reads_host() {
            return None;
        }
        let key = self.sections.get(ask.index)?.key.clone();
        let (cache, _) = self.shown.clone()?;
        // The round goes with the `r` that asked for it: a section shown
        // while the claim waits drops only an `r` not taken yet.
        if ask.manual && ask.index == self.visible {
            self.take_round();
        }
        // `r` on the section on screen waits for this one.
        self.slot_wanted.store(
            self.refresh_wanted && ask.index != self.visible,
            std::sync::atomic::Ordering::Relaxed,
        );
        let claim = Arc::new(Claim::section(cache.clone(), key.clone()));
        self.sync_claim = Some(claim.clone());
        let due = (!ask.manual).then(|| self.due_ms());
        let (clock, backoff, failed_sync) = (self.clock, self.backoff_until_ms, self.failed_sync);
        Some(Box::pin(async move {
            if let Some(due) = due
                && !due.await.is_some_and(|d| d <= clock())
            {
                return Done::SlotAnswered(ask, SlotAnswer::Held);
            }
            let Some(shared) = shared_of(&cache, key, clock).await else {
                return Done::SlotAnswered(ask, SlotAnswer::Failed);
            };
            let now = clock();
            if allowed(backoff, failed_sync, &shared).is_some_and(|at| at > now) {
                return Done::SlotAnswered(ask, SlotAnswer::Held);
            }
            let until = now + ms(schedule::jitter(schedule::FOCUSED, 0.0));
            let answer = match claim.take(now, until, ask.manual).await {
                Ok(true) => SlotAnswer::Won { now, until, shared },
                // Another process holds the slot; the loop shows its data.
                Ok(false) => SlotAnswer::Held,
                Err(e) => {
                    tracing::warn!("cannot claim the sync slot: {}", e.log_text());
                    SlotAnswer::Failed
                }
            };
            Done::SlotAnswered(ask, answer)
        }))
    }

    /// The round asked for last syncs next. It names every other section,
    /// so it replaces one that did not start.
    fn take_round(&mut self) {
        if !self.round.is_empty() {
            self.others_wanted = std::mem::take(&mut self.round);
        }
    }

    /// The slot's answer: start the section's sync if the slot is ours.
    /// Its pages reach the screen only while it is the section on screen
    /// (`Early`).
    async fn start_sync<'a>(&mut self, ask: SlotAsk, answer: SlotAnswer) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let claim = self.sync_claim.take()?;
        let (now, until, shared) = match answer {
            SlotAnswer::Won { now, until, shared } => (now, until, shared),
            SlotAnswer::Held => return None,
            // Do not retry at once: that would spin on a broken cache. A
            // longer wait stays: a limit met while the claim waited.
            SlotAnswer::Failed => {
                let soon = (self.clock)() + ms(schedule::MANUAL_GAP);
                self.backoff_until_ms = self.backoff_until_ms.max(Some(soon));
                return None;
            }
        };
        // The token was refused, or a read met a rate limit, while the
        // claim waited: the sync would ask the host all the same.
        let waits = self
            .allowed_ms(&shared)
            .is_some_and(|at| at > (self.clock)());
        let provider = self
            .provider
            .clone()
            .filter(|_| self.reads_host() && !waits);
        let Some(provider) = provider else {
            self.give_back(claim).await;
            return None;
        };
        self.sync_claim = Some(claim.clone());
        let index = ask.index;
        self.syncing = Some(index);
        self.left_reading = false;
        let cache = claim.cache().clone();
        let key = self.sections[index].key.clone();
        self.last_attempt_ms.insert(key, now);
        // A sync that starts answers a pending `r`, whatever started it,
        // and starts the round that `r` asked for: also one pressed while
        // the claim waited.
        if index == self.visible {
            self.refresh_wanted = false;
            self.take_round();
            self.slot_wanted
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        // The round has this section now, also when it starts on its own:
        // the user opened it while the round read another one (#63).
        self.others_wanted.retain(|i| *i != index);
        self.jitter_unit = schedule::random_unit();
        let section = self.sections[index].clone();
        // Every configured key: the prune forgets other sections (NEX-36).
        let configured: Vec<String> = self.sections.iter().map(|s| s.key.clone()).collect();
        let (clock, failures) = (self.clock, self.failures);
        let (rows, screen) = (self.updates.clone(), self.screen.clone());
        let wanted = self.slot_wanted.clone();
        let round = !self.others_wanted.is_empty();
        Some(Box::pin(async move {
            let early = Early {
                updates: &rows,
                screen: &screen,
                section: index,
                wanted: &wanted,
                round,
            };
            let synced = sync_section_showing(
                &*provider,
                &cache,
                &section,
                &configured,
                clock,
                failures,
                Some(&early),
            );
            Done::Synced(index, claim.hold(until, clock, synced).await)
        }))
    }

    /// The next section of a round, which the syncs beside the slot do
    /// not read now: one they read waits for them.
    fn next_of_round(&mut self) -> Option<SlotAsk> {
        let beside = |i: &usize| self.beside.iter().any(|(b, _)| b == i);
        let at = self.others_wanted.iter().position(|i| !beside(i))?;
        Some(SlotAsk {
            index: self.others_wanted.remove(at),
            manual: true,
            follows: true,
        })
    }

    /// Whether the sync in the slot leaves it (#63): the user waits for
    /// another section, and a list of hundreds of PRs takes minutes to
    /// read. It goes on beside, and its next page lets the section on
    /// screen go first (`provider::as_walk`).
    fn leaves_slot(&self) -> bool {
        let wanted = || self.slot_wanted.load(std::sync::atomic::Ordering::Relaxed);
        let back = || self.beside.iter().any(|(i, _)| *i == self.visible);
        self.syncing.is_some_and(|i| i != self.visible)
            && (back() || (wanted() && self.beside.len() < MAX_BESIDE))
    }

    /// No sync starts for `ask`: show the cache as it is now; the status
    /// says why. The `r` that asked is answered, and its round goes. What
    /// is followed too (#899): another process's sync can have moved it,
    /// and a hold can be long. A round's next section shows nothing: the
    /// sync before it just did.
    async fn slot_held(&mut self, ask: SlotAsk) -> bool {
        if ask.manual {
            self.others_wanted.clear();
        }
        ask.follows || (self.show_section().await && self.send_followed())
    }

    fn fail(&mut self, retry_in: Option<Duration>) {
        self.failures += 1;
        match retry_in {
            Some(wait) => self.backoff_until_ms = Some((self.clock)() + ms(wait)),
            None => self.blocked = true,
        }
    }

    /// A read met a rate limit until `until`. The wait that holds now is no
    /// longer a failed sync's alone: no good sync ends it.
    fn limit_met(&mut self, until: i64) {
        limit(&mut self.backoff_until_ms, &mut self.failed_sync, until);
    }

    /// A read met a rate limit, which binds the whole account: extend the
    /// wait, never shorten it, and tell other processes (NEX-52). This
    /// process waits from now on; the store waits for the writer beside
    /// the loop (NEX-188), and `Cache::hold_sections` holds this process's
    /// other reads meanwhile.
    async fn account_limited(&mut self, retry_after_secs: u64) {
        let until = (self.clock)().saturating_add(wait_ms(retry_after_secs));
        self.limit_met(until);
        let Some((cache, _)) = self.shown.clone() else {
            return;
        };
        let key = self.section().key.clone();
        self.queue_claim_write(async move {
            if let Err(e) = cache.hold_sections(key, until).await {
                tracing::warn!("cannot store the rate-limit wait: {}", e.log_text());
            }
        })
        .await;
    }

    /// `fail` for a sync. A rate limit binds the account: no good sync
    /// ends it.
    fn sync_failed(&mut self, f: &Failure) {
        self.fail(f.retry_in);
        self.failed_sync = self
            .backoff_until_ms
            .filter(|_| f.retry_in.is_some() && !matches!(f.error, Error::RateLimited { .. }))
            .map(|until| (until, (self.clock)()));
    }

    /// A finished sync: update the schedule, then show the section as
    /// stored, success or failure.
    async fn synced(&mut self, index: usize, result: std::result::Result<(), Failure>) -> bool {
        // The sync ended: its claim is the schedule now (`Claim::hold`).
        match self.beside.iter().position(|(i, _)| *i == index) {
            Some(at) => drop(self.beside.remove(at)),
            None => {
                self.sync_claim = None;
                self.syncing = None;
                self.left_reading = false;
            }
        }
        match result {
            Ok(()) => {
                self.failures = 0;
                self.backoff_until_ms = None;
                // New list rows may be newer than stored details (NEX-94).
                if self.prefetch_next_ms.is_some() {
                    self.prefetch_next_ms = Some((self.clock)());
                }
                self.token_reread = false;
            }
            // A refused token may have changed since connect (`gh auth
            // refresh`, short-lived tokens): read it from gh again and sync
            // once more before blocking (NEX-76). The cache keeps its data.
            Err(f) if matches!(f.error, Error::Auth { .. }) && self.reread_token() => {}
            // Another gic rebuilt the cache: the loop connects again.
            Err(f) if matches!(f.error, Error::CacheReplaced) => {}
            Err(f) => {
                self.sync_failed(&f);
                if f.retry_in.is_none() && !self.send(Update::blocked(&f.error)).await {
                    return false;
                }
            }
        }
        self.show_section().await
            && self
                .send(Update::Syncing(self.syncing.is_some() || self.left_reading))
                .await
            && self.send_values()
            && self.send_followed()
    }

    /// The host refused the token of a sync, a read or a write. Ask the
    /// loop for one reconnect: it reads the token from gh again, checks
    /// the account (`connected`) and syncs the section, as after `r`.
    /// `true`: the reconnect is asked for, now or by an earlier refusal
    /// of the same token. `false`: the token was read again since the
    /// last good sync and is refused again, so the caller says so. Never
    /// a loop: a good sync allows the next re-read (NEX-76, #665).
    fn reread_token(&mut self) -> bool {
        // No provider: a refusal before this one asked already, and this
        // request still had the old token.
        if self.provider.is_none() {
            return true;
        }
        if self.token_reread {
            return false;
        }
        tracing::info!("the token was refused; reading it again");
        self.token_reread = true;
        self.provider = None;
        self.refresh_wanted = true;
        true
    }

    /// What a prepare that `e` ended says: with a refused token, that gic
    /// reads it again (#665).
    fn said_with_token(&mut self, said: String, e: &Error) -> String {
        if token_refused(e) && self.reread_token() {
            format!("{said} ({TOKEN_READ_AGAIN}: try again)")
        } else {
            said
        }
    }

    /// Connected: show the account and its own cache at once, before any
    /// sync, so no row of an old account stays under the new name.
    async fn connected(&mut self, c: Connected<P>) -> bool {
        let previous = self.shown.as_ref().map(|(_, l)| l.clone());
        let same_account = self
            .shown
            .as_ref()
            .is_some_and(|(cache, _)| c.same_account(cache));
        // The same file, rebuilt for other token scopes since it was shown
        // (here or by another gic): show the new cache (NEX-125).
        let same = same_account
            && self
                .shown
                .as_ref()
                .is_some_and(|(cache, _)| cache.built_for() == c.cache.built_for());
        if !same_account {
            // The open PR belongs to the old account: never fetch it with the
            // new token, never write it into the new cache.
            self.open_pr = None;
            self.detail_next_ms = None;
            self.prepared = None;
            self.rerun_prepared = None;
            self.viewed_prepared = None;
            self.reopen = None;
            // `:next`'s problems were the old account's, and so were the
            // reads alerts compare with.
            self.next_problem = None;
            *lock(&self.snooze_problem) = None;
            self.alert_seen = crate::alert::Seen::default();
            // A pass of the old account's cache keeps the old flag.
            self.log_due = Arc::default();
            self.next_asked = false;
            self.red_waits.clear();
            self.followed = None;
            // The front-end drops the old account's red branches too.
            self.red_mains.clear();
            self.mains = crate::ci::Mains::default();
        } else if !same {
            // A write prepared from the old cache's rows is not sent. The
            // open PR is fetched again now, with the current token, into
            // the new cache.
            self.prepared = None;
            self.rerun_prepared = None;
            self.viewed_prepared = None;
            if self.open_pr.is_some() {
                self.detail_next_ms = Some((self.clock)());
            }
        }
        if self.events_next_ms.is_none() || !same {
            self.events_next_ms = Some((self.clock)() + ms(EVENTS_AFTER_CONNECT));
        }
        // A feed may bring the first world sync forward once per connect
        // (NEX-185).
        self.events_kicked = false;
        if !same {
            // The old cache's claim and the old token's rate limit, and
            // an `r` the old account's feed asked for (NEX-172).
            self.events_until = None;
            self.events_last_ms = None;
            self.events_ended_ms = None;
            self.events_hold_ms = None;
            self.next_held_ms = None;
            self.events_manual = false;
            self.events_manual_ms = None;
            // A round of the old account's sections.
            self.round.clear();
            // A host read that waits is the old account's (review of #424).
            self.preview_fetch_next = None;
            // So is a running prefetch: it ends for the old cache, and a
            // pane of this account must not wait for it (re-review of
            // #550).
            self.prefetching.clear();
            self.prefetch_wanted.clear();
            self.prefetch_failed.clear();
            self.preview_after_prefetch = None;
            self.others_wanted.clear();
        }
        // Alerts read `:next`'s searches on their own: the first read is
        // the baseline, after the section the user looks at.
        if self.alerts.iter().any(|k| k.reads_next()) && (self.next_auto_ms.is_none() || !same) {
            self.next_auto_ms = Some((self.clock)() + ms(EVENTS_AFTER_CONNECT));
        }
        if self.warm_enabled && self.warm_account.as_deref() != Some(c.cache.path()) {
            self.warm_account = Some(c.cache.path().to_owned());
            self.warm_queue = self
                .sections
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != self.visible)
                .take(2)
                .map(|(_, section)| section.clone())
                .collect();
        }
        // A rebuild while connecting: new token scopes, or `r` after
        // another gic's rebuild (NEX-431).
        if !self.send_rebuilt(&c.cache).await {
            return false;
        }
        self.shown = Some((c.cache, c.label.clone()));
        self.provider = Some(Arc::new(c.provider));
        self.rebuild = crate::cache::Rebuild::Allowed;
        self.blocked = false;
        self.failures = 0;
        self.backoff_until_ms = None;
        self.connect_held_ms = None;
        if same {
            return true;
        }
        let previous = previous.filter(|p| *p != c.label);
        let reopen = self.reopen.take();
        self.send(Update::Account {
            label: c.label,
            previous,
        })
        .await
            && self.send_history().await
            && self.send_prefs().await
            && self.show_section().await
            && self.send_values()
            && self.send_red_mains(false).await
            && self.send_accounts().await
            && self.send_followed()
            && match reopen {
                Some(id) => self.open(id).await,
                None => true,
            }
    }

    async fn connect_failed(&mut self, err: &Error) -> bool {
        // Another gic rebuilt the cache, and it does not fit this one
        // (other token scopes, another version). Stop here, never rebuild
        // it back: the two would delete each other's rows in turn. `r`
        // rebuilds it for this gic (NEX-129).
        if self.rebuild == crate::cache::Rebuild::Refused && err.code() == ErrorCode::NotFound {
            self.rebuild = crate::cache::Rebuild::Allowed;
            self.fail(None);
            self.refresh_wanted = false;
            self.round.clear();
            return self
                .send(Update::Blocked {
                    code: ErrorCode::Cache.as_str(),
                    message: "another gic uses this cache now, with other token scopes or \
                              another version"
                        .into(),
                    remediation: Some(
                        "Quit the other gic, or press r to rebuild the cache for this one \
                         (it then fetches its rows again)."
                            .into(),
                    ),
                    cache_read: false,
                })
                .await;
        }
        logged("cannot connect", err);
        let retry_in = match err.code() {
            // Waiting does not bring a token; `r` retries after a login.
            ErrorCode::Auth | ErrorCode::Usage => None,
            _ => schedule::backoff(err, self.failures + 1, schedule::random_unit()),
        };
        self.fail(retry_in);
        self.connect_held_ms = match err {
            Error::RateLimited { .. } => self.backoff_until_ms,
            _ => None,
        };
        // This try was the answer to a pending `r`; the next `r` tries again.
        self.refresh_wanted = false;
        self.round.clear();
        self.send(Update::blocked(err)).await
    }

    async fn open(&mut self, id: PrId) -> bool {
        self.open_pr = None;
        self.detail_next_ms = None;
        self.detail_user = None;
        self.merge_unknown = 0;
        let Some((cache, _)) = &self.shown else {
            return self.send(Update::PrMissing(id)).await;
        };
        // Retention keeps a PR opened recently; a failure only costs that.
        // Not awaited: the write may wait behind a long one (the daily
        // prune), and the PR shows from the reader at once (NEX-187).
        let (marker, at, opened) = (cache.clone(), (self.clock)(), id.clone());
        tokio::spawn(async move {
            if let Err(e) = marker.mark_opened(opened, at).await {
                tracing::warn!("cannot mark the PR as opened: {}", e.log_text());
            }
        });
        match cache.get_pr(id.clone()).await {
            Ok(Some(pr)) => {
                let pr = cache.with_main_ci_history(pr).await;
                // Cached detail first; fetch again if it is older than 15 s.
                let now = (self.clock)();
                let fresh = pr
                    .detail
                    .as_ref()
                    .map(|d| d.fetched_at_ms)
                    .filter(|at| now - at < ms(schedule::DETAIL_FOCUSED));
                self.detail_next_ms =
                    Some(fresh.map_or(now, |at| at + ms(schedule::DETAIL_FOCUSED)));
                self.detail_user = fresh.is_none().then(crate::provider::next_turn);
                self.open_pr = Some((id.clone(), pr.node_id.clone()));
                // "Updating" comes before the stored PR, so the view never
                // calls it stale while its fetch starts (NEX-157).
                let due = self.detail_wake_ms().is_some_and(|w| w <= now);
                let reading = Reading {
                    pr: due.then_some(id.clone()),
                    ..self.reading.clone()
                };
                // The issues it closes, as stored (NEX-422), after it.
                let links = pr_links(&pr);
                let cache = cache.clone();
                self.tell_reading(reading).await
                    && self.send(Update::Pr(Box::new(pr))).await
                    && self.send_pr_fixes(&cache, id, links).await
                    && self.say_detail_held().await
            }
            Ok(None) => self.send(Update::PrMissing(id)).await,
            // Another gic rebuilt the cache: open it again after the
            // session connects to the new one (NEX-129).
            Err(Error::CacheReplaced) => {
                self.reopen = Some(id);
                true
            }
            Err(e) => {
                logged("cannot read the PR to open it", &e);
                self.send(Update::read_failed(&e)).await
            }
        }
    }

    /// Tell the front-end which reads run, when that changed (NEX-157).
    async fn tell_reading(&mut self, now: Reading) -> bool {
        if now == self.reading {
            return true;
        }
        self.reading = now.clone();
        self.send(Update::Reading(now)).await
    }

    /// The history file of the account on screen.
    fn history_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(history::file(self.state_dir.as_ref()?, cache.account()))
    }

    /// Send the history of the account on screen.
    async fn send_history(&self) -> bool {
        let Some(path) = self.history_file() else {
            return true;
        };
        let lines = self.choices.read(move || history::load(&path)).await;
        self.send(Update::History(lines)).await
    }

    /// Send what the `:` bar completes values from (NEX-159). A failed
    /// read keeps the last values: completion is a convenience, and the
    /// log says why. Not awaited here (#1019): the read takes 25 ms in a
    /// large cache, and a key's command waited behind it after each sync.
    fn send_values(&mut self) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        self.answer_later(async move {
            match cache.completion_values(now).await {
                Ok(values) => vec![Update::Values(Arc::new(values))],
                Err(Error::CacheReplaced) => vec![],
                Err(e) => {
                    tracing::warn!("cannot read the completion values: {}", e.log_text());
                    vec![]
                }
            }
        });
        true
    }

    /// My world under the scope (NEX-321): the repos it holds, and how
    /// many it hides. `asked`: a repo the view names (`--repo`), read
    /// whatever the scope, as an explicit ask wins.
    async fn scoped_world(&self, cache: &Cache, now: i64, asked: bool) -> Result<(Vec<u64>, u64)> {
        Self::world_in_scope(cache, self.scope.shared().filter(|_| !asked), now).await
    }

    /// The scope every read is under from now on. What the last one held
    /// out of the alerts counts as seen.
    fn set_scope(&mut self, scope: crate::scope::Active) {
        if self.scope != scope {
            self.alert_seen.scope_changed();
            self.scope = scope;
        }
    }

    /// The scope whose people terms a feed follows (NEX-320). An explicit
    /// ask wins: for a repo outside the scope (`--repo`) the scope does
    /// not apply, and `--actor` names the person.
    fn scope_people(
        &self,
        repo: Option<&str>,
        actor: Option<&str>,
    ) -> Option<Arc<crate::scope::Scope>> {
        self.scope
            .shared()
            .filter(|s| actor.is_none() && repo.is_none_or(|r| s.holds(r)))
    }

    async fn world_in_scope(
        cache: &Cache,
        scope: Option<Arc<crate::scope::Scope>>,
        now: i64,
    ) -> Result<(Vec<u64>, u64)> {
        let since = now - ms(crate::events::STAY);
        let scope = match scope {
            Some(scope) => scope,
            _ => return Ok((cache.world_repos(since).await?, 0)),
        };
        let (held, hid): (Vec<_>, Vec<_>) = cache
            .world_named(since)
            .await?
            .into_iter()
            .partition(|(_, name)| scope.holds(name.as_deref().unwrap_or("")));
        Ok((
            held.into_iter().map(|(id, _)| id).collect(),
            hid.len() as u64,
        ))
    }

    /// Tell the front-end which default branches are red, when that
    /// changed (NEX-292). Only the cache, by the board's rule, after each
    /// world sync: the top line never reads on its own. A read that fails
    /// keeps what the front-end shows. `FOCUSED` is half the stale limit
    /// the front-end applies to the times it holds.
    ///
    /// `alert`: after this process's own world sync: a default branch that
    /// went from green to red alerts (NEX-132), from the same read (#662):
    /// each repo's newest landings as far back as `:landed` reaches, so a
    /// quiet repo's last landing still says whether its branch was green
    /// (NEX-134).
    async fn send_red_mains(&mut self, alert: bool) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        let every = ms(schedule::FOCUSED);
        let alert = alert && self.alerts.contains(&crate::alert::Kind::MainRed);
        let mains = async {
            let (scoped, _) = self.scoped_world(&cache, now, false).await?;
            // For the alert every branch, scope or not: `alert` keeps what
            // the scope holds, and one outside it is seen, so it never
            // alerts late.
            let world = match alert {
                true => cache.world_repos(now - ms(crate::events::STAY)).await?,
                false => scoped.clone(),
            };
            let mains = cache.mains(world, now).await?;
            let scoped: std::collections::HashSet<u64> = scoped.into_iter().collect();
            // The badge and its pulse: the scope alone.
            Ok((mains.scoped(&scoped), mains.states))
        }
        .await;
        match mains {
            Ok((mains, states)) => {
                let red = mains.red.clone();
                let turned = self.mains.next(mains);
                if crate::ci::red_mains_news(&self.red_mains, &red, now, every) {
                    self.red_mains.clone_from(&red);
                    if !self.send(Update::RedMains(red)).await
                        || (turned && !self.send(Update::MainTurnedRed).await)
                    {
                        return false;
                    }
                }
                if alert {
                    let new = self.alert_seen.new_red(states);
                    // The log's pass after this sync can name the change
                    // that turned a branch red: one alert of both.
                    if self.alerts.contains(&crate::alert::Kind::MainFailed) {
                        self.red_waits.extend(new);
                    } else {
                        self.alert(new, None).await;
                    }
                }
                true
            }
            Err(Error::CacheReplaced) => true,
            Err(e) => {
                tracing::warn!("cannot read the red branches: {}", e.log_text());
                true
            }
        }
    }

    /// The view choices file of the account on screen.
    fn prefs_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::prefs::file(
            self.state_dir.as_ref()?,
            cache.account(),
        ))
    }

    /// Send the view choices of the account on screen (NEX-159).
    async fn send_prefs(&mut self) -> bool {
        let Some(path) = self.prefs_file() else {
            // Another account starts with no scope, as the front-end's.
            self.set_scope(crate::scope::Active::Off);
            return true;
        };
        let prefs = self.choices.read(move || crate::prefs::load(&path)).await;
        self.diff_order = prefs.diff_order();
        let scope = crate::scope::Active::of(prefs.scope.as_ref(), &self.scopes);
        self.set_scope(scope.clone());
        self.send(Update::Prefs(prefs)).await && self.send(Update::Scope(scope)).await
    }

    /// How many accounts of this host have a cache on this machine, off
    /// the loop. Last of what a connect sends: only the copy menu
    /// and the account's name beside the places need it.
    async fn send_accounts(&self) -> bool {
        let Some((cache, _)) = &self.shown else {
            return true;
        };
        let path = cache.path().to_owned();
        let n = tokio::task::spawn_blocking(move || crate::cache::inspect::beside(&path))
            .await
            .unwrap_or(1);
        // One is what the front-end takes a new account for.
        n < 2 || self.send(Update::AccountsOnHost(n)).await
    }

    /// Change and save the view choices, in the order of the commands and
    /// off the loop (#788). The file's lock keeps another gic's changes.
    fn save_prefs(&self, change: impl FnOnce(&mut crate::prefs::Prefs) + Send + 'static) {
        if let Some(path) = self.prefs_file() {
            self.choices.save("the view choices", move || {
                crate::prefs::update(&path, change)
            });
        }
    }

    /// Save one line, as `save_prefs` does.
    fn remember(&self, line: String) {
        if let Some(path) = self.history_file() {
            self.choices
                .save("the command history", move || history::add(&path, &line));
        }
    }

    /// Find a PR in the cache; if it is not there, start fetching it from
    /// the host. Returns the fetch to run, if any.
    async fn find<'a>(&mut self, target: PrTarget) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        let failed = |code: ErrorCode, message: String| Update::FindFailed {
            target: target.clone(),
            code: code.as_str(),
            message,
        };
        let Some((cache, _)) = self.shown.clone() else {
            let u = failed(ErrorCode::Usage, self.no_account().into());
            return (self.send(u).await, None);
        };
        let host = cache.account().host.clone();
        let (id, name) = match &target {
            PrTarget::Id(id) => (Some(id.clone()), None),
            PrTarget::Ref {
                host: Some(h),
                full_name,
                ..
            } if *h != host => {
                let u = failed(
                    ErrorCode::Usage,
                    format!("{full_name} is on {h}; this account is on {host}"),
                );
                return (self.send(u).await, None);
            }
            PrTarget::Ref {
                full_name, number, ..
            } => match cache.find_pr(full_name.clone(), *number).await {
                Ok(id) => (id, Some((full_name.clone(), *number))),
                Err(e) => {
                    let m = logged("cannot look up the PR in the cache", &e);
                    return (self.send(failed(e.code(), m)).await, None);
                }
            },
        };
        if let Some(id) = id {
            let u = match cache.get_pr_summary(id).await {
                Ok(Some(pr)) => Update::Found {
                    target: target.clone(),
                    pr: Box::new(pr),
                },
                Ok(None) => failed(
                    ErrorCode::NotFound,
                    "not in the cache; use owner/repo#123 to fetch it".into(),
                ),
                Err(e) => failed(e.code(), logged("cannot read the PR from the cache", &e)),
            };
            return (self.send(u).await, None);
        }
        let (Some((full_name, number)), Some(provider)) = (name, self.provider.clone()) else {
            let u = failed(
                ErrorCode::Network,
                "not in the cache, and not connected to the host".into(),
            );
            return (self.send(u).await, None);
        };
        let clock = self.clock;
        // A `:` bar read: the user waits for it (NEX-154).
        let fetch = Box::pin(as_user(async move {
            let result = async {
                let id =
                    fetch_by_number(provider.as_ref(), &cache, clock, &full_name, number).await?;
                cache
                    .get_pr_summary(id)
                    .await?
                    .ok_or_else(|| Error::Internal("the fetched PR is not in the cache".into()))
            }
            .await;
            Done::Found(target, cache.path().to_owned(), Box::new(result))
        }));
        (true, Some(fetch))
    }

    async fn found(&self, target: PrTarget, cache: PathBuf, result: Result<PrSummary>) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        let u = match result {
            Ok(pr) => Update::Found {
                target,
                pr: Box::new(pr),
            },
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "finding a PR failed: {}",
                    e.log_text()
                );
                Update::FindFailed {
                    target,
                    code: e.code().as_str(),
                    message: e.to_string(),
                }
            }
        };
        self.send(u).await
    }

    fn write_failed(target: WriteTarget, kind: WriteKind, message: String) -> Update {
        Update::WriteFailed {
            target,
            kind,
            message,
            unknown: false,
            refresh_failed: None,
        }
    }

    /// Read what a write depends on. Refusals that need no question (your
    /// own PR, already a draft) come back at once.
    fn prepare<'a>(
        &mut self,
        target: WriteTarget,
        kind: WriteKind,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let (Some(provider), Some((cache, _))) = (self.provider.clone(), self.shown.clone()) else {
            return Err(Box::new(Self::write_failed(
                target,
                kind,
                "not connected to the host".into(),
            )));
        };
        if target.pr.host != cache.account().host {
            return Err(Box::new(Self::write_failed(
                target,
                kind,
                "the PR is on another host".into(),
            )));
        }
        self.prepared = None;
        let clock = self.clock;
        // The user waits for each write step (NEX-154).
        Ok(Box::pin(as_user(async move {
            let path = cache.path().to_owned();
            // A resolve or an unresolve keeps the rule of `pr resolve`
            // (NEX-199), on the stored thread that the view shows.
            if let (Some(thread), WriteKind::Resolve | WriteKind::Unresolve) =
                (target.thread.clone(), kind)
            {
                let stored = match cache.get_pr(target.pr.clone()).await {
                    Ok(pr) => pr,
                    Err(e) => return Done::Prepared(target, kind, path, Err(e), None),
                };
                let why = stored
                    .as_ref()
                    .and_then(|pr| pr.detail.as_ref())
                    .and_then(|d| d.threads.iter().find(|t| t.node_id == thread))
                    .and_then(|t| review::thread_refusal(kind, t));
                if let Some(why) = why {
                    return Done::Prepared(target, kind, path, Err(Error::Usage(why)), None);
                }
            }
            // A merge goes only when the merge line says ready (NEX-167):
            // read the PR again first, so the line is the host's now.
            let pr = if kind == WriteKind::Merge {
                let started = clock();
                let read = match provider.pr_detail(&target.node_id).await {
                    Ok(detail) => match cache.record_pr_detail(started, detail).await {
                        Ok(()) => cache.get_pr(target.pr.clone()).await,
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                };
                match read {
                    Ok(Some(pr)) => Some(Box::new(pr)),
                    Ok(None) => {
                        let e = Error::NotFound {
                            what: "the PR in the cache".into(),
                        };
                        return Done::Prepared(target, kind, path, Err(e), None);
                    }
                    Err(e) => return Done::Prepared(target, kind, path, Err(e), None),
                }
            } else {
                None
            };
            // `R` proposes who reviewed the PR's files before (#676):
            // from the cache only, read while the host answers.
            let history = async {
                if kind == WriteKind::RequestReview {
                    Some(cache.path_history(target.pr.clone()).await)
                } else {
                    None
                }
            };
            let (result, history) =
                tokio::join!(provider.write_context(&target.node_id, None), history);
            let result = result.map(|mut ctx| {
                ctx.line = pr.as_deref().map(review::MergeLine::of);
                if let Some(read) = history {
                    if let Err(e) = &read {
                        logged("cannot read who reviewed the PR's files", e);
                    }
                    review::propose(&mut ctx, read, cache.login());
                }
                ctx
            });
            Done::Prepared(target, kind, path, result, pr)
        })))
    }

    async fn prepared_done(
        &mut self,
        target: WriteTarget,
        kind: WriteKind,
        cache: PathBuf,
        result: Result<WriteContext>,
        pr: Option<Box<crate::cache::PrView>>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        // The PR view shows the merge line the dialog acts on.
        if let Some(pr) = pr
            && !self.show_fresh_pr(pr).await
        {
            return false;
        }
        let u = match result {
            Ok(context) => match review::refusal(kind, &context) {
                Some(why) => Self::write_failed(target, kind, why),
                None => {
                    self.prepared = Some((target.clone(), kind, cache));
                    Update::Prepared {
                        target,
                        kind,
                        context: Box::new(context),
                    }
                }
            },
            // A refusal the user caused (the thread is already resolved)
            // is not a fault to log.
            Err(e) if e.code() == ErrorCode::Usage => {
                Self::write_failed(target, kind, e.to_string())
            }
            Err(e) => {
                let said = logged("cannot prepare the write", &e);
                // The front-end adds that nothing was sent.
                let said = self.said_with_token(said, &e);
                Self::write_failed(target, kind, said)
            }
        };
        self.send(u).await
    }

    /// Send a confirmed write, then fetch the PR again, whatever happened.
    fn write<'a>(&mut self, w: Box<Write>) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let prepared = self.prepared.take();
        let (provider, cache) = match (self.provider.clone(), self.shown.clone(), prepared) {
            (Some(p), Some((cache, _)), Some((t, k, path)))
                if t == w.target && k == w.kind && path == cache.path() =>
            {
                (p, cache)
            }
            _ => {
                return Err(Box::new(Self::write_failed(
                    w.target,
                    w.kind,
                    "the write was not prepared for this account; nothing was sent".into(),
                )));
            }
        };
        let clock = self.clock;
        Ok(Box::pin(as_user(async move {
            let result = match still_so(&*provider, &w).await {
                Ok(()) => provider.write(&w).await,
                Err(e) => Err(e),
            };
            let started = clock();
            let refreshed = match provider.pr_detail(&w.target.node_id).await {
                Ok(detail) => cache.record_pr_detail(started, detail).await,
                Err(e) => Err(e),
            };
            Done::Written(w, result, refreshed)
        })))
    }

    /// Read what Viewed marks depend on (NEX-297): the PR's head. Nothing
    /// is sent.
    fn prepare_viewed<'a>(
        &mut self,
        plan: Box<crate::viewed::Plan>,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let (Some(provider), Some((cache, _))) = (self.provider.clone(), self.shown.clone()) else {
            return Err(Box::new(Update::ViewedRefused {
                pr: plan.pr.clone(),
                message: "not connected to the host".into(),
            }));
        };
        Ok(Box::pin(as_user(async move {
            let result = crate::viewed::prepare(&*provider, &plan).await;
            Done::ViewedPrepared(plan, cache.path().to_owned(), result)
        })))
    }

    async fn viewed_prepared(
        &mut self,
        plan: Box<crate::viewed::Plan>,
        cache: PathBuf,
        result: Result<Option<String>>,
    ) -> bool {
        let refused = match result {
            Ok(why) => why,
            Err(e) => {
                let said = logged("cannot prepare the Viewed marks", &e);
                Some(self.said_with_token(said, &e))
            }
        };
        if let Some(message) = refused {
            return self
                .send(Update::ViewedRefused {
                    pr: plan.pr,
                    message,
                })
                .await;
        }
        // Only this plan, for this account, may be sent.
        self.viewed_prepared = Some(((*plan).clone(), cache));
        self.send(Update::ViewedPrepared(plan)).await
    }

    /// Send prepared Viewed marks once, then read the marks and store them
    /// (NEX-297): the read says what the host holds.
    fn send_viewed<'a>(
        &mut self,
        plan: Box<crate::viewed::Plan>,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let prepared = self.viewed_prepared.take();
        let (provider, cache) = match (self.provider.clone(), self.shown.clone(), prepared) {
            (Some(p), Some((cache, _)), Some((prepared, path)))
                if prepared == *plan && path == cache.path() =>
            {
                (p, cache)
            }
            _ => {
                return Err(Box::new(Update::ViewedRefused {
                    pr: plan.pr.clone(),
                    message: crate::viewed::not_prepared().to_string(),
                }));
            }
        };
        let clock = self.clock;
        Ok(Box::pin(as_user(async move {
            let sent = crate::viewed::send(&*provider, &plan).await;
            // Counts only: a path is the host's text (ADR 0008).
            tracing::info!(
                files = plan.marks.len(),
                done = sent.done(),
                "Viewed marks sent"
            );
            let marks = if sent.none_sent() {
                None
            } else {
                // A mark the host may have set: its stored mark is no
                // longer known. A mark refused or not sent stays.
                let sent_paths: Vec<String> = sent
                    .files
                    .iter()
                    .filter(|(_, o)| {
                        matches!(
                            o,
                            crate::viewed::Outcome::Done | crate::viewed::Outcome::Unknown(_)
                        )
                    })
                    .map(|(m, _)| m.path.clone())
                    .collect();
                let read = async {
                    read_viewed_and_files(&*provider, &cache, &plan.pr, clock, sent_paths).await?;
                    cache
                        .get_pr_viewed(plan.pr.clone())
                        .await?
                        .ok_or_else(|| Error::Internal("the stored marks are gone".into()))
                };
                Some(read.await)
            };
            Done::ViewedSent(plan, cache.path().to_owned(), sent, marks)
        })))
    }

    async fn viewed_sent(
        &mut self,
        plan: Box<crate::viewed::Plan>,
        cache: PathBuf,
        sent: crate::viewed::Sent,
        marks: Option<Result<crate::diff::ViewedFiles>>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        let mut sent = sent;
        // The marks not sent wait: the user sends them again.
        if sent.token_refused && self.reread_token() {
            for (_, outcome) in &mut sent.files {
                if let crate::viewed::Outcome::NotSent(why) = outcome {
                    why.push_str(&format!(" ({TOKEN_READ_AGAIN}: try again)"));
                }
            }
        }
        let (sent, refresh_failed) = match marks {
            None => (sent, None),
            Some(Ok(marks)) => {
                let sent = crate::viewed::settle(&plan, sent, &marks);
                let viewed = Update::Viewed {
                    id: plan.pr.clone(),
                    viewed: std::sync::Arc::new(marks),
                };
                if !self.send(viewed).await {
                    return false;
                }
                (sent, None)
            }
            Some(Err(e)) => (sent, Some(logged("reading the Viewed marks failed", &e))),
        };
        self.send(Update::ViewedSent {
            pr: plan.pr,
            sent,
            refresh_failed,
        })
        .await
    }

    /// Read what a re-run acts on: the job's run, and its jobs that did not
    /// pass. Nothing is sent.
    async fn prepare_rerun<'a>(
        &mut self,
        pr: PrId,
        job_id: u64,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let refused = |pr: PrId, message: String| Box::new(Update::RerunRefused { pr, message });
        let (Some(provider), Some((cache, _))) = (self.provider.clone(), self.shown.clone()) else {
            return Err(refused(pr, "not connected to the host".into()));
        };
        let summary = match cache.get_pr_summary(pr.clone()).await {
            Ok(Some(summary)) => summary,
            Ok(None) => return Err(refused(pr, "the PR is not in the cache".into())),
            Err(e) => return Err(refused(pr, logged("cannot read the PR to re-run", &e))),
        };
        let pr_ref = summary.pr_ref.clone();
        let pr_head = summary.details.as_ref().and_then(|d| d.head_sha.clone());
        Ok(Box::pin(as_user(async move {
            let result = async {
                let repo = &pr_ref.full_name;
                let run = provider.run_of_job(repo, job_id).await?;
                let failed = provider.failed_jobs(repo, run.id).await?;
                Ok(crate::rerun::RerunPlan {
                    pr: pr.clone(),
                    pr_ref: pr_ref.clone(),
                    run,
                    failed,
                    pr_head,
                })
            }
            .await;
            Done::RerunPrepared(pr, cache.path().to_owned(), result)
        })))
    }

    async fn rerun_prepared(
        &mut self,
        pr: PrId,
        cache: PathBuf,
        result: Result<crate::rerun::RerunPlan>,
    ) -> bool {
        let plan = match result {
            Ok(plan) => plan,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "preparing a re-run failed: {}",
                    e.log_text()
                );
                let message = self.said_with_token(e.to_string(), &e);
                return self.send(Update::RerunRefused { pr, message }).await;
            }
        };
        if let Some(why) = crate::rerun::refusal(&plan) {
            return self.send(Update::RerunRefused { pr, message: why }).await;
        }
        // Only this plan, for this account, may be sent.
        self.rerun_prepared = Some((plan.clone(), cache));
        self.send(Update::RerunPrepared(Box::new(plan))).await
    }

    /// Send a prepared re-run once, then read the run and the PR again.
    async fn rerun<'a>(
        &mut self,
        plan: Box<crate::rerun::RerunPlan>,
    ) -> std::result::Result<Pending<'a, P>, Box<Update>>
    where
        P: 'a,
    {
        let prepared = self.rerun_prepared.take();
        let (provider, cache) = match (self.provider.clone(), self.shown.clone(), prepared) {
            (Some(p), Some((cache, _)), Some((prepared, path)))
                if prepared == *plan && path == cache.path() =>
            {
                (p, cache)
            }
            _ => {
                return Err(Box::new(Update::RerunRefused {
                    pr: plan.pr.clone(),
                    message: "the re-run was not prepared for this account; nothing was sent"
                        .into(),
                }));
            }
        };
        let node_id = match cache.pr_handle(plan.pr.clone()).await {
            Ok(Some(pr)) => Some(pr.node_id),
            _ => None,
        };
        let clock = self.clock;
        Ok(Box::pin(as_user(async move {
            let (outcome, refused) = crate::rerun::send(&*provider, &plan).await;
            let started = clock();
            let refreshed = match node_id {
                Some(id) => match provider.pr_detail(&id).await {
                    Ok(detail) => cache.record_pr_detail(started, detail).await,
                    Err(e) => Err(e),
                },
                None => Err(Error::Internal("the PR is not in the cache".into())),
            };
            Done::Rerun(plan, outcome, refused, refreshed)
        })))
    }

    /// A re-run's outcome, after showing the PR as fetched again (NEX-105:
    /// never call stale checks fresh).
    async fn rerun_done(
        &mut self,
        plan: Box<crate::rerun::RerunPlan>,
        mut outcome: crate::rerun::RerunOutcome,
        refused: bool,
        refreshed: Result<()>,
    ) -> bool {
        use crate::rerun::RerunOutcome as O;
        if let O::Failed(why) | O::NotSent(why) = &mut outcome
            && refused
            && self.reread_token()
        {
            why.push_str(&format!(" ({TOKEN_READ_AGAIN}: try again)"));
        }
        let read = match (refreshed, &self.shown) {
            (Err(e), _) => Err(e),
            (Ok(()), Some((cache, _))) => cache.get_pr(plan.pr.clone()).await,
            (Ok(()), None) => Ok(None),
        };
        let refresh_failed = match read {
            Ok(Some(pr)) => {
                if !self.show_fresh_pr(Box::new(pr)).await {
                    return false;
                }
                None
            }
            Ok(None) => Some("the PR is not in the cache".to_owned()),
            Err(e) => {
                tracing::warn!("fetching the PR after a re-run failed: {}", e.log_text());
                Some(e.to_string())
            }
        };
        self.send(Update::Rerun {
            pr: plan.pr.clone(),
            outcome,
            refresh_failed,
        })
        .await
    }

    /// A write's outcome, after showing the PR as fetched again. The
    /// outcome says whether that fetch and its read worked (NEX-105): the
    /// user must never take the PR on screen as fresh when it is not.
    async fn written(&mut self, w: Box<Write>, result: Result<()>, refreshed: Result<()>) -> bool {
        let Write { target, kind, .. } = *w;
        let read = match (refreshed, &self.shown) {
            (Err(e), _) => Err(e),
            (Ok(()), Some((cache, _))) => cache.get_pr(target.pr.clone()).await,
            (Ok(()), None) => Ok(None),
        };
        let refresh_failed = match read {
            Ok(Some(pr)) => {
                if !self.show_fresh_pr(Box::new(pr)).await {
                    return false;
                }
                None
            }
            Ok(None) => Some("the PR is not in the cache".to_owned()),
            Err(e) => {
                tracing::warn!("fetching the PR after a write failed: {}", e.log_text());
                Some(e.to_string())
            }
        };
        let u = match result {
            Ok(()) => Update::Written {
                target,
                kind,
                refresh_failed,
            },
            Err(e) => {
                tracing::warn!(code = e.code().as_str(), "write failed: {}", e.log_text());
                // GitHub refuses a write with a refused token before it
                // runs. The loop connects again; the write is never sent
                // again by itself (#665).
                let message = if !token_refused(&e) {
                    e.to_string()
                } else if self.reread_token() {
                    format!("{e}; nothing was sent ({TOKEN_READ_AGAIN}: send it again)")
                } else {
                    format!("{e}; nothing was sent")
                };
                Update::WriteFailed {
                    target,
                    kind,
                    unknown: e.may_have_applied(),
                    message,
                    refresh_failed,
                }
            }
        };
        self.send(u).await
    }

    fn looked_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::events::looked::file(
            self.state_dir.as_ref()?,
            cache.account(),
        ))
    }

    /// Landed's looks (NEX-380).
    fn landed_looked_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::events::looked::landed_file(
            self.state_dir.as_ref()?,
            cache.account(),
        ))
    }

    /// A feed's looks (NEX-336, NEX-380): `pinned`, or the ones saved in
    /// `file`, and the marks of the repos the feed covers (my world, or
    /// the one repo asked for). A look from another cache is lost: its
    /// cursors would hide every new row (NEX-66).
    async fn looks(
        &self,
        cache: &Cache,
        file: Option<PathBuf>,
        pinned: Option<Option<crate::events::Looks>>,
        repo: Option<&str>,
        world: &[u64],
    ) -> Result<crate::events::FeedLooks> {
        let loaded = match (pinned, file) {
            (Some(p), _) => p,
            (None, Some(f)) => {
                self.looks
                    .read(move || crate::events::looked::load(&f))
                    .await
            }
            (None, None) => None,
        };
        let cache_id = cache.cache_id().await?;
        let covered = crate::events::covered(cache, repo, world).await?;
        Ok(crate::events::FeedLooks::of(loaded, &cache_id, &covered))
    }

    /// Read the feed. `pinned`: the looks a view opened with, so a
    /// refresh keeps the same window and marks (NEX-60); `None` loads my
    /// last looks.
    async fn activity_feed(
        &self,
        filter: crate::events::Filter,
        pinned: Option<Option<crate::events::Looks>>,
    ) -> bool {
        use crate::events::DEFAULT_SINCE;
        // A failure names its request, so only the view that asked shows
        // it (NEX-149).
        let asked = filter.clone();
        let failed = |message: String| Update::ActivityFailed {
            filter: asked.clone(),
            message,
        };
        // No account yet: no answer. `Blocked` says why, and the view asks
        // again when the account comes (#774); so every read of the cache.
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        let (world, outside) = match self.scoped_world(&cache, now, filter.repo.is_some()).await {
            Ok(w) => w,
            Err(e) => {
                return self
                    .send(failed(logged("cannot read the activity feed", &e)))
                    .await;
            }
        };
        let crate::events::FeedLooks {
            last,
            lost: look_lost,
            marks,
        } = match self
            .looks(
                &cache,
                self.looked_file(),
                pinned,
                filter.repo.as_deref(),
                &world,
            )
            .await
        {
            Ok(l) => l,
            Err(e) => {
                return self
                    .send(failed(logged("cannot read the activity feed", &e)))
                    .await;
            }
        };
        let looks = crate::events::FeedLooks {
            last,
            lost: look_lost,
            marks,
        };
        let mut window = looks.window(filter.since, DEFAULT_SINCE, now);
        window.people = self.scope_people(filter.repo.as_deref(), filter.actor.as_deref());
        let looked_at_ms = looks.looked_at_ms();
        let (last, look_lost) = (looks.last, looks.lost);
        // Syncs read older events only back to `HISTORY` (NEX-162).
        let reading = window
            .since_ms
            .is_some_and(|s| s >= now - ms(crate::events::HISTORY));
        let feed = match cache.event_feed(filter, window, world).await {
            Ok(mut feed) => {
                feed.outside = outside;
                feed.last_looked = last;
                feed.looked_at_ms = looked_at_ms;
                feed.look_lost = look_lost;
                feed.problem = self.events_problem(&cache).await;
                feed.sync_ended_ms = self.events_ended_ms;
                feed.history.reading = reading;
                let covered = feed.repos + feed.unsynced;
                feed.asked = self
                    .repo_asked(&cache, feed.filter.repo.as_deref(), covered)
                    .await;
                feed
            }
            Err(e) => {
                return self
                    .send(failed(logged("cannot read the activity feed", &e)))
                    .await;
            }
        };
        self.send(Update::Activity(Box::new(feed))).await
    }

    /// The user left the feed (NEX-158): "now" is my last look at each
    /// repo of `marks`, up to its cursor (NEX-336). Only for the cache on
    /// screen: a cursor means something only in the cache that gave it
    /// (NEX-66).
    async fn looked(&self, marks: Vec<(u64, i64)>, cache_id: String) {
        self.save_look(self.looked_file(), marks, cache_id).await
    }

    /// The user left Landed (NEX-380): as `looked`, in Landed's file.
    async fn landed_looked(&self, marks: Vec<(u64, i64)>, cache_id: String) {
        self.save_look(self.landed_looked_file(), marks, cache_id)
            .await
    }

    async fn save_look(&self, file: Option<PathBuf>, marks: Vec<(u64, i64)>, cache_id: String) {
        let (Some((cache, _)), Some(file)) = (self.shown.clone(), file) else {
            return;
        };
        match cache.cache_id().await {
            Ok(id) if id == cache_id => {}
            Ok(_) => {
                tracing::info!("a look from another cache is not saved");
                return;
            }
            Err(e) => {
                tracing::warn!("cannot save when I last looked: {}", e.log_text());
                return;
            }
        }
        let at_ms = (self.clock)();
        self.looks.save("when I last looked", move || {
            crate::events::looked::save(&file, &cache_id, at_ms, &marks)
        });
    }

    /// What landed in my world, over the window the filter asks for.
    /// `pinned`: the looks the view opened with, so a refresh keeps the
    /// same window and marks (NEX-380, as activity's NEX-60).
    async fn landed_feed(
        &self,
        filter: crate::landed::Filter,
        pinned: Option<Option<crate::events::Looks>>,
    ) -> bool {
        // A failure names its request (NEX-149).
        let asked = filter.clone();
        let failed = |message: String| Update::LandedFailed {
            filter: asked.clone(),
            message,
        };
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        let (world, outside) = match self.scoped_world(&cache, now, filter.repo.is_some()).await {
            Ok(w) => w,
            Err(e) => {
                return self
                    .send(failed(logged("cannot read the landed feed", &e)))
                    .await;
            }
        };
        let looks = match self
            .looks(
                &cache,
                self.landed_looked_file(),
                pinned,
                filter.repo.as_deref(),
                &world,
            )
            .await
        {
            Ok(l) => l,
            Err(e) => {
                return self
                    .send(failed(logged("cannot read the landed feed", &e)))
                    .await;
            }
        };
        // "Since I last looked" with a mark reads all of `landed::REACH`
        // (`since_ms` `None`), by when each landing was mapped.
        let mut window = looks.window(filter.since, crate::landed::DEFAULT_SINCE, now);
        window.people = self.scope_people(filter.repo.as_deref(), None);
        let reading = window
            .since_ms
            .is_some_and(|s| s >= now - ms(crate::events::HISTORY));
        let looked_at_ms = looks.looked_at_ms();
        match cache.landed_feed_in(filter, window, world, true).await {
            Ok(mut feed) => {
                feed.outside = outside;
                feed.last_looked = looks.last;
                feed.looked_at_ms = looked_at_ms;
                feed.look_lost = looks.lost;
                feed.problem = self.events_problem(&cache).await;
                feed.sync_ended_ms = self.events_ended_ms;
                feed.history.reading = reading;
                let covered = feed.repos + feed.unsynced;
                feed.asked = self
                    .repo_asked(&cache, feed.filter.repo.as_deref(), covered)
                    .await;
                self.send(Update::Landed(Box::new(feed))).await
            }
            Err(e) => {
                self.send(failed(logged("cannot read the landed feed", &e)))
                    .await
            }
        }
    }

    /// One pending read per view keeps cache work out of command dispatch.
    /// A newer request drops the old future; queued cache work then skips it.
    fn read_landing_runs<'a>(&self, repo: String, oid: String) -> Option<Pending<'a, P>> {
        let cache = self.shown.as_ref()?.0.clone();
        Some(Box::pin(async move {
            let result = cache.landing_runs(repo.clone(), oid.clone()).await;
            Done::LandingRunsRead(repo, oid, cache, result)
        }))
    }

    /// The board keeps the scope captured when it was asked for. Its
    /// result is accepted only while that scope and account still apply.
    fn read_ci_board<'a>(&self) -> Option<Pending<'a, P>> {
        let cache = self.shown.as_ref()?.0.clone();
        let scope = self.scope.clone();
        let now = (self.clock)();
        Some(Box::pin(async move {
            let result = async {
                let (world, outside) = Self::world_in_scope(&cache, scope.shared(), now).await?;
                let mut board = cache
                    .ci_board(world, scope.shared(), LIST_LIMIT, now)
                    .await?;
                board.outside = outside as usize;
                Ok(board)
            }
            .await;
            Done::CiBoardRead(cache, scope, result)
        }))
    }

    fn shows_cache(&self, cache: &Cache) -> bool {
        self.shown.as_ref().is_some_and(|(current, _)| {
            current.path() == cache.path() && current.built_for() == cache.built_for()
        })
    }

    /// `:xray path` (NEX-234): send the path as stored, and start a read
    /// from the host when it is due and none runs for it (`running`).
    /// Returns whether the front-end still listens, and the read.
    async fn open_path<'a>(
        &self,
        ask: crate::xray::path::Ask,
        refresh: bool,
        running: bool,
    ) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        let Some((cache, _)) = self.shown.clone() else {
            return (true, None);
        };
        let view = match cache.xray_path(ask.clone(), (self.clock)()).await {
            Ok(view) => view,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "cannot read a path: {}",
                    e.log_text()
                );
                let failed = Update::XrayPathFailed {
                    ask,
                    message: e.to_string(),
                };
                return (self.send(failed).await, None);
            }
        };
        let start = !running && (refresh || view.wants_read());
        let read = self.provider.clone().filter(|_| start).map(|provider| {
            let clock = self.clock;
            let path = cache.path().to_owned();
            let ask = ask.clone();
            let read: Pending<'a, P> = Box::pin(crate::provider::as_user(async move {
                let result = async {
                    crate::events::not_held(&cache, clock).await?;
                    crate::xray::path::read(&*provider, &cache, &ask, clock).await
                }
                .await;
                Done::PathRead(ask, path, result)
            }));
            read
        });
        let sent = self
            .send(Update::XrayPath {
                view: Arc::new(view),
                reading: running || read.is_some(),
            })
            .await;
        (sent, read)
    }

    /// A path read ended (NEX-234): send what is stored now, then why the
    /// read failed. A read for another account's cache is dropped.
    async fn path_done(
        &self,
        ask: crate::xray::path::Ask,
        cache_path: PathBuf,
        result: Result<crate::xray::path::Outcome>,
    ) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        if cache.path() != cache_path {
            return true;
        }
        match &result {
            Ok(out) => tracing::info!(pages = out.pages, complete = out.complete, "path read"),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "path read failed: {}",
                e.log_text()
            ),
        }
        let sent = match cache.xray_path(ask.clone(), (self.clock)()).await {
            Ok(view) => {
                self.send(Update::XrayPath {
                    view: Arc::new(view),
                    reading: false,
                })
                .await
            }
            Err(e) => {
                self.send(Update::XrayPathFailed {
                    ask: ask.clone(),
                    message: e.to_string(),
                })
                .await
            }
        };
        match result {
            Err(e) if sent => {
                self.send(Update::XrayPathFailed {
                    ask,
                    message: e.to_string(),
                })
                .await
            }
            _ => sent,
        }
    }

    /// The overlap map, as stored now (NEX-173).
    async fn overlap(&self, repo: Option<String>) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let now = (self.clock)();
        let scope = self.scope.shared();
        match crate::overlap::read(&cache, repo.as_deref(), scope, now).await {
            Ok(map) => self.send(Update::Overlap(std::sync::Arc::new(map))).await,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "cannot read the overlap map: {}",
                    e.log_text()
                );
                self.send(Update::OverlapFailed(e.to_string())).await
            }
        }
    }

    /// `r` on a feed or the CI board: sync my world's events now. A rate
    /// limit holds `r` too: the next sync waits for it. One stored by
    /// another process stops the sync before it asks the host (NEX-183).
    /// As in a section, `r` syncs at most once per `MANUAL_GAP`.
    fn want_events_sync(&mut self) {
        let now = (self.clock)();
        if self.provider.is_some() && self.events_hold_ms.is_none_or(|h| h <= now) {
            let at = self
                .events_manual_ms
                .map_or(now, |t| t + ms(schedule::MANUAL_GAP))
                .max(now);
            self.events_next_ms = Some(self.events_next_ms.map_or(at, |n| n.min(at)));
            self.events_manual = true;
        }
    }

    /// When my world's events are due, if the session can read them now.
    fn events_wake_ms(&self) -> Option<i64> {
        if self.provider.is_none() || self.blocked {
            return None;
        }
        self.events_next_ms
    }

    /// Ask for the world sync's slot, beside the loop as a section's is
    /// (`ask_slot`); `None` when the user is gone. `Done::EventsClaimed`
    /// says what came of it.
    fn ask_events<'a>(&mut self) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let now = (self.clock)();
        // Alerts keep the world syncing while the user is gone, up to
        // `alert::STOP` (NEX-132).
        let every = crate::events::interval(self.presence()).or_else(|| {
            (self.alerts.iter().any(|k| k.reads_world()) && self.alerting())
                .then(|| crate::events::interval(Presence::Away))
                .flatten()
        });
        let Some(every) = every else {
            self.events_next_ms = Some(now + ms(schedule::FOCUSED));
            return None;
        };
        self.events_next_ms = Some(now + ms(every));
        let manual = std::mem::take(&mut self.events_manual);
        if manual {
            self.events_manual_ms = Some(now);
        }
        self.provider.as_ref()?;
        let (cache, _) = self.shown.clone()?;
        // A running read needs a lease longer than the renewal window.
        // Restore the polling deadline when it ends, as for a long sync.
        let lease_until = now + ms(every.max(schedule::FOCUSED));
        let claim = Arc::new(Claim::events(cache));
        self.events_claim = Some(claim.clone());
        self.events_claiming = true;
        let clock = self.clock;
        Some(Box::pin(async move {
            let won = claim.take(now, lease_until, manual).await;
            // Also one met while the claim waited. A check that fails says
            // nothing: the sync checks again, and says why it stops.
            let limited = crate::events::rate_limit_held(claim.cache(), clock).await;
            Done::EventsClaimed(now + ms(every), won, limited.ok().flatten())
        }))
    }

    /// The world sync's slot answered: start the sync if the slot is ours.
    /// The next one is due at `due`; `limited`: a rate limit holds it.
    async fn start_events<'a>(
        &mut self,
        due: i64,
        won: Result<bool>,
        limited: Option<Error>,
    ) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        self.events_claiming = false;
        let claim = self.events_claim.take()?;
        let ours = self.shows_cache(claim.cache());
        match won {
            Ok(true) => {}
            Ok(false) => {
                // Another process syncs. An `r` pressed meanwhile stays
                // wanted: it takes the slot next.
                self.events_elsewhere = ours;
                return None;
            }
            Err(e) => {
                tracing::warn!("cannot claim the event sync: {}", e.log_text());
                return None;
            }
        }
        let provider = self.provider.clone().filter(|_| ours && self.reads_host());
        let Some(provider) = provider else {
            // The account changed, or its token was refused, while the
            // claim waited. The same account syncs after its reconnect.
            if ours {
                self.events_next_ms = Some((self.clock)());
            }
            self.give_back(claim).await;
            return None;
        };
        // A rate limit met while the claim waited: give the slot back and
        // ask nothing (ADR 0015). The feeds say why, as after a sync that
        // a stored limit stops.
        if let Some(limit) = limited {
            self.events_done(Err(limit));
            self.events_elsewhere = true;
            self.give_back(claim).await;
            return None;
        }
        let cache = claim.cache().clone();
        self.events_claim = Some(claim.clone());
        self.events_last_ms = Some((self.clock)());
        self.events_next_ms = Some(due);
        // This sync answers an `r` pressed while the claim waited.
        if std::mem::take(&mut self.events_manual) {
            self.events_manual_ms = self.events_last_ms;
        }
        let (mut extra, clock) = (self.world_repos.clone(), self.clock);
        for asked in self.asked_repos.iter_mut().filter(|a| !a.gone) {
            asked.reading = true;
            extra.push(asked.name.clone());
        }
        let progress = self.events_progress.clone();
        let screen = self.feed_screen.clone();
        // What is followed keeps its repos in my world (NEX-438), read
        // after the follow file's saves. One that cannot be read keeps
        // none of them: the world does not wait for it.
        let follows = (self.follow_file()).map(|p| {
            self.follows.read(move || {
                (crate::follows::load(&p))
                    .map_err(|e| tracing::warn!("{}", e.log_text()))
                    .ok()
            })
        });
        Some(Box::pin(async move {
            let follows = match follows {
                Some(read) => read.await.unwrap_or_default(),
                None => Default::default(),
            };
            let told = || progress.notify_one();
            let focus = || {
                screen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .and_then(|s| s.repo.clone())
            };
            let sync = crate::events::sync_world_with(
                &*provider, &cache, &extra, &follows, clock, &told, &focus,
            );
            let result = claim.hold(due, clock, sync).await;
            Done::Events(cache.path().to_owned(), result)
        }))
    }

    /// A feed is on screen while repos of my world or of `[changes]
    /// repos` were never tried (a first run, a repo just added to the
    /// config, NEX-337): bring the world sync forward, not after
    /// `EVENTS_AFTER_CONNECT` or the section's whole first sync (NEX-185).
    /// Once per connect, and only while no world sync runs: feed reads
    /// follow every sync and every section update, so anything more could
    /// loop. `events_followup` moves only this process's own claim and
    /// keeps a rate limit; a repo that joins later is its job anyway.
    async fn world_for_feed(&mut self) {
        let now = (self.clock)();
        if self.events_kicked
            || self.provider.is_none()
            || self.events_hold_ms.is_some_and(|h| h > now)
            || self.events_next_ms.is_none_or(|n| n <= now)
        {
            return;
        }
        let Some((cache, _)) = self.shown.clone() else {
            return;
        };
        let unsynced = match cache.unsynced_world(now - ms(crate::events::STAY)).await {
            Ok(0) => cache.unsynced_names(self.world_repos.clone()).await,
            n => n,
        };
        match unsynced {
            Ok(0) => {}
            Ok(_) => {
                self.events_kicked = true;
                self.events_at(&cache, now).await;
            }
            Err(e) => tracing::warn!("cannot count the unsynced repos: {}", e.log_text()),
        }
    }

    /// Bring the next world sync forward when it has work (NEX-162): at
    /// once for a repo of my world that never synced, and after
    /// `HISTORY_GAP` while older events are still to be read.
    async fn events_followup(&mut self, history_left: bool) {
        let Some((cache, _)) = self.shown.clone() else {
            return;
        };
        let now = (self.clock)();
        let unsynced = match cache.unsynced_world(now - ms(crate::events::STAY)).await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("cannot count the unsynced repos: {}", e.log_text());
                return;
            }
        };
        let at = if unsynced > 0 {
            now
        } else if history_left {
            now + ms(crate::events::HISTORY_GAP)
        } else {
            return;
        };
        self.events_at(&cache, at).await;
    }

    /// Bring the next world sync forward to `at`.
    async fn events_at(&mut self, cache: &Cache, at: i64) {
        // A rate limit, or a sync due sooner, stays.
        if self.events_hold_ms.is_some_and(|h| h > at)
            || self.events_next_ms.is_some_and(|n| n <= at)
        {
            return;
        }
        // The claim this process made is the shared schedule: move it, so
        // the next claim succeeds. A claim another process took since
        // stays, and that process syncs: the next claim here is refused.
        self.move_events_claim(cache, at).await;
        self.events_next_ms = Some(at);
    }

    /// Move this process's last world sync claim, if it made one, to end
    /// at `at`. The next claim is asked after this write (NEX-188).
    async fn move_events_claim(&mut self, cache: &Cache, at: i64) {
        let Some(until) = self.events_until else {
            return;
        };
        self.events_until = Some(at);
        let cache = cache.clone();
        self.queue_claim_write(async move {
            if let Err(e) = cache.move_events_claim(until, at).await {
                tracing::warn!("cannot move the event claim: {}", e.log_text());
            }
        })
        .await;
    }

    /// Send a write of the shared schedule to the cache's writer, and do
    /// not wait for it: it can wait behind a long one (NEX-188). One poll
    /// puts it in the writer's queue, so these writes and the claims asked
    /// after them run in the order the loop asked.
    async fn queue_claim_write(&mut self, write: impl Future<Output = ()> + Send + 'static) {
        while self.claim_writes.try_join_next().is_some() {}
        let mut write = Box::pin(write);
        tokio::select! {
            biased;
            () = &mut write => {}
            () = std::future::ready(()) => {
                self.claim_writes.spawn(write);
            }
        }
    }

    /// Give `claim` back without waiting for the write.
    async fn give_back(&mut self, claim: Arc<Claim>) {
        self.queue_claim_write(async move { claim.give_back().await })
            .await;
    }

    /// Why a feed that asks for `repo` by name and covers `covered` repos
    /// does not read it (NEX-337): it is in `[changes] repos` and waits
    /// for the world sync, GitHub did not find it, or gic does not read
    /// it. A cache that cannot say claims nothing.
    async fn repo_asked(
        &self,
        cache: &Cache,
        repo: Option<&str>,
        covered: u64,
    ) -> crate::events::RepoAsked {
        use crate::events::RepoAsked;
        // Only a repo the feed does not cover needs the stored lookups.
        if repo.is_none() || covered > 0 {
            return RepoAsked::Read;
        }
        let gone = match cache.config_not_found().await {
            Ok(gone) => gone,
            Err(e) => {
                tracing::warn!("cannot read the config repos not found: {}", e.log_text());
                Vec::new()
            }
        };
        let asked = (self.asked_repos.iter())
            .find(|a| repo.is_some_and(|name| a.name.eq_ignore_ascii_case(name)));
        match asked {
            Some(a) if a.gone => RepoAsked::NotFound,
            Some(_) => RepoAsked::Queued,
            None => RepoAsked::of(repo, covered, &self.world_repos, &gone),
        }
    }

    /// The user asks for `name` (`Command::ReadRepo`): the next world sync
    /// looks it up and reads it. One of the config is read anyway.
    fn want_repo(&mut self, name: String) {
        let same = |n: &str| n.eq_ignore_ascii_case(&name);
        if !crate::grammar::is_repo_name(&name) || self.world_repos.iter().any(|n| same(n)) {
            return;
        }
        // One that GitHub did not find is looked up again.
        self.asked_repos.retain(|a| !(a.gone && same(&a.name)));
        if !self.asked_repos.iter().any(|a| same(&a.name)) {
            self.asked_repos.push(AskedRepo {
                name,
                reading: false,
                gone: false,
            });
        }
    }

    /// A world sync ended: what came of the repos the user asked for. One
    /// that was found is in my world now, and is not asked for again. One
    /// that GitHub did not find is not looked up again until the user
    /// asks. One that failed waits for the next sync. Returns why, for
    /// those: the config's own faults stay in `w`.
    fn asked_done(&mut self, w: &mut crate::events::WorldSync) -> Option<String> {
        use crate::events::ConfigFault;
        let mut failed = Vec::new();
        self.asked_repos.retain_mut(|a| {
            if !std::mem::take(&mut a.reading) {
                return true;
            }
            let fault = (w.unknown_config.iter()).position(|c| c.name == a.name);
            match fault.map(|i| w.unknown_config.remove(i)) {
                None => false,
                Some(c) => match c.fault {
                    ConfigFault::Renamed => false,
                    ConfigFault::NotFound => {
                        a.gone = true;
                        true
                    }
                    ConfigFault::Passing | ConfigFault::Refused => {
                        failed.push(format!("{} not read: {}", c.name, c.why));
                        true
                    }
                },
            }
        });
        (!failed.is_empty()).then(|| failed.join(" · "))
    }

    /// `events_problem` for a feed read now. A stopped world sync no longer
    /// holds once a repo's events were read after it (NEX-353): by the next
    /// world sync while it runs, or by another process.
    async fn events_problem(&self, cache: &Cache) -> Option<String> {
        let problem = self.events_problem.clone()?;
        let Some(stopped) = self.events_stopped_ms else {
            return Some(problem);
        };
        match cache.last_event_success().await {
            Ok(Some(read)) if read > stopped => None,
            Ok(_) => Some(problem),
            Err(e) => {
                tracing::warn!("cannot read the event sync state: {}", e.log_text());
                Some(problem)
            }
        }
    }

    /// Store a world sync's outcome. An open feed reads again after every
    /// one (NEX-144): a quiet 304 moves its sync age, and a failure or a
    /// recovery changes its failing repos, with no new rows.
    /// Returns whether repos have older events left to read (NEX-162).
    fn events_done(&mut self, result: Result<crate::events::WorldSync>) -> bool {
        // The claim stays as the shared schedule of the next world sync.
        if let Some(until) = self.events_claim.take().and_then(|c| c.end()) {
            self.events_until = Some(until);
        }
        match result {
            Ok(mut w) => {
                let asked = self.asked_done(&mut w);
                tracing::info!(
                    repos = w.repos,
                    ms = self.events_last_ms.map(|t| (self.clock)() - t),
                    new = w.new_events,
                    landed = w.landed,
                    failed = w.failed.len(),
                    history_left = w.history_left,
                    "events synced"
                );
                self.events_stopped_ms = None;
                self.events_ended_ms = Some((self.clock)());
                let problems: Vec<String> = asked.into_iter().chain(w.config_problem()).collect();
                self.events_problem = (!problems.is_empty()).then(|| problems.join(" · "));
                w.history_left > 0
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "event sync stopped: {}",
                    e.log_text()
                );
                for asked in &mut self.asked_repos {
                    asked.reading = false;
                }
                self.events_problem = Some(format!("the last event sync stopped: {e}"));
                self.events_stopped_ms = Some((self.clock)());
                if let Error::RateLimited {
                    retry_after_secs, ..
                } = &e
                {
                    let until = (self.clock)().saturating_add(wait_ms(*retry_after_secs));
                    self.events_next_ms = Some(self.events_next_ms.unwrap_or(until).max(until));
                    self.events_hold_ms = Some(until);
                }
                false
            }
        }
    }

    /// Show the stored diff, and fetch one if it is not for the current head.
    async fn open_diff<'a>(&mut self, id: PrId) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        let failed = |message: String| Update::DiffFailed {
            id: id.clone(),
            message,
        };
        let Some((cache, _)) = self.shown.clone() else {
            return (self.send(failed("no account yet".into())).await, None);
        };
        let pr = match cache.get_pr_summary(id.clone()).await {
            Ok(Some(pr)) => pr,
            Ok(None) => {
                return (
                    self.send(failed("the PR is not in the cache".into())).await,
                    None,
                );
            }
            Err(e) => {
                return (
                    self.send(failed(logged("cannot read the stored diff", &e)))
                        .await,
                    None,
                );
            }
        };
        match cache.get_pr_diff(id.clone()).await {
            Ok(Some(diff)) => {
                let current = diff_current(pr.details.as_ref(), &diff);
                let rows = match rows_of(diff, self.diff_order).await {
                    Ok(rows) => rows,
                    Err(e) => {
                        return (
                            self.send(failed(logged("cannot read the stored diff", &e)))
                                .await,
                            None,
                        );
                    }
                };
                let head = rows.diff.head_oid.clone();
                let u = Update::Diff {
                    id: id.clone(),
                    diff: std::sync::Arc::new(rows),
                    current,
                };
                if !self.send(u).await {
                    return (false, None);
                }
                self.save_looked(&id, &head);
                if current {
                    return (true, None);
                }
            }
            Ok(None) => {}
            Err(e) => {
                return (
                    self.send(failed(logged("cannot read the stored diff", &e)))
                        .await,
                    None,
                );
            }
        }
        let Some(provider) = self.provider.clone() else {
            return (
                self.send(failed("not connected to the host".into())).await,
                None,
            );
        };
        let (full_name, number, clock) = (pr.pr_ref.full_name, id.number, self.clock);
        let order = self.diff_order;
        // The user waits for the diff (NEX-154).
        let fetch = Box::pin(crate::provider::as_user_at(self.diff_turn, async move {
            let result = async {
                crate::events::not_held(&cache, clock).await?;
                let started = clock();
                let diff = provider.pr_diff(&full_name, number, started).await?;
                let fetched = (diff.head_oid.clone(), diff.base_oid.clone());
                cache.record_pr_diff(id.clone(), started, diff).await?;
                let stored = cache
                    .get_pr_diff(id.clone())
                    .await?
                    .ok_or_else(|| Error::Internal("the stored diff is gone".into()))?;
                // Current only if the cache kept what was just fetched
                // (NEX-107): a write it refused leaves an older diff.
                let current = (&stored.head_oid, &stored.base_oid) == (&fetched.0, &fetched.1);
                Ok((rows_of(stored, order).await?, current))
            }
            .await;
            Done::Diffed(id, cache.path().to_owned(), result)
        }));
        (true, Some(fetch))
    }

    /// The seen-hunks file of the account on screen (NEX-258).
    fn seen_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::seen::file(self.state_dir.as_ref()?, cache.account()))
    }

    /// The diff's stored entry (NEX-258), read off the loop: its seen
    /// hunks and the head the user looked at last. `None`: no state
    /// directory. A file that cannot be read is an empty entry: every
    /// hunk shows as not seen.
    fn seen_entry(
        &self,
        id: &PrId,
    ) -> impl Future<Output = Option<crate::seen::Entry>> + Send + Sync + 'static {
        self.seen_entry_of(id.to_string())
    }

    /// The seen file's entry under `key`: a PR's or an issue's stable ID.
    /// With every save before it (`StateFiles::read`).
    fn seen_entry_of(
        &self,
        key: String,
    ) -> impl Future<Output = Option<crate::seen::Entry>> + Send + Sync + 'static {
        let read = self.seen_file().map(|path| {
            self.seen
                .read(move || crate::seen::load(&path).remove(&key).unwrap_or_default())
        });
        async move { Some(read?.await) }
    }

    /// Send what `read` answers, once it does, without holding the loop
    /// (#788): reads of state files that wait for saves before them. The
    /// answers go in the order they were asked for, so an older `:next`
    /// never comes after a newer one. Not sent if the account on screen
    /// changed meanwhile. The answer runs in the loop: a panic in it ends
    /// the session, so it must not panic.
    fn answer_later(&mut self, read: impl Future<Output = Vec<Update>> + Send + Sync + 'static) {
        self.answer_later_as(async move { Answer::Updates(read.await) });
    }

    /// `answer_later` for any `Answer`.
    fn answer_later_as(&mut self, read: impl Future<Output = Answer> + Send + Sync + 'static) {
        let path = self
            .shown
            .as_ref()
            .map(|(cache, _)| cache.path().to_owned());
        self.later
            .push_back(Box::pin(async move { (path, read.await) }));
    }

    /// Send what a later answer brought, in the loop.
    async fn answered(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::Updates(updates) => {
                for u in updates {
                    if let Update::Followed(view) = &u {
                        self.keep_followed(view);
                    }
                    if !self.send(u).await {
                        return false;
                    }
                }
                true
            }
            Answer::Log((news, view), snoozes) => {
                let (scope, now) = (self.scope.scope(), (self.clock)());
                let told = crate::alert::of_log(&news, &view, &snoozes, scope, &self.alerts, now);
                let red = std::mem::take(&mut self.red_waits);
                self.alert(crate::alert::join(red, told), None).await;
                true
            }
            Answer::Next {
                shown,
                syncing,
                problem,
                alert,
            } => {
                // After this process's own sync: what is new alerts
                // (NEX-132). Each kind is judged by its own search, whole
                // or not (NEX-134).
                if alert && self.alerts.iter().any(|k| k.reads_next()) {
                    let complete = crate::alert::complete_kinds(&shown, &self.alerts);
                    let now_set = crate::alert::of_queue(&shown, &self.alerts);
                    let scope = self.scope.scope();
                    let out = scope.map(|s| crate::alert::held_out(&shown, s));
                    let new =
                        (self.alert_seen).new_prs(now_set, &out.unwrap_or_default(), &complete);
                    self.alert(new, Some(&shown)).await;
                }
                self.send(Update::Next {
                    shown: std::sync::Arc::new(*shown),
                    syncing,
                    problem,
                })
                .await
            }
        }
    }

    /// A world sync ended: the next pass of the log takes its news.
    fn world_ended(&self) {
        if self.alerts.iter().any(|k| k.of_log()) {
            let due = &self.log_due;
            due.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// What is followed, for `:next` (NEX-438): when another change is off
    /// track, or for another reason, the queue is sent again.
    fn keep_followed(&mut self, view: &Arc<crate::followed::FollowedView>) {
        let before = self.followed.replace(view.clone());
        if !self.next_asked {
            return;
        }
        let now = (self.clock)();
        let off = |v| crate::next::off_track(v, now).map(|(pr, s)| (&pr.id, &s.track));
        self.next_moved |= match &before {
            Some(before) => !off(before.as_ref()).eq(off(view.as_ref())),
            None => off(view.as_ref()).next().is_some(),
        };
    }

    /// A pass of the log ended (NEX-438): judge its news once the snoozes
    /// are read, after the saves before them. With none, the branches that
    /// waited for it alert alone.
    async fn log_pass_ended(&mut self, told: LogTold) -> bool {
        if (self.shown.as_ref()).is_none_or(|(c, _)| c.path() != told.cache) {
            return true;
        }
        let Some(news) = told.news else {
            let red = std::mem::take(&mut self.red_waits);
            self.alert(red, None).await;
            return true;
        };
        // A file that cannot be read is no snooze, as for `:next` (#816).
        let snoozes = self.snooze_file().map(|p| {
            self.snoozes
                .read(move || crate::next::snooze::load(&p).unwrap_or_default())
        });
        self.answer_later_as(async move {
            let snoozes = match snoozes {
                Some(read) => read.await,
                None => Default::default(),
            };
            Answer::Log(news, snoozes)
        });
        true
    }

    /// A diff's seen hunks into the local state (NEX-258), off the loop.
    /// They join the PR's stored ones (`seen::put`). A save that fails
    /// is logged; the marks stay on screen until the diff leaves.
    fn save_seen(&self, id: PrId, head: String, shown: Vec<u64>, hunks: Vec<u64>) {
        let Some(path) = self.seen_file() else {
            return;
        };
        let now = (self.clock)();
        self.seen.save("the seen hunks", move || {
            crate::seen::update(&path, |seen| {
                crate::seen::put(seen, &id.to_string(), &head, &shown, &hunks, now);
            })
        });
    }

    /// The user sees the diff of PR `id` at `head` (NEX-261): keep the
    /// head for "since you looked", off the loop. A save that fails is
    /// logged; `:next` then compares with the head kept before.
    fn save_looked(&self, id: &PrId, head: &str) {
        let Some(path) = self.seen_file() else {
            return;
        };
        let (key, head, now) = (id.to_string(), head.to_owned(), (self.clock)());
        self.seen.save("the looked head", move || {
            crate::seen::update(&path, |seen| crate::seen::look(seen, &key, &head, now))
        });
    }

    /// The user left PR `id`'s view (NEX-315): keep the visit, off the
    /// loop. A save that fails is logged; the next visit then marks from
    /// the visit kept before, so it may mark more, never less.
    fn save_opened(&self, id: PrId, data_ms: i64, head: Option<String>) {
        self.save_opened_of(id.to_string(), data_ms, head);
    }

    /// The view of `key` (a PR's or an issue's stable ID) left (NEX-315,
    /// NEX-423): keep the visit.
    fn save_opened_of(&self, key: String, data_ms: i64, head: Option<String>) {
        let Some(path) = self.seen_file() else {
            return;
        };
        let now = (self.clock)();
        self.seen.save("the PR's visit", move || {
            crate::seen::update(&path, |seen| {
                crate::seen::open(seen, &key, now, data_ms, head.as_deref());
            })
        });
    }

    /// The snooze file of the account on screen.
    fn snooze_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::next::snooze::file(
            self.state_dir.as_ref()?,
            cache.account(),
        ))
    }

    /// The follow file of the shown account (NEX-438).
    fn follow_file(&self) -> Option<PathBuf> {
        let (cache, _) = self.shown.as_ref()?;
        Some(crate::follows::file(
            self.state_dir.as_ref()?,
            cache.account(),
        ))
    }

    /// Send what is followed, as stored now (NEX-438, `follow.md`,
    /// section 2): the follow file and the cache are read off the loop, in
    /// the order of the answers before it. A follow file that cannot be
    /// read is said in `problem`, and my PRs alone are followed: it is
    /// never taken for "none chosen". A cache read that fails sends
    /// nothing: the views keep the last good one. Always true: it sends
    /// nothing on the loop.
    fn send_followed(&mut self) -> bool {
        if let Some(read) = self.followed_read() {
            self.answer_later(async move { read.await.into_iter().collect() });
        }
        true
    }

    /// What is followed, as `send_followed` sends it: the follow file's
    /// read is queued now, after the saves before it; the future reads the
    /// cache when it has the file. `None`: no account shown. A failed cache
    /// read gives no update.
    fn followed_read(
        &self,
    ) -> Option<impl Future<Output = Option<Update>> + Send + Sync + 'static> {
        let (cache, _) = self.shown.clone()?;
        let now = (self.clock)();
        let busy = self.log_pass.clone();
        let ticket = self.followed_latest.take();
        let (tell, due) = (self.log_told.clone(), self.log_due.clone());
        // After the saves before it (`StateFiles::read`). `None`: the read
        // did not end (its job was lost): no "none chosen" either.
        let read = self.follow_file().map(|p| {
            self.follows.read(move || {
                Some(crate::follows::load(&p).map_err(|e| {
                    tracing::warn!("{}", e.log_text());
                    e.to_string()
                }))
            })
        });
        Some(async move {
            let read = match read {
                Some(read) => read.await.unwrap_or_else(|| {
                    Err("cannot read the follow file: the read did not end".into())
                }),
                None => Ok(Default::default()),
            };
            let (choices, problem) = match read {
                Ok(c) => (c, None),
                Err(problem) => (Default::default(), Some(problem)),
            };
            // A newer read was queued while this one waited (#865, 4): it
            // reads later, so it says all this one would, and more. No
            // pass and no read here: a burst of syncs costs one of each.
            // Its file read is queued after this one's, after the same
            // saves or later ones.
            if !ticket.is_latest() {
                return None;
            }
            use std::sync::atomic::Ordering;
            // The newest read: it was asked at or after the world sync's
            // end, so its pass sees all that sync stored (NEX-438).
            let take = due.swap(false, Ordering::AcqRel);
            let path = cache.path().to_owned();
            // No pass: a branch that waits for one alerts alone, and the
            // log keeps its news for the next world sync.
            if problem.is_some() && take {
                let _ = tell.send(LogTold {
                    cache: path.clone(),
                    news: None,
                });
            }
            // The log's pass (ADR 0036): a job of the cache's writer, after
            // the sync's writes, and never in the answers' queue: the view
            // below is the reader's. With no choices read, no pass: it
            // would find every chosen change gone. One pass at a time
            // (review of #866): while one is queued or runs, a burst of
            // sends adds none; a fact it did not see waits for the next.
            // But for the one after a world sync, which takes the news.
            if problem.is_none() && (!busy.swap(true, Ordering::AcqRel) || take) {
                let (writer, choices) = (cache.clone(), choices.clone());
                tokio::spawn(async move {
                    /// Frees the flag however the pass ends.
                    struct Done(Arc<std::sync::atomic::AtomicBool>);
                    impl Drop for Done {
                        fn drop(&mut self) {
                            self.0.store(false, Ordering::Release);
                        }
                    }
                    let _done = Done(busy);
                    match writer.follow_pass(choices.clone(), now).await {
                        Ok(pass) if pass.events > 0 => {
                            tracing::debug!(events = pass.events, "the log's pass stored events");
                        }
                        Ok(_) => {}
                        Err(e) => tracing::warn!(
                            code = e.code().as_str(),
                            "the log's pass failed: {}",
                            e.log_text()
                        ),
                    }
                    if !take {
                        return;
                    }
                    let news = log_news(&writer, choices, now).await;
                    let _ = tell.send(LogTold { cache: path, news });
                });
            }
            match cache.followed(choices, now).await {
                Ok(mut view) => {
                    view.problem = problem;
                    Some(Update::Followed(Arc::new(view)))
                }
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot read what is followed: {}",
                        e.log_text()
                    );
                    None
                }
            }
        })
    }

    /// `*` on one change (NEX-438), off the loop: whether it is mine comes
    /// from the cache, then `follows::toggle` decides against the file under
    /// its lock. The save is queued now, so a later read waits for it; it
    /// waits in turn for the cache's answer. Then what is followed, read
    /// after the save. No state directory: the status line says so, as a
    /// snooze does.
    fn follow(&mut self, key: crate::follows::Key) -> bool {
        let Some(path) = self.follow_file() else {
            let message = "cannot follow: no state directory".to_owned();
            self.answer_later(async move { vec![Update::NotSaved { message }] });
            return true;
        };
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let at_ms = (self.clock)();
        let (tell, mine) = tokio::sync::oneshot::channel::<bool>();
        let toggled = key.clone();
        let done = self.follows.read(move || {
            // The future below drops `tell` when it goes: then nothing.
            let mine = mine.blocking_recv().ok()?;
            let saved = crate::follows::toggle(&path, &toggled, mine, at_ms);
            Some((mine, saved.map_err(|e| e.to_string())))
        });
        let followed = self.followed_read();
        self.answer_later(async move {
            // Mine by the rule of the Following read (#865). A read that
            // fails is no answer, and nor is a PR whose author no stored
            // fact names (#897): nothing is toggled, and it says so.
            let mine = match &key {
                crate::follows::Key::Pr(id) => cache.mine_to_follow(id.clone(), at_ms).await,
                // Only PRs are followed by themselves.
                crate::follows::Key::Issue(_) => Ok(Some(false)),
            };
            let unknown = match mine {
                Ok(Some(mine)) => {
                    let _ = tell.send(mine);
                    None
                }
                Ok(None) => {
                    drop(tell);
                    Some("not read yet".to_owned())
                }
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "cannot tell whether a PR is mine: {}",
                        e.log_text()
                    );
                    // The job sees no answer and leaves the file as it is.
                    drop(tell);
                    Some(e.to_string())
                }
            };
            let done = done.await;
            let mut out = vec![match (unknown, done) {
                (Some(e), _) => Update::NotSaved {
                    message: format!("cannot follow: cannot tell whether it is yours ({e})"),
                },
                (None, Some((mine, Ok(how)))) => Update::FollowChanged { key, how, mine },
                (None, Some((_, Err(e)))) => Update::NotSaved {
                    message: format!("cannot save the follow: {e}"),
                },
                (None, None) => Update::NotSaved {
                    message: "cannot save the follow: the save did not end".to_owned(),
                },
            }];
            if let Some(followed) = followed {
                out.extend(followed.await);
            }
            out
        });
        true
    }

    /// Send `:next` as stored now; drop the snoozes of PRs that changed.
    /// Returns whether the searches or details are due for a focused
    /// refresh. An open view asks again after each section update.
    async fn send_next(&mut self, syncing: bool, alert: bool) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return false;
        };
        let now = (self.clock)();
        // Each row's standing (#883), in the same read.
        let mut inputs = match cache.next_inputs_with_standings(LIST_LIMIT, now).await {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "cannot read :next: {}",
                    e.log_text()
                );
                // The view keeps what it showed, and says why it did not
                // change (NEX-126). A read error is not a sync's problem:
                // the next good read shows the stored ones again.
                // After any `:next` still waiting for its read (#806).
                let problem = e.to_string();
                self.answer_later(async move { vec![Update::NextFailed { problem }] });
                return false;
            }
        };
        // A search that failed, or a read of waiting workflows that
        // failed, is in the cache, also when another gic synced: its
        // rows may be old, or "not checked".
        // This session's own rate limit says it once (NEX-350): a stored
        // search's limit names an older wait.
        let mut stored = stored_next_problems(&inputs.syncs, self.next_held_ms.is_some());
        // YOUR ISSUES' searches (review of NEX-426): a failed one says so,
        // named as the lane's.
        for e in inputs
            .issues
            .syncs
            .iter()
            .filter_map(|(_, s)| s.as_ref()?.last_error.as_ref())
        {
            let text = format!("your issues not read: {}", e.message);
            if !stored.searches.contains(&text) {
                stored.searches.push(text);
            }
        }
        // The alert sync keeps the searches young but reads no details:
        // `:next` is stale too when its last full sync is old (NEX-134).
        // Use the earliest section poll: jitter can bring its update
        // at 27 s. A 30 s cutoff would skip that round and wait nearly
        // a minute, even though the view is asking for current data.
        let refresh_after = ms(schedule::jitter(schedule::FOCUSED, 0.0));
        let stale = inputs.syncs.iter().any(|(_, s)| {
            s.as_ref()
                .and_then(|s| s.last_synced_at_ms)
                .is_none_or(|at| now - at >= refresh_after)
        }) || self.next_full_ms.is_none_or(|at| now - at >= refresh_after);
        // What I follow that is off track, as last sent (NEX-438).
        inputs.followed.clone_from(&self.followed);
        let queue = crate::next::derive(inputs, now);
        // The snoozes, after the saves before them, and "since you looked"
        // (NEX-261): the heads of the diffs opened. Both reads are queued
        // here, in order; they wait for their files' saves, and the loop
        // does not (#806, #815). The queue is sent once both are there.
        // The snooze problem is read in the same job, at its place in the
        // queue: a later save must not set or clear it first.
        let problem_of = self.snooze_problem.clone();
        let snoozes = self.snooze_file().map(|p| {
            let read = p.clone();
            (
                p,
                self.snoozes.read(move || {
                    let problem = lock(&problem_of)
                        .clone()
                        .filter(|(at, _)| at.as_ref() == Some(&read))
                        .map(|(_, problem)| problem);
                    // #816: a file that cannot be read is said, never
                    // taken for "no snoozes".
                    match crate::next::snooze::load(&read) {
                        Ok(snoozes) => (snoozes, None, problem),
                        Err(e) => (Default::default(), Some(e.to_string()), problem),
                    }
                }),
            )
        });
        let seen = (self.seen_file()).map(|p| self.seen.read(move || crate::seen::load(&p)));
        // This session's own sync problem first; a stored search failure
        // with the same text is the same one.
        let mut problems: Vec<String> = self.next_problem.iter().cloned().collect();
        for p in stored.searches.into_iter().chain(stored.waiting) {
            if !problems.contains(&p) {
                problems.push(p);
            }
        }
        if snoozes.is_none()
            && let Some((None, problem)) = lock(&self.snooze_problem).clone()
        {
            problems.push(problem);
        }
        let files = self.snoozes.clone();
        self.answer_later_as(async move {
            let ((snoozes, unread, snooze_problem), path) = match snoozes {
                Some((p, read)) => (read.await, Some(p)),
                None => Default::default(),
            };
            // Every PR shows when the snoozes cannot be read (#816).
            problems.extend(unread);
            let (mut shown, woken) = crate::next::split(queue, &snoozes);
            if !woken.is_empty()
                && let Some(p) = path
            {
                // Read again under the lock: another gic may have snoozed
                // a PR since this read.
                let woken: crate::next::snooze::Snoozes = woken
                    .into_iter()
                    .filter_map(|id| snoozes.get(&id).map(|at| (id, at.clone())))
                    .collect();
                files.run(move || {
                    if let Err(e) =
                        crate::next::snooze::update(&p, |s| crate::next::snooze::wake(s, &woken))
                    {
                        tracing::warn!("cannot save the snoozes: {}", e.log_text());
                    }
                });
            }
            if let Some(seen) = seen {
                crate::next::looked_at(
                    shown.queue.rows.iter_mut().chain(shown.snoozed.iter_mut()),
                    &seen.await,
                );
            }
            problems.extend(snooze_problem);
            Answer::Next {
                shown: Box::new(shown),
                syncing,
                problem: (!problems.is_empty()).then(|| problems.join("; ")),
                alert,
            }
        });
        stale
    }

    /// Snooze or wake one PR, off the loop (#815). The queue keeps the
    /// order, so two changes never read the file at the same time and
    /// lose one, and `:next` reads after them. A failure shows in the
    /// view. `id`: a PR's or an issue's stable ID, as text (NEX-426).
    fn snooze(&mut self, id: String, fingerprint: Option<String>) {
        let Some(path) = self.snooze_file() else {
            *lock(&self.snooze_problem) = Some((None, "cannot snooze: no state directory".into()));
            return;
        };
        let problem = self.snooze_problem.clone();
        self.snoozes.run(move || {
            let saved = crate::next::snooze::update(&path, |s| {
                match fingerprint {
                    Some(f) => s.insert(id, f),
                    None => s.remove(&id),
                };
            });
            let mut problem = lock(&problem);
            match saved {
                Err(e) => {
                    tracing::warn!("cannot save the snoozes: {}", e.log_text());
                    *problem = Some((Some(path), format!("cannot save the snooze: {e}")));
                }
                // Only this file's problem: one of another account stays.
                Ok(_)
                    if problem
                        .as_ref()
                        .is_some_and(|(at, _)| at.as_ref() == Some(&path)) =>
                {
                    *problem = None;
                }
                Ok(_) => {}
            }
        });
    }

    /// `:next`'s sync: the three built-in searches, then my PRs' details
    /// (at most `next::DETAILS`), in the background.
    fn start_next_sync<'a>(&mut self, details: crate::next::Details) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let with_details = details != crate::next::Details::None;
        if with_details {
            self.next_full_ms = Some((self.clock)());
        }
        let Some(provider) = self.provider.clone() else {
            self.next_problem = Some("cannot sync: not connected to the host".into());
            return None;
        };
        let (cache, _) = self.shown.clone()?;
        let clock = self.clock;
        let configured: Vec<String> = self.sections.iter().map(|s| s.key.clone()).collect();
        Some(Box::pin(async move {
            let result = crate::next::sync(&*provider, &cache, &configured, clock, details).await;
            Done::NextSynced(cache.path().to_owned(), with_details, result)
        }))
    }

    /// `:next`'s sync ended: say why it stopped, and send the queue again.
    /// A rate limit holds the next asked sync until it ends (NEX-350).
    async fn next_synced(&mut self, cache: PathBuf, details: bool, result: Result<()>) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        if details {
            self.next_held_ms = match &result {
                Err(Error::RateLimited {
                    retry_after_secs, ..
                }) => Some((self.clock)().saturating_add(wait_ms(*retry_after_secs))),
                _ => None,
            };
        }
        self.next_problem = match result {
            Ok(()) => None,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    ":next sync failed: {}",
                    e.log_text()
                );
                Some(e.to_string())
            }
        };
        self.send_next(false, self.next_problem.is_none()).await;
        self.send_followed()
    }

    /// Ring the terminal for what is new, when the user is away
    /// (NEX-132). The reads alerts compare with move on either way.
    /// `shown`: the read of `:next` the PRs among them come from.
    async fn alert(
        &mut self,
        mut items: Vec<(crate::alert::Kind, String)>,
        shown: Option<&crate::next::Shown>,
    ) {
        if self.presence() == Presence::Here {
            return;
        }
        // Only what the scope holds (NEX-321): `:next` still counts the
        // rest. Each is seen all the same, so it does not alert later; a
        // PR that only a label hides is not among them (`held_out`).
        if let Some(scope) = self.scope.scope() {
            items = crate::alert::held(items, scope, shown);
        }
        if let Some(text) = crate::alert::text(&items) {
            tracing::info!(count = items.len(), "alert");
            self.send(Update::Alert { text }).await;
        }
    }

    /// Whether alerts keep their syncs going: until the user has been
    /// idle for `alert::STOP`.
    fn alerting(&self) -> bool {
        (self.clock)() - self.last_active_ms < ms(crate::alert::STOP)
    }

    /// When `:next`'s searches sync on their own for alerts (NEX-132),
    /// or a sync asked during a rate limit runs (NEX-350).
    fn next_wake_ms(&self) -> Option<i64> {
        if self.provider.is_none() || self.blocked {
            return None;
        }
        let auto = self.next_auto_ms.filter(|_| self.alerting());
        match (auto, self.next_held_ms) {
            (Some(a), Some(h)) => Some(a.min(h)),
            (a, h) => a.or(h),
        }
    }

    /// Send the paths of a repo for `:xray path` completion (NEX-352),
    /// if they are of the cache still shown. A failed read sends no
    /// paths and says it failed (NEX-393); the log says why.
    async fn repo_paths_done(
        &self,
        repo: String,
        cache: PathBuf,
        paths: Result<Option<(Vec<String>, bool)>>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        match paths {
            Ok(Some((paths, cut))) => {
                let paths = crate::complete::RepoPaths {
                    repo,
                    paths,
                    cut,
                    failed: false,
                    known: true,
                };
                self.send(Update::RepoPaths(Arc::new(paths))).await
            }
            // The cache does not hold the repo: a typo shows (NEX-393).
            Ok(None) => {
                let unknown = crate::complete::RepoPaths {
                    repo,
                    ..Default::default()
                };
                self.send(Update::RepoPaths(Arc::new(unknown))).await
            }
            Err(Error::CacheReplaced) => true,
            Err(e) => {
                tracing::warn!("cannot read the paths to complete: {}", e.log_text());
                let failed = crate::complete::RepoPaths {
                    repo,
                    failed: true,
                    ..Default::default()
                };
                self.send(Update::RepoPaths(Arc::new(failed))).await
            }
        }
    }

    /// A search's answer, if it is for the account still on screen.
    async fn searched(
        &self,
        seq: u64,
        cache: PathBuf,
        found: Result<crate::search::Found>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        match found {
            Ok(found) => {
                self.send(Update::Searched {
                    seq,
                    found: std::sync::Arc::new(found),
                })
                .await
            }
            Err(e) => {
                tracing::warn!(code = e.code().as_str(), "search failed: {}", e.log_text());
                self.send(Update::SearchFailed {
                    seq,
                    code: e.code().as_str(),
                    message: e.to_string(),
                })
                .await
            }
        }
    }

    async fn diffed(
        &self,
        id: PrId,
        cache: PathBuf,
        result: Result<(crate::diff::rows::DiffRows, bool)>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        // `O` while the fetch ran: the stored diff, in the new order.
        if let Ok((rows, current)) = &result
            && rows.order != self.diff_order
        {
            return self.reorder_diff(id, Some(*current)).await;
        }
        let u = match result {
            Ok((rows, current)) => {
                if self.diff_shown.as_ref() == Some(&id) {
                    self.save_looked(&id, &rows.diff.head_oid);
                }
                Update::Diff {
                    id,
                    diff: std::sync::Arc::new(rows),
                    current,
                }
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "diff fetch failed: {}",
                    e.log_text()
                );
                Update::DiffFailed {
                    id,
                    message: e.to_string(),
                }
            }
        };
        self.send(u).await
    }

    /// Send the stored diff of `id` again, in the order chosen now
    /// (NEX-258), with no read from the host. `current`: known from the
    /// fetch that stored it; else from the PR's stored head. With no
    /// stored diff, a fetch is on its way and takes the order as it ends.
    async fn reorder_diff(&self, id: PrId, current: Option<bool>) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        let failed = |e: &Error| Update::DiffFailed {
            id: id.clone(),
            message: logged("cannot read the stored diff", e),
        };
        let diff = match cache.get_pr_diff(id.clone()).await {
            Ok(Some(diff)) => diff,
            Ok(None) => return true,
            Err(e) => return self.send(failed(&e)).await,
        };
        let current = match current {
            Some(c) => c,
            None => match cache.get_pr_summary(id.clone()).await {
                Ok(pr) => pr.is_some_and(|pr| diff_current(pr.details.as_ref(), &diff)),
                Err(e) => return self.send(failed(&e)).await,
            },
        };
        // `O` while a fetch ran sends its head here (review of #367).
        if self.diff_shown.as_ref() == Some(&id) {
            self.save_looked(&id, &diff.head_oid);
        }
        match rows_of(diff, self.diff_order).await {
            Ok(rows) => {
                self.send(Update::Diff {
                    id,
                    diff: std::sync::Arc::new(rows),
                    current,
                })
                .await
            }
            Err(e) => self.send(failed(&e)).await,
        }
    }

    /// Fetch the open PR's diff ahead (NEX-217), in the background lane,
    /// so `d` shows it at once. Only when its files fit one page, no
    /// current diff is stored, and no rate limit, backoff or refused token
    /// holds the account. `open_diff` checks the stored diff against the
    /// head as always: a diff fetched ahead shows as current only for it.
    async fn diff_ahead<'a>(&self) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let provider = self.provider.clone()?;
        let (cache, _) = self.shown.clone()?;
        let (id, _) = self.open_pr.clone()?;
        if self.blocked {
            return None;
        }
        // This process's backoff, or a rate limit any process stored. A
        // stored wait further ahead than the client's longest is from
        // before a backward clock step (NEX-91), as in `events::held`.
        let now = (self.clock)();
        let held = |t: Option<i64>| t.is_some_and(|t| t > now);
        if held(self.backoff_until_ms) {
            return None;
        }
        let latest = now + MAX_WAIT_MS + crate::time::CLOCK_STEP_MS;
        match cache.world_hold().await {
            Ok(until) if held(until.filter(|t| *t <= latest)) => return None,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("cannot read the rate-limit wait: {}", e.log_text());
                return None;
            }
        }
        let pr = match cache.get_pr_summary(id.clone()).await {
            Ok(Some(pr)) => pr,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!("cannot read the open PR: {}", e.log_text());
                return None;
            }
        };
        // An unknown size is not a small one.
        let details = pr.details.as_ref()?;
        if details.head_sha.is_none()
            || details
                .size
                .is_none_or(|s| s.changed_files > DIFF_AHEAD_FILES)
        {
            return None;
        }
        match cache.get_pr_diff(id.clone()).await {
            Ok(Some(diff)) if diff_current(Some(details), &diff) => return None,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("cannot read the stored diff: {}", e.log_text());
                return None;
            }
        }
        let (full_name, number, clock) = (pr.pr_ref.full_name, id.number, self.clock);
        Some(Box::pin(async move {
            let started = clock();
            let result = match provider.pr_diff(&full_name, number, started).await {
                Ok(diff) => cache.record_pr_diff(id.clone(), started, diff).await,
                Err(e) => Err(e),
            };
            Done::DiffAhead(cache.path().to_owned(), result)
        }))
    }

    /// A diff fetched ahead ended. The user did not ask for it: a failure
    /// is only logged, and a stored diff stays. A rate limit binds the
    /// account (NEX-52).
    async fn diff_ahead_done(&mut self, cache: PathBuf, result: Result<()>) {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return; // for an account no longer on screen
        }
        let Err(e) = result else {
            return;
        };
        tracing::warn!(
            code = e.code().as_str(),
            "fetching the diff ahead failed: {}",
            e.log_text()
        );
        if let Error::RateLimited {
            retry_after_secs, ..
        } = &e
        {
            self.account_limited(*retry_after_secs).await;
        }
    }

    /// `:xray pr` (NEX-33), after the PR opened: send the stored commits
    /// and files, and read the commits when the stored list is not for
    /// the PR's head and base (NEX-382), older than `COMMITS_ON_OPEN`, or
    /// `refresh` asks.
    /// `running`: a read of commits started before runs still.
    async fn open_xray<'a>(
        &mut self,
        id: PrId,
        refresh: bool,
        running: bool,
    ) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        self.xray_pr = Some(id.clone());
        let failed = |message: String| Update::XrayFailed {
            id: id.clone(),
            oid: None,
            message,
        };
        let Some((cache, _)) = self.shown.clone() else {
            return (self.send(failed("no account yet".into())).await, None);
        };
        // `open` said so already when the PR is not stored.
        let pr = match cache.pr_handle(id.clone()).await {
            Ok(Some(pr)) => pr,
            Ok(None) => return (true, None),
            Err(e) => {
                return (
                    self.send(failed(logged("cannot read the stored x-ray", &e)))
                        .await,
                    None,
                );
            }
        };
        let stored = match cache.xray(id.clone()).await {
            Ok(stored) => stored,
            Err(e) => {
                return (
                    self.send(failed(logged("cannot read the stored x-ray", &e)))
                        .await,
                    None,
                );
            }
        };
        let now = (self.clock)();
        let head = pr.head_sha.as_deref();
        let base = pr.seen_base();
        let due = refresh
            || stored.commits.as_ref().is_none_or(|l| {
                now - l.fetched_at_ms >= ms(COMMITS_ON_OPEN) || l.older(head, base)
            });
        let read = if due {
            self.read_commits(id.clone(), pr.node_id.clone(), true)
        } else {
            None
        };
        let alive = self
            .send(Update::Xray {
                id: id.clone(),
                stored: std::sync::Arc::new(stored),
                reading: read.is_some() || running,
                files_of: None,
            })
            .await;
        if due && read.is_none() {
            return (
                alive && self.send(failed("not connected to the host".into())).await,
                None,
            );
        }
        (alive, read)
    }

    /// A read of a PR's commits. `user`: the user waits for the tree, so
    /// it goes in the user lane (NEX-154); else the background lane.
    fn read_commits<'a>(&self, id: PrId, node_id: String, user: bool) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let clock = self.clock;
        let read = async move {
            let result = async {
                crate::events::not_held(&cache, clock).await?;
                crate::xray::read_commits(&*provider, &cache, &id, &node_id, clock)
                    .await
                    .map(|_| ())
            }
            .await;
            Done::XrayRead(id, cache.path().to_owned(), result)
        };
        Some(if user {
            Box::pin(as_user(read))
        } else {
            Box::pin(read)
        })
    }

    /// The tree's PR got a fresh detail (NEX-33): when its head or base
    /// (NEX-382) is not the one the stored commits are for, read them
    /// again, in the lane of that detail read (`user`: the user's). The
    /// base alone changes rarely: GitHub moves it at a retarget, not when
    /// the base branch moves (NEX-387).
    async fn xray_followup<'a>(&self, id: &PrId, user: bool) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        if self.xray_pr.as_ref() != Some(id) {
            return None;
        }
        let (cache, _) = self.shown.clone()?;
        let needed: Result<Option<String>> = async {
            let Some(pr) = cache.pr_handle(id.clone()).await? else {
                return Ok(None);
            };
            let Some(head) = pr.head_sha.as_ref() else {
                return Ok(None);
            };
            let base = pr.seen_base();
            let stored = cache.xray(id.clone()).await?;
            Ok(stored
                .commits
                .is_none_or(|l| l.older(Some(head), base))
                .then_some(pr.node_id.clone()))
        }
        .await;
        match needed {
            Ok(Some(node_id)) => self.read_commits(id.clone(), node_id, user),
            Ok(None) => None,
            Err(error) => {
                // Use the normal completion path to log the error and tell
                // the open tree why its commits could not be refreshed.
                let id = id.clone();
                let path = cache.path().to_owned();
                Some(Box::pin(
                    async move { Done::XrayRead(id, path, Err(error)) },
                ))
            }
        }
    }

    /// One commit's files, in the user lane: the user unfolded it.
    fn read_commit_files<'a>(&self, id: PrId, oid: String) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let clock = self.clock;
        Some(Box::pin(as_user(async move {
            let result = async {
                let pr = cache
                    .pr_handle(id.clone())
                    .await?
                    .ok_or_else(|| Error::NotFound {
                        what: "the PR in the cache".into(),
                    })?;
                crate::events::not_held(&cache, clock).await?;
                crate::xray::read_files(&*provider, &cache, &id, &pr.pr_ref.full_name, &oid, clock)
                    .await
                    .map(|_| ())
            }
            .await;
            Done::CommitFilesRead(id, oid, cache.path().to_owned(), result)
        })))
    }

    /// Commit files that cannot be read now (NEX-33): no connection.
    /// Each view that waits for them hears why.
    async fn files_unread(&self, jobs: Vec<(PrId, String)>) -> bool {
        for (id, oid) in jobs {
            let failed = Update::XrayFailed {
                id,
                oid: Some(oid),
                message: "not connected to the host".into(),
            };
            if !self.send(failed).await {
                return false;
            }
        }
        true
    }

    /// A read for a PR's tree ended (NEX-33): send what is stored now, or
    /// why the read failed. `oid`: a commit's files. `list_running`: a
    /// read of the commits runs still.
    async fn xray_done(
        &self,
        id: PrId,
        oid: Option<String>,
        cache: PathBuf,
        result: Result<()>,
        list_running: bool,
    ) -> bool {
        let Some((shown, _)) = self.shown.clone().filter(|(c, _)| c.path() == cache) else {
            return true; // for an account no longer on screen
        };
        if let Err(e) = result {
            tracing::warn!(
                code = e.code().as_str(),
                "reading a PR's commits or files failed: {}",
                e.log_text()
            );
            return self
                .send(Update::XrayFailed {
                    id,
                    oid,
                    message: e.to_string(),
                })
                .await;
        }
        match shown.xray(id.clone()).await {
            Ok(stored) => {
                self.send(Update::Xray {
                    id,
                    stored: std::sync::Arc::new(stored),
                    reading: list_running,
                    files_of: oid,
                })
                .await
            }
            Err(e) => {
                self.send(Update::XrayFailed {
                    id,
                    oid,
                    message: logged("cannot read the stored x-ray", &e),
                })
                .await
            }
        }
    }

    /// A read of PR `id`'s commits was dropped for another PR's read
    /// (NEX-228): its tree hears that nothing reads now, with what is
    /// stored.
    async fn xray_dropped(&self, id: PrId) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        self.xray_done(id, None, cache.path().to_owned(), Ok(()), false)
            .await
    }

    /// A compare came on screen (NEX-233): send what is stored, and read
    /// it when it is not stored or `refresh` asks (`running`: a read of
    /// it runs already). Returns whether the app is alive, the read, and
    /// the first step of counting when a stored compare needs one.
    async fn open_compare<'a>(
        &mut self,
        id: PrId,
        a: String,
        b: String,
        refresh: bool,
        running: bool,
    ) -> (bool, Option<Pending<'a, P>>, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        self.compare_shown = Some((id.clone(), a.clone(), b.clone()));
        self.count_bytes = 0;
        self.count_slow.clear();
        let failed = |message: String| Update::CompareFailed {
            id: id.clone(),
            a: a.clone(),
            b: b.clone(),
            message,
            counting: false,
        };
        let Some((cache, _)) = self.shown.clone() else {
            return (self.send(failed("no account yet".into())).await, None, None);
        };
        let stored = match cache
            .version_compare(id.clone(), a.clone(), b.clone())
            .await
        {
            Ok(stored) => stored,
            Err(e) => {
                let message = logged("cannot read the stored compare", &e);
                return (self.send(failed(message)).await, None, None);
            }
        };
        let due = refresh || (stored.is_none() && !running);
        let read = if due {
            self.read_compare(id.clone(), a.clone(), b.clone())
        } else {
            None
        };
        let count = match &stored {
            Some(c) if read.is_none() && self.counting_wanted(c) => {
                self.count(id.clone(), a.clone(), b.clone())
            }
            _ => None,
        };
        let alive = self
            .send(Update::Compare {
                id: id.clone(),
                a: a.clone(),
                b: b.clone(),
                compare: stored.map(std::sync::Arc::new),
                reading: read.is_some() || running,
                counting: count.is_some(),
                slow: Vec::new(),
                budget_reached: false,
            })
            .await;
        if due && read.is_none() {
            let more = self.send(failed("not connected to the host".into())).await;
            return (alive && more, None, None);
        }
        (alive, read, count)
    }

    /// A compare's read from the host, in the user lane: the user waits
    /// for it.
    fn read_compare<'a>(&self, id: PrId, a: String, b: String) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let clock = self.clock;
        Some(Box::pin(as_user(async move {
            let result = async {
                crate::events::not_held(&cache, clock).await?;
                crate::xray::compare::read(&*provider, &cache, &id, &a, &b, clock)
                    .await
                    .map(|_| ())
            }
            .await;
            Done::Compared(id, a, b, cache.path().to_owned(), result)
        })))
    }

    /// The compare on screen has files gic counts, and may count now.
    fn counting_wanted(&self, c: &crate::xray::compare::Compare) -> bool {
        self.counting_left(c) && self.count_bytes < crate::xray::compare::COUNT_BUDGET_BYTES
    }

    /// The compare on screen has files left that gic counts.
    fn counting_left(&self, c: &crate::xray::compare::Compare) -> bool {
        self.provider.is_some()
            && self.shows_compare(&c.a, &c.b)
            && !c.to_count_but(&self.count_slow).is_empty()
    }

    fn shows_compare(&self, a: &str, b: &str) -> bool {
        self.compare_shown
            .as_ref()
            .is_some_and(|(_, sa, sb)| sa == a && sb == b)
    }

    /// One step of counting a compare's lines, in the background lane.
    fn count<'a>(&self, id: PrId, a: String, b: String) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let skip = self.count_slow.clone();
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = async {
                crate::events::not_held(&cache, clock).await?;
                crate::xray::compare::count_step(&*provider, &cache, &id, &a, &b, &skip).await
            }
            .await;
            Done::Counted(id, a, b, cache.path().to_owned(), result)
        }))
    }

    /// Send the stored compare of PR `id`, or `failed` when it cannot be
    /// read. `reading`: a read of it runs still.
    async fn send_compare(
        &self,
        cache: &crate::cache::Cache,
        id: PrId,
        a: String,
        b: String,
        reading: bool,
    ) -> (bool, Option<crate::xray::compare::Compare>) {
        match cache
            .version_compare(id.clone(), a.clone(), b.clone())
            .await
        {
            Ok(stored) => {
                let counting = stored.as_ref().is_some_and(|c| self.counting_wanted(c));
                let budget_reached =
                    !counting && stored.as_ref().is_some_and(|c| self.counting_left(c));
                let slow = if self.shows_compare(&a, &b) {
                    self.count_slow.iter().copied().collect()
                } else {
                    Vec::new()
                };
                let alive = self
                    .send(Update::Compare {
                        id,
                        a,
                        b,
                        compare: stored.clone().map(std::sync::Arc::new),
                        reading,
                        counting,
                        slow,
                        budget_reached,
                    })
                    .await;
                (alive, stored.filter(|_| counting))
            }
            Err(e) => {
                let alive = self
                    .send(Update::CompareFailed {
                        id,
                        a,
                        b,
                        message: logged("cannot read the stored compare", &e),
                        counting: false,
                    })
                    .await;
                (alive, None)
            }
        }
    }

    /// A compare's read ended (NEX-233): send what is stored now, or why
    /// the read failed. Returns the first step of counting, when the
    /// compare is on screen and gic counts its lines.
    async fn compare_done<'a>(
        &mut self,
        id: PrId,
        a: String,
        b: String,
        cache: PathBuf,
        result: Result<()>,
    ) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        let Some((shown, _)) = self.shown.clone().filter(|(c, _)| c.path() == cache) else {
            return (true, None); // for an account no longer on screen
        };
        if let Err(e) = result {
            tracing::warn!(
                code = e.code().as_str(),
                "comparing two versions failed: {}",
                e.log_text()
            );
            let alive = self
                .send(Update::CompareFailed {
                    id,
                    a,
                    b,
                    message: crate::xray::compare::failure_text(&e),
                    counting: false,
                })
                .await;
            return (alive, None);
        }
        // A new read starts a new run of counting, for the compare on
        // screen only.
        if self.shows_compare(&a, &b) {
            self.count_bytes = 0;
            self.count_slow.clear();
        }
        let (alive, counting) = self
            .send_compare(&shown, id.clone(), a.clone(), b.clone(), false)
            .await;
        let count = counting.and_then(|_| self.count(id, a, b));
        (alive, count)
    }

    /// A step of counting ended (NEX-233): send the counts, and return
    /// the next step while files are left, the compare is on screen and
    /// the budget holds. `reading`: a read of the same compare runs.
    async fn counted<'a>(
        &mut self,
        id: PrId,
        a: String,
        b: String,
        cache: PathBuf,
        result: Result<crate::xray::compare::Counted>,
        reading: bool,
    ) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        let Some((shown, _)) = self.shown.clone().filter(|(c, _)| c.path() == cache) else {
            return (true, None);
        };
        match result {
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "counting a compare's lines failed: {}",
                    e.log_text()
                );
                let alive = self
                    .send(Update::CompareFailed {
                        id,
                        a,
                        b,
                        message: e.to_string(),
                        counting: true,
                    })
                    .await;
                (alive, None)
            }
            Ok(step) => {
                if self.shows_compare(&a, &b) {
                    self.count_bytes = self.count_bytes.saturating_add(step.bytes);
                    self.count_slow.extend(step.slow.iter().copied());
                }
                let (alive, counting) = self
                    .send_compare(&shown, id.clone(), a.clone(), b.clone(), reading)
                    .await;
                let next = counting
                    .filter(|_| step.more)
                    .and_then(|_| self.count(id, a, b));
                (alive, next)
            }
        }
    }

    /// Send a commit's diff (NEX-258), or why it could not be read. An
    /// answer for an account no longer on screen is dropped.
    async fn commit_diffed(
        &self,
        id: PrId,
        oid: Option<String>,
        cache: PathBuf,
        result: Result<crate::xray::commit_diff::CommitDiff>,
    ) -> bool {
        let ours = cache.as_os_str().is_empty()
            || self.shown.as_ref().is_some_and(|(c, _)| c.path() == cache);
        if !ours {
            return true;
        }
        let update = match result {
            Ok(d) => Update::CommitDiff {
                id,
                steps: std::sync::Arc::new(d.steps),
                at: d.at,
                total: d.total,
                diff: std::sync::Arc::new(d.rows),
            },
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "a commit diff failed: {}",
                    e.log_text()
                );
                Update::CommitDiffFailed {
                    id,
                    oid,
                    message: e.to_string(),
                }
            }
        };
        self.send(update).await
    }

    /// The next part of a line's origin (NEX-234 part 2).
    fn line_step<'a>(&self, origin: crate::xray::line::Origin) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let (provider, keep, clock) = (
            self.provider.clone(),
            Arc::clone(&self.line_keep),
            self.clock,
        );
        Some(Box::pin(as_user(async move {
            let (origin, failed) =
                crate::xray::line::step(provider.as_deref(), &cache, &keep, origin, clock).await;
            Done::LineRead(cache.path().to_owned(), Box::new(origin), failed)
        })))
    }

    /// A part of a line's origin: send it, and read the next. An answer
    /// for an account no longer on screen is dropped.
    async fn line_read<'a>(
        &self,
        cache: PathBuf,
        origin: crate::xray::line::Origin,
        failed: Option<Error>,
    ) -> (bool, Option<Pending<'a, P>>)
    where
        P: 'a,
    {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return (true, None);
        }
        if let Some(e) = failed {
            tracing::warn!(
                code = e.code().as_str(),
                "reading a line's origin failed: {}",
                e.log_text()
            );
        }
        let next = origin
            .reading()
            .then(|| self.line_step(origin.clone()))
            .flatten();
        (self.send(Update::LineOrigin(Arc::new(origin))).await, next)
    }

    /// Send the change since a head (NEX-299), or why it could not be
    /// read. An answer for an account no longer on screen is dropped.
    async fn since_diffed(
        &self,
        id: PrId,
        from: String,
        to: String,
        cache: PathBuf,
        result: Result<crate::xray::since::Since>,
    ) -> bool {
        let ours = cache.as_os_str().is_empty()
            || self.shown.as_ref().is_some_and(|(c, _)| c.path() == cache);
        if !ours {
            return true;
        }
        let update = match result {
            Ok(since) => Update::SinceDiff {
                id,
                from,
                to,
                since: std::sync::Arc::new(since),
            },
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "the change since a review failed: {}",
                    e.log_text()
                );
                Update::SinceDiffFailed {
                    id,
                    from,
                    to,
                    message: e.to_string(),
                }
            }
        };
        self.send(update).await
    }

    /// The next step of a whole compare's diff (NEX-347). `user`: the
    /// user waits for it (the first step).
    fn compare_step<'a>(
        &self,
        mut job: Box<crate::xray::compare_diff::Job>,
        user: bool,
    ) -> Pending<'a, P>
    where
        P: 'a,
    {
        let (provider, shown, clock) = (self.provider.clone(), self.shown.clone(), self.clock);
        let work = async move {
            match shown {
                Some((cache, _)) => {
                    let r = crate::xray::compare_diff::step(
                        provider.as_deref(),
                        &cache,
                        &mut job,
                        clock,
                    )
                    .await;
                    Done::CompareDiffStep(job, cache.path().to_owned(), r)
                }
                None => Done::CompareDiffStep(
                    job,
                    PathBuf::new(),
                    Err(Error::Internal("no account yet".into())),
                ),
            }
        };
        if user {
            Box::pin(as_user(work))
        } else {
            Box::pin(work)
        }
    }

    /// A step of a whole compare's diff ended (NEX-347): send the diff,
    /// or why it failed. Returns the job, to read on, when files are left
    /// and the answer was this account's.
    async fn compare_stepped(
        &self,
        job: Box<crate::xray::compare_diff::Job>,
        cache: PathBuf,
        result: Result<crate::xray::compare_diff::WholeDiff>,
    ) -> (bool, Option<Box<crate::xray::compare_diff::Job>>) {
        let ours = cache.as_os_str().is_empty()
            || self.shown.as_ref().is_some_and(|(c, _)| c.path() == cache);
        if !ours {
            return (true, None);
        }
        let (id, a, b) = (job.id.clone(), job.a.clone(), job.b.clone());
        match result {
            Ok(whole) => {
                let alive = self
                    .send(Update::CompareDiff {
                        id,
                        a,
                        b,
                        whole: std::sync::Arc::new(whole),
                    })
                    .await;
                (alive, Some(job))
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "a whole compare's diff failed: {}",
                    e.log_text()
                );
                let alive = self
                    .send(Update::CompareDiffFailed {
                        id,
                        a,
                        b,
                        message: e.to_string(),
                    })
                    .await;
                (alive, None)
            }
        }
    }

    /// Colour files of the stored diff (NEX-72) as one job. `user`: the
    /// files are on screen, and this is the turn the user asked with
    /// (NEX-154, NEX-169); `None`: they are read ahead, in the background
    /// lane (NEX-156). The loop runs one job of each kind at a time.
    fn colour<'a>(&self, id: PrId, paths: Vec<String>, user: Option<u64>) -> Pending<'a, P>
    where
        P: 'a,
    {
        let shown = self.shown.clone();
        let provider = self.provider.clone();
        let clock = self.clock;
        let job = async move {
            let Some((cache, _)) = shown else {
                return Done::Coloured(
                    id,
                    PathBuf::new(),
                    Err(Error::Internal("no account yet".into())),
                );
            };
            let result = colour_files(provider, &cache, &id, paths, clock).await;
            Done::Coloured(id, cache.path().to_owned(), result)
        };
        match user {
            Some(turn) => Box::pin(crate::provider::as_user_at(turn, job)),
            None => Box::pin(job),
        }
    }

    /// Send a PR's stored Viewed marks, if any (NEX-156).
    async fn stored_viewed(&self, id: &PrId) -> bool {
        let Some((cache, _)) = self.shown.clone() else {
            return true;
        };
        match cache.get_pr_viewed(id.clone()).await {
            Ok(Some(v)) => {
                self.send(Update::Viewed {
                    id: id.clone(),
                    viewed: std::sync::Arc::new(v),
                })
                .await
            }
            Ok(None) => true,
            Err(e) => {
                self.send(Update::ViewedFailed {
                    id: id.clone(),
                    message: logged("cannot read the viewed marks", &e),
                })
                .await
            }
        }
    }

    /// Read the viewer's Viewed marks from the host and store them
    /// (NEX-156), with the PR's whole file list (NEX-173). The diff shows
    /// them, so the user lane. `None` without an account or a host.
    fn read_viewed<'a>(&self, id: PrId) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let clock = self.clock;
        Some(Box::pin(crate::provider::as_user_at(
            self.diff_turn,
            async move {
                let result = async {
                    crate::events::not_held(&cache, clock).await?;
                    read_viewed_and_files(&*provider, &cache, &id, clock, Vec::new()).await?;
                    cache
                        .get_pr_viewed(id.clone())
                        .await?
                        .ok_or_else(|| Error::Internal("the stored marks are gone".into()))
                }
                .await;
                Done::ViewedRead(id, cache.path().to_owned(), result)
            },
        )))
    }

    /// Read the open PR's whole file list when it wants one (NEX-173):
    /// the same read as the diff's Viewed marks, in the background lane.
    async fn read_open_files<'a>(&self) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let (id, _) = self.open_pr.clone()?;
        match cache.pr_file_count(id.clone()).await {
            Ok(Some((summary, list))) if files_wanted_of(&summary, list) => {}
            Ok(_) => return None,
            Err(e) => {
                tracing::warn!("cannot read the open PR's files: {}", e.log_text());
                return None;
            }
        }
        // Not while a rate limit any process stored holds (NEX-371).
        if let Err(e) = crate::events::not_held(&cache, self.clock).await {
            tracing::debug!("the open PR's files wait: {}", e.log_text());
            return None;
        }
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = read_viewed_and_files(&*provider, &cache, &id, clock, Vec::new()).await;
            Done::FilesRead(id, cache.path().to_owned(), result)
        }))
    }

    /// The open PR's base drift (NEX-387), read in the background lane:
    /// after a detail read the user asked for (open, `r`), or when the
    /// stored drift is not for the PR's head and base and no read of it
    /// failed in the last `DRIFT_RETRY`. Not while a rate limit holds:
    /// this process's backoff, or one any process stored (NEX-417). A
    /// merged PR has no drift: its first release then (#42).
    async fn read_open_drift<'a>(&self, user: bool) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let (id, _) = self.open_pr.clone()?;
        let now = (self.clock)();
        if self.backoff_until_ms.is_some_and(|until| until > now) {
            return None;
        }
        match crate::events::rate_limit_held(&cache, self.clock).await {
            Ok(None) => {}
            Ok(Some(_)) => return None,
            Err(e) => {
                tracing::warn!("cannot read the rate-limit wait: {}", e.log_text());
                return None;
            }
        }
        let (summary, drift) = match cache.pr_drift_kind(id.clone()).await {
            Ok(Some(read)) => read,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!("cannot read the open PR's base drift: {}", e.log_text());
                return None;
            }
        };
        if summary.state == gic_proto::PrState::Merged {
            return self.read_open_first_release(cache, provider, id, now).await;
        }
        let target = crate::drift::Target::of(&summary)?;
        let wanted = match &drift {
            Some(crate::cache::DriftKind::NotRead { failed }) => {
                user || failed
                    .as_ref()
                    .is_none_or(|f| f.at_ms + ms(DRIFT_RETRY) <= now)
            }
            Some(crate::cache::DriftKind::Read) => user,
            None => false,
        };
        if !wanted {
            return None;
        }
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = crate::drift::read(&*provider, &cache, &target, clock, None).await;
            Done::DriftRead(id, cache.path().to_owned(), result)
        }))
    }

    /// The first release of the open PR (#42), a merged one that Landed
    /// does not hold, when the stored answer is due
    /// (`first_release::Target::due`). Not when the GraphQL budget is low.
    async fn read_open_first_release<'a>(
        &self,
        cache: Cache,
        provider: Arc<P>,
        id: PrId,
        now: i64,
    ) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        if (provider.graphql_budget()).is_some_and(|b| !b.allows_background(now)) {
            return None;
        }
        let warn = |e: Error| {
            tracing::warn!("cannot look up the PR's first release: {}", e.log_text());
        };
        let target = (cache.first_release_target(id.clone()).await)
            .map_err(warn)
            .ok()??;
        if !target.due(now) {
            return None;
        }
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = crate::first_release::read(&*provider, &cache, &target, clock).await;
            Done::FirstReleaseRead(id, cache.path().to_owned(), result)
        }))
    }

    /// How long the merged PRs of the open PR's repo waited for a first
    /// review (#891), read in the background lane: only for a PR that
    /// waits for review, in a repo of my world, at most once a day per
    /// repo (`review_wait::READ_EVERY_MS`, failed reads too). Not while a
    /// rate limit holds, nor when the GraphQL budget is low. Never in the
    /// frame, never in `get_pr`: the PR's read only reads what is stored.
    async fn read_open_review_wait<'a>(&self) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let (cache, _) = self.shown.clone()?;
        let provider = self.provider.clone()?;
        let (id, _) = self.open_pr.clone()?;
        let now = (self.clock)();
        if self.backoff_until_ms.is_some_and(|until| until > now) {
            return None;
        }
        let warn = |e: Error| {
            tracing::warn!("cannot plan the review wait read: {}", e.log_text());
        };
        match crate::events::rate_limit_held(&cache, self.clock).await {
            Ok(None) => {}
            Ok(Some(_)) => return None,
            Err(e) => {
                warn(e);
                return None;
            }
        }
        // Only while it waits for review: when `get_pr` fills
        // `PrView::review_wait`.
        let (summary, waits) = match cache.pr_waits_for_review(id.clone()).await {
            Ok(Some(read)) => read,
            Ok(None) => return None,
            Err(e) => {
                warn(e);
                return None;
            }
        };
        if !waits {
            return None;
        }
        let branch = summary.details.as_ref()?.base_ref.clone()?;
        let repo = id.repo_db_id;
        let since = now - ms(crate::events::STAY);
        match cache.world_repos(since).await {
            Ok(world) if world.contains(&repo) => {}
            Ok(_) => return None,
            Err(e) => {
                warn(e);
                return None;
            }
        }
        match cache.review_wait_read_ms(repo).await {
            // A stored time far ahead is from before a clock step.
            Ok(Some(last))
                if last + crate::review_wait::READ_EVERY_MS > now
                    && last <= now + crate::time::CLOCK_STEP_MS =>
            {
                return None;
            }
            Ok(_) => {}
            Err(e) => {
                warn(e);
                return None;
            }
        }
        if provider
            .graphql_budget()
            .is_some_and(|b| !b.allows_background(now))
        {
            tracing::info!("review wait: not read, the GraphQL budget is low");
            return None;
        }
        let full_name = summary.pr_ref.full_name.clone();
        let clock = self.clock;
        Some(Box::pin(async move {
            let result =
                crate::review_wait::read(&*provider, &cache, repo, &full_name, &branch, clock)
                    .await;
            Done::ReviewWaitRead(id, cache.path().to_owned(), result)
        }))
    }

    /// The review wait of the open PR's repo was read (#891): show the PR
    /// again, and what is followed (#958). A host error is stored with the
    /// read; only a cache error is here. A rate limit holds the account's
    /// reads, as the drift read's.
    async fn review_wait_read(
        &mut self,
        id: PrId,
        cache: PathBuf,
        result: Result<crate::review_wait::Outcome>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        let stored = match result {
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "cannot store the review wait: {}",
                    e.log_text()
                );
                false
            }
            Ok(crate::review_wait::Outcome {
                retry_after_secs: Some(secs),
                ..
            }) => {
                self.account_limited(secs).await;
                true
            }
            Ok(_) => true,
        };
        // Following shows the same stored read (#958): send it now, or its
        // line keeps the old number until its next read. At most once a
        // day per repo (`review_wait::READ_EVERY_MS`).
        if stored {
            self.send_followed();
        }
        if self.open_pr.as_ref().is_some_and(|(o, _)| *o == id) {
            self.show_open_pr().await
        } else {
            true
        }
    }

    /// The open PR's base drift was read (NEX-387): show the PR again.
    /// A host error is stored with the drift; only a cache error is here.
    /// A rate limit binds the whole account: extend the wait and store it
    /// for other processes, as the diff read ahead does (review of #580).
    async fn drift_read(
        &mut self,
        id: PrId,
        cache: PathBuf,
        result: Result<crate::drift::Outcome>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        match result {
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "cannot store the base drift: {}",
                e.log_text()
            ),
            Ok(crate::drift::Outcome {
                retry_after_secs: Some(secs),
                ..
            }) => {
                self.account_limited(secs).await;
            }
            Ok(_) => {}
        }
        if self.open_pr.as_ref().is_some_and(|(o, _)| *o == id) {
            self.show_open_pr().await
        } else {
            true
        }
    }

    /// The open PR's first release was read (#42): show the PR again. A
    /// read that failed stored nothing, and the view keeps what it says.
    async fn first_release_read(&mut self, id: PrId, cache: PathBuf, result: Result<()>) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        if let Err(e) = result {
            tracing::warn!(
                code = e.code().as_str(),
                "first release not read: {}",
                e.log_text()
            );
            if let Error::RateLimited {
                retry_after_secs, ..
            } = e
            {
                self.account_limited(retry_after_secs).await;
            }
            return true;
        }
        match self.open_pr.as_ref().is_some_and(|(o, _)| *o == id) {
            true => self.show_open_pr().await,
            false => true,
        }
    }

    /// The open PR's file list was read (NEX-173): show it, or say why
    /// it failed.
    async fn files_read(&self, id: PrId, cache: PathBuf, result: Result<()>) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        match result {
            Ok(()) if self.open_pr.as_ref().is_some_and(|(o, _)| *o == id) => {
                self.show_open_pr().await
            }
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "reading the PR's files failed: {}",
                    e.log_text()
                );
                self.send(Update::FilesFailed {
                    id,
                    message: e.to_string(),
                })
                .await
            }
        }
    }

    async fn viewed_read(
        &self,
        id: PrId,
        cache: PathBuf,
        result: Result<crate::diff::ViewedFiles>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        let u = match result {
            Ok(viewed) => Update::Viewed {
                id,
                viewed: std::sync::Arc::new(viewed),
            },
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "reading viewed marks failed: {}",
                    e.log_text()
                );
                Update::ViewedFailed {
                    id,
                    message: e.to_string(),
                }
            }
        };
        self.send(u).await
    }

    /// `ahead`: the files are not on screen, so nobody waits to hear why
    /// they have no colour.
    async fn coloured(
        &self,
        id: PrId,
        cache: PathBuf,
        result: Result<Coloured>,
        ahead: bool,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        let u = match result {
            Ok(c) => Update::Colours {
                id,
                head_oid: c.head_oid,
                files: c.files,
            },
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "reading files for syntax colour failed: {}",
                    e.log_text()
                );
                if ahead {
                    return true;
                }
                Update::ColoursFailed {
                    id,
                    message: e.to_string(),
                }
            }
        };
        self.send(u).await
    }

    /// Start the browser on `page` of the account's host, in a worker: a
    /// launcher can take a while, and must never hold the loop.
    async fn browse(&self, page: crate::web::Page) -> bool {
        let Some((cache, _)) = &self.shown else {
            return self
                .send(Update::BrowseFailed {
                    message: "no account yet".into(),
                })
                .await;
        };
        let Some(url) = crate::web::url(&page, &cache.account().host) else {
            return self
                .send(Update::BrowseFailed {
                    message: "nothing to open: the item has no page".into(),
                })
                .await;
        };
        // A place in a diff adds 70 characters that nobody reads: the
        // message names the page, and `y` copies the whole link.
        let shown = crate::web::without_place(&url).to_owned();
        if !self.send(Update::Browsing { url: shown.clone() }).await {
            return false;
        }
        let updates = self.updates.clone();
        tokio::spawn(async move {
            let opened = tokio::task::spawn_blocking({
                let url = url.clone();
                move || crate::web::open(&url)
            })
            .await
            .unwrap_or_else(|e| Err(crate::error::stopped_words("the browser worker", &e)));
            let message = match opened {
                Ok(crate::web::Opened::Started) => return,
                Ok(crate::web::Opened::NoDisplay) => {
                    format!("no display to open a browser on; open it yourself: {shown}")
                }
                Err(e) => {
                    tracing::warn!("opening the browser failed: {e}");
                    format!("cannot open the browser: {e}; the page is {shown}")
                }
            };
            let _ = updates.send(Update::BrowseFailed { message }).await;
        });
        true
    }

    /// Copy `page`'s URL or label, in a worker: a clipboard tool can take
    /// a while, and must never hold the loop.
    async fn copy(&self, page: crate::web::Page, what: CopyWhat) -> bool {
        let host = self.shown.as_ref().map(|(cache, _)| &cache.account().host);
        let text = crate::web::copy_text(&page, &what, host);
        let Some(text) = text else {
            return self
                .send(Update::CopyFailed {
                    message: "nothing to copy: the item has no page".into(),
                })
                .await;
        };
        let updates = self.updates.clone();
        tokio::spawn(async move {
            let copied = tokio::task::spawn_blocking({
                let text = text.clone();
                move || crate::clip::copy(&text)
            })
            .await
            .unwrap_or_else(|e| Err(crate::error::stopped_words("the copy worker", &e)));
            let u = match copied {
                Ok(how) => Update::Copied { text, how },
                Err(e) => Update::CopyFailed {
                    message: format!("cannot copy {text}: {e}"),
                },
            };
            let _ = updates.send(u).await;
        });
        true
    }

    /// Write the `[ui]` keys on the blocking pool (NEX-256). The answer
    /// says where, or why not; the log gets the kind of error only (the
    /// config can name private repos).
    async fn save_theme(&self, saved: crate::config::ThemeSettings) -> bool {
        let updates = self.updates.clone();
        let Some(path) = self.config_file.clone() else {
            tokio::spawn(async move {
                let message = "no config file in this run".to_owned();
                let _ = updates.send(Update::ThemeNotSaved { message }).await;
            });
            return true;
        };
        // Taken here, on the loop, so the writes keep the order of the
        // commands; the lock is fair. The writer holds it until its answer
        // is sent, so the answers keep that order too: the app keeps what
        // the file holds from them (CI on #423).
        let turn = std::sync::Arc::clone(&self.theme_writes).lock_owned().await;
        tokio::spawn(async move {
            let written = tokio::task::spawn_blocking({
                let path = path.clone();
                // The user's words, and the log's (no paths, no text).
                move || {
                    crate::config::set_theme(&path, saved)
                        .map_err(|e| (e.to_string(), format!("{:?}", e.code())))
                }
            })
            .await
            .unwrap_or_else(|e| {
                let words = crate::error::stopped_words("the config writer", &e);
                Err((words.clone(), words))
            });
            let u = match written {
                Ok(()) => Update::ThemeSaved { saved, path },
                Err((words, log)) => {
                    tracing::warn!("cannot write the theme: {log}");
                    Update::ThemeNotSaved {
                        message: format!("theme not saved: {words}"),
                    }
                }
            };
            let _ = updates.send(u).await;
            drop(turn);
        });
        true
    }

    /// Copy text gic built (the doctor report, NEX-153), in a worker.
    /// Its lines are cleaned: no control character reaches a paste.
    fn copy_text(&self, text: String) -> bool {
        let text = text
            .lines()
            .map(crate::text::clean)
            .collect::<Vec<_>>()
            .join("\n");
        let updates = self.updates.clone();
        tokio::spawn(async move {
            let copied = tokio::task::spawn_blocking({
                let text = text.clone();
                move || crate::clip::copy(&text)
            })
            .await
            .unwrap_or_else(|e| Err(crate::error::stopped_words("the copy worker", &e)));
            let u = match copied {
                Ok(how) => Update::Copied { text, how },
                Err(e) => Update::CopyFailed {
                    message: format!("cannot copy the text: {e}"),
                },
            };
            let _ = updates.send(u).await;
        });
        true
    }

    /// Run doctor (NEX-153). It runs gh, reads every cache and, with
    /// `--online` or `--verify`, asks the host: all on the blocking pool,
    /// so the loop and the UI never wait for it.
    async fn doctor(&self, args: crate::grammar::DoctorArgs) -> bool {
        let Some(runner) = self.doctor.clone() else {
            return self
                .send(Update::DoctorFailed(
                    "doctor runs in a shell here: gic doctor".into(),
                ))
                .await;
        };
        let updates = self.updates.clone();
        tokio::spawn(async move {
            let u = match tokio::task::spawn_blocking(move || runner.shown(&args)).await {
                Ok(shown) => Update::Doctor(Arc::new(shown)),
                Err(e) => {
                    let words = crate::error::stopped_words("the doctor worker", &e);
                    tracing::warn!("{words}");
                    Update::DoctorFailed(words)
                }
            };
            let _ = updates.send(u).await;
        });
        true
    }

    /// When the open PR's detail is due, while the user is here.
    fn detail_wake_ms(&self) -> Option<i64> {
        if self.open_pr.is_none() || self.provider.is_none() || self.blocked {
            return None;
        }
        if self.presence() != Presence::Here {
            return None; // paused while away
        }
        let next = self.detail_next_ms?;
        // The wait of a failed sync is its section's (#934): it holds the
        // read that repeats, not one the user asks for, as with a diff.
        let failed = self.failed_sync.map(|(end, _)| end);
        let wait = self
            .backoff_until_ms
            .filter(|until| self.detail_user.is_none() || failed != Some(*until));
        Some(next.max(wait.unwrap_or(next)))
    }

    /// When the next prefetch may start (NEX-94): only with PRs wanted, a
    /// connection, the user here, no backoff, and room in the hour.
    fn prefetch_wake_ms(&self) -> Option<i64> {
        if self.prefetch_wanted.is_empty() || self.provider.is_none() || self.blocked {
            return None;
        }
        if self.presence() != Presence::Here {
            return None; // paused while away
        }
        let mut at = self.prefetch_next_ms?;
        at = at.max(self.prefetch_wanted_at + ms(PREFETCH_DWELL));
        // The token's GraphQL budget is shared: under its reserve,
        // prefetch waits for the window's end (#459). The user's reads
        // do not.
        if let Some(b) = self.provider.as_ref().and_then(|p| p.graphql_budget())
            && !b.allows_background((self.clock)())
        {
            at = at.max(b.reset_ms);
        }
        at = at.max(self.backoff_until_ms.unwrap_or(at));
        if self.prefetch_starts.len() >= PREFETCH_PER_HOUR
            && let Some(oldest) = self.prefetch_starts.front()
        {
            at = at.max(oldest + ms(HOUR));
        }
        Some(at)
    }

    /// The preview pane shows the PR `job` reads by number.
    fn preview_shows(&self, job: &Prefetching) -> bool {
        matches!(&self.preview, Some(Previewing::Number(n)) if job.reads_number(&n.repo, n.number))
    }

    /// One first page, only for a section with no rows and no prior
    /// sync attempt. A warm page never prunes or claims freshness.
    fn start_warm<'a>(&mut self) -> Option<(PathBuf, String, Pending<'a, P>)>
    where
        P: 'a,
    {
        let section = self.warm_queue.pop_front()?;
        if section.key == self.sections[self.visible].key {
            return None;
        }
        let provider = self.provider.clone()?;
        let (cache, _) = self.shown.clone()?;
        let path = cache.path().to_owned();
        let key = section.key.clone();
        let clock = self.clock;
        let job = Box::pin(async move {
            let result = async {
                let before = cache.section(section.key.clone(), 1).await?;
                if !before.prs.is_empty() || before.sync.is_some() {
                    return Ok(());
                }
                // A hold stored by another process also binds sections
                // that have no schedule row. Skip this optional read.
                if crate::events::rate_limit_held(&cache, clock)
                    .await?
                    .is_some()
                {
                    return Ok(());
                }
                let started = clock();
                let result = provider
                    .search_prs_paged(
                        &section.search_query(),
                        crate::provider::Paging {
                            first: Some(FIRST_PAGE),
                            pages: Some(1),
                            each: None,
                        },
                    )
                    .await;
                match result {
                    Ok(found) => {
                        cache
                            .record_section_page(section.key.clone(), started, found.prs)
                            .await?;
                        Ok(())
                    }
                    Err(e) => {
                        let next = schedule::backoff(&e, 1, schedule::random_unit())
                            .map(|d| clock() + ms(d));
                        cache
                            .record_section_failure(section.key.clone(), started, &e, next)
                            .await?;
                        hold_on_rate_limit(&cache, &section.key, &e, clock).await;
                        Err(e)
                    }
                }
            }
            .await;
            Done::Warmed(section.key, result)
        });
        Some((path, key, job))
    }

    /// The account, selection and competing detail reads for this lookup.
    fn prefetch_context(
        &self,
        busy: Option<&PrId>,
        finding: Option<&PrNumber>,
    ) -> Option<PrefetchContext> {
        Some(PrefetchContext {
            cache: self.shown.as_ref()?.0.path().to_owned(),
            wanted: self.prefetch_wanted.clone(),
            preview: self.preview.clone(),
            open: self.open_pr.as_ref().map(|(id, _)| id.clone()),
            busy: busy.cloned(),
            finding: finding.cloned(),
            preview_fetching: self.preview_fetching.clone(),
        })
    }

    fn prune_prefetch_starts(&mut self, now: i64) {
        while self
            .prefetch_starts
            .front()
            .is_some_and(|t| *t <= now - ms(HOUR))
        {
            self.prefetch_starts.pop_front();
        }
    }

    fn selected_prefetch(&self, busy: Option<&PrId>) -> Option<PrefetchWant> {
        match (&self.preview, self.prefetch_wanted.first()) {
            (Some(Previewing::Id(id)), Some(want @ PrefetchWant::Id(wanted)))
                if wanted == id
                    && self.open_pr.as_ref().is_none_or(|(open, _)| open != id)
                    && Some(id) != busy =>
            {
                Some(want.clone())
            }
            (Some(Previewing::Number(pr)), Some(want @ PrefetchWant::Number { repo, number }))
                if pr.number == *number && pr.repo.eq_ignore_ascii_case(repo) =>
            {
                // The cache resolves this wish and applies open/busy ID
                // exclusions before returning its complete-detail time.
                Some(want.clone())
            }
            _ => None,
        }
    }

    /// Read scheduling facts without holding command dispatch. This
    /// lookup consumes no host request or hourly slot.
    fn plan_prefetch<'a>(
        &mut self,
        busy: Option<&PrId>,
        finding: Option<&PrNumber>,
    ) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let now = (self.clock)();
        self.prune_prefetch_starts(now);
        if self.prefetch_starts.len() >= PREFETCH_PER_HOUR {
            return None;
        }
        let Some((cache, _)) = self.shown.clone() else {
            self.prefetch_next_ms = Some(now + ms(PREFETCH_RECHECK));
            return None;
        };
        let context = self.prefetch_context(busy, finding)?;
        // Resolve ID and number wishes in the cache so an excluded PR
        // does not hold up the rows behind it (NEX-381).
        let skip = context
            .open
            .iter()
            .chain(context.busy.iter())
            .cloned()
            .collect();
        let wanted = context
            .wanted
            .iter()
            .filter(|w| !self.prefetch_failed.iter().any(|f| f.holds(w, now)))
            .filter(|w| match w {
                PrefetchWant::Id(_) => true,
                PrefetchWant::Number { repo, number } => {
                    let user_reads =
                        |n: &PrNumber| n.number == *number && n.repo.eq_ignore_ascii_case(repo);
                    !context.finding.as_ref().is_some_and(user_reads)
                        && !context.preview_fetching.as_ref().is_some_and(user_reads)
                }
            })
            .cloned()
            .collect();
        let selected = self.selected_prefetch(busy);
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = async {
                let plan = cache.prefetch_plan(wanted, skip, selected).await?;
                // Check after the lookup: it may have waited for the reader.
                if let Some(e) = crate::events::rate_limit_held(&cache, clock).await? {
                    return Err(e);
                }
                Ok(plan)
            }
            .await;
            Done::PrefetchPlanned(context, result)
        }))
    }

    /// Accept a lookup only for the current account and selection. Focus,
    /// dwell, backoff and budget can have changed while the cache worked.
    fn start_prefetch<'a>(
        &mut self,
        context: PrefetchContext,
        result: Result<crate::cache::PrefetchPlan>,
        busy: Option<&PrId>,
        finding: Option<&PrNumber>,
    ) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let now = (self.clock)();
        if self.prefetch_context(busy, finding).as_ref() != Some(&context) {
            self.prefetch_next_ms = Some(now);
            return None;
        }
        if self.prefetch_wake_ms().is_none_or(|at| at > now) {
            return None;
        }
        let (Some(provider), Some((cache, _))) = (self.provider.clone(), self.shown.clone()) else {
            self.prefetch_next_ms = Some(now + ms(PREFETCH_RECHECK));
            return None;
        };
        let plan = match result {
            Ok(plan) => plan,
            Err(e) => {
                self.prefetched(&Err::<(), _>(e));
                return None;
            }
        };
        self.prune_prefetch_starts(now);
        let selected = self.selected_prefetch(busy);
        let mut picks = plan.picks;
        let mut next = now + ms(PREFETCH_RECHECK);
        if let (Some(want), Some((id, node, fetched))) = (selected, plan.selected) {
            let due = if fetched > now.saturating_add(crate::time::CLOCK_STEP_MS) {
                now
            } else {
                fetched.saturating_add(ms(schedule::FOCUSED))
            };
            next = next.min(due);
            if due <= now && !picks.iter().any(|(_, read)| matches!(read, PrefetchRead::Detail { id: picked, .. } if *picked == id)) {
                picks.insert(0, (want, PrefetchRead::Detail { id, node_id: node }));
            }
        }
        if picks.is_empty() {
            self.prefetch_next_ms = Some(next);
            return None;
        }
        let room = PREFETCH_PER_HOUR - self.prefetch_starts.len();
        // The selected row (first wanted) gets its own request. A batch
        // must not hold its preview behind its neighbours.
        let take = if picks
            .first()
            .is_some_and(|(id, _)| self.prefetch_wanted.first() == Some(id))
        {
            1
        } else {
            crate::provider::DETAIL_BATCH
        };
        let picks: Vec<_> = picks.into_iter().take(room.min(take)).collect();
        self.prefetch_starts
            .extend(std::iter::repeat_n(now, picks.len()));
        self.prefetch_next_ms = None;
        let jobs: Vec<Prefetching> = picks
            .iter()
            .map(|(want, read)| Prefetching {
                want: want.clone(),
                id: match read {
                    PrefetchRead::Detail { id, .. } => Some(id.clone()),
                    PrefetchRead::Number => None,
                },
            })
            .collect();
        self.prefetching = jobs.clone();
        // A PR the cache does not hold goes alone, by number.
        let by_number = match picks.as_slice() {
            [(PrefetchWant::Number { repo, number }, PrefetchRead::Number)] => {
                Some((repo.clone(), *number))
            }
            _ => None,
        };
        let (ids, nodes): (Vec<PrId>, Vec<String>) = picks
            .into_iter()
            .filter_map(|(_, read)| match read {
                PrefetchRead::Detail { id, node_id } => Some((id, node_id)),
                PrefetchRead::Number => None,
            })
            .unzip();
        let clock = self.clock;
        Some(Box::pin(async move {
            let started = clock();
            let result = match by_number {
                // In the background lane: never `as_user`.
                Some((repo, number)) => Ok(vec![
                    fetch_by_number(provider.as_ref(), &cache, clock, &repo, number).await,
                ]),
                None => match provider.pr_details(&nodes).await {
                    Ok(details) if details.len() == ids.len() => {
                        let mut results = Vec::with_capacity(ids.len());
                        for (id, detail) in ids.iter().zip(details) {
                            let result = match detail {
                                Ok(d)
                                    if d.pr.repo.db_id == id.repo_db_id
                                        && d.pr.number == id.number =>
                                {
                                    cache
                                        .record_pr_detail(started, d)
                                        .await
                                        .map(|()| id.clone())
                                }
                                Ok(_) => {
                                    Err(Error::Internal("detail batch returned another PR".into()))
                                }
                                Err(e) => Err(e),
                            };
                            results.push(result);
                        }
                        Ok(results)
                    }
                    Ok(_) => Err(Error::Internal(
                        "detail batch returned another row count".into(),
                    )),
                    Err(e) => Err(e),
                },
            };
            // A limit binds every process using this account, whether
            // it came from a batch or from a single by-number read.
            match &result {
                Err(e) => crate::events::hold_rate_limit(&cache, e, clock).await,
                Ok(results) => {
                    for e in results.iter().filter_map(|r| r.as_ref().err()) {
                        crate::events::hold_rate_limit(&cache, e, clock).await;
                    }
                }
            }
            Done::Prefetched(jobs, cache.path().to_owned(), result)
        }))
    }

    /// Start a resync of `repo` or of my whole world (NEX-92).
    fn start_resync<'a>(&mut self, repo: Option<String>) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let Some(provider) = self.provider.clone() else {
            self.events_problem = Some("cannot resync: not connected to the host".into());
            self.events_stopped_ms = None;
            return None;
        };
        let (cache, _) = self.shown.clone()?;
        let clock = self.clock;
        Some(Box::pin(async move {
            let result = crate::events::resync(&*provider, &cache, repo.as_deref(), clock)
                .await
                .map(|done| {
                    done.into_iter()
                        .map(|(name, r)| (name, r.map(|_| ()).map_err(|e| e.to_string())))
                        .collect()
                });
            Done::Resynced(cache.path().to_owned(), result)
        }))
    }

    /// A resync ended: the feeds say so when a repo failed.
    fn resynced(&mut self, result: Result<Vec<(String, std::result::Result<(), String>)>>) {
        self.events_stopped_ms = None;
        self.events_problem = match result {
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "the resync stopped: {}",
                    e.log_text()
                );
                Some(format!("the resync stopped: {e}"))
            }
            Ok(done) => {
                let failed: Vec<&(String, std::result::Result<(), String>)> =
                    done.iter().filter(|(_, r)| r.is_err()).collect();
                tracing::info!(repos = done.len(), failed = failed.len(), "resync ended");
                failed.first().map(|(name, r)| {
                    format!(
                        "the resync failed for {} of {} repos; {name}: {}",
                        failed.len(),
                        done.len(),
                        r.as_ref().err().map_or("", String::as_str)
                    )
                })
            }
        };
    }

    /// A newer preview drops this read. Queued cache reads then skip work.
    fn read_preview<'a>(&self) -> Option<Pending<'a, P>> {
        let what = self.preview.clone()?;
        let cache = self.shown.as_ref()?.0.clone();
        Some(Box::pin(async move {
            let result = match &what {
                Previewing::Id(id) => cache
                    .get_pr_preview(id.clone())
                    .await
                    .map(|pr| PreviewRead::Pr(pr.map(Box::new))),
                Previewing::Number(n) => cache
                    .get_pr_preview_by_number(n.repo.clone(), n.number)
                    .await
                    .map(|pr| PreviewRead::Pr(pr.map(Box::new))),
                Previewing::Commit { repo, oid } => cache
                    .landing_runs(repo.clone(), oid.clone())
                    .await
                    .map(|runs| PreviewRead::Runs(Box::new(runs))),
            };
            Done::Previewed(what, cache, result)
        }))
    }

    /// Ask for a new preview. A host read that waits for another PR is
    /// dropped: the user moved on (founder, 2026-11-05).
    fn want_preview(&mut self, what: Previewing) {
        if self
            .preview_fetch_next
            .as_ref()
            .is_some_and(|n| !matches!(&what, Previewing::Number(w) if w == n))
        {
            self.preview_fetch_next = None;
        }
        self.preview = Some(what);
    }

    async fn preview_done(
        &self,
        what: Previewing,
        cache: Cache,
        result: Result<PreviewRead>,
    ) -> bool {
        if self.preview.as_ref() != Some(&what)
            || self.shown.as_ref().is_none_or(|(current, _)| {
                current.path() != cache.path() || current.built_for() != cache.built_for()
            })
        {
            return true;
        }
        let result = result.inspect_err(|e| {
            tracing::warn!(
                code = e.code().as_str(),
                "cannot read the preview: {}",
                e.log_text()
            );
        });
        let u = match (what, result) {
            (Previewing::Id(id), Ok(PreviewRead::Pr(pr))) => Update::Preview { id, pr },
            (Previewing::Id(id), Err(e)) => Update::PreviewFailed {
                id,
                message: e.to_string(),
            },
            (Previewing::Number(pr), Ok(PreviewRead::Pr(view))) => {
                Update::PreviewNumber { pr, view }
            }
            (Previewing::Number(pr), Err(e)) => Update::PreviewNumberFailed {
                pr,
                message: e.to_string(),
                from_host: false,
            },
            (Previewing::Commit { .. }, Ok(PreviewRead::Runs(runs))) => {
                Update::LandingRuns(Arc::new(*runs))
            }
            (Previewing::Commit { repo, oid }, Err(e)) => Update::LandingRunsFailed {
                repo,
                oid,
                message: e.to_string(),
            },
            (_, Ok(_)) => unreachable!("each preview reads its own kind"),
        };
        self.send(u).await
    }

    /// Read a preview's PR from the host and store it, as `find` does
    /// (founder, 2026-11-05). `None`: no account or no host yet; the
    /// answer says so.
    async fn fetch_preview<'a>(&mut self, pr: PrNumber) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let failed = |message: &str| Update::PreviewNumberFailed {
            pr: pr.clone(),
            message: message.into(),
            from_host: true,
        };
        let Some((cache, _)) = self.shown.clone() else {
            self.send(failed(self.no_account())).await;
            return None;
        };
        let Some(provider) = self.provider.clone() else {
            self.send(failed("not connected to the host")).await;
            return None;
        };
        self.preview_fetching = Some(pr.clone());
        let clock = self.clock;
        // The user waits for it, as for a `:` bar read (NEX-154).
        Some(Box::pin(as_user(async move {
            let result = async {
                let id =
                    fetch_by_number(provider.as_ref(), &cache, clock, &pr.repo, pr.number).await?;
                cache
                    .get_pr_preview(id)
                    .await?
                    .map(Box::new)
                    .ok_or_else(|| Error::Internal("the fetched PR is not in the cache".into()))
            }
            .await;
            Done::PreviewFetched(pr, cache.path().to_owned(), result)
        })))
    }

    async fn preview_fetched(
        &mut self,
        pr: PrNumber,
        cache: PathBuf,
        result: Result<Box<PrPreview>>,
    ) -> bool {
        self.preview_fetching = None;
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true; // for an account no longer on screen
        }
        self.preview_refresh(
            &Prefetching {
                want: PrefetchWant::Number {
                    repo: pr.repo.clone(),
                    number: pr.number,
                },
                id: result.as_ref().ok().map(|view| view.summary.id.clone()),
            },
            result.as_ref().err(),
        )
        .await;
        let u = match result {
            Ok(view) => Update::PreviewNumber {
                pr,
                view: Some(view),
            },
            Err(e) => Update::PreviewNumberFailed {
                pr,
                message: logged("cannot read the PR to preview", &e),
                from_host: true,
            },
        };
        self.send(u).await
    }

    /// Only the selected preview reports optional host work. A failed
    /// neighbour must not put a warning on a different PR.
    async fn preview_refresh(&self, job: &Prefetching, error: Option<&Error>) -> bool {
        let want = match &self.preview {
            Some(Previewing::Id(id)) if job.reads(id) => PrefetchWant::Id(id.clone()),
            Some(Previewing::Number(pr)) if job.reads_number(&pr.repo, pr.number) => {
                PrefetchWant::Number {
                    repo: pr.repo.clone(),
                    number: pr.number,
                }
            }
            _ => return true,
        };
        self.send(Update::PreviewRefresh {
            want,
            error: error.map(ToString::to_string),
        })
        .await
    }

    /// Send the open PR as stored now, and the issues it closes (its
    /// Fixes line follows a new read of its links, NEX-422).
    async fn show_open_pr(&self) -> bool {
        let (Some((cache, _)), Some((id, _))) = (&self.shown, &self.open_pr) else {
            return true;
        };
        match cache.get_pr(id.clone()).await {
            Ok(Some(pr)) => {
                let pr = cache.with_main_ci_history(pr).await;
                let links = pr_links(&pr);
                self.send(Update::Pr(Box::new(pr))).await
                    && self.send_pr_fixes(cache, id.clone(), links).await
            }
            Ok(None) => true,
            Err(e) => {
                tracing::warn!("cannot read the open PR: {}", e.log_text());
                true
            }
        }
    }

    /// A prefetch ended: look for the next at once, or after a pause when
    /// it failed. A rate limit binds the account (NEX-52).
    fn prefetched<T>(&mut self, result: &Result<T>) {
        let now = (self.clock)();
        match result {
            Ok(_) => {
                self.prefetch_again = false;
                self.prefetch_next_ms = Some(now);
            }
            // A refused token (#665): the loop connects again, and the
            // queue looks for work at once after it.
            Err(e) if token_refused(e) && !self.prefetch_again && self.reread_token() => {
                self.prefetch_again = true;
                self.prefetch_next_ms = Some(now);
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "prefetch failed: {}",
                    e.log_text()
                );
                if let Error::RateLimited {
                    retry_after_secs, ..
                } = e
                {
                    let until = now.saturating_add(wait_ms(*retry_after_secs));
                    self.limit_met(until);
                }
                self.prefetch_next_ms = Some(now + ms(PREFETCH_RECHECK));
            }
        }
    }

    fn start_detail<'a>(&mut self) -> Option<Pending<'a, P>>
    where
        P: 'a,
    {
        let provider = self.provider.clone()?;
        let (cache, _) = self.shown.clone()?;
        let (id, node_id) = self.open_pr.clone()?;
        let clock = self.clock;
        self.detail_next_ms = None;
        let user = self.detail_user.take();
        let fetch = async move {
            // A rate limit any process stored holds it (NEX-371). Checked
            // here: the loop never waits for the cache's reader.
            match crate::events::rate_limit_held(&cache, clock).await {
                Ok(None) => {}
                Ok(Some(held)) => {
                    return Done::DetailHeld(id, cache.path().to_owned(), held, user);
                }
                Err(e) => return Done::Detail(id, cache.path().to_owned(), Err(e)),
            }
            let started = clock();
            let result = match provider.pr_detail(&node_id).await {
                Ok(detail) => cache.record_pr_detail(started, detail).await,
                Err(e) => Err(e),
            };
            let result = match result {
                Ok(()) => refresh_since_review(&*provider, &cache, &id, &node_id, clock).await,
                failed => failed,
            };
            Done::Detail(id, cache.path().to_owned(), result)
        };
        if let Some(turn) = user {
            Some(Box::pin(crate::provider::as_user_at(turn, fetch)))
        } else {
            Some(Box::pin(fetch))
        }
    }

    /// Quitting: give back the claims of syncs that did not end, so the
    /// next start syncs at once (NEX-96), also a claim whose write still
    /// waits. A crash keeps them; they run out. A claim another process
    /// took since stays (`release_sync`). Then wait for the writes of the
    /// schedule still queued.
    async fn release_claims(&mut self) {
        for claim in [self.sync_claim.take(), self.events_claim.take()]
            .into_iter()
            .flatten()
        {
            self.give_back(claim).await;
        }
        self.drop_beside().await;
        self.release_issue_claims().await;
        while self.claim_writes.join_next().await.is_some() {}
    }

    /// The syncs beside the slot stop: give back their claims.
    async fn drop_beside(&mut self) {
        for (_, claim) in std::mem::take(&mut self.beside) {
            self.give_back(claim).await;
        }
    }

    /// The session drops the running issue tab walks, or quits: give back
    /// each walk's claim on its tab's slot, if it made one and it is still
    /// that one (NEX-422 follow-up). Else the tab, on screen again within
    /// the claim, meets this walk's claim and waits for the next poll.
    async fn release_issue_claims(&mut self) {
        for (_, (cache, scope, claimed)) in std::mem::take(&mut self.issue_claims) {
            let until = claimed.load(std::sync::atomic::Ordering::Relaxed);
            if until == 0 {
                continue;
            }
            self.queue_claim_write(async move {
                if let Err(e) = cache.release_scope(scope, until).await {
                    tracing::warn!("cannot give back the issue tab's claim: {}", e.log_text());
                }
            })
            .await;
        }
    }

    /// A stored rate limit held the detail read (NEX-371): nothing was
    /// sent. The stored PR stays, the view says why, and the read starts
    /// when the limit ends, in the lane it was asked in. `held` is not
    /// stored again: each store would move its end a little.
    async fn detail_held(
        &mut self,
        id: PrId,
        cache: PathBuf,
        held: Error,
        user: Option<u64>,
    ) -> bool {
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        if self.open_pr.as_ref().is_none_or(|(open, _)| *open != id) {
            return true;
        }
        if let Error::RateLimited {
            retry_after_secs, ..
        } = &held
        {
            let until = (self.clock)().saturating_add(wait_ms(*retry_after_secs));
            self.detail_next_ms = Some(until);
        }
        self.detail_user = user;
        self.send(Update::DetailFailed {
            id,
            code: held.code().as_str(),
            message: held.to_string(),
        })
        .await
    }

    /// The user asks for the open PR's detail, and this process's backoff
    /// holds it: say so when a rate limit is why (NEX-371). A read that
    /// starts checks the stored limit itself (`start_detail`).
    async fn say_detail_held(&self) -> bool {
        let now = (self.clock)();
        let waits = self.detail_next_ms.is_some_and(|at| at <= now)
            && self.backoff_until_ms.is_some_and(|until| until > now);
        let (true, Some((id, _)), Some((cache, _))) = (waits, &self.open_pr, &self.shown) else {
            return true;
        };
        match crate::events::rate_limit_held(cache, self.clock).await {
            Ok(Some(held)) => {
                self.send(Update::DetailFailed {
                    id: id.clone(),
                    code: held.code().as_str(),
                    message: held.to_string(),
                })
                .await
            }
            Ok(None) => true,
            Err(e) => {
                tracing::warn!("cannot read the rate-limit wait: {}", e.log_text());
                true
            }
        }
    }

    /// A finished detail fetch: show the PR as stored, or say what failed.
    async fn detail_done(
        &mut self,
        id: PrId,
        cache: std::path::PathBuf,
        result: Result<()>,
    ) -> bool {
        // A result for another account's cache (the account changed while it
        // ran) says nothing about what is on screen now.
        if self.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) {
            return true;
        }
        // Another gic rebuilt the cache while it ran: the session connects
        // again and fetches the PR anew (NEX-125).
        if matches!(result, Err(Error::CacheReplaced)) {
            return true;
        }
        let now = (self.clock)();
        let still_open = self.open_pr.as_ref().is_some_and(|(open, _)| *open == id);
        match result {
            Ok(()) => {
                self.detail_again = false;
                if still_open {
                    self.detail_next_ms = Some(now + ms(schedule::DETAIL_FOCUSED));
                    // A failed read skips the fast retry below; the next
                    // refresh reads again (NEX-212).
                    if let Some((cache, _)) = &self.shown
                        && let Some(pr) = match cache.get_pr(id).await {
                            Ok(pr) => pr,
                            Err(e) => {
                                tracing::warn!(
                                    code = e.code().as_str(),
                                    "cannot read the PR after its detail: {}",
                                    e.log_text()
                                );
                                None
                            }
                        }
                    {
                        // GitHub computes the merge state lazily: UNKNOWN
                        // now often has a value seconds later (NEX-79).
                        // A merged or closed PR says UNKNOWN for good
                        // (NEX-180).
                        let (verdict, _) = crate::merge::of(&pr.summary, pr.detail.as_ref());
                        if verdict == crate::merge::Verdict::Unknown
                            && pr.summary.state == gic_proto::PrState::Open
                            && self.merge_unknown < crate::merge::RETRIES
                        {
                            self.merge_unknown += 1;
                            self.detail_next_ms = Some(now + ms(crate::merge::RETRY));
                        } else if verdict != crate::merge::Verdict::Unknown {
                            self.merge_unknown = 0;
                        }
                        return self.show_fresh_pr(Box::new(pr)).await;
                    }
                }
                true
            }
            // The token was refused, and gh may have a new one (#665): the
            // loop connects again, and the read runs again after it. For
            // the same account only: `connected` closes another account's
            // PR. In the user lane: the sync that follows the connect must
            // not hold it.
            Err(e) if token_refused(&e) && !self.detail_again && self.reread_token() => {
                self.detail_again = true;
                if still_open {
                    self.detail_next_ms = Some(now);
                    self.detail_user = Some(crate::provider::next_turn());
                }
                true
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "PR detail fetch failed: {}",
                    e.log_text()
                );
                if let Error::RateLimited {
                    retry_after_secs, ..
                } = &e
                {
                    self.account_limited(*retry_after_secs).await;
                }
                if still_open {
                    // A PR that is gone is not asked for again.
                    self.detail_next_ms = (e.code() != ErrorCode::NotFound)
                        .then_some(now + ms(schedule::DETAIL_FOCUSED));
                }
                self.send(Update::DetailFailed {
                    id,
                    code: e.code().as_str(),
                    message: e.to_string(),
                })
                .await
            }
        }
    }

    /// An away poll can have put the next world sync 15 minutes ahead:
    /// with the user here, bring it to the focused pace. Move only our own
    /// completed claim; another process's claim and every rate-limit hold
    /// still apply. While our sync runs, its end does it.
    async fn feeds_catch_up(&mut self) {
        let now = (self.clock)();
        let at = self
            .events_last_ms
            .map_or(now, |last| last + ms(schedule::FEED_FOCUSED))
            .max(now)
            .max(self.events_hold_ms.unwrap_or(now));
        if (self.events_claim.is_none() || self.events_claiming)
            && self.events_next_ms.is_some_and(|next| at < next)
            && let Some((cache, _)) = self.shown.clone()
        {
            // A claim that waits for the writer decides itself: ours
            // sets the next time, another process's leaves this one.
            if !self.events_claiming {
                self.move_events_claim(&cache, at).await;
            }
            self.events_next_ms = Some(at);
        }
    }

    /// The user is back after being away: show what the cache holds now
    /// (another process may have synced). The schedule then syncs at once if
    /// the data is older than one focused interval.
    async fn activity(&mut self, focused: Option<bool>) -> bool {
        let was = self.presence();
        if let Some(on) = focused {
            self.focused = Some(on);
        }
        // Start the away timer on focus loss, even after a long watch.
        self.last_active_ms = (self.clock)();
        if was != Presence::Here && self.presence() == Presence::Here {
            self.feeds_catch_up().await;
            return self.show_section().await;
        }
        true
    }
}

/// The value behind `m`, also after a thread panicked while it held it.
fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Why the last snooze was not saved, and the snooze file it is of
/// (`None`: no state directory).
type SnoozeProblem = Option<(Option<PathBuf>, String)>;

/// An answer that waits for a state file's read (`answer_later`), and
/// the cache it is of.
type Later = Pin<Box<dyn Future<Output = (Option<PathBuf>, Answer)> + Send + Sync>>;

/// A pass of the log ended, or none could run (NEX-438).
struct LogTold {
    /// The cache it is of.
    cache: PathBuf,
    /// The log's news this process took, with what is followed read after
    /// the pass. `None`: none.
    news: Option<LogNews>,
}

type LogNews = (
    Vec<crate::follow_log::News>,
    Box<crate::followed::FollowedView>,
);

/// What a `Later` answer sends, once its reads are done.
enum Answer {
    Updates(Vec<Update>),
    /// The log's news, with the snoozes (NEX-438): judged in the loop, as
    /// `Next`'s alerts are.
    Log(LogNews, crate::next::snooze::Snoozes),
    /// `:next`'s queue (#815). Its alerts are judged when it is sent:
    /// they keep the session's own state (`alert_seen`).
    Next {
        shown: Box<crate::next::Shown>,
        syncing: bool,
        problem: Option<String>,
        alert: bool,
    },
}

/// The log's news no process took yet (NEX-438), with what is followed as
/// the pass before this left it. `None`: none, or a read failed (logged).
/// The news are taken last: a read that fails leaves them to the next.
async fn log_news(cache: &Cache, choices: crate::follows::Choices, now_ms: i64) -> Option<LogNews> {
    let read = async {
        let Some(upto) = cache.log_news_to().await? else {
            return Ok(None);
        };
        let (view, _) = cache.followed_for_status(choices, now_ms).await?;
        let news = cache.take_log_news(upto).await?;
        Ok::<_, Error>((!news.is_empty()).then(|| (news, Box::new(view))))
    };
    read.await.unwrap_or_else(|e| {
        tracing::warn!(
            code = e.code().as_str(),
            "cannot read the log's news: {}",
            e.log_text()
        );
        None
    })
}

/// Run a session until the front-end closes its command channel.
///
/// `preload` is the last session's account and cache, if known: it paints
/// before any network call. `connect` resolves the token and the account; it
/// runs at start, on `r`, and on backoff while it fails for a reason that
/// may pass (the network). `state_dir` holds the command-bar history.
pub async fn run<P, C, F>(
    preload: Option<(Cache, String)>,
    setup: Setup,
    connect: C,
    commands: mpsc::Receiver<Command>,
    updates: mpsc::Sender<Update>,
    clock: Clock,
) where
    P: Provider + Send + Sync,
    C: FnMut(crate::cache::Rebuild) -> F,
    F: Future<Output = Result<Connected<P>>> + Send,
{
    let (choices, choices_saved) = files::StateFiles::start(updates.clone());
    let (looks, looks_saved) = files::StateFiles::start(updates.clone());
    let (seen, seen_saved) = files::StateFiles::start(updates.clone());
    let (snoozes, snoozes_saved) = files::StateFiles::start(updates.clone());
    let (follows, follows_saved) = files::StateFiles::start(updates.clone());
    let files = (choices, looks, seen, snoozes, follows);
    run_loop(preload, setup, connect, commands, updates, clock, files).await;
    // The loop dropped the queues: what the user did last is on the disk
    // before the session ends.
    let all = [
        choices_saved,
        looks_saved,
        seen_saved,
        snoozes_saved,
        follows_saved,
    ];
    for saved in all {
        let _ = saved.await;
    }
}

async fn run_loop<P, C, F>(
    preload: Option<(Cache, String)>,
    setup: Setup,
    mut connect: C,
    mut commands: mpsc::Receiver<Command>,
    updates: mpsc::Sender<Update>,
    clock: Clock,
    (choices, looks, seen, snoozes, follows): (
        files::StateFiles,
        files::StateFiles,
        files::StateFiles,
        files::StateFiles,
        files::StateFiles,
    ),
) where
    P: Provider + Send + Sync,
    C: FnMut(crate::cache::Rebuild) -> F,
    F: Future<Output = Result<Connected<P>>> + Send,
{
    let Setup {
        sections,
        state_dir,
        repos,
        alerts,
        doctor,
        config_file,
        scopes,
        warm_sections,
        issue_tabs,
        triage,
    } = setup;
    assert!(
        !sections.is_empty(),
        "at least one section (config checks this)"
    );
    // The log's passes say here that they ended (NEX-438).
    let (log_told, mut log_told_came) = mpsc::unbounded_channel::<LogTold>();
    let mut s: Session<P> = Session {
        sections,
        issue_tabs: issue_tabs::IssueTabs::new(issue_tabs),
        issue_view: None,
        triage: triage::Triage::new(triage),
        warm_enabled: warm_sections,
        warm_account: None,
        warm_queue: std::collections::VecDeque::new(),
        world_repos: repos,
        asked_repos: Vec::new(),
        scopes,
        scope: crate::scope::Active::Off,
        alerts,
        next_auto_ms: None,
        alert_seen: crate::alert::Seen::default(),
        log_due: Arc::default(),
        red_waits: Vec::new(),
        log_told,
        followed: None,
        next_asked: false,
        next_moved: false,
        red_mains: Vec::new(),
        mains: crate::ci::Mains::default(),
        next_full_ms: None,
        next_held_ms: None,
        next_full_wanted: None,
        events_next_ms: None,
        events_last_ms: None,
        events_ended_ms: None,
        events_problem: None,
        events_stopped_ms: None,
        events_elsewhere: false,
        events_until: None,
        events_hold_ms: None,
        events_kicked: false,
        events_manual_ms: None,
        events_manual: false,
        events_progress: Arc::new(tokio::sync::Notify::new()),
        feed_screen: Arc::default(),
        reading: Reading::default(),
        next_problem: None,
        snooze_problem: Arc::default(),
        rebuild: crate::cache::Rebuild::Allowed,
        reopen: None,
        visible: 0,
        screen: Arc::default(),
        slot_wanted: Arc::default(),
        log_pass: Arc::default(),
        followed_latest: Latest::default(),
        updates,
        clock,
        provider: None,
        shown: preload,
        failures: 0,
        blocked: false,
        backoff_until_ms: None,
        connect_held_ms: None,
        failed_sync: None,
        last_attempt_ms: std::collections::HashMap::new(),
        last_manual_ms: None,
        refresh_wanted: false,
        round: Vec::new(),
        others_wanted: Vec::new(),
        token_reread: false,
        detail_again: false,
        prefetch_again: false,
        jitter_unit: schedule::random_unit(),
        focused: None,
        last_active_ms: clock(),
        open_pr: None,
        preview: None,
        preview_fetching: None,
        preview_fetch_next: None,
        preview_after_prefetch: None,
        detail_next_ms: None,
        detail_user: None,
        diff_turn: 0,
        diff_pr: None,
        diff_shown: None,
        diff_order: crate::diff::order::Order::Path,
        xray_pr: None,
        compare_shown: None,
        count_bytes: 0,
        count_slow: std::collections::BTreeSet::new(),
        line_keep: Arc::default(),
        merge_unknown: 0,
        left_count: 0,
        prefetch_wanted: Vec::new(),
        prefetch_wanted_at: 0,
        prefetching: Vec::new(),
        prefetch_next_ms: None,
        prefetch_starts: std::collections::VecDeque::new(),
        prefetch_failed: Vec::new(),
        sync_claim: None,
        syncing: None,
        beside: Vec::new(),
        left_reading: false,
        events_claim: None,
        events_claiming: false,
        claim_writes: tokio::task::JoinSet::new(),
        issue_claims: Vec::new(),
        state_dir,
        prepared: None,
        rerun_prepared: None,
        viewed_prepared: None,
        doctor,
        config_file,
        theme_writes: std::sync::Arc::default(),
        choices,
        looks,
        seen,
        snoozes,
        follows,
        later: std::collections::VecDeque::new(),
    };
    if let Some((cache, label)) = s.shown.clone()
        && (!s
            .send(Update::Account {
                label,
                previous: None,
            })
            .await
            || !s.send_rebuilt(&cache).await
            || !s.send_history().await
            || !s.send_prefs().await
            || !s.show_section().await
            || !s.send_values()
            || !s.send_red_mains(false).await
            || !s.send_accounts().await
            // What is followed, as stored (#899): before the first sync,
            // and offline, the tab and the cells are not empty.
            || !s.send_followed())
    {
        return;
    }

    let mut pending: Option<Pending<'_, P>> =
        Some(connecting(&mut connect, crate::cache::Rebuild::Allowed));
    // `pending` is a connect, not a sync (NEX-182). A connect can also
    // run while the provider is set: `r` after a refused token.
    let mut connect_pending = true;
    // The syncs of `Session::beside`, by section (#63).
    let mut beside: Vec<(usize, Pending<'_, P>)> = Vec::new();
    let mut detail_pending: Option<Pending<'_, P>> = None;
    // The PR the detail fetch reads: an open of another PR drops it.
    let mut detail_for: Option<PrId> = None;
    // The detail fetch is in the user lane (NEX-154).
    let mut detail_for_user = false;
    // One prefetch at a time, apart from the open PR's fetch (NEX-94).
    let mut prefetch_pending: Option<Pending<'_, P>> = None;
    let mut prefetch_planning = false;
    // One resync at a time (NEX-92).
    let mut resync_pending: Option<Pending<'_, P>> = None;
    let mut find_pending: Option<Pending<'_, P>> = None;
    // The PR that find reads from the host, by repo and number: no
    // prefetch reads it too (NEX-381).
    let mut find_for: Option<PrNumber> = None;
    let mut write_pending: Option<Pending<'_, P>> = None;
    let mut diff_pending: Option<Pending<'_, P>> = None;
    // The open PR's diff, fetched ahead in the background (NEX-217).
    let mut diff_ahead_pending: Option<Pending<'_, P>> = None;
    let mut diff_ahead_for: Option<PrId> = None;
    // `:xray pr` (NEX-33): one commit-list read at a time, a newer one
    // replaces it; commit files one at a time, in the order asked. The
    // PR whose list is read: only its tree says "reading" (NEX-228).
    let mut xray_pending: Option<Pending<'_, P>> = None;
    let mut xray_for: Option<PrId> = None;
    let mut files_pending: Option<Pending<'_, P>> = None;
    let mut files_queue: std::collections::VecDeque<(PrId, String)> =
        std::collections::VecDeque::new();
    let mut files_for: Option<(PrId, String)> = None;
    // NEX-233: one compare read at a time, a newer one replaces it, and
    // one step of counting the compare on screen.
    let mut compare_pending: Option<Pending<'_, P>> = None;
    let mut compare_for: Option<(PrId, String, String)> = None;
    let mut count_pending: Option<Pending<'_, P>> = None;
    // One whole compare's diff at a time (NEX-347); a newer one replaces
    // it, and its colours, found after its rows, one file at a time.
    let mut version_pending: Option<Pending<'_, P>> = None;
    let mut compare_diff_for: Option<PrId> = None;
    // The file of it the user moved to (NEX-370), for its next step.
    let mut compare_diff_at: Option<(PrId, String, String, usize)> = None;
    let mut compare_colours: CompareColours = std::collections::VecDeque::new();
    // The commit diff the user waits for (NEX-258): a newer ask replaces it.
    let mut commit_pending: Option<Pending<'_, P>> = None;
    let mut line_pending: Option<Pending<'_, P>> = None;
    // The PR whose line it reads.
    let mut line_for: Option<PrId> = None;
    let mut version_colour_pending: Option<Pending<'_, P>> = None;
    let mut log_pending: Option<Pending<'_, P>> = None;
    // The log that is read, and the one to read again after the reconnect
    // a refused token asked for (#665): its repo and job.
    let mut log_for: Option<(String, u64)> = None;
    let mut log_again: Option<(String, u64)> = None;
    let mut jobs_pending: Option<Pending<'_, P>> = None;
    // The Shipped tab's reads (NEX-440): the stored census, then the
    // host's; a newer ask replaces one that runs, except an ask that does
    // not sync, for the window a running sync reads (review of #938: the
    // tab shown again dropped the read of `r`). `shipped_syncing`: the
    // cache and window of the sync that runs, or that the stored read was
    // asked to start.
    let mut shipped_pending: Option<Pending<'_, P>> = None;
    let mut shipped_syncing: Option<(std::path::PathBuf, u32)> = None;
    // `:xray path` (NEX-234): one read at a time, and the path it is for.
    let mut path_pending: Option<Pending<'_, P>> = None;
    let mut path_for: Option<crate::xray::path::Ask> = None;
    let mut context_pending: Option<Pending<'_, P>> = None;
    let mut ci_board_pending: Option<Pending<'_, P>> = None;
    let mut landing_runs_pending: Option<Pending<'_, P>> = None;
    let mut preview_pending: Option<Pending<'_, P>> = None;
    // The preview's host read (founder, 2026-11-05): one at a time.
    let mut preview_fetch_pending: Option<Pending<'_, P>> = None;
    let mut search_pending: Option<Pending<'_, P>> = None;
    // `:xray path` completion (NEX-352): a newer ask replaces it.
    let mut paths_pending: Option<Pending<'_, P>> = None;
    let mut diff_search_pending: Option<Pending<'_, P>> = None;
    // One `:next` sync at a time (NEX-64).
    let mut next_pending: Option<Pending<'_, P>> = None;
    // The issue tab a sync reads (NEX-422), and the cache it writes to.
    let mut issues_pending: Option<Pending<'_, P>> = None;
    let mut issues_for: Option<PathBuf> = None;
    // The syncs of `IssueTabs::beside`, by tab (#70), for the same cache.
    let mut issues_beside: Vec<(usize, Pending<'_, P>)> = Vec::new();
    // Its pages as they are stored: the session sends the tab on screen.
    let (issue_pages, mut issue_pages_came) =
        tokio::sync::mpsc::unbounded_channel::<(PathBuf, usize)>();
    // Colour (NEX-72): one job for files on screen at a time, the newest
    // first, each with the turn the user asked with (NEX-169). Files read
    // ahead (NEX-156) have a slot of their own in the background lane, so
    // a file on screen never waits for them; they start only while no
    // file on screen waits.
    let mut colour_pending: Option<(PrId, Pending<'_, P>)> = None;
    let mut colour_queue: std::collections::VecDeque<(PrId, Vec<String>, u64)> =
        std::collections::VecDeque::new();
    let mut ahead_pending: Option<(PrId, Pending<'_, P>)> = None;
    let mut ahead_queue: std::collections::VecDeque<(PrId, Vec<String>)> =
        std::collections::VecDeque::new();
    macro_rules! start_colours {
        () => {
            if colour_pending.is_none() {
                colour_pending = colour_queue
                    .pop_front()
                    .map(|(id, paths, turn)| (id.clone(), s.colour(id, paths, Some(turn))));
            }
            if colour_pending.is_none() && ahead_pending.is_none() {
                ahead_pending = ahead_queue
                    .pop_front()
                    .map(|(id, paths)| (id.clone(), s.colour(id, paths, None)));
            }
        };
    }
    // The Viewed marks of the diff on screen; a newer read replaces one
    // still running (NEX-156).
    let mut viewed_pending: Option<Pending<'_, P>> = None;
    // The open PR's base drift (NEX-387), or the first release of a merged
    // one (#42): one read at a time, for the PR it names; an open of
    // another PR replaces it.
    let mut drift_pending: Option<Pending<'_, P>> = None;
    let mut drift_for: Option<PrId> = None;
    // The review wait of the open PR's repo (#891): one read at a time.
    let mut review_wait_pending: Option<Pending<'_, P>> = None;
    // The issue view's read (NEX-423): the issue and the cache it writes.
    let mut issue_read_pending: Option<Pending<'_, P>> = None;
    let mut issue_read_for: Option<crate::grammar::IssueTarget> = None;
    let mut issue_read_path: Option<PathBuf> = None;
    let mut events_pending: Option<Pending<'_, P>> = None;
    let events_progress = s.events_progress.clone();
    let mut warm_pending: Option<(PathBuf, String, Pending<'_, P>)> = None;
    let mut due_ms: Option<i64> = None;
    let mut due_pending: Option<Pin<Box<dyn Future<Output = Option<i64>> + Send>>> = None;
    // `Open`, and `Xray`, which opens the PR the same way (NEX-33).
    macro_rules! open_pr {
        ($id:expr) => {{
            let id = $id;
            // Opening never waits behind another PR's fetch
            // (NEX-94): that one is dropped. Its cache write is
            // one transaction, done or not done.
            if detail_for.as_ref().is_some_and(|f| *f != id) {
                detail_pending = None;
                detail_for = None;
            }
            if diff_ahead_for.as_ref().is_some_and(|f| *f != id) {
                diff_ahead_pending = None;
                diff_ahead_for = None;
            }
            // Its own prefetch would read it a second time: the open's
            // fetch, in the user lane, reads it now.
            if s.prefetching.iter().any(|p| p.reads(&id)) {
                prefetch_pending = None;
                prefetch_planning = false;
                s.prefetching.clear();
                s.prefetch_next_ms = Some(clock());
            }
            let alive = s.activity(None).await && s.open(id.clone()).await;
            // The user waits for this PR now: a background refresh
            // of it must not hold the user's fetch (NEX-154).
            if s.detail_user.is_some() && !detail_for_user {
                detail_pending = None;
                detail_for = None;
            } else if detail_for_user && detail_for.is_some() {
                // The user's fetch of this PR (another PR's was
                // dropped above) still runs and
                // answers this open: the next one is a scheduled
                // refresh, in the background (NEX-169 review).
                s.detail_user = None;
            }
            // Its whole file list, for its areas and overlap
            // (NEX-173); a diff's read replaces it.
            if viewed_pending.is_none() {
                viewed_pending = s.read_open_files().await;
            }
            // A fresh stored detail starts no read now (prefetch, NEX-94,
            // makes this the common case): fetch the diff ahead at once,
            // not after the next refresh (NEX-217).
            let detail_now =
                detail_pending.is_some() || s.detail_wake_ms().is_some_and(|w| w <= (s.clock)());
            if alive && !detail_now && diff_ahead_pending.is_none() {
                diff_ahead_pending = s.diff_ahead().await;
                diff_ahead_for = diff_ahead_pending.as_ref().map(|_| id.clone());
            }
            alive
        }};
    }
    // A section's sync ended, in the slot or beside it.
    macro_rules! synced {
        ($index:expr, $result:expr) => {{
            let (index, result) = ($index, $result);
            let ok = result.is_ok();
            let alive = s.synced(index, result).await;
            // A round goes on once the slot is free.
            let next = if pending.is_none() {
                s.next_of_round()
            } else {
                None
            };
            let alive = alive
                && match next {
                    None => true,
                    Some(next) => {
                        pending = s.ask_slot(next);
                        // Held (a backoff after a failure, a refused
                        // token): the rest waits for another `r`; the
                        // status says why.
                        pending.is_some() || s.slot_held(next).await
                    }
                };
            // A section can bring a new repo into my world.
            if ok && events_pending.is_none() {
                s.events_followup(false).await;
            }
            alive
        }};
    }
    loop {
        // Another gic rebuilt the cache for other token scopes: this
        // handle refuses every job. Connect again (NEX-125).
        if s.provider.is_some() && s.shown.as_ref().is_some_and(|(c, _)| c.replaced()) {
            tracing::info!("another gic rebuilt the cache; connecting again");
            s.provider = None;
            s.refresh_wanted = true;
            // Use the new cache as it is; never rebuild it back (NEX-129).
            s.rebuild = crate::cache::Rebuild::Refused;
        }
        // A connect brings another token, and maybe another account: no
        // sync goes on with the old one.
        if !beside.is_empty() && (connect_pending || s.provider.is_none()) {
            beside.clear();
            s.drop_beside().await;
        }
        if s.leaves_slot()
            && let (Some(index), Some(claim)) = (s.syncing.take(), s.sync_claim.take())
            && let Some(sync) = pending.take()
        {
            s.beside.push((index, claim));
            beside.push((index, sync));
            s.left_reading = true;
            s.slot_wanted
                .store(false, std::sync::atomic::Ordering::Relaxed);
            due_pending = Some(s.due_ms());
        }
        // The user is back at a section that is read beside.
        let back = beside.iter().position(|(i, _)| *i == s.visible);
        if pending.is_none()
            && let Some(at) = back
        {
            pending = Some(beside.remove(at).1);
            if let Some(at) = s.beside.iter().position(|(i, _)| *i == s.visible) {
                s.sync_claim = Some(s.beside.remove(at).1);
            }
            s.syncing = Some(s.visible);
            s.left_reading = false;
            (due_ms, due_pending) = (None, None);
            if !s.send(Update::Syncing(true)).await {
                s.release_claims().await;
                return;
            }
        }
        let now = clock();
        // The section on screen is fresh: nothing reads it now.
        if s.left_reading
            && pending.is_none()
            && due_pending.is_none()
            && !s.refresh_wanted
            && due_ms.is_none_or(|at| at > now)
        {
            s.left_reading = false;
            if !s.send(Update::Syncing(false)).await {
                s.release_claims().await;
                return;
            }
        }
        // Which reads run, or start in this round (NEX-157).
        let detail_due = detail_pending.is_none() && s.detail_wake_ms().is_some_and(|w| w <= now);
        let reading = Reading {
            pr: if detail_pending.is_some() {
                detail_for.clone()
            } else {
                s.open_pr
                    .as_ref()
                    .filter(|_| detail_due)
                    .map(|(id, _)| id.clone())
            },
            feeds: (events_pending.is_some() && !s.events_claiming) || resync_pending.is_some(),
            connecting: connect_pending,
        };
        if !s.tell_reading(reading).await {
            s.release_claims().await;
            return;
        }
        let manual_ms = s.refresh_wanted.then(|| {
            s.last_manual_ms
                .map_or(now, |t| t + ms(schedule::MANUAL_GAP))
                .max(now)
                // Set only until a connect works.
                .max(s.connect_held_ms.unwrap_or(now))
        });
        let earliest = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let section_wake = if pending.is_none() {
            earliest(due_ms, manual_ms)
        } else {
            None
        };
        let detail_wake = if detail_pending.is_none() {
            s.detail_wake_ms()
        } else {
            None
        };
        let events_wake = if events_pending.is_none() {
            s.events_wake_ms()
        } else {
            None
        };
        let prefetch_wake = if prefetch_pending.is_none() {
            s.prefetch_wake_ms()
        } else {
            None
        };
        let next_wake = if next_pending.is_none() {
            s.next_wake_ms()
        } else {
            None
        };
        // The old account's tab sync stops (second review of NEX-422):
        // the new account's tab waits for no read of it. Its writes are
        // each one transaction, done or not done; its claim is given
        // back, so that account's tab syncs at once when it is back.
        if issues_for.as_ref().is_some_and(|path| {
            s.shown
                .as_ref()
                .is_none_or(|(cache, _)| cache.path() != path)
        }) {
            issues_pending = None;
            issues_beside.clear();
            issues_for = None;
            s.release_issue_claims().await;
        }
        // The user waits for a tab while another one is read (#70).
        if issues_pending.is_some()
            && let Some(tab) = s.issue_tabs.make_room()
        {
            issues_beside.extend(issues_pending.take().map(|sync| (tab, sync)));
        }
        // An issue tab waits to sync (NEX-422): start it.
        if issues_pending.is_none() && s.issue_tabs.wants_start() {
            issues_pending = s.start_issue_sync(&issue_pages).await;
            if issues_pending.is_some() {
                issues_for = s.shown.as_ref().map(|(c, _)| c.path().to_owned());
            }
        }
        let issues_wake = if issues_pending.is_none() {
            s.issues_wake_ms()
        } else {
            None
        };
        // The old account's issue read stops, as its tab sync does.
        if issue_read_path.as_ref().is_some_and(|path| {
            s.shown
                .as_ref()
                .is_none_or(|(cache, _)| cache.path() != path)
        }) {
            issue_read_pending = None;
            issue_read_for = None;
            issue_read_path = None;
        }
        // The issue view's issue is due a read (NEX-423): start it.
        if issue_read_pending.is_none()
            && let Some((read, id, path)) = s.start_issue_read().await
        {
            issue_read_pending = Some(read);
            issue_read_for = Some(id);
            issue_read_path = Some(path);
        }
        // The loop starts the read itself: the timer only wakes it.
        let issue_view_wake = if issue_read_pending.is_none() {
            s.issue_view_wake_ms()
        } else {
            None
        };
        let wake_ms = earliest(
            earliest(
                earliest(earliest(section_wake, detail_wake), events_wake),
                earliest(prefetch_wake, next_wake),
            ),
            earliest(issues_wake, issue_view_wake),
        );
        if warm_pending.as_ref().is_some_and(|(path, key, _)| {
            s.shown
                .as_ref()
                .is_none_or(|(cache, _)| cache.path() != path)
                || s.sections[s.visible].key == *key
                || s.presence() != Presence::Here
        }) {
            warm_pending = None;
        }
        if warm_pending.is_none()
            && pending.is_none()
            && beside.is_empty()
            && detail_pending.is_none()
            && prefetch_pending.is_none()
            && events_pending.is_none()
            && next_pending.is_none()
            && due_ms.is_some_and(|due| due > now)
            && !s.blocked
            && s.presence() == Presence::Here
            && s.backoff_until_ms.is_none_or(|until| until <= now)
            && s.provider
                .as_ref()
                .and_then(|p| p.graphql_budget())
                .is_none_or(|b| b.allows_background(now))
        {
            warm_pending = s.start_warm();
        }
        let sleep = Duration::from_millis(wake_ms.map_or(0, |w| (w - now).max(0)) as u64);
        let mut refresh_due = true;
        let alive = tokio::select! {
            cmd = commands.recv() => match cmd {
                None => {
                    s.release_claims().await;
                    return;
                }
                Some(Command::Open(id)) => {
                    if s.xray_pr.as_ref().is_some_and(|x| *x != id) {
                        s.xray_pr = None;
                    }
                    let alive = open_pr!(id.clone());
                    // The last visit, after the stored PR (NEX-315): the
                    // read parses the whole seen file, 20 ms with 2,000
                    // seen hunks in each of 200 PRs (review of #468), and
                    // the PR must not wait for it. Asked for here, in order,
                    // so a `LeftPr` sent before is in it; its answer waits
                    // for that save and the loop does not (#788).
                    let (entry, left) = (s.seen_entry(&id), s.left_count);
                    s.answer_later(async move {
                        let opened = entry.await.and_then(|e| e.opened);
                        vec![Update::PrOpened { id, opened, left }]
                    });
                    alive
                }
                Some(Command::Xray { id, refresh }) => {
                    let alive = open_pr!(id.clone());
                    // `r`: the detail now too, as `Refresh` does.
                    if refresh && s.open_pr.is_some() && (detail_pending.is_none() || !detail_for_user) {
                        detail_pending = None;
                        detail_for = None;
                        s.detail_next_ms = Some(clock());
                        s.detail_user = Some(crate::provider::next_turn());
                    }
                    let running = xray_for.as_ref() == Some(&id);
                    let (mut sent, read) = s.open_xray(id.clone(), refresh, running).await;
                    if read.is_some() {
                        xray_pending = read;
                        // The read it replaces was another PR's: that
                        // tree must not wait for it (NEX-228).
                        if let Some(old) = xray_for.replace(id.clone()).filter(|old| *old != id) {
                            sent = sent && s.xray_dropped(old).await;
                        }
                    }
                    alive && sent
                }
                Some(Command::CommitFiles { id, oid }) => {
                    let job = (id, oid);
                    if !files_queue.contains(&job) && files_for.as_ref() != Some(&job) {
                        files_queue.push_back(job);
                    }
                    let mut alive = true;
                    if files_pending.is_none()
                        && let Some((id, oid)) = files_queue.pop_front()
                    {
                        files_for = Some((id.clone(), oid.clone()));
                        files_pending = s.read_commit_files(id.clone(), oid.clone());
                        if files_pending.is_none() {
                            files_for = None;
                            let jobs = std::iter::once((id, oid)).chain(files_queue.drain(..));
                            alive = s.files_unread(jobs.collect()).await;
                        }
                    }
                    alive && s.activity(None).await
                }
                Some(Command::Resync(repo)) => {
                    if resync_pending.is_none() {
                        resync_pending = s.start_resync(repo);
                    } else {
                        tracing::info!("a resync runs already; this one is dropped");
                    }
                    s.activity(None).await
                }
                Some(Command::Prefetch(ids)) => {
                    if ids != s.prefetch_wanted {
                        s.prefetch_wanted_at = clock();
                        // The cursor left the PR the prefetch reads: drop
                        // it, the rows it moved to read next. Its write
                        // is one transaction, done or not done. The
                        // cursor on it, with the pane on, leaves it out of
                        // the wish, as the pane reads its own PR: keep it
                        // then, so it is not read twice (review of #550).
                        // A wish by ID for a PR read by number (the list
                        // after landed) keeps it too: it was counted once.
                        let wanted = |p: &Prefetching| {
                            ids.iter().any(|w| {
                                *w == p.want || matches!(w, PrefetchWant::Id(i) if p.reads(i))
                            })
                        };
                        if prefetch_planning || (!s.prefetching.is_empty()
                            && !s.prefetching.iter().any(|p| wanted(p) || s.preview_shows(p)))
                        {
                            prefetch_pending = None;
                            prefetch_planning = false;
                            s.prefetching.clear();
                            s.preview_after_prefetch = None;
                        }
                        // A failed PR the view no longer wants is forgotten:
                        // wanted again later, it is read again (NEX-400).
                        s.prefetch_failed
                            .retain(|f| ids.iter().any(|w| f.job.serves(w)));
                        s.prefetch_wanted = ids;
                        if prefetch_pending.is_none() {
                            s.prefetch_next_ms = Some(clock());
                        }
                    }
                    true
                }
                Some(Command::Close) => {
                    // Colours of a PR the user left wait for nobody, and may
                    // read blobs from the host (NEX-149).
                    colour_queue.clear();
                    ahead_queue.clear();
                    files_queue.clear();
                    s.xray_pr = None;
                    s.compare_shown = None;
                    s.diff_shown = None;
                    count_pending = None;
                    s.open_pr = None;
                    s.detail_next_ms = None;
                    s.detail_user = None;
                    true
                }
                Some(Command::Refresh) => {
                    s.refresh_wanted = true;
                    s.want_slot();
                    // The list's own `r`: no round.
                    s.round.clear();
                    // With a PR open, `r` also fetches its detail now, in
                    // the user lane: a background refresh that still runs
                    // gives way (NEX-154).
                    if s.open_pr.is_some() && (detail_pending.is_none() || !detail_for_user) {
                        detail_pending = None;
                        detail_for = None;
                        s.detail_next_ms = Some(clock());
                        s.detail_user = Some(crate::provider::next_turn());
                    }
                    s.say_detail_held().await && s.activity(None).await
                }
                // The section on screen as `r` syncs it; the others follow
                // it, each once, when it is done.
                Some(Command::SyncSections) => {
                    s.refresh_wanted = true;
                    s.want_slot();
                    s.round = (0..s.sections.len()).filter(|i| *i != s.visible).collect();
                    s.activity(None).await
                }
                Some(Command::Show(i)) => s.activity(None).await && s.show(i).await,
                Some(Command::Focus(on)) => s.activity(Some(on)).await,
                Some(Command::Active) => s.activity(None).await,
                Some(Command::Find(target)) => {
                    // A PR its prefetch reads by number (NEX-381): the
                    // find reads it now in the user lane, as an open
                    // does for its own prefetch.
                    if let PrTarget::Ref { full_name, number, .. } = &target
                        && s.prefetching.iter().any(|p| p.reads_number(full_name, *number))
                    {
                        prefetch_pending = None;
                        s.prefetching.clear();
                        s.preview_after_prefetch = None;
                        s.prefetch_next_ms = Some(clock());
                    }
                    let number = match &target {
                        PrTarget::Ref { full_name, number, .. } => Some(PrNumber {
                            repo: full_name.clone(),
                            number: *number,
                        }),
                        PrTarget::Id(_) => None,
                    };
                    let (alive, fetch) = s.find(target).await;
                    // A newer find replaces one still running.
                    find_for = fetch.as_ref().and(number);
                    find_pending = fetch;
                    alive && s.activity(None).await
                }
                Some(Command::Remember(line)) => {
                    s.remember(line);
                    true
                }
                Some(Command::HideDrafts(hide)) => {
                    s.save_prefs(move |p| p.hide_drafts = hide);
                    true
                }
                Some(Command::Scope(saved)) => {
                    s.set_scope(crate::scope::Active::of(saved.as_ref(), &s.scopes));
                    s.save_prefs(move |p| {
                        if let Some(crate::scope::Saved::Typed(filter)) = &saved {
                            crate::scope::remember(&mut p.recent_scopes, filter);
                        }
                        p.scope = saved;
                    });
                    // The badge counts the branches in the scope.
                    s.send_red_mains(false).await
                }
                Some(Command::DiffWrap(wrap)) => {
                    s.save_prefs(move |p| p.diff_no_wrap = !wrap);
                    true
                }
                Some(Command::DiffOrder { id, order }) => {
                    s.diff_order = order;
                    s.save_prefs(move |p| p.set_diff_order(order));
                    // Not by `diff_pr`: back from another PR's diff, the
                    // diff on top asked for no read (review of #347).
                    s.reorder_diff(id, None).await
                }
                Some(Command::LargeHeader(large)) => {
                    s.save_prefs(move |p| p.large_header = large);
                    true
                }
                Some(Command::StartLine { found }) => {
                    s.save_prefs(move |p| p.count_start(found));
                    true
                }
                Some(Command::HidePreview(hide)) => {
                    s.save_prefs(move |p| p.hide_preview = hide);
                    true
                }
                Some(Command::HideDiffFiles(hide)) => {
                    s.save_prefs(move |p| p.hide_diff_files = hide);
                    true
                }
                Some(Command::DiffHideSpace(hide)) => {
                    s.save_prefs(move |p| p.diff_hide_space = hide);
                    true
                }
                Some(Command::Preview(id)) => {
                    s.want_preview(Previewing::Id(id.clone()));
                    if prefetch_planning {
                        prefetch_pending = None;
                        prefetch_planning = false;
                    }
                    // A fresh selected detail still needs an age deadline.
                    if prefetch_pending.is_none() && s.selected_prefetch(detail_for.as_ref()).is_some() {
                        s.prefetch_next_ms = Some(clock());
                    }
                    preview_pending = s.read_preview();
                    refresh_due = false;
                    if preview_pending.is_none() {
                        s.send(Update::PreviewFailed { id, message: "no account yet".into() }).await
                    } else {
                        true
                    }
                }
                Some(Command::PreviewNumber(pr)) => {
                    s.want_preview(Previewing::Number(pr.clone()));
                    if prefetch_planning {
                        prefetch_pending = None;
                        prefetch_planning = false;
                    }
                    if prefetch_pending.is_none() && s.selected_prefetch(detail_for.as_ref()).is_some() {
                        s.prefetch_next_ms = Some(clock());
                    }
                    preview_pending = s.read_preview();
                    refresh_due = false;
                    if preview_pending.is_none() {
                        s.send(Update::PreviewNumberFailed {
                            pr,
                            message: "no account yet".into(),
                            from_host: false,
                        })
                        .await
                    } else {
                        true
                    }
                }
                Some(Command::PreviewCommit { repo, oid }) => {
                    s.want_preview(Previewing::Commit { repo: repo.clone(), oid: oid.clone() });
                    preview_pending = s.read_preview();
                    refresh_due = false;
                    if preview_pending.is_none() {
                        s.send(Update::LandingRunsFailed {
                            repo,
                            oid,
                            message: "no account yet".into(),
                        })
                        .await
                    } else {
                        true
                    }
                }
                // One host read at a time: a newer one waits, and
                // replaces one that waits (founder, 2026-11-05).
                Some(Command::FetchPreview(pr)) => {
                    // The prefetch reads it now (review of #550): its end
                    // answers the pane, and a failure reads it here.
                    if s.prefetching.iter().any(|p| p.reads_number(&pr.repo, pr.number)) {
                        s.preview_after_prefetch = Some(pr);
                    } else if preview_fetch_pending.is_none() {
                        preview_fetch_pending = s.fetch_preview(pr).await;
                    } else if s.preview_fetching.as_ref() != Some(&pr) {
                        s.preview_fetch_next = Some(pr);
                    }
                    true
                }
                Some(Command::Sort { section, order }) => {
                    s.save_prefs(move |p| p.set_sort(&section, order));
                    true
                }
                // A feed read is no sign of the user: the TUI sends one after
                // each world sync, and keys already send `Active` (NEX-144).
                Some(Command::Activity { filter, pinned }) => {
                    if events_pending.is_none() {
                        s.world_for_feed().await;
                    }
                    s.activity_feed(filter, pinned).await
                }
                Some(Command::Looked { marks, cache_id }) => {
                    s.looked(marks, cache_id).await;
                    true
                }
                Some(Command::Landed { filter, pinned }) => {
                    if events_pending.is_none() {
                        s.world_for_feed().await;
                    }
                    s.landed_feed(filter, pinned).await
                }
                Some(Command::LandedLooked { marks, cache_id }) => {
                    s.landed_looked(marks, cache_id).await;
                    true
                }
                Some(Command::CiBoard) => {
                    ci_board_pending = s.read_ci_board();
                    refresh_due = false;
                    true
                },
                Some(Command::Overlap(repo)) => s.overlap(repo).await,
                Some(Command::XrayPath { ask, refresh }) => {
                    let running = path_for.as_ref() == Some(&ask);
                    let (sent, read) = s.open_path(ask.clone(), refresh, running).await;
                    if let Some(read) = read {
                        path_pending = Some(read);
                        path_for = Some(ask);
                    }
                    sent
                }
                Some(Command::FeedOnScreen(screen)) => {
                    *s.feed_screen
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = screen;
                    true
                }
                Some(Command::SyncEvents) => {
                    s.want_events_sync();
                    s.activity(None).await
                }
                Some(Command::ReadRepo(name)) => {
                    s.want_repo(name);
                    s.want_events_sync();
                    // The open feed says at once that the repo waits.
                    s.send(Update::EventsChanged).await
                }
                Some(Command::Context { id, path, colour }) => {
                    // The user waits for the lines (NEX-154). A newer
                    // request replaces one still running.
                    let (provider, shown, clock) = (s.provider.clone(), s.shown.clone(), s.clock);
                    context_pending = Some(Box::pin(as_user(async move {
                        let result = match shown {
                            Some((cache, _)) => {
                                context_text(provider, &cache, &id, &path, colour, clock).await
                            }
                            None => Err(Error::Internal("no account yet".into())),
                        };
                        Done::Context(id, path, result)
                    })));
                    true
                }
                Some(Command::JobLog { repo, job_id }) => match s.provider.clone() {
                    Some(provider) => {
                        // A newer request replaces one still running.
                        log_for = Some((repo.clone(), job_id));
                        log_again = None;
                        log_pending = Some(read_log(provider, s.shown.clone(), s.clock, repo, job_id));
                        true
                    }
                    None => {
                        s.send(Update::JobLogFailed {
                            job_id,
                            not_ready: false,
                            message: "not connected to the host".into(),
                        })
                        .await
                    }
                },
                Some(Command::LandingRuns { repo, oid }) => {
                    landing_runs_pending = s.read_landing_runs(repo.clone(), oid.clone());
                    refresh_due = false;
                    if landing_runs_pending.is_none() {
                        s.send(Update::LandingRunsFailed { repo, oid, message: "no account yet".into() }).await
                    } else { true }
                },
                Some(Command::RunJobs { repo, run_id, attempt, open }) => match s.provider.clone() {
                    Some(provider) => {
                        let cache = s.shown.as_ref().map(|(cache, _)| cache.clone());
                        let clock = s.clock;
                        // A newer request replaces one still running.
                        let work = async move {
                            let result = async {
                                if let Some(cache) = &cache {
                                    crate::events::not_held(cache, clock).await?;
                                }
                                run_jobs(provider.as_ref(), cache, &repo, run_id, attempt).await
                            }
                            .await;
                            Done::Jobs(repo, run_id, attempt, result)
                        };
                        // The user waits for the jobs (NEX-154), or the
                        // view reads ahead.
                        jobs_pending = Some(if open {
                            Box::pin(as_user(work))
                        } else {
                            Box::pin(work)
                        });
                        true
                    }
                    None => {
                        s.send(Update::RunJobsFailed {
                            repo,
                            run_id,
                            attempt,
                            message: "not connected to the host".into(),
                        })
                        .await
                    }
                },
                Some(cmd @ (Command::Next { .. } | Command::SyncBoard)) => {
                    // The board's `r` syncs its branches too.
                    if cmd == Command::SyncBoard {
                        s.want_events_sync();
                    }
                    let sync = matches!(cmd, Command::Next { sync: true } | Command::SyncBoard);
                    s.next_asked = true;
                    let stale = s.send_next(next_pending.is_some(), false).await;
                    // A rate limit holds it: it runs when the limit ends,
                    // and the view says why (NEX-350).
                    let held = s.next_held_ms.is_some_and(|h| h > (s.clock)());
                    if (sync || stale) && !held && s.reads_host() {
                        // An open view that is stale reads what can have
                        // changed (#1018); `r` reads all.
                        let details = if sync {
                            crate::next::Details::All
                        } else {
                            crate::next::Details::Due
                        };
                        if next_pending.is_none() {
                            next_pending = s.start_next_sync(details);
                            // Syncing, or why it cannot.
                            s.send_next(next_pending.is_some(), false).await;
                        } else {
                            // The alert sync reads no details: one with
                            // them follows it (NEX-134).
                            if sync || s.next_full_wanted.is_none() {
                                s.next_full_wanted = Some(details);
                            }
                        }
                    }
                    true
                }
                Some(Command::Shipped { days, sync }) => match s.shown.clone() {
                    // The sync of this window runs: its answer comes.
                    Some((cache, _))
                        if !sync
                            && (shipped_syncing.as_ref())
                                .is_some_and(|(at, d)| *d == days && at == cache.path()) =>
                    {
                        true
                    }
                    Some((cache, _)) => {
                        shipped_syncing = sync.then(|| (cache.path().to_owned(), days));
                        shipped_pending = Some(shipped_stored(cache, days, sync, s.clock));
                        true
                    }
                    None => {
                        s.send(Update::Shipped {
                            census: None,
                            days,
                            syncing: false,
                            problem: Some(s.no_account().to_owned()),
                        })
                        .await
                    }
                },
                Some(Command::IssueTab { tab, sync }) => s.issue_tab_shown(tab, sync).await,
                Some(Command::IssuesLeft) => {
                    s.issues_left();
                    true
                }
                Some(Command::IssuePreview(id)) => s.send_issue_preview(id).await,
                Some(Command::OpenIssue { target, refresh }) => {
                    // Another issue: its read waits for nobody now.
                    if issue_read_for.as_ref().is_some_and(|f| *f != target) {
                        issue_read_pending = None;
                        issue_read_for = None;
                        issue_read_path = None;
                    }
                    s.open_issue(target, refresh, issue_read_pending.is_some()).await
                }
                Some(Command::LeftIssue { id, data_ms }) => {
                    s.left_count += 1;
                    s.save_opened_of(id.to_string(), data_ms, None);
                    true
                }
                Some(Command::IssueLeft { target }) => {
                    if s.left_issue(&target) {
                        issue_read_pending = None;
                        issue_read_for = None;
                        issue_read_path = None;
                    }
                    true
                }
                Some(Command::TriageStage { items }) => s.triage_stage(items).await,
                Some(Command::TriageUnstage { items }) => s.triage_unstage(items).await,
                Some(Command::TriageSnooze { items }) => s.triage_snooze(items).await,
                Some(Command::TriageAsked(id)) => s.triage_asked(id).await,
                Some(Command::TriageReplies) => s.triage_replies().await,
                Some(Command::Follow { key }) => s.follow(key),
                Some(Command::Snooze { id, fingerprint }) => {
                    s.snooze(id.to_string(), fingerprint);
                    s.send_next(next_pending.is_some(), false).await;
                    true
                }
                Some(Command::SnoozeIssue { id, fingerprint }) => {
                    s.snooze(id.to_string(), fingerprint);
                    s.send_next(next_pending.is_some(), false).await;
                    true
                }
                Some(Command::DiffSearch {
                    seq,
                    rows,
                    threads,
                    query,
                }) => {
                    // A newer search replaces one still running: its
                    // answer is never sent.
                    diff_search_pending = Some(Box::pin(async move {
                        let found = tokio::task::spawn_blocking(move || {
                            crate::diff::find::search(&rows, &threads, &query)
                        })
                        .await
                        .map_err(|e| format!("the search stopped: {e}"));
                        Done::DiffSearched(seq, found)
                    }));
                    true
                }
                Some(Command::RepoPaths { repo }) => match s.shown.clone() {
                    Some((cache, _)) => {
                        paths_pending = Some(Box::pin(async move {
                            let paths = cache
                                .repo_paths(repo.clone(), crate::complete::PATHS_KEPT)
                                .await;
                            Done::RepoPaths(repo, cache.path().to_owned(), paths)
                        }));
                        true
                    }
                    // No cache is open (before sign-in, a failed auth):
                    // none holds the repo. An answer, so the bar does not
                    // wait for good (NEX-393).
                    None => {
                        let none = crate::complete::RepoPaths {
                            repo,
                            ..Default::default()
                        };
                        s.send(Update::RepoPaths(Arc::new(none))).await
                    }
                },
                Some(Command::Search { seq, query }) => match s.shown.clone() {
                    Some((cache, _)) => {
                        // `since:` counts back from the session's clock.
                        let now = (s.clock)();
                        // The TUI's scope (NEX-325), as the feeds read.
                        let scope = s.scope.shared();
                        let keys: Vec<String> =
                            s.sections.iter().map(|s| s.key.clone()).collect();
                        let sections = kept_sections(&keys);
                        // A newer search replaces one still running.
                        search_pending = Some(Box::pin(async move {
                            let found = async {
                                // The age first: never newer than the rows.
                                // All of my world, as a query can name a repo
                                // outside the scope.
                                let since = now - ms(crate::events::STAY);
                                let world = cache.world_repos(since).await?;
                                let age = cache.search_age(sections, world).await?;
                                let found = cache
                                    .search_at(query, crate::search::LIMIT, now, scope)
                                    .await?;
                                Ok(crate::search::Found { age, ..found })
                            }
                            .await;
                            Done::Searched(seq, cache.path().to_owned(), found)
                        }));
                        true
                    }
                    None => true,
                },
                Some(Command::OpenDiff(id)) => {
                    s.diff_turn = crate::provider::next_turn();
                    s.diff_pr = Some(id.clone());
                    s.diff_shown = Some(id.clone());
                    // Read before the diff shows: showing it keeps its
                    // head as the one looked at (NEX-299). Queued here, in
                    // order; the answer waits for the saves before it, and
                    // the loop and the diff do not (#788). The view keeps
                    // the first answer, and reads it only on `i`.
                    let entry = s.seen_entry(&id);
                    let looked_of = id.clone();
                    s.answer_later(async move {
                        let Some(entry) = entry.await else {
                            return Vec::new();
                        };
                        vec![
                            Update::DiffLooked {
                                id: looked_of.clone(),
                                looked: entry.looked.clone(),
                            },
                            Update::DiffSeen {
                                id: looked_of,
                                hunks: entry.hunks.into_iter().collect(),
                            },
                        ]
                    });
                    let (alive, fetch) = s.open_diff(id.clone()).await;
                    if fetch.is_some() {
                        // A newer request replaces one still running. The
                        // Viewed marks are read after it (NEX-156).
                        diff_pending = fetch;
                        // The user's fetch, in the user lane, replaces the
                        // one ahead (NEX-217).
                        if diff_ahead_for.as_ref() == Some(&id) {
                            diff_ahead_pending = None;
                            diff_ahead_for = None;
                        }
                    } else if alive {
                        viewed_pending = s.read_viewed(id.clone());
                    }
                    alive
                        && s.stored_viewed(&id).await
                        && s.activity(None).await
                }
                Some(Command::SeenHunks {
                    id,
                    head,
                    shown,
                    hunks,
                }) => {
                    s.save_seen(id, head, shown, hunks);
                    true
                }
                Some(Command::LeftPr { id, data_ms, head }) => {
                    s.left_count += 1;
                    s.save_opened(id, data_ms, head);
                    true
                }
                Some(Command::Browse(page)) => s.browse(page).await,
                Some(Command::Copy { page, what }) => s.copy(page, what).await,
                Some(Command::CopyText(text)) => s.copy_text(text),
                Some(Command::SaveTheme(saved)) => s.save_theme(saved).await,
                Some(Command::Doctor(args)) => s.doctor(args).await,
                Some(Command::Colour { id, paths, ahead }) => {
                    // The user moved to this PR's diff: jobs queued for
                    // another PR wait for nobody (NEX-149).
                    colour_queue.retain(|(queued, ..)| *queued == id);
                    ahead_queue.retain(|(queued, _)| *queued == id);
                    if !paths.is_empty() {
                        let turn = crate::provider::next_turn();
                        colour_queue.push_front((id.clone(), paths, turn));
                    }
                    if !ahead.is_empty() {
                        ahead_queue.push_back((id, ahead));
                    }
                    start_colours!();
                    true
                }
                Some(Command::Compare { id, a, b, refresh }) => {
                    let key = (id.clone(), a.clone(), b.clone());
                    let running = compare_for.as_ref() == Some(&key);
                    let (alive, read, count) = s.open_compare(id, a, b, refresh, running).await;
                    if read.is_some() {
                        compare_pending = read;
                        compare_for = Some(key);
                    }
                    // Another compare's counting waits for nobody now.
                    count_pending = count;
                    alive && s.activity(None).await
                }
                Some(Command::CommitDiff { id, oid }) => {
                    let (provider, shown, clock, order) =
                        (s.provider.clone(), s.shown.clone(), s.clock, s.diff_order);
                    commit_pending = Some(Box::pin(as_user(async move {
                        let (cache, result) = match shown {
                            Some((cache, _)) => {
                                let r = crate::xray::commit_diff::read(
                                    provider.as_deref(),
                                    &cache,
                                    &id,
                                    oid.clone(),
                                    order,
                                    clock,
                                )
                                .await;
                                (cache.path().to_owned(), r)
                            }
                            None => (PathBuf::new(), Err(Error::Internal("no account yet".into()))),
                        };
                        Done::CommitDiffed(id, oid, cache, result)
                    })));
                    true
                }
                Some(Command::LineLeft(id)) => {
                    if line_for.as_ref() == Some(&id) {
                        line_for = None;
                        line_pending = None;
                    }
                    true
                }
                Some(Command::LineOrigin(ask)) => {
                    line_for = Some(ask.id.clone());
                    let origin = crate::xray::line::Origin::new(*ask);
                    match s.line_step(origin.clone()) {
                        Some(read) => {
                            line_pending = Some(read);
                            true
                        }
                        None => {
                            let base = crate::xray::line::Part::Failed("no account yet".into());
                            let origin = crate::xray::line::Origin { base, ..origin };
                            s.send(Update::LineOrigin(Arc::new(origin))).await
                        }
                    }
                }
                Some(Command::SinceDiff { id, from, to }) => {
                    let (provider, shown, clock, order) =
                        (s.provider.clone(), s.shown.clone(), s.clock, s.diff_order);
                    // The diff shows one scope at a time: this replaces a
                    // commit read still running.
                    commit_pending = Some(Box::pin(as_user(async move {
                        let (cache, result) = match shown {
                            Some((cache, _)) => {
                                let r = crate::xray::since::read(
                                    provider.as_deref(),
                                    &cache,
                                    &id,
                                    &from,
                                    &to,
                                    order,
                                    clock,
                                )
                                .await;
                                (cache.path().to_owned(), r)
                            }
                            None => (PathBuf::new(), Err(Error::Internal("no account yet".into()))),
                        };
                        Done::SinceDiffed(id, from, to, cache, result)
                    })));
                    true
                }
                Some(Command::CompareDiff { id, a, b, paths, first }) => {
                    // A newer whole diff replaces the one before, and its
                    // colours.
                    version_colour_pending = None;
                    compare_colours.clear();
                    compare_diff_for = Some(id.clone());
                    compare_diff_at = None;
                    let job = crate::xray::compare_diff::Job::new(id, a, b, paths, first);
                    // The user waits for the first file (NEX-154).
                    version_pending = Some(s.compare_step(Box::new(job), true));
                    true
                }
                Some(Command::CompareDiffAt { id, a, b, file }) => {
                    // Its step in flight holds the job: the next step
                    // takes it.
                    if compare_diff_for.as_ref() == Some(&id) {
                        compare_diff_at = Some((id, a, b, file));
                    }
                    true
                }
                Some(Command::CompareLeft(id)) => {
                    if s.compare_shown.as_ref().is_some_and(|(shown, ..)| *shown == id) {
                        s.compare_shown = None;
                        count_pending = None;
                    }
                    true
                }
                Some(Command::XrayLeft(id)) => {
                    if s.xray_pr.as_ref() == Some(&id) {
                        s.xray_pr = None;
                    }
                    // Nobody waits for its commits' files now (NEX-228).
                    files_queue.retain(|(queued, _)| *queued != id);
                    true
                }
                Some(Command::DiffLeft(id)) => {
                    if s.diff_shown.as_ref() == Some(&id) {
                        s.diff_shown = None;
                    }
                    // Nor does a line's card (NEX-234 part 2).
                    if line_for.as_ref() == Some(&id) {
                        line_for = None;
                        line_pending = None;
                    }
                    // A whole compare's diff reads for nobody now (NEX-347).
                    if compare_diff_for.as_ref() == Some(&id) {
                        compare_diff_for = None;
                        compare_diff_at = None;
                        version_pending = None;
                        version_colour_pending = None;
                        compare_colours.clear();
                    }
                    colour_queue.retain(|(queued, ..)| *queued != id);
                    ahead_queue.retain(|(queued, _)| *queued != id);
                    // Its running jobs stop, and send nothing (#980).
                    colour_pending.take_if(|(of, _)| *of == id);
                    ahead_pending.take_if(|(of, _)| *of == id);
                    start_colours!();
                    true
                }
                Some(Command::TriagePrepare { only }) => {
                    if write_pending.is_some() {
                        s.send(Update::TriageRefused("another write is still running; nothing was sent".into())).await
                    } else {
                        match s.triage_prepare(only).await {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::TriageSend { batch, held }) => {
                    if write_pending.is_some() {
                        s.send(Update::TriageRefused("another write is still running; nothing was sent".into())).await
                    } else {
                        match s.triage_send(batch, held) {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::Prepare { target, kind }) => {
                    if write_pending.is_some() {
                        s.send(Session::<P>::write_failed(target, kind, "another write is still running".into())).await
                    } else {
                        match s.prepare(target, kind) {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::PrepareViewed(plan)) => {
                    if write_pending.is_some() {
                        s.send(Update::ViewedRefused { pr: plan.pr.clone(), message: "another write is still running".into() }).await
                    } else {
                        match s.prepare_viewed(plan) {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::SendViewed(plan)) => {
                    if write_pending.is_some() {
                        s.send(Update::ViewedRefused { pr: plan.pr.clone(), message: "another write is still running; nothing was sent".into() }).await
                    } else {
                        match s.send_viewed(plan) {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::PrepareRerun { pr, job_id }) => {
                    if write_pending.is_some() {
                        s.send(Update::RerunRefused { pr, message: "another write is still running".into() }).await
                    } else {
                        match s.prepare_rerun(pr, job_id).await {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::Rerun(plan)) => {
                    if write_pending.is_some() {
                        s.send(Update::RerunRefused { pr: plan.pr.clone(), message: "another write is still running; nothing was sent".into() }).await
                    } else {
                        match s.rerun(plan).await {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
                Some(Command::Write(w)) => {
                    if write_pending.is_some() {
                        s.send(Session::<P>::write_failed(w.target, w.kind, "another write is still running; nothing was sent".into())).await
                    } else {
                        match s.write(w) {
                            Ok(fut) => {
                                write_pending = Some(fut);
                                true
                            }
                            Err(u) => s.send(*u).await,
                        }
                    }
                }
            },
            (at, done) = first_of(&mut beside), if !beside.is_empty() => {
                let _ = beside.remove(at);
                match done {
                    Done::Synced(index, result) => synced!(index, result),
                    _ => unreachable!("only syncs run beside the slot"),
                }
            }
            done = async { pending.as_mut().expect("guarded").await }, if pending.is_some() => {
                pending = None;
                connect_pending = false;
                match done {
                    Done::Connected(Ok(c)) => {
                        let same = s.shown.as_ref().is_some_and(|(cache, _)| c.same_account(cache));
                        let alive = s.connected(c).await && s.issues_reconnected(same).await;
                        // The log the old token was refused for (#665):
                        // read again, for the same account only.
                        match (log_again.take(), s.provider.clone().filter(|_| same)) {
                            (Some((repo, job_id)), Some(provider)) => {
                                log_pending = Some(read_log(provider, s.shown.clone(), s.clock, repo, job_id));
                                alive
                            }
                            (Some((_, job_id)), None) => {
                                alive
                                    && s.send(Update::JobLogFailed {
                                        job_id,
                                        not_ready: false,
                                        message: "the account changed; the log was not read".into(),
                                    })
                                    .await
                            }
                            (None, _) => alive,
                        }
                    }
                    Done::Connected(Err(err)) => {
                        let alive = s.connect_failed(&err).await;
                        // No new token: the log's read says so.
                        match log_again.take() {
                            Some((_, job_id)) => {
                                alive
                                    && s.send(Update::JobLogFailed {
                                        job_id,
                                        not_ready: false,
                                        message: err.to_string(),
                                    })
                                    .await
                            }
                            None => alive,
                        }
                    }
                    Done::SlotAnswered(ask, answer) => match s.start_sync(ask, answer).await {
                        Some(sync) => {
                            pending = Some(sync);
                            s.send(Update::Syncing(true)).await
                        }
                        None => s.slot_held(ask).await,
                    },
                    Done::Synced(index, result) => synced!(index, result),
                    Done::Detail(id, cache, result) => s.detail_done(id, cache, result).await,
                    Done::DetailHeld(..)
                    | Done::Found(..)
                    | Done::Prepared(..)
                    | Done::Written(..)
                    | Done::Diffed(..)
                    | Done::DiffAhead(..)
                    | Done::XrayRead(..)
                    | Done::PathRead(..)
                    | Done::CommitFilesRead(..)
                    | Done::Compared(..)
                    | Done::Counted(..)
                    | Done::CompareDiffStep(..)
                    | Done::CommitDiffed(..)
                    | Done::LineRead(..)
                    | Done::SinceDiffed(..)
                    | Done::CompareColoured(..)
                    | Done::Coloured(..)
                    | Done::ViewedRead(..)
                    | Done::FilesRead(..)
                    | Done::Logged(..)
                    | Done::Jobs(..)
                    | Done::Context(..)
                    | Done::CiBoardRead(..)
                    | Done::LandingRunsRead(..)
                    | Done::Previewed(..)
                    | Done::PreviewFetched(..)
                    | Done::Searched(..)
                    | Done::RepoPaths(..)
                    | Done::DriftRead(..)
                    | Done::FirstReleaseRead(..)
                    | Done::ReviewWaitRead(..)
                    | Done::DiffSearched(..)
                    | Done::NextSynced(..)
                    | Done::IssuesSynced(..)
                    | Done::IssueRead(..)
                    | Done::ViewedPrepared(..)
                    | Done::ViewedSent(..)
                    | Done::RerunPrepared(..)
                    | Done::Rerun(..)
                    | Done::TriagePrepared(..)
                    | Done::TriageSent(..)
                    | Done::Warmed(..)
                    | Done::Prefetched(..)
                    | Done::PrefetchPlanned(..)
                    | Done::Resynced(..)
                    | Done::ShippedStored(..)
                    | Done::ShippedSynced(..)
                    | Done::EventsClaimed(..)
                    | Done::Events(..) => {
                        unreachable!("finds and writes run in their own slots")
                    }
                }
            },
            done = async { write_pending.as_mut().expect("guarded").await }, if write_pending.is_some() => {
                write_pending = None;
                match done {
                    Done::Prepared(target, kind, cache, result, pr) => s.prepared_done(target, kind, cache, result, pr).await,
                    Done::Written(w, result, refreshed) => s.written(w, result, refreshed).await,
                    Done::ViewedPrepared(plan, cache, result) => s.viewed_prepared(plan, cache, result).await,
                    Done::ViewedSent(plan, cache, sent, marks) => s.viewed_sent(plan, cache, sent, marks).await,
                    Done::RerunPrepared(pr, cache, result) => s.rerun_prepared(pr, cache, result).await,
                    Done::Rerun(plan, outcome, refused, refreshed) => s.rerun_done(plan, outcome, refused, refreshed).await,
                    Done::TriagePrepared(cache, result) => s.triage_prepared(cache, result).await,
                    Done::TriageSent(cache, sent) => s.triage_sent(cache, sent).await,
                    _ => unreachable!("only writes run here"),
                }
            },
            // A world sync stored a repo: open feeds read again now, not
            // only after the last repo (NEX-162).
            () = events_progress.notified() => s.send(Update::EventsChanged).await,
            done = async { events_pending.as_mut().expect("guarded").await }, if events_pending.is_some() => {
                events_pending = None;
                match done {
                    Done::EventsClaimed(due, won, limited) => {
                        events_pending = s.start_events(due, won, limited).await;
                        // The world sync is held (another process, or this
                        // one's own claim after `r`): what is stored reaches
                        // the feed only if the feed reads again (NEX-144).
                        if std::mem::take(&mut s.events_elsewhere) {
                            s.world_ended();
                            s.send(Update::EventsChanged).await
                                && s.send_red_mains(false).await
                                && s.send_followed()
                        } else {
                            true
                        }
                    }
                    Done::Events(cache, result) => {
                        // A result for an account no longer on screen changes nothing.
                        let ours = s.shown.as_ref().is_some_and(|(c, _)| c.path() == cache);
                        let ok = result.is_ok();
                        // An error can come after some repos were stored.
                        let news = result.as_ref().map_or(true, |w| w.new_events > 0);
                        let (alive, history_left) = if ours {
                            let left = s.events_done(result);
                            if ok {
                                s.world_ended();
                            }
                            // The user came back while it ran or waited.
                            if s.presence() == Presence::Here {
                                s.feeds_catch_up().await;
                            }
                            // New actors for the bar's values (NEX-159).
                            // New CI on main and releases reach what is
                            // followed now, not at the next section sync (#899).
                            let told = s.send(Update::EventsChanged).await
                                && (!news || s.send_values())
                                && s.send_red_mains(ok).await
                                && s.send_followed();
                            (told, left)
                        } else {
                            s.events_claim = None;
                            (true, false)
                        };
                        if ours && ok {
                            s.events_followup(history_left).await;
                        }
                        alive
                    }
                    _ => unreachable!("only event syncs run here"),
                }
            },
            Some((cache, index)) = issue_pages_came.recv() => s.issue_page_stored(cache, index).await,
            (at, done) = first_of(&mut issues_beside), if !issues_beside.is_empty() => {
                let _ = issues_beside.remove(at);
                match done {
                    Done::IssuesSynced(cache, index, result) => {
                        s.issue_synced(cache, index, result).await
                    }
                    _ => unreachable!("only issue tab syncs run here"),
                }
            }
            done = async { issues_pending.as_mut().expect("guarded").await }, if issues_pending.is_some() => {
                issues_pending = None;
                match done {
                    Done::IssuesSynced(cache, index, result) => {
                        s.issue_synced(cache, index, result).await
                    }
                    _ => unreachable!("only issue tab syncs run here"),
                }
            },
            done = async { issue_read_pending.as_mut().expect("guarded").await }, if issue_read_pending.is_some() => {
                issue_read_pending = None;
                issue_read_for = None;
                issue_read_path = None;
                match done {
                    Done::IssueRead(cache, id, result) => s.issue_read_done(cache, id, result).await,
                    _ => unreachable!("only issue reads run here"),
                }
            },
            done = async { next_pending.as_mut().expect("guarded").await }, if next_pending.is_some() => {
                next_pending = None;
                match done {
                    Done::NextSynced(cache, details, result) => {
                        let ok = result.is_ok();
                        let alive = s.next_synced(cache, details, result).await;
                        // `:next` can bring a new repo into my world.
                        if ok && events_pending.is_none() {
                            s.events_followup(false).await;
                        }
                        if let Some(details) = s.next_full_wanted.take() {
                            next_pending = s.start_next_sync(details);
                            s.send_next(next_pending.is_some(), false).await;
                        }
                        alive
                    }
                    _ => unreachable!("only :next syncs run here"),
                }
            },
            done = async { diff_search_pending.as_mut().expect("guarded").await }, if diff_search_pending.is_some() => {
                diff_search_pending = None;
                match done {
                    Done::DiffSearched(seq, found) => {
                        if let Err(e) = &found {
                            tracing::warn!("diff search failed: {e}");
                        }
                        s.send(Update::DiffSearched {
                            seq,
                            found: found.map(std::sync::Arc::new),
                        })
                        .await
                    }
                    _ => unreachable!("only diff searches run here"),
                }
            },
            (path, answer) = async { s.later.front_mut().expect("guarded").await }, if !s.later.is_empty() => {
                s.later.pop_front();
                refresh_due = false;
                // Of an account no longer on screen: nothing.
                let alive = path.as_deref() != s.shown.as_ref().map(|(c, _)| c.path())
                    || s.answered(answer).await;
                // Another change is off track: the queue has its row.
                if alive && std::mem::take(&mut s.next_moved) {
                    s.send_next(next_pending.is_some(), false).await;
                }
                alive
            },
            Some(told) = log_told_came.recv() => {
                refresh_due = false;
                s.log_pass_ended(told).await
            },
            next = async { due_pending.as_mut().expect("guarded").await }, if due_pending.is_some() => {
                due_pending = None;
                refresh_due = false;
                // Keep a promised wake even if another process moved its
                // deadline: that wake must show the data it stored.
                due_ms = match (due_ms, next) {
                    (Some(earlier), Some(next)) => Some(earlier.min(next)),
                    (_, next) => next,
                };
                true
            },
            done = async { ci_board_pending.as_mut().expect("guarded").await }, if ci_board_pending.is_some() => {
                ci_board_pending = None;
                refresh_due = false;
                match done {
                    Done::CiBoardRead(cache, scope, result) if s.shows_cache(&cache) && s.scope == scope => {
                        let update = match result {
                            Ok(board) => Update::CiBoard(Arc::new(board)),
                            Err(e) => Update::CiBoardFailed(logged("cannot read the ci board", &e)),
                        };
                        s.send(update).await
                    }
                    Done::CiBoardRead(..) => true,
                    _ => unreachable!("only CI board cache reads run here"),
                }
            },
            done = async { landing_runs_pending.as_mut().expect("guarded").await }, if landing_runs_pending.is_some() => {
                landing_runs_pending = None;
                refresh_due = false;
                match done {
                    Done::LandingRunsRead(repo, oid, cache, result) if s.shows_cache(&cache) => {
                        let update = match result {
                            Ok(runs) => Update::LandingRuns(Arc::new(runs)),
                            Err(e) => Update::LandingRunsFailed { repo, oid, message: logged("cannot read the landing's runs", &e) },
                        };
                        s.send(update).await
                    }
                    Done::LandingRunsRead(..) => true,
                    _ => unreachable!("only landing-run cache reads run here"),
                }
            },
            done = async { preview_pending.as_mut().expect("guarded").await }, if preview_pending.is_some() => {
                preview_pending = None;
                refresh_due = false;
                match done {
                    Done::Previewed(what, cache, result) => s.preview_done(what, cache, result).await,
                    _ => unreachable!("only previews run here"),
                }
            },
            done = async { preview_fetch_pending.as_mut().expect("guarded").await }, if preview_fetch_pending.is_some() => {
                preview_fetch_pending = None;
                let alive = match done {
                    Done::PreviewFetched(pr, cache, result) => s.preview_fetched(pr, cache, result).await,
                    _ => unreachable!("only preview reads from the host run here"),
                };
                if let Some(pr) = s.preview_fetch_next.take() {
                    preview_fetch_pending = s.fetch_preview(pr).await;
                }
                alive
            },
            done = async { paths_pending.as_mut().expect("guarded").await }, if paths_pending.is_some() => {
                paths_pending = None;
                match done {
                    Done::RepoPaths(repo, cache, paths) => s.repo_paths_done(repo, cache, paths).await,
                    _ => unreachable!("only path completion reads run here"),
                }
            },
            done = async { search_pending.as_mut().expect("guarded").await }, if search_pending.is_some() => {
                search_pending = None;
                match done {
                    Done::Searched(seq, cache, found) => s.searched(seq, cache, found).await,
                    _ => unreachable!("only searches run here"),
                }
            },
            done = async { path_pending.as_mut().expect("guarded").await }, if path_pending.is_some() => {
                path_pending = None;
                path_for = None;
                match done {
                    Done::PathRead(ask, cache, result) => s.path_done(ask, cache, result).await,
                    _ => unreachable!("only path reads run here"),
                }
            },
            done = async { log_pending.as_mut().expect("guarded").await }, if log_pending.is_some() => {
                log_pending = None;
                match done {
                    Done::Logged(job_id, Ok(rows)) => {
                        s.send(Update::JobLog { job_id, log: std::sync::Arc::new(rows) }).await
                    }
                    // A refused token (#665): the loop connects again,
                    // and the log is read again after it.
                    // Once: the read after it says what it got.
                    Done::Logged(job_id, Err(e))
                        if token_refused(&e)
                            && log_for.as_ref().is_some_and(|(_, id)| *id == job_id)
                            && s.reread_token() =>
                    {
                        log_again = log_for.take();
                        true
                    }
                    Done::Logged(job_id, Err(e)) => {
                        tracing::warn!(code = e.code().as_str(), "job log failed: {}", e.log_text());
                        s.send(Update::JobLogFailed {
                            job_id,
                            not_ready: e.code() == crate::error::ErrorCode::NotFound,
                            message: e.to_string(),
                        })
                        .await
                    }
                    _ => unreachable!("only logs run here"),
                }
            },
            done = async { shipped_pending.as_mut().expect("guarded").await }, if shipped_pending.is_some() => {
                shipped_pending = None;
                shipped_syncing = None;
                let shown = s.shown.as_ref().map(|(c, _)| c.path().to_owned());
                match done {
                    // Another account's cache is on screen now.
                    Done::ShippedStored(cache, ..) | Done::ShippedSynced(cache, ..)
                        if shown.as_deref() != Some(cache.path()) => true,
                    Done::ShippedStored(cache, days, sync, read) => {
                        let (census, problem) = match read {
                            Ok(c) => (c, None),
                            Err(e) => (None, Some(logged("reading the census failed", &e))),
                        };
                        // No census of this window, or `r`: read it.
                        let read = problem.is_none()
                            && (sync || census.as_ref().is_none_or(|c| c.days != days));
                        let host = s.provider.clone().filter(|_| read && s.reads_host());
                        let syncing = host.is_some();
                        if let Some(provider) = host {
                            shipped_syncing = Some((cache.path().to_owned(), days));
                            let clock = s.clock;
                            let cache = cache.clone();
                            shipped_pending = Some(Box::pin(as_user(async move {
                                let done =
                                    crate::shipped::sync(provider.as_ref(), &cache, days, clock).await;
                                Done::ShippedSynced(cache, days, done)
                            })));
                        }
                        s.send(Update::Shipped {
                            census: census.map(Arc::new),
                            days,
                            syncing,
                            problem,
                        })
                        .await
                    }
                    Done::ShippedSynced(cache, days, done) => match done {
                        Ok(()) => {
                            shipped_pending = Some(shipped_stored(cache, days, false, s.clock));
                            true
                        }
                        Err(e) => {
                            let problem = logged("reading the census from the host failed", &e);
                            // What is stored stays: a failed read stores nothing.
                            let census = cache.census((s.clock)()).await.ok().flatten();
                            s.send(Update::Shipped {
                                census: census.map(Arc::new),
                                days,
                                syncing: false,
                                problem: Some(problem),
                            })
                            .await
                        }
                    },
                    _ => unreachable!("only the census runs here"),
                }
            },
            done = async { jobs_pending.as_mut().expect("guarded").await }, if jobs_pending.is_some() => {
                jobs_pending = None;
                match done {
                    Done::Jobs(repo, run_id, attempt, Ok((jobs, list))) => {
                        s.send(Update::RunJobs { repo, run_id, attempt, jobs, list }).await
                    }
                    Done::Jobs(repo, run_id, attempt, Err(e)) => {
                        let message = logged("reading a run's jobs failed", &e);
                        s.send(Update::RunJobsFailed { repo, run_id, attempt, message }).await
                    }
                    _ => unreachable!("only jobs run here"),
                }
            },
            done = async { context_pending.as_mut().expect("guarded").await }, if context_pending.is_some() => {
                context_pending = None;
                match done {
                    Done::Context(id, path, Ok((head_oid, text))) => {
                        s.send(Update::Context { id, head_oid, path, text: Arc::new(text) }).await
                    }
                    Done::Context(id, path, Err(e)) => {
                        tracing::warn!(code = e.code().as_str(), "file text failed: {}", e.log_text());
                        s.send(Update::ContextFailed { id, path, message: e.to_string() }).await
                    }
                    _ => unreachable!("only file texts run here"),
                }
            },
            done = async { diff_pending.as_mut().expect("guarded").await }, if diff_pending.is_some() => {
                diff_pending = None;
                match done {
                    Done::Diffed(id, cache, result) => {
                        if result.is_ok() && s.diff_pr.as_ref() == Some(&id) {
                            viewed_pending = s.read_viewed(id.clone());
                        }
                        s.diffed(id, cache, result).await
                    }
                    _ => unreachable!("only diffs run here"),
                }
            },
            done = async { diff_ahead_pending.as_mut().expect("guarded").await }, if diff_ahead_pending.is_some() => {
                diff_ahead_pending = None;
                diff_ahead_for = None;
                match done {
                    Done::DiffAhead(cache, result) => s.diff_ahead_done(cache, result).await,
                    _ => unreachable!("only diffs fetched ahead run here"),
                }
                true
            },
            done = async { xray_pending.as_mut().expect("guarded").await }, if xray_pending.is_some() => {
                xray_pending = None;
                xray_for = None;
                match done {
                    Done::XrayRead(id, cache, result) => s.xray_done(id, None, cache, result, false).await,
                    _ => unreachable!("only commit lists run here"),
                }
            },
            done = async { compare_pending.as_mut().expect("guarded").await }, if compare_pending.is_some() => {
                compare_pending = None;
                compare_for = None;
                match done {
                    Done::Compared(id, a, b, cache, result) => {
                        let (alive, count) = s.compare_done(id, a, b, cache, result).await;
                        if count.is_some() {
                            count_pending = count;
                        }
                        alive
                    }
                    _ => unreachable!("only compares run here"),
                }
            },
            done = async { commit_pending.as_mut().expect("guarded").await }, if commit_pending.is_some() => {
                commit_pending = None;
                match done {
                    Done::CommitDiffed(id, oid, cache, result) => s.commit_diffed(id, oid, cache, result).await,
                    Done::SinceDiffed(id, from, to, cache, result) => s.since_diffed(id, from, to, cache, result).await,
                    _ => unreachable!("only commit diffs and the change since a head run here"),
                }
            },
            done = async { line_pending.as_mut().expect("guarded").await }, if line_pending.is_some() => {
                match done {
                    Done::LineRead(cache, origin, failed) => {
                        let (alive, next) = s.line_read(cache, *origin, failed).await;
                        line_pending = next;
                        alive
                    }
                    _ => unreachable!("only a line's origin runs here"),
                }
            },
            done = async { version_pending.as_mut().expect("guarded").await }, if version_pending.is_some() => {
                version_pending = None;
                match done {
                    Done::CompareDiffStep(job, cache, result) => {
                        let (alive, job) = s.compare_stepped(job, cache, result).await;
                        if let Some(mut job) = job {
                            // Its colours wait in turn; the lines first.
                            while let Some((path, colour, start)) = job.next_colour() {
                                compare_colours.push_back((job.id.clone(), job.a.clone(), job.b.clone(), path, colour, start));
                            }
                            // The file the user moved to goes first, for
                            // the user (NEX-370).
                            let moved = compare_diff_at
                                .take_if(|(id, a, b, _)| job.id == *id && job.a == *a && job.b == *b)
                                .is_some_and(|(.., file)| job.prefer(file));
                            if !job.done() {
                                version_pending = Some(s.compare_step(job, moved));
                            }
                        }
                        if version_colour_pending.is_none() {
                            version_colour_pending = next_compare_colour(&mut compare_colours);
                        }
                        alive
                    }
                    _ => unreachable!("only whole compare diffs run here"),
                }
            },
            done = async { version_colour_pending.as_mut().expect("guarded").await }, if version_colour_pending.is_some() => {
                version_colour_pending = next_compare_colour(&mut compare_colours);
                match done {
                    Done::CompareColoured(id, a, b, path, start, Ok(colours)) => {
                        let colours = crate::xray::compare_diff::relative(path, colours, start);
                        s.send(Update::CompareColours { id, a, b, colours: Arc::new(colours) }).await
                    }
                    Done::CompareColoured(.., Err(e)) => {
                        // The lines stay plain, as a file of no known
                        // language does.
                        tracing::warn!("a file of a whole compare got no colour: {}", e.log_text());
                        true
                    }
                    _ => unreachable!("only whole compare colours run here"),
                }
            },
            done = async { count_pending.as_mut().expect("guarded").await }, if count_pending.is_some() => {
                match done {
                    Done::Counted(id, a, b, cache, result) => {
                        let reading = compare_for.as_ref() == Some(&(id.clone(), a.clone(), b.clone()));
                        let (alive, next) = s.counted(id, a, b, cache, result, reading).await;
                        count_pending = next;
                        alive
                    }
                    _ => unreachable!("only counting runs here"),
                }
            },
            done = async { files_pending.as_mut().expect("guarded").await }, if files_pending.is_some() => {
                let alive = match done {
                    Done::CommitFilesRead(id, oid, cache, result) => {
                        let running = xray_for.as_ref() == Some(&id);
                        s.xray_done(id, Some(oid), cache, result, running).await
                    }
                    _ => unreachable!("only commit files run here"),
                };
                files_for = files_queue.pop_front();
                files_pending = files_for
                    .clone()
                    .and_then(|(id, oid)| s.read_commit_files(id, oid));
                // No provider now: each job left waits for nobody, and
                // its view must hear so, or it says "reading" for good.
                let unread = match files_for.take() {
                    Some(job) if files_pending.is_none() => {
                        std::iter::once(job).chain(files_queue.drain(..)).collect()
                    }
                    other => {
                        files_for = other;
                        Vec::new()
                    }
                };
                alive && s.files_unread(unread).await
            },
            done = async { drift_pending.as_mut().expect("guarded").await }, if drift_pending.is_some() => {
                drift_pending = None;
                drift_for = None;
                match done {
                    Done::DriftRead(id, cache, result) => s.drift_read(id, cache, result).await,
                    Done::FirstReleaseRead(id, cache, result) => {
                        s.first_release_read(id, cache, result).await
                    }
                    _ => unreachable!("only drift and first release reads run here"),
                }
            },
            done = async { review_wait_pending.as_mut().expect("guarded").await }, if review_wait_pending.is_some() => {
                review_wait_pending = None;
                match done {
                    Done::ReviewWaitRead(id, cache, result) => s.review_wait_read(id, cache, result).await,
                    _ => unreachable!("only review wait reads run here"),
                }
            },
            done = async { viewed_pending.as_mut().expect("guarded").await }, if viewed_pending.is_some() => {
                viewed_pending = None;
                match done {
                    Done::ViewedRead(id, cache, result) => s.viewed_read(id, cache, result).await,
                    Done::FilesRead(id, cache, result) => s.files_read(id, cache, result).await,
                    _ => unreachable!("only viewed reads run here"),
                }
            },
            done = async { colour_pending.as_mut().expect("guarded").1.as_mut().await }, if colour_pending.is_some() => {
                colour_pending = None;
                start_colours!();
                match done {
                    Done::Coloured(id, cache, result) => s.coloured(id, cache, result, false).await,
                    _ => unreachable!("only colours run here"),
                }
            },
            done = async { ahead_pending.as_mut().expect("guarded").1.as_mut().await }, if ahead_pending.is_some() => {
                ahead_pending = None;
                start_colours!();
                match done {
                    Done::Coloured(id, cache, result) => s.coloured(id, cache, result, true).await,
                    _ => unreachable!("only colours run here"),
                }
            },
            done = async { find_pending.as_mut().expect("guarded").await }, if find_pending.is_some() => {
                find_pending = None;
                find_for = None;
                match done {
                    Done::Found(target, cache, result) => s.found(target, cache, *result).await,
                    _ => unreachable!("only finds run here"),
                }
            },
            done = async { detail_pending.as_mut().expect("guarded").await }, if detail_pending.is_some() => {
                detail_pending = None;
                detail_for = None;
                match done {
                    Done::DetailHeld(id, cache, held, user) => {
                        s.detail_held(id, cache, held, user).await
                    }
                    Done::Detail(id, cache, result) => {
                        let read = result.is_ok();
                        let alive = s.detail_done(id.clone(), cache, result).await;
                        // Its diff, ahead of `d` (NEX-217).
                        let open = s.open_pr.as_ref().is_some_and(|(o, _)| *o == id);
                        // Not while the user's own fetch of it runs.
                        let asked = diff_pending.is_some() && s.diff_pr.as_ref() == Some(&id);
                        if read && open && !asked && diff_ahead_pending.is_none() {
                            diff_ahead_pending = s.diff_ahead().await;
                            diff_ahead_for = diff_ahead_pending.as_ref().map(|_| id.clone());
                        }
                        // A new head wants its files (NEX-173).
                        if viewed_pending.is_none() {
                            viewed_pending = s.read_open_files().await;
                        }
                        // And what landed on its base (NEX-387), or the
                        // first release that holds it (#42).
                        if read && open && drift_for.as_ref() != Some(&id) {
                            drift_pending = s.read_open_drift(detail_for_user).await;
                            drift_for = drift_pending.as_ref().map(|_| id.clone());
                        }
                        // And how long its repo's merged PRs waited for
                        // review (#891), while it waits for one.
                        if read && open && review_wait_pending.is_none() {
                            review_wait_pending = s.read_open_review_wait().await;
                        }
                        // And the tree on screen its commits (NEX-33).
                        if xray_pending.is_none() {
                            xray_pending = s.xray_followup(&id, detail_for_user).await;
                            xray_for = xray_pending.as_ref().map(|_| id.clone());
                        }
                        alive
                    }
                    _ => unreachable!("only detail fetches run here"),
                }
            },
            done = async { resync_pending.as_mut().expect("guarded").await }, if resync_pending.is_some() => {
                resync_pending = None;
                match done {
                    // A result for an account no longer on screen changes nothing.
                    Done::Resynced(cache, result)
                        if s.shown.as_ref().is_some_and(|(c, _)| c.path() == cache) =>
                    {
                        s.resynced(result);
                        s.send(Update::EventsChanged).await
                            && s.send_values()
                            && s.send_red_mains(false).await
                    }
                    Done::Resynced(..) => true,
                    _ => unreachable!("only resyncs run here"),
                }
            },
            done = async { warm_pending.as_mut().expect("guarded").2.as_mut().await }, if warm_pending.is_some() => {
                warm_pending = None;
                let Done::Warmed(key, result) = done else { unreachable!("only warm pages run here") };
                if let Err(e) = result {
                    tracing::warn!("cannot warm a section: {}", e.log_text());
                    if e.stops_all() || e.is_transient() { s.warm_queue.clear(); }
                    if let Error::RateLimited { retry_after_secs, .. } = e {
                        let until = clock().saturating_add(wait_ms(retry_after_secs));
                        s.limit_met(until);
                    }
                }
                if s.sections[s.visible].key == key { s.show_section().await } else { s.send_sizes().await }
            },
            done = async { prefetch_pending.as_mut().expect("guarded").await }, if prefetch_pending.is_some() => {
                prefetch_pending = None;
                prefetch_planning = false;
                s.prefetching.clear();
                match done {
                    Done::PrefetchPlanned(context, result) => {
                        prefetch_pending = s.start_prefetch(context, result, detail_for.as_ref(), find_for.as_ref());
                    }
                    // A result for another account's cache: this account
                    // looks for work at once.
                    Done::Prefetched(_, cache, _)
                        if s.shown.as_ref().is_none_or(|(c, _)| c.path() != cache) =>
                    {
                        s.prefetch_next_ms = Some(clock());
                        s.preview_after_prefetch = None;
                    }
                    Done::Prefetched(jobs, _, result) => {
                        // The pane waited for one of them (review of #550).
                        let awaited = s.preview_after_prefetch.take();
                        let mut awaited_read = false;
                        let results = match result {
                            Ok(results) => results,
                            Err(e) => {
                                for job in &jobs {
                                    s.preview_refresh(job, Some(&e)).await;
                                }
                                s.prefetched(&Err::<(), _>(e));
                                Vec::new()
                            }
                        };
                        // Keep each complete success even if a neighbour failed.
                        // Process errors last so success cannot clear their delay.
                        if !results.is_empty() {
                            s.prefetched(&Ok::<(), Error>(()));
                        }
                        let mut open_changed = false;
                        let mut preview_changed = false;
                        let mut pane_changed = false;
                        let mut failed = Vec::new();
                        for (job, result) in jobs.into_iter().zip(results) {
                            s.preview_refresh(&job, result.as_ref().err()).await;
                            let id = match result {
                                Ok(id) => id,
                                Err(e) => {
                                    failed.push((job, e));
                                    continue;
                                }
                            };
                            // Read again: a later failure starts its waits anew.
                            s.prefetch_failed.retain(|f| !f.job.serves(&job.want));
                            open_changed |= s.open_pr.as_ref().is_some_and(|(o, _)| *o == id);
                            preview_changed |= s.preview == Some(Previewing::Id(id));
                            // A landed or activity row's pane (NEX-381).
                            pane_changed |= s.preview_shows(&job);
                            awaited_read |= awaited
                                .as_ref()
                                .is_some_and(|n| job.reads_number(&n.repo, n.number));
                        }
                        for (job, e) in failed {
                            // A missing or refused PR, or one its organization
                            // keeps from the token, is local: it is not read
                            // again while the view wants it. A refused token,
                            // rate, network and cache failures still pause
                            // the queue.
                            // A missing PR, HTTP 4xx and an organization's
                            // denial are the PR's own: no timer. Another host
                            // error may pass: read it again after a growing
                            // wait (review of #590).
                            let own = matches!(&e, Error::NotFound { .. })
                                || e.is_org_denial()
                                || matches!(&e, Error::Host { message, .. } if message.starts_with("HTTP 4"));
                            let other = matches!(&e, Error::Host { .. }) && !e.is_transient();
                            if own || other {
                                tracing::warn!(code = e.code().as_str(), "prefetch failed: {}", e.log_text());
                                let now = clock();
                                let tries = s
                                    .prefetch_failed
                                    .iter()
                                    .find(|f| f.job.serves(&job.want))
                                    .map_or(0, |f| f.tries + 1);
                                s.prefetch_failed.retain(|f| !f.job.serves(&job.want));
                                let wait = PREFETCH_RETRY[tries.min(PREFETCH_RETRY.len() - 1)];
                                s.prefetch_failed.push(FailedPrefetch {
                                    job,
                                    retry_at: (!own).then(|| now.saturating_add(ms(wait))),
                                    tries,
                                });
                            } else {
                                s.prefetched(&Err::<(), _>(e));
                            }
                        }
                        if open_changed {
                            s.show_open_pr().await;
                        }
                        // The preview shows it: its row first, so the list
                        // and the pane agree on the head (NEX-254).
                        if preview_changed {
                            s.show_section().await;
                            preview_pending = s.read_preview();
                        } else if pane_changed {
                            preview_pending = s.read_preview();
                        }
                        // The pane waited for it, and it failed: the pane
                        // reads it itself now, in the user lane.
                        if let Some(pr) = awaited.filter(|_| !awaited_read) {
                            if preview_fetch_pending.is_none() {
                                preview_fetch_pending = s.fetch_preview(pr).await;
                            } else if s.preview_fetching.as_ref() != Some(&pr) {
                                s.preview_fetch_next = Some(pr);
                            }
                        }
                    }
                    _ => unreachable!("only prefetches run here"),
                }
                true
            },
            _ = tokio::time::sleep(sleep), if wake_ms.is_some() => {
                let now = clock();
                if detail_wake.is_some_and(|w| w <= now) {
                    detail_for_user = s.detail_user.is_some();
                    detail_pending = s.start_detail();
                    detail_for = detail_pending
                        .as_ref()
                        .and_then(|_| s.open_pr.as_ref().map(|(id, _)| id.clone()));
                }
                if prefetch_wake.is_some_and(|w| w <= now) {
                    prefetch_pending = s.plan_prefetch(detail_for.as_ref(), find_for.as_ref());
                    prefetch_planning = prefetch_pending.is_some();
                }
                if events_wake.is_some_and(|w| w <= now) {
                    events_pending = s.ask_events();
                }
                if issues_wake.is_some_and(|w| w <= now) {
                    s.issues_woke();
                }
                if s.next_held_ms.is_some_and(|h| h <= now) && next_wake.is_some() {
                    // A sync asked during a rate limit, now that it ended
                    // (NEX-350). A limit stored since stops it again.
                    s.next_held_ms = None;
                    next_pending = s.start_next_sync(crate::next::Details::Due);
                    s.send_next(next_pending.is_some(), false).await;
                } else if next_wake.is_some_and(|w| w <= now) {
                    // A rate-limit hold or this process's backoff waits
                    // the round, as it waits the sections (NEX-134).
                    let held = match s.shared().await {
                        Some(shared) => s.allowed_ms(&shared),
                        None => s.backoff_until_ms,
                    };
                    if let Some(until) = held.filter(|u| *u > now) {
                        s.next_auto_ms = Some(until);
                    } else {
                        // Only the searches (NEX-132).
                        let every = schedule::jitter(crate::alert::EVERY, s.jitter_unit);
                        s.next_auto_ms = Some(now + ms(every));
                        next_pending = s.start_next_sync(crate::next::Details::None);
                    }
                }
                let manual = manual_ms.is_some_and(|m| m <= now);
                // Consume this wake only when its timer ran. A feed update
                // must not postpone the cache read promised by this timer.
                if section_wake.is_some_and(|w| w <= now) {
                    due_ms = None;
                }
                if section_wake.is_none_or(|w| w > now) {
                    true
                } else if s.provider.is_none() || (manual && s.blocked) {
                    // Not connected, or the token was refused: connect
                    // again. A pending `r` stays wanted: its sync follows a
                    // good connect; a failed one clears it. `r` connects at
                    // most once per 5 s.
                    if manual {
                        s.last_manual_ms = Some(now);
                    }
                    s.blocked = false;
                    pending = Some(connecting(&mut connect, s.rebuild));
                    connect_pending = true;
                    // What is followed, as stored (review of #937): a
                    // standing also moves with the clock (an old
                    // auto-merge on claims nothing), and offline no sync
                    // sends it. No host read: the cache and the log.
                    s.send_followed()
                } else {
                    if manual {
                        s.refresh_wanted = false;
                        s.last_manual_ms = Some(clock());
                    }
                    let ask = SlotAsk {
                        index: s.visible,
                        manual,
                        follows: false,
                    };
                    pending = s.ask_slot(ask);
                    pending.is_some() || s.slot_held(ask).await
                }
            },
        };
        if !alive {
            s.release_claims().await;
            return;
        }
        if pending.is_some() {
            due_ms = None;
            due_pending = None;
        } else if refresh_due {
            // Read the shared schedule without holding command dispatch.
            // A state change replaces a read made with older local state.
            due_pending = Some(s.due_ms());
        }
    }
}

/// Fetch what changed since the viewer's review (NEX-38), once per pair
/// of commits: only when the head moved and nothing is stored for the pair.
async fn refresh_since_review<P: Provider>(
    provider: &P,
    cache: &Cache,
    id: &PrId,
    node_id: &str,
    clock: Clock,
) -> Result<()> {
    let Some((summary, since)) = cache.pr_since_review(id.clone()).await? else {
        return Ok(());
    };
    let Some(details) = summary.details.as_ref() else {
        return Ok(());
    };
    let Some(Some(mine)) = &details.my_review else {
        return Ok(());
    };
    if !details.changed_since_my_review() || since.is_some() {
        return Ok(());
    }
    let started = clock();
    let changes = provider.since_review(node_id, mine).await?;
    cache
        .record_since_review(id.clone(), started, changes)
        .await
}

/// The failures the cache holds for `:next`'s searches.
struct StoredProblems {
    searches: Vec<String>,
    waiting: Vec<String>,
}

/// `rate_limit_said`: the session's own problem is a rate limit, so a
/// stored one is left out.
fn stored_next_problems(
    syncs: &[(crate::next::Source, Option<crate::cache::SyncStatus>)],
    rate_limit_said: bool,
) -> StoredProblems {
    let mut out = StoredProblems {
        searches: Vec::new(),
        waiting: Vec::new(),
    };
    for status in syncs.iter().filter_map(|(_, s)| s.as_ref()) {
        if let Some(e) = &status.last_error
            && !(rate_limit_said && e.code == ErrorCode::RateLimited.as_str())
            && !out.searches.contains(&e.message)
        {
            out.searches.push(e.message.clone());
        }
        if let Some(w) = &status.waiting_error {
            let text = format!("waiting workflows not read: {w}");
            if !out.waiting.contains(&text) {
                out.waiting.push(text);
            }
        }
        if let Some(w) = &status.asks_error {
            let text = format!("review request times not read: {w}");
            if !out.waiting.contains(&text) {
                out.waiting.push(text);
            }
        }
        if let Some(w) = &status.since_error {
            let text = format!("changes since your reviews not read: {w}");
            if !out.waiting.contains(&text) {
                out.waiting.push(text);
            }
        }
        if let Some(w) = &status.links_error {
            let text = format!("PRs that close the same issue not read: {w}");
            if !out.waiting.contains(&text) {
                out.waiting.push(text);
            }
        }
    }
    out
}

/// Read a job's log and cut it into rows, off the loop. The user waits
/// for it (NEX-154). A stored rate limit holds it (#659).
fn read_log<'a, P: Provider + Send + Sync + 'a>(
    provider: Arc<P>,
    shown: Option<(Cache, String)>,
    clock: Clock,
    repo: String,
    job_id: u64,
) -> Pending<'a, P> {
    Box::pin(as_user(async move {
        let result = async {
            if let Some((cache, _)) = &shown {
                crate::events::not_held(cache, clock).await?;
            }
            let log = provider.job_log(&repo, job_id).await?;
            tokio::task::spawn_blocking(move || crate::ci_log::LogRows::new(&log))
                .await
                .map_err(|e| Error::stopped("the log worker", &e))
        }
        .await;
        Done::Logged(job_id, result)
    }))
}

fn connecting<'a, P, C, F>(connect: &mut C, rebuild: crate::cache::Rebuild) -> Pending<'a, P>
where
    P: Send,
    C: FnMut(crate::cache::Rebuild) -> F,
    F: Future<Output = Result<Connected<P>>> + Send + 'a,
{
    let fut = connect(rebuild);
    Box::pin(async move { Done::Connected(fut.await) })
}

/// Which of several queued reads is the newest (#865, 4): each takes a
/// ticket when it is queued, and only the last one taken is the latest.
#[derive(Clone, Default)]
struct Latest(Arc<std::sync::atomic::AtomicU64>);

/// A queued read's place in `Latest`.
struct Ticket {
    latest: Arc<std::sync::atomic::AtomicU64>,
    n: u64,
}

impl Latest {
    fn take(&self) -> Ticket {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        Ticket {
            latest: self.0.clone(),
            n,
        }
    }
}

impl Ticket {
    /// No read was queued after this one.
    fn is_latest(&self) -> bool {
        self.latest.load(std::sync::atomic::Ordering::Acquire) == self.n
    }
}

/// Before a confirmed write goes out: what GitHub does not check itself is
/// still as the question said. The question can stay open for long. Most
/// writes need no read here.
async fn still_so<P: crate::provider::Provider>(provider: &P, w: &Write) -> Result<()> {
    let refused = |why: String| Error::WriteRefused(format!("{why}; nothing was sent"));
    let again = |what: &'static str| async move {
        let now = provider.write_context(&w.target.node_id, None).await;
        now.map_err(|e| refused(format!("cannot read {what} again ({e})")))
    };
    match (w.kind, &w.context.merge, &w.context.pending) {
        // The PR's author can change the base, and GitHub takes no expected
        // base (security audit 2026-12-30).
        (WriteKind::Merge, Some(asked), _) => match again("the PR's base branch").await?.merge {
            Some(now) if now.base == asked.base => Ok(()),
            Some(now) => Err(refused(format!(
                "the PR now goes into {}, not {}",
                crate::text::clean(&now.base),
                crate::text::clean(&asked.base)
            ))),
            None => Err(refused("cannot read the PR's base branch again".into())),
        },
        // A comment that joins a pending review names no commit: GitHub
        // counts its lines at the newest one.
        (WriteKind::LineComment, _, Some(asked)) => {
            let now = again("the PR's newest commit").await?;
            if now.head_oid != w.context.head_oid {
                Err(refused(
                    "the PR has new commits, and the line can be another one there".into(),
                ))
            } else if now.pending.is_none_or(|p| p.id != asked.id) {
                Err(refused("your pending review is not there any more".into()))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
