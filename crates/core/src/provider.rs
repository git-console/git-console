//! The seam between core and a code host (ADR 0008). Only providers talk to a
//! host. GitHub is built in (`gic-github`); other hosts come later through a
//! stdio protocol that implements the same trait.

use std::future::Future;

use gic_proto::AccountId;

use crate::cache::{PrDetailRecord, PrRecord};
use crate::review::{Write, WriteContext};
use crate::{Error, Result};

/// Maximum complete PR details in one background request.
pub const DETAIL_BATCH: usize = 3;

/// A detail read's failure that stops the rest of its batch: a refused
/// token, a rate limit, a network or server failure. An organization
/// that keeps one PR from a working token (`Error::org_denial`) stops
/// only that row (NEX-400): the other PRs of the batch still read.
pub fn stops_batch(e: &Error) -> bool {
    e.stops_all() || e.is_transient()
}

/// Who waits for a host request (NEX-154). A provider keeps the lanes
/// apart: a `User` request never waits for a `Background` one (NEX-169). The default is `Background`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// The user asked for it and waits: a write step, the PR they opened,
    /// a diff, a log, a `:` bar read.
    User,
    /// Syncs, scheduled refreshes and reads ahead.
    Background,
}

tokio::task_local! {
    static LANE: Lane;
    static TURN: u64;
    static WALK: std::sync::Arc<std::sync::atomic::AtomicBool>;
}

/// The turn of the next `as_user`: the user's newest ask has the highest.
static NEXT_TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Run `fut` in the user lane: its host requests never wait for
/// background ones. A task-local: work that `fut` hands to `tokio::spawn` or
/// `spawn_blocking` is in the background lane again. Each call takes the
/// next turn, when it is called: in the user lane the newest ask goes
/// first (NEX-169). The user waits for what they asked last, such as the
/// diff they opened while the PR's own detail was still being read.
pub fn as_user<F: Future>(fut: F) -> impl Future<Output = F::Output> {
    as_user_at(next_turn(), fut)
}

/// A new turn, for work the user asks for now that starts later: a
/// queued colour job, the detail of the PR just opened (NEX-169).
pub fn next_turn() -> u64 {
    NEXT_TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// `as_user` with the turn taken when the user asked.
pub fn as_user_at<F: Future>(turn: u64, fut: F) -> impl Future<Output = F::Output> {
    LANE.scope(Lane::User, TURN.scope(turn, fut))
}

/// The lane of the request being sent now.
pub fn lane() -> Lane {
    LANE.try_with(|l| *l).unwrap_or(Lane::Background)
}

/// The turn of the request being sent now: higher is newer, 0 outside
/// `as_user`.
pub fn turn() -> u64 {
    TURN.try_with(|t| *t).unwrap_or(0)
}

/// The priority of a section's search walk (NEX-220). It goes first
/// until `end` is called: a long walk (28 pages, 134 s) must not hold
/// every other background request back.
#[derive(Debug, Clone, Default)]
pub struct Walk(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Walk {
    pub fn new() -> Self {
        Self(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )))
    }

    /// From now on its pages take turns with other background requests.
    pub fn end(&self) {
        self.0.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// From now on its pages go first again: the user started to wait
    /// for a walk that began in the background (NEX-422).
    pub fn go_first(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether its pages go first now.
    pub fn goes_first(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Run the search walk of the section on screen (NEX-220): in the
/// background lane, its next page goes before other background requests
/// that wait (a prefetch, the world sync, `:next`), until `walk` ends.
/// Its rows show page by page, so a request between two pages delays the
/// rows the user waits for. A task-local, as the lane is.
pub fn as_walk<F: Future>(walk: &Walk, fut: F) -> impl Future<Output = F::Output> + use<F> {
    WALK.scope(walk.0.clone(), fut)
}

/// Whether the request being sent now is a page of a walk that goes
/// first.
pub fn walking() -> bool {
    WALK.try_with(|w| w.load(std::sync::atomic::Ordering::Relaxed))
        .unwrap_or(false)
}

/// The account a token belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    pub account: AccountId,
    pub login: String,
    /// Token scopes, sorted and comma-joined, for the cache owner check.
    pub scopes: String,
}

/// One section query, all pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub prs: Vec<PrRecord>,
    /// True only if every match was fetched. Only a complete result may
    /// remove PRs from a section (spec rule 6).
    pub complete: bool,
    /// Matches the host reported, which can exceed `prs.len()`.
    pub total: u64,
    /// Rows an organization kept from this token (SAML SSO, OAuth-app
    /// restrictions, NEX-63). The rest are kept; the result is incomplete.
    pub hidden: Option<Hidden>,
    /// Every page was read, in one stable walk under the host's cap. With
    /// `hidden`, the hidden rows are the only ones missing (NEX-140).
    /// `complete` is `read_all` with nothing hidden.
    pub read_all: bool,
}

/// Rows kept from the token, why, and what to do. `why` holds only our
/// own words; `hint` can hold the organization and an authorize link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hidden {
    pub count: u64,
    pub why: String,
    pub hint: String,
}

/// The workflows that wait for approval on one PR's head (NEX-89).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The PR's node ID.
    pub node_id: String,
    pub head_sha: String,
    /// GitHub's rollup for this head, as the list reads it.
    pub ci_state: Option<gic_proto::CiState>,
    pub ci_known: bool,
    /// `None`: more check suites than one page, so not counted.
    pub waiting: Option<u64>,
}

/// What a read of waiting workflows gave (#658). A PR in neither list has
/// no answer now: hidden from the token, or its head moves.
#[derive(Debug, Default)]
pub struct WaitingReads {
    pub reads: Vec<Waiting>,
    /// PRs the host does not answer for, also asked alone: their suites
    /// reach its limits, or the PR is gone. Asking again would not help.
    pub uncounted: Vec<String>,
    /// PRs the host stopped as too slow, also asked alone: they stay due.
    /// At `WAITING_TIMEOUTS` the rest was not read.
    pub timeouts: Vec<crate::Error>,
}

/// PRs asked alone that the host stopped as too slow (10 s each), of
/// which the last ends a read of waiting workflows, and those of a sync.
pub const WAITING_TIMEOUTS: usize = 2;

/// Who a review request names (NEX-261).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A person, a bot or a mannequin, by login.
    Login(String),
    /// A team, by `org/team`.
    Team(String),
    /// The host names no one: a team the token cannot see, or a deleted
    /// account.
    Hidden,
}

/// One PR's review requests (NEX-261): the open ones, and the newest
/// request events with their times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewAsks {
    /// The PR's node ID.
    pub node_id: String,
    /// The requests still open. `None`: more than the host sends at once.
    pub open: Option<Vec<Asked>>,
    /// The newest request events, oldest first, at UTC milliseconds.
    pub events: Vec<(Asked, i64)>,
    /// The host holds older request events than `events`.
    pub older: bool,
}

/// What changed since my latest review of one PR (NEX-261), as the host
/// said at one read. A PR with no submitted review of mine is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinceMyReview {
    /// The PR's node ID.
    pub node_id: String,
    /// The head this read is for.
    pub head_oid: String,
    /// My latest submitted review: its commit, its time (UTC ms) and its
    /// state, verbatim (`DISMISSED` once dismissed).
    pub review_oid: String,
    pub review_at_ms: i64,
    pub review_state: String,
    /// The state the review had before its dismissal, verbatim, and
    /// whether a push dismissed it: from the dismissal event, when the
    /// review is dismissed and its event was among those read.
    pub dismissed_from: Option<String>,
    pub dismissed_by_push: Option<bool>,
    pub commits: Option<u64>,
    pub forced: u64,
    pub forced_more: bool,
}

/// The issues one PR closes and the open PRs that close each (NEX-261),
/// as the host said at one read. CI is not in it: `pr_rollups` reads it
/// for the PRs of a group only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLinks {
    /// The PR's node ID.
    pub node_id: String,
    pub links: crate::links::Links,
}

/// GitHub's rollup of some PRs' head checks, by node ID (NEX-261), and the
/// head commit it is of (#766; `None`: not given). Inner `None`: no
/// checks; `None`: a word new to gic.
pub type Rollups = Vec<(String, Option<Option<gic_proto::CiState>>, Option<String>)>;

/// Told the new PRs of each search page as it comes (NEX-169).
pub type OnPage<'a, T = PrRecord> = &'a (dyn Fn(&[T]) + Sync);

/// How a search reads its pages (NEX-169): of PRs, or of issues
/// (`Paging<'_, IssueRecord>`, NEX-422). The default reads every page at
/// the provider's own size and tells nobody.
pub struct Paging<'a, T = PrRecord> {
    /// At most this many rows on the first page: a small page comes
    /// sooner (10 PRs in 1.8 s, 25 in 4.0 s, cli/cli, 2026-10-09). The
    /// pages after it have the provider's own size.
    pub first: Option<u64>,
    /// Maximum successful pages. A capped read stays incomplete when
    /// the host still has a next page. Zero means one; None reads every page.
    pub pages: Option<u64>,
    /// Told the new rows of each page as it comes. The result still
    /// holds every row; a page is no snapshot of the section or tab.
    pub each: Option<OnPage<'a, T>>,
}

// By hand: a derive would ask `T: Copy`, and a record is not.
impl<T> Clone for Paging<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Paging<'_, T> {}

impl<T> Default for Paging<'_, T> {
    fn default() -> Self {
        Self {
            first: None,
            pages: None,
            each: None,
        }
    }
}

/// What is left of the host's GraphQL rate limit, from its last answer
/// (#459). Every tool on the token shares it: gh, editors, other gic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub remaining: u64,
    pub limit: u64,
    /// When the hour's window ends, in ms since the epoch (the host's).
    pub reset_ms: i64,
}

impl Budget {
    /// Background reads (prefetch) leave a tenth of the limit, 500 of
    /// 5,000 points, for the user's own reads and the token's other tools
    /// until the window ends. An end more than an hour away is clock skew
    /// or a proxy: it holds nothing (as `MAX_WAIT_SECS` in the client).
    pub fn allows_background(&self, now_ms: i64) -> bool {
        const HOUR_MS: i64 = 3_600_000;
        now_ms >= self.reset_ms
            || self.reset_ms - now_ms > HOUR_MS
            || self.remaining.saturating_mul(10) >= self.limit
    }
}

pub trait Provider {
    /// Who the token belongs to.
    fn viewer(&self) -> impl Future<Output = Result<Viewer>> + Send;

    /// The GraphQL budget the host's last answer named (#459). `None`:
    /// no answer named it yet, or the provider has none.
    fn graphql_budget(&self) -> Option<Budget> {
        None
    }

    /// All pull requests that match a host search query.
    fn search_prs(&self, query: &str) -> impl Future<Output = Result<SearchResult>> + Send {
        self.search_prs_paged(query, Paging::default())
    }

    /// `search_prs`, with the pages read as `paging` says (NEX-169).
    fn search_prs_paged(
        &self,
        query: &str,
        paging: Paging<'_>,
    ) -> impl Future<Output = Result<SearchResult>> + Send;

    /// One PR with its checks, reviews and review threads, by the host's
    /// node ID for the PR. A PR that an organization keeps from a working
    /// token (SSO, app restrictions) is `Error::org_denial`, never a bare
    /// `Auth`: a bare `Auth` means the token itself is refused, and it
    /// stops every read (NEX-400).
    fn pr_detail(&self, node_id: &str) -> impl Future<Output = Result<PrDetailRecord>> + Send;

    /// Complete details in request order, at most three IDs. Each row can
    /// fail on its own. A request failure stops the batch
    /// ([`stops_batch`]); an organization's denial of one PR
    /// (`Error::org_denial`) is an error of its row only. Providers that
    /// cannot batch keep the serial path.
    fn pr_details(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<Result<PrDetailRecord>>>> + Send {
        let valid = node_ids.len() <= DETAIL_BATCH;
        let reads: Vec<_> = node_ids
            .iter()
            .take(DETAIL_BATCH)
            .map(|id| self.pr_detail(id))
            .collect();
        async move {
            if !valid {
                return Err(Error::Usage(
                    "a detail batch holds at most three PRs".into(),
                ));
            }
            let mut rows = Vec::with_capacity(reads.len());
            for read in reads {
                let row = read.await;
                if row.as_ref().is_err_and(stops_batch) {
                    return Err(row.expect_err("checked"));
                }
                rows.push(row);
            }
            Ok(rows)
        }
    }

    /// The same, by `owner/repo` and number: for a PR the cache does not
    /// hold. A PR that does not exist or that the token cannot see is
    /// `NotFound`.
    fn pr_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> impl Future<Output = Result<PrDetailRecord>> + Send;

    /// Every issue that matches a host search query (NEX-421, ADR 0034),
    /// with the facts of the issue list's row and the closing PRs.
    fn search_issues(
        &self,
        query: &str,
    ) -> impl Future<Output = Result<crate::issues::IssueSearch>> + Send {
        self.search_issues_paged(query, Paging::default())
    }

    /// `search_issues`, with the pages read as `paging` says (NEX-422).
    fn search_issues_paged(
        &self,
        _query: &str,
        _paging: Paging<'_, crate::issues::IssueRecord>,
    ) -> impl Future<Output = Result<crate::issues::IssueSearch>> + Send {
        async { Err(Error::NotImplemented("issues")) }
    }

    /// The Triage tab's facts of these repos (node IDs, at most
    /// `triage` batch size), in order (NEX-424): the viewer's permission,
    /// whether issues are on, the labels and the issue types.
    fn triage_repos(
        &self,
        _node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::triage::RepoNow>>> + Send {
        async { Err(Error::NotImplemented("triage")) }
    }

    /// The viewer's saved replies on the host (NEX-424): title and text,
    /// at most 100.
    fn saved_replies(&self) -> impl Future<Output = Result<Vec<(String, String)>>> + Send {
        async { Err(Error::NotImplemented("saved replies")) }
    }

    /// One repo's open issues for the Triage tab, with who spoke and
    /// when (NEX-424): newest update first, and when that read is cut,
    /// those with its intake label.
    fn triage_issues(
        &self,
        _ask: &crate::triage::RepoAsk,
    ) -> impl Future<Output = Result<crate::triage::RepoRead>> + Send {
        async { Err(Error::NotImplemented("triage")) }
    }

    /// What the host says now of these issues (node IDs, at most 100) of
    /// repo `repo_db_id` (#645): after a triage read that was cut, for
    /// the rows it did not return. An issue the host gave no answer for
    /// is left out, and so is one an organization keeps from the token:
    /// it is not known.
    fn issue_states(
        &self,
        _repo_db_id: u64,
        _node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, crate::triage::StateNow)>>> + Send {
        async { Err(Error::NotImplemented("issue states")) }
    }

    /// One issue by the host's node ID, with its body, newest comments
    /// and timeline events (NEX-421). An issue that does not exist or that
    /// the token cannot see is `NotFound`. An ID from before a transfer
    /// can answer with the issue where it lives now, under a new ID
    /// (ADR 0034 notes).
    fn issue_detail(
        &self,
        _node_id: &str,
    ) -> impl Future<Output = Result<crate::issues::IssueDetailRecord>> + Send {
        async { Err(Error::NotImplemented("issues")) }
    }

    /// The same, by `owner/repo` and number: for an issue the cache does
    /// not hold. A number that is a pull request is `NotFound`, and so is
    /// a transferred issue's old number (GitHub, 2026-11-16).
    fn issue_by_number(
        &self,
        _full_name: &str,
        _number: u64,
    ) -> impl Future<Output = Result<crate::issues::IssueDetailRecord>> + Send {
        async { Err(Error::NotImplemented("issues")) }
    }

    /// What issue `node_id` names beyond its row (NEX-423): its first
    /// sub-issues, the first issues that block it, and its parent, each
    /// as a list read gives it. A related issue the token cannot see is
    /// counted, not listed: it never fails the read.
    fn issue_related(
        &self,
        _node_id: &str,
    ) -> impl Future<Output = Result<crate::issues::IssueRelated>> + Send {
        async { Err(Error::NotImplemented("issues")) }
    }

    /// The prepare step of an issue write (NEX-425, ADR 0019): the issue
    /// by repo and number, and what the write names (labels, people,
    /// the issue it duplicates, the repo it moves to). Read only.
    fn issue_write_context(
        &self,
        _ask: &crate::issue_writes::Ask,
    ) -> impl Future<Output = Result<crate::issue_writes::Context>> + Send {
        async { Err(Error::NotImplemented("issue writes")) }
    }

    /// Send one step of a confirmed issue write, on the issue with node
    /// ID `issue`. Sent once, never retried: after a network error the
    /// host may or may not have applied it.
    fn issue_write(
        &self,
        _issue: &str,
        _step: &crate::issue_writes::Step,
    ) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::NotImplemented("issue writes")) }
    }

    /// The workflows that wait for a maintainer's approval on the heads
    /// of these PRs (node IDs), at most 10 (NEX-89). GitHub's rollup
    /// leaves them out: a head whose tests never ran reads "passing". A PR
    /// the host does not return is left out.
    fn waiting_workflows(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<WaitingReads>> + Send;

    /// The review requests of these PRs (node IDs), at most 25 (NEX-261):
    /// when my review was asked, for `:next`. A PR the host does not
    /// return is left out.
    fn review_asks(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<ReviewAsks>>> + Send;

    /// What changed since my latest review of these PRs (node IDs), at
    /// most 25 (NEX-261): for `:next`'s WAITING ON ME. A PR the host
    /// does not return, or with no submitted review of mine, is left out.
    fn since_my_reviews(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<SinceMyReview>>> + Send;

    /// The issues these PRs (node IDs) close, at most 25, and the open
    /// PRs that close each (NEX-261): for `:next`'s duplicates. A PR the
    /// host does not return is left out.
    fn issue_links(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<IssueLinks>>> + Send;

    /// GitHub's rollup of the head's checks of these PRs (node IDs), at
    /// most 50 (NEX-261). Inner `None`: no checks; `None`: a word new to
    /// gic. A PR the host does not return is left out.
    fn pr_rollups(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<crate::provider::Rollups>> + Send;

    /// The teams `login` is in, as `org/team` (NEX-273): a review request
    /// through one of them is mine. `None`: the host gave only part of
    /// them (more organizations or teams than it sends at once).
    fn my_teams(&self, login: &str) -> impl Future<Output = Result<Option<Vec<String>>>> + Send;

    /// PRs by node ID, at most 100, with the same fields as a search list
    /// (NEX-92): `doctor --verify` compares them with the stored rows. A PR
    /// the host no longer returns is left out.
    fn prs_by_id(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::cache::PrRecord>>> + Send;

    /// The state of these PRs (node IDs), at most 100 (NEX-100): after an
    /// incomplete section sync, for the members it did not see. A PR the
    /// host no longer returns (deleted, or out of the token's reach) is
    /// `None`. A PR it gave no answer for is left out, and so is one an
    /// organization keeps from the token (SAML SSO, OAuth-app rules,
    /// NEX-140): its state is not known.
    fn pr_states(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, Option<gic_proto::PrState>)>>> + Send;

    /// One page of a repo's activity, newest first (NEX-48). `etag` for
    /// the first page only: an unchanged feed answers `NotModified`.
    fn repo_activity(
        &self,
        repo_db_id: u64,
        after: Option<String>,
        etag: Option<String>,
    ) -> impl Future<Output = Result<crate::events::ActivityPage>> + Send;

    /// A repo by `owner/name`: for repos listed in the config.
    fn repo(
        &self,
        full_name: &str,
    ) -> impl Future<Output = Result<crate::cache::RepoRecord>> + Send;

    /// A PR's files and patches, as one snapshot of its head and base
    /// (NEX-29). `started_ms` is when the fetch started.
    fn pr_diff(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::diff::PrDiff>> + Send;

    /// The viewer's Viewed marks on a PR's files, as one snapshot of its
    /// head (NEX-156), with the files themselves up to the host's cap
    /// (NEX-173); `None` when a page did not list them. Read only. `started_ms` is when the read
    /// started.
    fn viewed_files(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> impl Future<Output = Result<(crate::diff::ViewedFiles, Option<crate::files::FileList>)>> + Send;

    /// The changed files of these PRs (node IDs), at most
    /// `files::BATCH`, each cut at the host's first page (NEX-173). A PR
    /// the host does not return, or keeps from the token, is left out.
    /// `started_ms` is when the read started.
    fn pr_files(
        &self,
        node_ids: &[String],
        started_ms: i64,
    ) -> impl Future<Output = Result<Vec<(String, crate::files::FileList)>>> + Send;

    /// What changed between the viewer's review and the PR's head: new
    /// commits, force pushes and the paths that differ (NEX-38).
    fn since_review(
        &self,
        node_id: &str,
        reviewed: &crate::review::ReviewedAt,
    ) -> impl Future<Output = Result<crate::review::SinceReview>> + Send;

    /// A PR's commits, oldest first, by the PR's node ID (NEX-33): every
    /// page, up to the host's cap (`xray::MAX_COMMITS`), as one snapshot
    /// of its head. `started_ms` is when the read started.
    fn pr_commits(
        &self,
        node_id: &str,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::CommitList>> + Send;

    /// Compare two versions of a PR (NEX-233): the paths that differ
    /// between their heads, how they relate, and line counts where the
    /// host gives them. `started_ms` is when the read started.
    fn compare_versions(
        &self,
        ask: &crate::xray::compare::Ask,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::compare::Compare>> + Send;

    /// The files one commit of a repo changes (NEX-33), up to the host's
    /// cap (`xray::MAX_COMMIT_FILES`). `started_ms` is when the read
    /// started.
    fn commit_files(
        &self,
        full_name: &str,
        oid: &str,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::CommitFiles>> + Send;

    /// What `:xray path` reads besides the merged PRs (NEX-234): the
    /// repo, its default branch, what `path` is on it, and the CODEOWNERS
    /// file that applies with the errors GitHub reports in it.
    fn path_facts(
        &self,
        _full_name: &str,
        _path: &str,
    ) -> impl Future<Output = Result<crate::xray::path::Facts>> + Send {
        async { Err(crate::Error::NotImplemented("xray path")) }
    }

    /// One search page of PRs merged into `branch` from `from_ms` to
    /// `to_ms`, each with its first files and reviews (NEX-234).
    /// `after`: the cursor of the page before.
    fn merged_with_files(
        &self,
        _full_name: &str,
        _branch: &str,
        _from_ms: i64,
        _to_ms: i64,
        _after: Option<String>,
    ) -> impl Future<Output = Result<crate::xray::path::MergedPage>> + Send {
        async { Err(crate::Error::NotImplemented("xray path")) }
    }

    /// One page of a census search of my PRs (NEX-440,
    /// `shipped::Kind`): those merged, closed without a merge, created, or
    /// open now and created (`open_before`, asked for the time before the
    /// window) from `from_ms` to `to_ms`, both ends included, in whole
    /// seconds;
    /// 100 a page, light fields only. `after`: the cursor of the page
    /// before.
    fn census_page(
        &self,
        _kind: crate::shipped::Kind,
        _from_ms: i64,
        _to_ms: i64,
        _after: Option<String>,
    ) -> impl Future<Output = Result<crate::shipped::CensusPage>> + Send {
        async { Err(crate::Error::NotImplemented("shipped")) }
    }

    /// One search page of PRs merged into `branch` from `from_ms` to
    /// `to_ms`, each with its creation, its first ready and draft events
    /// and its first reviews (#891, `review_wait`). `after`: the cursor of
    /// the page before.
    fn merged_review_waits(
        &self,
        _full_name: &str,
        _branch: &str,
        _from_ms: i64,
        _to_ms: i64,
        _after: Option<String>,
    ) -> impl Future<Output = Result<crate::review_wait::Page>> + Send {
        async { Err(crate::Error::NotImplemented("review wait")) }
    }

    /// The blame of file `path` at commit `oid` (NEX-234 part 2): every
    /// line, as the host has no line range. `started_ms`: the read's
    /// start, kept with it. A commit the host does not have is
    /// `NotFound`.
    fn blame(
        &self,
        _full_name: &str,
        _oid: &str,
        _path: &str,
        _started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::line::Blame>> + Send {
        async { Err(crate::Error::NotImplemented("blame")) }
    }

    /// The PRs of one repo that hold commit `oid`, merged or not (NEX-234
    /// part 2), by the repo's numeric ID.
    fn prs_of_commit(
        &self,
        _repo_db_id: u64,
        _oid: &str,
    ) -> impl Future<Output = Result<crate::xray::line::CommitPrs>> + Send {
        async { Err(crate::Error::NotImplemented("a commit's PRs")) }
    }

    /// What a write on this PR depends on, read just before it (NEX-37).
    /// `login`: a person to ask for a review; the people the repo can
    /// assign are then searched for it, not only the first page (NEX-167).
    fn write_context(
        &self,
        node_id: &str,
        login: Option<&str>,
    ) -> impl Future<Output = Result<WriteContext>> + Send;

    /// Send one confirmed write. Sent once, never retried: after a network
    /// error the host may or may not have applied it.
    fn write(&self, write: &Write) -> impl Future<Output = Result<()>> + Send;

    /// One page of a repo's default-branch history, newest first, by the
    /// repo's node ID (NEX-50). `after`: the cursor of an older page.
    fn main_history(
        &self,
        repo_node_id: &str,
        after: Option<String>,
    ) -> impl Future<Output = Result<crate::landed::MainHistory>> + Send;

    /// A repo's default branch and its tip's commit time, by the repo's
    /// node ID, and nothing else (#908). `None`: the repo has no default
    /// branch (an empty repo).
    fn default_tip(
        &self,
        repo_node_id: &str,
    ) -> impl Future<Output = Result<Option<crate::landed::DefaultTip>>> + Send;

    /// One page of the history from `oid`, a commit of the repo: the
    /// commit and its ancestors, newest first (NEX-175). `after`: the
    /// cursor of an older page. `None`: the repo has no such commit.
    fn history_from(
        &self,
        repo_node_id: &str,
        oid: &str,
        after: Option<String>,
    ) -> impl Future<Output = Result<Option<crate::landed::HistoryPage>>> + Send;

    /// The IDs of `oid` and its newest ancestors, newest first: one page
    /// of its history and nothing else. It places a release off the
    /// first-parent chain (founder report 2026-11-06). `None`: the repo
    /// has no such commit.
    fn ancestors(
        &self,
        repo_node_id: &str,
        oid: &str,
    ) -> impl Future<Output = Result<Option<Vec<String>>>> + Send;

    /// PRs merged into `branch` from `from_ms` to `to_ms`, by the host's
    /// search (NEX-175). The list may stop before the last match.
    fn merged_prs_between(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::MergedPrs>> + Send;

    /// PRs merged into `branch`, newest updated first, back to `since_ms`.
    fn merged_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        since_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::MergedPrs>> + Send;

    /// The merged PR into `branch` of each commit, else the merged PR
    /// whose merge commit it is (a stacked PR, NEX-334), for commits the
    /// merged list did not match.
    fn commit_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::landed::CommitPr>>> + Send;

    /// The size of each merged PR `numbers` names, in a repo by its node
    /// ID: one answer per number. The size of a PR that is not
    /// merged can still change: it has none.
    fn merged_pr_sizes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> impl Future<Output = Result<Vec<crate::landed::PrSize>>> + Send;

    /// The issues each merged PR `numbers` names closes, in a repo by
    /// its node ID (#613): each PR read, not readable (gone, or not
    /// merged), or failed for a reason the same query meets again. An
    /// organization that keeps an issue from the token marks that PR
    /// `more`; it fails no other PR. What was read stays when a later
    /// query fails. `Err`: a rate limit or a refused token, and nothing
    /// is kept.
    fn merged_pr_closes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> impl Future<Output = Result<crate::landed::ClosesRead>> + Send;

    /// The PR of each push, in a repo by its node ID: the one PR from
    /// the pushed branch that holds the pushed commit, or else the one PR
    /// of the branch the host records with the commit as a head
    /// (NEX-319), with its head and size now (founder report
    /// 2026-11-06). One answer per push that was
    /// read. A failure keeps what was read, and names the pushes that
    /// failed (review of #430). `Err`: nothing was read. A new query
    /// starts only while the read has spent less than `budget`, and the
    /// first always does: the pushes not reached are in no list
    /// (NEX-358).
    fn push_prs(
        &self,
        repo_node_id: &str,
        pushes: &[crate::events::PushToRead],
        budget: std::time::Duration,
    ) -> impl Future<Output = Result<crate::events::PushPrs>> + Send;

    /// One page (from 1) of a repo's Actions runs of `event` created from
    /// `from_day` (`YYYY-MM-DD`, UTC) on; `push` runs of `branch` only.
    /// `etag` for the first page only.
    fn workflow_runs(
        &self,
        repo_db_id: u64,
        event: &str,
        branch: &str,
        from_day: &str,
        page: u32,
        etag: Option<String>,
    ) -> impl Future<Output = Result<crate::landed::RunsPage>> + Send;

    /// How attempt `attempt` of a run of a repo (by numeric ID) ended
    /// (NEX-335). An attempt GitHub does not have is `NotFound`.
    fn run_attempt(
        &self,
        repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<crate::landed::RunAttempt>> + Send;

    /// How many jobs attempt `attempt` of a run of a repo (by numeric
    /// ID) has (NEX-335).
    fn attempt_jobs(
        &self,
        repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<u64>> + Send;

    /// GitHub's rollup state of each commit (NEX-333), by repo node ID.
    /// A commit the host does not find is left out.
    fn commit_rollups(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::landed::RollupRead>>> + Send;

    /// The contexts of each commit's rollup (NEX-333): check runs of every
    /// app and commit statuses. A commit the host does not find is left
    /// out; one with no rollup has none.
    fn rollup_contexts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<crate::landed::CommitContexts>> + Send;

    /// What the host's counts of each commit's checks say of its failed
    /// rollup (rule 120). A commit it does not find is left out.
    fn rollup_counts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<crate::landed::CommitCounts>> + Send;

    /// The tip of a repo's branch now, by the repo's node ID (NEX-386):
    /// its first parents (at most `origin::LOOK_BACK - 1`) and its
    /// rollup's contexts. `None`: the repo has no such branch.
    fn branch_tip(
        &self,
        _repo_node_id: &str,
        _branch: &str,
    ) -> impl Future<Output = Result<Option<crate::origin::BranchTip>>> + Send {
        async { Err(crate::Error::NotImplemented("branch tip")) }
    }

    /// The tip of a repo's branch `branch` now and its merge base with
    /// the commit `head` (NEX-387, base drift), by the repo's numeric ID,
    /// with the host's count of branch commits since the merge base and
    /// the repo's default branch. `None`: the host has no such branch or
    /// commit.
    fn branch_merge_base(
        &self,
        _repo_db_id: u64,
        _branch: &str,
        _head: &str,
    ) -> impl Future<Output = Result<Option<crate::drift::MergeBase>>> + Send {
        async { Err(crate::Error::NotImplemented("merge base of a branch")) }
    }

    /// A repo's published releases, newest first, back to `from_ms` and
    /// on until the release rhythm has its line starts
    /// (`release_rhythm::read_enough`, #879), with a page cap; its tags if
    /// it has no published release (NEX-65). `moved`: the names the stored
    /// list holds as moving, which start no line.
    fn tags(
        &self,
        repo_node_id: &str,
        from_ms: i64,
        moved: &std::collections::HashSet<String>,
    ) -> impl Future<Output = Result<crate::landed::TagList>> + Send;

    /// A repo's published releases back to `from_ms`, or its tags, as
    /// `tags` gives them and with a higher page cap (#42): for the first
    /// release of one old PR.
    fn releases_from(
        &self,
        _repo_node_id: &str,
        _from_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::TagList>> + Send {
        async { Err(crate::Error::NotImplemented("releases after a merge")) }
    }

    /// Which of `tags`, and whether the default branch, hold the commit
    /// `oid` (#42), by a compare of each with it.
    fn holders(
        &self,
        _repo_node_id: &str,
        _oid: &str,
        _tags: &[String],
    ) -> impl Future<Output = Result<crate::first_release::Holders>> + Send {
        async { Err(crate::Error::NotImplemented("releases that hold a commit")) }
    }

    /// Where releases left the default branch (#879): for each tag in
    /// `tags`, the commits of the branch it holds, by a compare with the
    /// branch at `tip` (a commit oid, never a branch name), and how many
    /// of the tip's commits are dated up to `until_ms`. A host that cannot
    /// read them fails: the release rhythm then says it does not know.
    fn branch_points(
        &self,
        _repo_node_id: &str,
        _tip: &str,
        _until_ms: i64,
        _tags: &[String],
    ) -> impl Future<Output = Result<crate::landed::BranchPoints>> + Send {
        async { Err(crate::Error::NotImplemented("branch points of releases")) }
    }

    /// Blobs of a repo by oid, for diff syntax colour (NEX-72). An oid the
    /// host does not have, or that is not a blob, is `None`.
    fn blobs(
        &self,
        full_name: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, Option<crate::diff::Blob>)>>> + Send;

    /// Blobs of a repo by oid, or by path at a commit when no oid is
    /// known, in the order asked (NEX-233: a version's file; NEX-244: the
    /// blobs a compare counts, by oid). Each says whether it is text
    /// GitHub sent whole, changed text (not UTF-8), a submodule, or
    /// missing.
    fn blobs_at(
        &self,
        full_name: &str,
        at: &[crate::xray::version_diff::BlobAt],
    ) -> impl Future<Output = Result<Vec<crate::xray::version_diff::Fetched>>> + Send;

    /// A version's own change (NEX-247): the files the host lists between
    /// a merge base `base` and a head `head` of a repo (by numeric ID),
    /// with its counts, renames and patches.
    fn own_change(
        &self,
        repo_db_id: u64,
        base: &str,
        head: &str,
    ) -> impl Future<Output = Result<std::sync::Arc<crate::xray::compare::OwnChange>>> + Send;

    /// How many days the host keeps a repo's CI history (NEX-75). Where
    /// the token may not read the setting (a public repo you do not belong
    /// to answers 403), what the age of a run proves as of `now_ms`.
    fn ci_retention(
        &self,
        full_name: &str,
        now_ms: i64,
    ) -> impl Future<Output = Result<crate::ci::Retention>> + Send;

    /// The workflow run a job belongs to, by the job's ID (a check run's
    /// database ID, NEX-31).
    fn run_of_job(
        &self,
        full_name: &str,
        job_id: u64,
    ) -> impl Future<Output = Result<crate::rerun::RunInfo>> + Send;

    /// A workflow run by its ID.
    fn run_info(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> impl Future<Output = Result<crate::rerun::RunInfo>> + Send;

    /// The names of a run's latest-attempt jobs that did not pass.
    fn failed_jobs(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;

    /// The jobs of one attempt of a run, in the host's order (NEX-290):
    /// every page, or an error. Part of a list must not look like all
    /// of it.
    fn run_jobs(
        &self,
        full_name: &str,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<Vec<crate::rerun::JobInfo>>> + Send;

    /// The workflow runs of one commit, newest first (`ci rerun`).
    fn runs_for_head(
        &self,
        full_name: &str,
        head_sha: &str,
    ) -> impl Future<Output = Result<Vec<crate::rerun::RunInfo>>> + Send;

    /// Set or take back the viewer's Viewed marks on files of a PR, by its
    /// host ID (NEX-297): a write, sent once. At most `viewed::BATCH`
    /// marks; the answer has one result per mark.
    fn set_viewed(
        &self,
        node_id: &str,
        marks: &[crate::viewed::Mark],
    ) -> impl Future<Output = Result<crate::viewed::Answer>> + Send;

    /// Re-run a run's failed jobs: a write, sent once (ADR 0024).
    fn rerun_failed(&self, full_name: &str, run_id: u64)
    -> impl Future<Output = Result<()>> + Send;

    /// A check run's annotations, at most 50 (NEX-81). Actions keeps at
    /// most 10 errors and 10 warnings per step.
    fn check_annotations(
        &self,
        full_name: &str,
        check_run_id: u64,
    ) -> impl Future<Output = Result<Vec<crate::failures::Annotation>>> + Send;

    /// The log of a finished job, by its check run's database ID (NEX-31):
    /// the whole log, or its last part when it is big. A job that still
    /// runs has none yet: `NotFound`.
    fn job_log(
        &self,
        full_name: &str,
        job_id: u64,
    ) -> impl Future<Output = Result<crate::ci::JobLog>> + Send;

    /// The merge base of two commits of a repo: the best common ancestor.
    fn merge_base(
        &self,
        repo_db_id: u64,
        a: &str,
        b: &str,
    ) -> impl Future<Output = Result<String>> + Send;
}

/// A provider that refuses every write in read-only mode (NEX-82). The
/// binary wraps each provider it builds in it, so read-only holds for the
/// TUI, the CLI and any later front-end. A new write method must be
/// refused here, not delegated.
pub struct Guarded<P> {
    inner: P,
    read_only: bool,
}

impl<P> Guarded<P> {
    pub fn new(inner: P, read_only: bool) -> Self {
        Self { inner, read_only }
    }
}

impl<P: Provider> Provider for Guarded<P> {
    fn viewer(&self) -> impl Future<Output = Result<Viewer>> + Send {
        self.inner.viewer()
    }

    fn graphql_budget(&self) -> Option<Budget> {
        self.inner.graphql_budget()
    }

    fn search_prs_paged(
        &self,
        query: &str,
        paging: Paging<'_>,
    ) -> impl Future<Output = Result<SearchResult>> + Send {
        self.inner.search_prs_paged(query, paging)
    }

    fn pr_detail(&self, node_id: &str) -> impl Future<Output = Result<PrDetailRecord>> + Send {
        self.inner.pr_detail(node_id)
    }

    fn pr_details(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<Result<PrDetailRecord>>>> + Send {
        self.inner.pr_details(node_ids)
    }

    fn pr_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> impl Future<Output = Result<PrDetailRecord>> + Send {
        self.inner.pr_by_number(full_name, number)
    }

    fn search_issues_paged(
        &self,
        query: &str,
        paging: Paging<'_, crate::issues::IssueRecord>,
    ) -> impl Future<Output = Result<crate::issues::IssueSearch>> + Send {
        self.inner.search_issues_paged(query, paging)
    }

    fn triage_repos(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::triage::RepoNow>>> + Send {
        self.inner.triage_repos(node_ids)
    }

    fn triage_issues(
        &self,
        ask: &crate::triage::RepoAsk,
    ) -> impl Future<Output = Result<crate::triage::RepoRead>> + Send {
        self.inner.triage_issues(ask)
    }

    fn issue_states(
        &self,
        repo_db_id: u64,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, crate::triage::StateNow)>>> + Send {
        self.inner.issue_states(repo_db_id, node_ids)
    }

    fn saved_replies(&self) -> impl Future<Output = Result<Vec<(String, String)>>> + Send {
        self.inner.saved_replies()
    }

    fn issue_detail(
        &self,
        node_id: &str,
    ) -> impl Future<Output = Result<crate::issues::IssueDetailRecord>> + Send {
        self.inner.issue_detail(node_id)
    }

    fn issue_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> impl Future<Output = Result<crate::issues::IssueDetailRecord>> + Send {
        self.inner.issue_by_number(full_name, number)
    }

    fn issue_related(
        &self,
        node_id: &str,
    ) -> impl Future<Output = Result<crate::issues::IssueRelated>> + Send {
        self.inner.issue_related(node_id)
    }

    fn issue_write_context(
        &self,
        ask: &crate::issue_writes::Ask,
    ) -> impl Future<Output = Result<crate::issue_writes::Context>> + Send {
        self.inner.issue_write_context(ask)
    }

    fn issue_write(
        &self,
        issue: &str,
        step: &crate::issue_writes::Step,
    ) -> impl Future<Output = Result<()>> + Send {
        let sent = (!self.read_only).then(|| self.inner.issue_write(issue, step));
        async move {
            match sent {
                Some(f) => f.await,
                None => Err(Error::ReadOnly),
            }
        }
    }

    fn waiting_workflows(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<WaitingReads>> + Send {
        self.inner.waiting_workflows(node_ids)
    }

    fn review_asks(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<ReviewAsks>>> + Send {
        self.inner.review_asks(node_ids)
    }

    fn since_my_reviews(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<SinceMyReview>>> + Send {
        self.inner.since_my_reviews(node_ids)
    }

    fn issue_links(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<IssueLinks>>> + Send {
        self.inner.issue_links(node_ids)
    }

    fn pr_rollups(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<crate::provider::Rollups>> + Send {
        self.inner.pr_rollups(node_ids)
    }

    fn my_teams(&self, login: &str) -> impl Future<Output = Result<Option<Vec<String>>>> + Send {
        self.inner.my_teams(login)
    }

    fn prs_by_id(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::cache::PrRecord>>> + Send {
        self.inner.prs_by_id(node_ids)
    }

    fn pr_states(
        &self,
        node_ids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, Option<gic_proto::PrState>)>>> + Send {
        self.inner.pr_states(node_ids)
    }

    fn repo_activity(
        &self,
        repo_db_id: u64,
        after: Option<String>,
        etag: Option<String>,
    ) -> impl Future<Output = Result<crate::events::ActivityPage>> + Send {
        self.inner.repo_activity(repo_db_id, after, etag)
    }

    fn repo(
        &self,
        full_name: &str,
    ) -> impl Future<Output = Result<crate::cache::RepoRecord>> + Send {
        self.inner.repo(full_name)
    }

    fn pr_diff(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::diff::PrDiff>> + Send {
        self.inner.pr_diff(full_name, number, started_ms)
    }

    fn viewed_files(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> impl Future<Output = Result<(crate::diff::ViewedFiles, Option<crate::files::FileList>)>> + Send
    {
        self.inner.viewed_files(full_name, number, started_ms)
    }

    fn pr_files(
        &self,
        node_ids: &[String],
        started_ms: i64,
    ) -> impl Future<Output = Result<Vec<(String, crate::files::FileList)>>> + Send {
        self.inner.pr_files(node_ids, started_ms)
    }

    fn since_review(
        &self,
        node_id: &str,
        reviewed: &crate::review::ReviewedAt,
    ) -> impl Future<Output = Result<crate::review::SinceReview>> + Send {
        self.inner.since_review(node_id, reviewed)
    }

    fn pr_commits(
        &self,
        node_id: &str,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::CommitList>> + Send {
        self.inner.pr_commits(node_id, started_ms)
    }

    fn compare_versions(
        &self,
        ask: &crate::xray::compare::Ask,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::compare::Compare>> + Send {
        self.inner.compare_versions(ask, started_ms)
    }

    fn commit_files(
        &self,
        full_name: &str,
        oid: &str,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::CommitFiles>> + Send {
        self.inner.commit_files(full_name, oid, started_ms)
    }

    fn path_facts(
        &self,
        full_name: &str,
        path: &str,
    ) -> impl Future<Output = Result<crate::xray::path::Facts>> + Send {
        self.inner.path_facts(full_name, path)
    }

    fn merged_with_files(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> impl Future<Output = Result<crate::xray::path::MergedPage>> + Send {
        self.inner
            .merged_with_files(full_name, branch, from_ms, to_ms, after)
    }

    fn census_page(
        &self,
        kind: crate::shipped::Kind,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> impl Future<Output = Result<crate::shipped::CensusPage>> + Send {
        self.inner.census_page(kind, from_ms, to_ms, after)
    }

    fn merged_review_waits(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> impl Future<Output = Result<crate::review_wait::Page>> + Send {
        self.inner
            .merged_review_waits(full_name, branch, from_ms, to_ms, after)
    }

    fn blame(
        &self,
        full_name: &str,
        oid: &str,
        path: &str,
        started_ms: i64,
    ) -> impl Future<Output = Result<crate::xray::line::Blame>> + Send {
        self.inner.blame(full_name, oid, path, started_ms)
    }

    fn prs_of_commit(
        &self,
        repo_db_id: u64,
        oid: &str,
    ) -> impl Future<Output = Result<crate::xray::line::CommitPrs>> + Send {
        self.inner.prs_of_commit(repo_db_id, oid)
    }

    fn write_context(
        &self,
        node_id: &str,
        login: Option<&str>,
    ) -> impl Future<Output = Result<WriteContext>> + Send {
        self.inner.write_context(node_id, login)
    }

    fn write(&self, write: &Write) -> impl Future<Output = Result<()>> + Send {
        let sent = (!self.read_only).then(|| self.inner.write(write));
        async move {
            match sent {
                Some(f) => f.await,
                None => Err(Error::ReadOnly),
            }
        }
    }

    fn main_history(
        &self,
        repo_node_id: &str,
        after: Option<String>,
    ) -> impl Future<Output = Result<crate::landed::MainHistory>> + Send {
        self.inner.main_history(repo_node_id, after)
    }

    fn default_tip(
        &self,
        repo_node_id: &str,
    ) -> impl Future<Output = Result<Option<crate::landed::DefaultTip>>> + Send {
        self.inner.default_tip(repo_node_id)
    }

    fn history_from(
        &self,
        repo_node_id: &str,
        oid: &str,
        after: Option<String>,
    ) -> impl Future<Output = Result<Option<crate::landed::HistoryPage>>> + Send {
        self.inner.history_from(repo_node_id, oid, after)
    }

    fn ancestors(
        &self,
        repo_node_id: &str,
        oid: &str,
    ) -> impl Future<Output = Result<Option<Vec<String>>>> + Send {
        self.inner.ancestors(repo_node_id, oid)
    }

    fn merged_prs_between(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::MergedPrs>> + Send {
        self.inner
            .merged_prs_between(full_name, branch, from_ms, to_ms)
    }

    fn merged_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        since_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::MergedPrs>> + Send {
        self.inner.merged_prs(repo_node_id, branch, since_ms)
    }

    fn commit_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::landed::CommitPr>>> + Send {
        self.inner.commit_prs(repo_node_id, branch, oids)
    }

    fn merged_pr_sizes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> impl Future<Output = Result<Vec<crate::landed::PrSize>>> + Send {
        self.inner.merged_pr_sizes(repo_node_id, numbers)
    }

    fn merged_pr_closes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> impl Future<Output = Result<crate::landed::ClosesRead>> + Send {
        self.inner.merged_pr_closes(repo_node_id, numbers)
    }

    fn push_prs(
        &self,
        repo_node_id: &str,
        pushes: &[crate::events::PushToRead],
        budget: std::time::Duration,
    ) -> impl Future<Output = Result<crate::events::PushPrs>> + Send {
        self.inner.push_prs(repo_node_id, pushes, budget)
    }

    fn workflow_runs(
        &self,
        repo_db_id: u64,
        event: &str,
        branch: &str,
        from_day: &str,
        page: u32,
        etag: Option<String>,
    ) -> impl Future<Output = Result<crate::landed::RunsPage>> + Send {
        self.inner
            .workflow_runs(repo_db_id, event, branch, from_day, page, etag)
    }

    fn tags(
        &self,
        repo_node_id: &str,
        from_ms: i64,
        moved: &std::collections::HashSet<String>,
    ) -> impl Future<Output = Result<crate::landed::TagList>> + Send {
        self.inner.tags(repo_node_id, from_ms, moved)
    }

    fn releases_from(
        &self,
        repo_node_id: &str,
        from_ms: i64,
    ) -> impl Future<Output = Result<crate::landed::TagList>> + Send {
        self.inner.releases_from(repo_node_id, from_ms)
    }

    fn holders(
        &self,
        repo_node_id: &str,
        oid: &str,
        tags: &[String],
    ) -> impl Future<Output = Result<crate::first_release::Holders>> + Send {
        self.inner.holders(repo_node_id, oid, tags)
    }

    fn branch_points(
        &self,
        repo_node_id: &str,
        tip: &str,
        until_ms: i64,
        tags: &[String],
    ) -> impl Future<Output = Result<crate::landed::BranchPoints>> + Send {
        self.inner.branch_points(repo_node_id, tip, until_ms, tags)
    }

    fn blobs(
        &self,
        full_name: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<(String, Option<crate::diff::Blob>)>>> + Send {
        self.inner.blobs(full_name, oids)
    }

    fn blobs_at(
        &self,
        full_name: &str,
        at: &[crate::xray::version_diff::BlobAt],
    ) -> impl Future<Output = Result<Vec<crate::xray::version_diff::Fetched>>> + Send {
        self.inner.blobs_at(full_name, at)
    }

    fn own_change(
        &self,
        repo_db_id: u64,
        base: &str,
        head: &str,
    ) -> impl Future<Output = Result<std::sync::Arc<crate::xray::compare::OwnChange>>> + Send {
        self.inner.own_change(repo_db_id, base, head)
    }

    fn ci_retention(
        &self,
        full_name: &str,
        now_ms: i64,
    ) -> impl Future<Output = Result<crate::ci::Retention>> + Send {
        self.inner.ci_retention(full_name, now_ms)
    }

    fn run_of_job(
        &self,
        full_name: &str,
        job_id: u64,
    ) -> impl Future<Output = Result<crate::rerun::RunInfo>> + Send {
        self.inner.run_of_job(full_name, job_id)
    }

    fn run_info(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> impl Future<Output = Result<crate::rerun::RunInfo>> + Send {
        self.inner.run_info(full_name, run_id)
    }

    fn failed_jobs(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> impl Future<Output = Result<Vec<String>>> + Send {
        self.inner.failed_jobs(full_name, run_id)
    }

    fn run_jobs(
        &self,
        full_name: &str,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<Vec<crate::rerun::JobInfo>>> + Send {
        self.inner.run_jobs(full_name, run_id, attempt)
    }

    fn run_attempt(
        &self,
        repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<crate::landed::RunAttempt>> + Send {
        self.inner.run_attempt(repo_db_id, run_id, attempt)
    }

    fn attempt_jobs(
        &self,
        repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> impl Future<Output = Result<u64>> + Send {
        self.inner.attempt_jobs(repo_db_id, run_id, attempt)
    }

    fn commit_rollups(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<Vec<crate::landed::RollupRead>>> + Send {
        self.inner.commit_rollups(repo_node_id, oids)
    }

    fn rollup_contexts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<crate::landed::CommitContexts>> + Send {
        self.inner.rollup_contexts(repo_node_id, oids)
    }

    fn rollup_counts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> impl Future<Output = Result<crate::landed::CommitCounts>> + Send {
        self.inner.rollup_counts(repo_node_id, oids)
    }

    fn branch_tip(
        &self,
        repo_node_id: &str,
        branch: &str,
    ) -> impl Future<Output = Result<Option<crate::origin::BranchTip>>> + Send {
        self.inner.branch_tip(repo_node_id, branch)
    }

    fn branch_merge_base(
        &self,
        repo_db_id: u64,
        branch: &str,
        head: &str,
    ) -> impl Future<Output = Result<Option<crate::drift::MergeBase>>> + Send {
        self.inner.branch_merge_base(repo_db_id, branch, head)
    }

    fn runs_for_head(
        &self,
        full_name: &str,
        head_sha: &str,
    ) -> impl Future<Output = Result<Vec<crate::rerun::RunInfo>>> + Send {
        self.inner.runs_for_head(full_name, head_sha)
    }

    fn set_viewed(
        &self,
        node_id: &str,
        marks: &[crate::viewed::Mark],
    ) -> impl Future<Output = Result<crate::viewed::Answer>> + Send {
        let sent = (!self.read_only).then(|| self.inner.set_viewed(node_id, marks));
        async move {
            match sent {
                Some(f) => f.await,
                None => Err(Error::ReadOnly),
            }
        }
    }

    fn rerun_failed(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> impl Future<Output = Result<()>> + Send {
        let sent = (!self.read_only).then(|| self.inner.rerun_failed(full_name, run_id));
        async move {
            match sent {
                Some(f) => f.await,
                None => Err(Error::ReadOnly),
            }
        }
    }

    fn job_log(
        &self,
        full_name: &str,
        job_id: u64,
    ) -> impl Future<Output = Result<crate::ci::JobLog>> + Send {
        self.inner.job_log(full_name, job_id)
    }

    fn check_annotations(
        &self,
        full_name: &str,
        check_run_id: u64,
    ) -> impl Future<Output = Result<Vec<crate::failures::Annotation>>> + Send {
        self.inner.check_annotations(full_name, check_run_id)
    }

    fn merge_base(
        &self,
        repo_db_id: u64,
        a: &str,
        b: &str,
    ) -> impl Future<Output = Result<String>> + Send {
        self.inner.merge_base(repo_db_id, a, b)
    }
}

#[cfg(test)]
mod budget_tests {
    use super::Budget;

    /// #459: background reads leave a tenth of the limit until the
    /// window ends; an end more than an hour away holds nothing.
    #[test]
    fn background_reads_leave_a_tenth_of_the_budget() {
        let at = |remaining, reset_ms| Budget {
            remaining,
            limit: 5_000,
            reset_ms,
        };
        let now = 1_000_000;
        assert!(at(500, now + 60_000).allows_background(now), "a tenth left");
        assert!(!at(499, now + 60_000).allows_background(now), "less");
        assert!(at(0, now).allows_background(now), "the window ended");
        assert!(at(0, now + 3_600_001).allows_background(now), "skew");
        assert!(!at(0, now + 3_600_000).allows_background(now), "an hour");
    }
}
