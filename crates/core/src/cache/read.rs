//! Reads. Stored strings are parsed strictly: a value the schema should have
//! rejected is reported as a cache error, never shown as a guess.

use gic_proto::{CiState, Host, Mergeable, PrId, PrRef, PrState, ReviewDecision};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::write::{
    CheckKind, CheckRecord, CommentRecord, Label, ReviewRecord, ThreadRecord, to_i64,
};
use crate::{Error, Result};

/// Review and CI state with the time it was fetched. `PrSummary::details` is
/// `None` when it was never fetched: show "unknown", not a state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetailsView {
    /// Read it through `review`: a decision gic could not read is unknown.
    pub review_decision: Option<ReviewDecision>,
    /// The last answer gave a decision gic can read (NEX-90).
    pub review_known: bool,
    /// Read it through `ci`, which knows when "no checks" may be expired
    /// history (NEX-75).
    pub ci_state: Option<CiState>,
    /// The last answer said what the head's CI is.
    pub ci_known: bool,
    /// When the stored CI state was last seen.
    pub ci_at_ms: i64,
    /// Workflows that wait for a maintainer's approval on this head
    /// (NEX-89). `None`: not read for this head, or not countable.
    pub waiting: Option<u64>,
    /// Why `waiting` does not say whether workflows wait on this head
    /// (#658): `NotChecked` or `NotCounted`. `None`: it does.
    pub waiting_not_known: Option<crate::ci::Why>,
    /// What the head's stored checks say while GitHub's rollup is
    /// pending (#876, `checks::Runs::of`): read for this head, and no
    /// earlier than `ci_at_ms`. `None`: they do not say, or were not read
    /// so. Read it through `ci::unfinished`.
    pub runs: Option<crate::checks::Runs>,
    /// The head commit's date; `None` when not known.
    pub head_at_ms: Option<i64>,
    /// How long the repo keeps CI history.
    pub retention: crate::ci::Retention,
    pub head_sha: Option<String>,
    /// The branch the PR targets; `None` when not known.
    pub base_ref: Option<String>,
    /// The PR's head branch name, when the branch is in the PR's own repo
    /// (NEX-170); `None` when not known, or a fork's branch. Host text:
    /// check it before any use (`web::checked_branch`).
    pub head_ref: Option<String>,
    pub fetched_at_ms: i64,
    /// The viewer's latest submitted review. Outer `None`: not known (data
    /// from before gic fetched it); inner `None`: never reviewed.
    pub my_review: Option<Option<crate::review::ReviewedAt>>,
    /// The PR's place in its stack (NEX-39). Outer `None`: not read yet;
    /// inner `None`: not in a stack.
    pub stack: Option<Option<crate::stack::Place>>,
    /// GitHub's `isReadByViewer` at the last list read (NEX-119). It
    /// follows the notification thread: only `Some(false)` says something
    /// (new activity); `Some(true)` can mean "no notification". `None`:
    /// not known.
    pub read_by_viewer: Option<bool>,
    /// What reviewers with write access said last (NEX-151). `None`: not
    /// read yet, or the answer could not say.
    pub opinions: Option<crate::review::Opinions>,
    /// Lines added and removed, and files changed (NEX-160). `None`: not
    /// read for `head_sha`.
    pub size: Option<super::write::Size>,
    /// GitHub's `mergeable` for `head_sha` (NEX-160), and the start of the
    /// fetch that read it. `None`: not read for this head, or a value new
    /// to gic. `Mergeable::Unknown` is GitHub's: it is still checking.
    pub mergeable: Option<(Mergeable, i64)>,
    /// Whether auto-merge is on for `head_sha` (#928), as the newest list
    /// or detail read that asked saw it, and the start of that read.
    /// `None`: not read for this head. Read it through
    /// `merge::auto_merge`, which also takes a detail stored before
    /// step 106.
    pub auto_merge: Option<(crate::merge::AutoMerge, i64)>,
    /// Where the PR changes (NEX-173), from its file list for `head_sha`
    /// and `base_ref`. `None`: not read for them.
    pub areas: Option<crate::files::Areas>,
    /// When my review was asked (NEX-261, `next::asked_at`). `None`: not
    /// read for the PR's last update (a new request moves it), or not
    /// known.
    pub asked_at_ms: Option<i64>,
    /// What changed since my latest review (NEX-261), read for the PR's
    /// head, my review and its last update. `None`: not read for them.
    pub since: Option<crate::review::Since>,
    /// The issues the PR closes and the open PRs that close each
    /// (NEX-261), with the start of the read: read for the PR's last
    /// update. `None`: not read for it.
    pub links: Option<(crate::links::Links, i64)>,
}

impl PrDetailsView {
    /// The review decision: `None` when not known (NEX-90); `Some(None)`
    /// when the repo requires no review.
    pub fn review(&self) -> Option<Option<ReviewDecision>> {
        self.review_known.then_some(self.review_decision)
    }

    /// The review state to show (NEX-151): GitHub's decision, or with
    /// none, what reviewers said. A `null` decision with unknown opinions
    /// is unknown, never "no review required".
    pub fn review_now(&self) -> crate::review::ReviewNow {
        use crate::review::ReviewNow;
        match (self.review(), self.opinions) {
            (None, _) | (Some(None), None) => ReviewNow::Unknown,
            (Some(Some(d)), _) => ReviewNow::Decision(d),
            (Some(None), Some(o)) => ReviewNow::NoDecision(o),
        }
    }

    /// GitHub says approved, and every approval is a bot's (NEX-248):
    /// kyverno/kyverno#18298 was approved by Copilot alone. `false` when
    /// the kinds are not known. With no decision, gic never calls a bot's
    /// approval alone "approved" (NEX-237).
    pub fn approved_by_bots_alone(&self) -> bool {
        use crate::review::ReviewNow;
        self.review_now() == ReviewNow::Decision(ReviewDecision::Approved)
            && self.opinions.is_some_and(|o| o.only_bots_approved())
    }

    /// The head's CI as of `now_ms`: `HeadCi::at`.
    pub fn ci(&self, now_ms: i64) -> crate::ci::CiNow {
        self.head_ci().at(now_ms)
    }

    fn head_ci(&self) -> crate::ci::HeadCi {
        crate::ci::HeadCi {
            state: self.ci_state,
            known: self.ci_known,
            waiting: self.waiting,
            waiting_not_known: self.waiting_not_known,
            head_at_ms: self.head_at_ms,
            retention: self.retention,
        }
    }

    fn waits(&self) -> bool {
        self.waiting.is_some_and(|n| n > 0)
    }

    /// GitHub's own rollup, when `ci` differs from it because workflows
    /// wait for approval (NEX-89). `Some(None)`: GitHub gives no rollup.
    pub fn host_differs(&self) -> Option<Option<CiState>> {
        (self.ci_known && self.waits() && matches!(self.ci_state, Some(CiState::Success) | None))
            .then_some(self.ci_state)
    }

    /// The head moved since the viewer's review: new commits or a force
    /// push. `false` when either side is unknown.
    pub fn changed_since_my_review(&self) -> bool {
        match (&self.my_review, &self.head_sha) {
            (Some(Some(r)), Some(head)) => *head != r.commit_oid,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSummary {
    pub id: PrId,
    pub pr_ref: PrRef,
    pub title: String,
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    /// The author's tie to the repo (GitHub's `authorAssociation`),
    /// verbatim; `None`: not known.
    pub author_association: Option<String>,
    pub state: PrState,
    pub is_draft: bool,
    pub labels: Vec<Label>,
    /// `labels` holds every label of the PR. `false`: the list read did
    /// not give them all (#931), so a missing label is not known.
    pub labels_whole: bool,
    pub comments_count: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// When this row was last confirmed by the host.
    pub fetched_at_ms: i64,
    pub details: Option<PrDetailsView>,
    /// When a sync of the section listed last saw this PR in it (NEX-91):
    /// older than the section's last sync means that sync did not see it.
    /// `None` outside a section's list.
    pub seen_ms: Option<i64>,
}

impl PrSummary {
    /// GitHub said at the last list read that the viewer has not read
    /// the PR's latest activity (NEX-119): the `[new activity]` mark of
    /// `:next` and the PR list (NEX-315). It follows the notification
    /// thread, so "read" can also mean "no notification": only unread
    /// says anything, and not known says nothing.
    pub fn new_activity(&self) -> bool {
        self.details
            .as_ref()
            .is_some_and(|d| d.read_by_viewer == Some(false))
    }
}

/// How fresh a section is. `None` from [`section`] means never attempted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    /// Start of the last attempt, successful or not.
    pub last_attempt_at_ms: i64,
    /// Start of the last successful fetch. `None`: never succeeded.
    pub last_synced_at_ms: Option<i64>,
    /// When that fetch ended; `None` for one stored before NEX-103.
    /// Staleness counts from here: a big section's sync takes 90 s.
    pub last_synced_end_ms: Option<i64>,
    /// Whether the last successful fetch saw every match.
    pub complete: Option<bool>,
    /// Whether it read every page (NEX-140); `None` before NEX-140.
    pub read_all: Option<bool>,
    /// Matches the host reported in the last successful fetch.
    pub total: Option<u64>,
    /// Set when the last attempt failed. The list still shows the last good
    /// data, with its age.
    pub last_error: Option<SyncError>,
    /// After a failure: no sync before this time (backoff or the host's rate
    /// limit). Kept in the cache, so a restart waits too.
    pub next_allowed_at_ms: Option<i64>,
    /// PRs the last good fetch could not see (NEX-63).
    pub hidden: Option<crate::provider::Hidden>,
    /// Why the last read of waiting workflows failed (NEX-104). Rows not
    /// read then stay "not checked" (#658).
    pub waiting_error: Option<String>,
    /// Why the last read of when my reviews were asked failed (NEX-261).
    /// Rows not read since their update then show no wait.
    pub asks_error: Option<String>,
    /// Why the last read of what changed since my reviews failed
    /// (NEX-261); `None`: it did not.
    pub since_error: Option<String>,
    /// Why the last read of the issues the rows close failed (NEX-261);
    /// `None`: it did not.
    pub links_error: Option<String>,
}

impl SyncStatus {
    /// The last good fetch missed no PR the token can read (NEX-140): it
    /// was complete, or it read every page and only PRs an organization
    /// hides from the token are missing. A PR that is not a member then
    /// is not in the search, or the token cannot see it.
    pub fn complete_for_token(&self) -> bool {
        self.complete == Some(true) || self.read_all == Some(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncError {
    /// An `ErrorCode` name, for example `rate_limited`.
    pub code: String,
    pub message: String,
}

/// A section's PRs together with its freshness. Read in one go on the cache
/// thread, so the list and its status always match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionView {
    /// The section this view is of. A front-end shows a view only under
    /// this section's title.
    pub key: String,
    pub sync: Option<SyncStatus>,
    pub prs: Vec<PrSummary>,
}

/// How many PRs a section holds, for its tab (NEX-405): what the list
/// would show if the section were on screen, without its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSize {
    pub key: String,
    pub sync: Option<SyncStatus>,
    /// Its rows among the first `limit` the list reads, per repo, author
    /// and labels: a front-end counts those its scope holds.
    pub rows_of: Vec<crate::scope::RowsOf>,
}

impl SectionSize {
    /// The rows the list would read: all repos together.
    pub fn rows(&self) -> usize {
        self.rows_of.iter().map(|r| r.n).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrView {
    pub summary: PrSummary,
    pub body: String,
    /// `body` as lines for a terminal (NEX-161).
    pub doc: std::sync::Arc<crate::markdown::Doc>,
    /// The code blocks with hidden characters in the detail's comments
    /// and reviews (NEX-243, `bodies_code`). Built with `doc`: a test that
    /// changes a comment's body builds it again.
    pub code: std::sync::Arc<crate::markdown::BodiesCode>,
    /// The host's node ID, for fetching this PR's detail.
    pub node_id: String,
    /// Checks, reviews and threads from the last detail fetch. `None`: never
    /// fetched; show "unknown", not "none".
    pub detail: Option<PrDetailView>,
    /// What changed since the viewer's latest review, for exactly the
    /// review commit and head this row holds. `None`: not fetched for this
    /// pair (or no review, or the head did not move).
    pub since_review: Option<crate::review::SinceReview>,
    /// For a merged PR: its commits on the default branch, with CI and
    /// release (NEX-51). `None` for a PR that is not merged.
    pub landing: Option<crate::landed::PrLanding>,
    /// Its changed files for the head and base the row holds (NEX-173).
    /// `None`: not read for them.
    pub files: Option<std::sync::Arc<crate::files::FileList>>,
    /// The open PRs on its repo and base that change the same files
    /// (NEX-173). `None`: the PR is not open, or its files or base are
    /// not known.
    pub overlap: Option<crate::overlap::ForPr>,
    /// What landed on its base since its merge base (NEX-387). `None`:
    /// the PR is not open, or its head or base is not known.
    pub drift: Option<crate::drift::Drift>,
    /// Where it stands (NEX-438), from the facts of this same read, so it
    /// never stands beside a newer state. `None`: not known, as no read
    /// gives it yet; the PR view then shows its Journey and Landed lines.
    pub standing: Option<crate::standing::Standing>,
    /// What the host says was checked on the head (#672), from this same
    /// read. `None`: not filled; the views then say not known.
    pub checked: Option<crate::checked::Checked>,
    /// How long main CI usually takes on its repo (#669), for a merged PR
    /// whose standing is `main_ci`, from this same read. `None`: another
    /// stage, or not filled.
    pub main_ci_time: Option<crate::main_ci_time::Expected>,
    /// How long the repo's merged PRs waited for a first review (#891),
    /// for a PR that waits for review (`review_wait::waits`), from this
    /// same read. `None`: another stage, or not filled.
    pub review_wait: Option<crate::review_wait::Wait>,
}

/// A preview's stored facts. Full PR reads also load files, comparisons,
/// landing history and comment code; a preview does not use those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrPreview {
    pub summary: PrSummary,
    pub doc: std::sync::Arc<crate::markdown::Doc>,
    pub detail: Option<std::sync::Arc<PrDetailView>>,
}

impl From<PrView> for PrPreview {
    fn from(pr: PrView) -> Self {
        Self {
            summary: pr.summary,
            doc: pr.doc,
            detail: pr.detail.map(std::sync::Arc::new),
        }
    }
}

/// The threads' part of `bodies_code`.
pub fn threads_code(
    threads: &[ThreadRecord],
) -> std::collections::HashMap<u64, Vec<crate::markdown::HiddenCode>> {
    let comments = threads.iter().flat_map(|t| &t.comments);
    comments
        .map(|c| (c.db_id, crate::markdown::hidden_code(&c.body)))
        .filter(|(_, blocks)| !blocks.is_empty())
        .collect()
}

/// The code blocks with hidden characters in a detail's comments and
/// reviews (NEX-243): `PrView::code`.
pub fn bodies_code(detail: Option<&PrDetailView>) -> crate::markdown::BodiesCode {
    use crate::markdown::hidden_code;
    let mut out = crate::markdown::BodiesCode::default();
    let Some(d) = detail else {
        return out;
    };
    out.thread_comments = threads_code(&d.threads);
    for c in d.conversation.iter().flat_map(|c| &c.comments) {
        let blocks = hidden_code(&c.body);
        if !blocks.is_empty() {
            out.comments.insert(c.db_id, blocks);
        }
    }
    let opinions = d.opinions.iter().flat_map(|o| &o.reviews);
    for r in d.reviews.iter().chain(opinions) {
        let blocks = hidden_code(r.body.as_deref().unwrap_or_default());
        if !blocks.is_empty() {
            out.reviews
                .insert((r.author_login.clone(), r.submitted_at_ms), blocks);
        }
    }
    out
}

/// A check's median duration when it passes (NEX-263): its repo's runs of
/// the same name and workflow (for another app's check, also of the same
/// app, NEX-396) that succeeded on other heads in the
/// `CHECK_HISTORY_DAYS` before the detail's fetch, from `check_history`.
/// By `stats::Measure` with `time_left::RULE` (#669): nearest rank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckMedian {
    pub ms: i64,
    /// The 90th percentile (#669): `None` under `time_left::RULE.p90_from`
    /// runs.
    pub p90_ms: Option<i64>,
    /// The runs it is the median of.
    pub runs: u32,
}

/// Runs a median needs: fewer say "median not known" (founder,
/// 2026-11-01).
pub const MEDIAN_FROM: usize = 3;

/// The passing runs of a PR's checks in its repo's history (#722). It
/// reads only the index `check_history_ok` (schema step 92): SQLite uses
/// a partial index only when the query holds its condition word for
/// word, so `h.conclusion = 'SUCCESS'` must stay as it is
/// (`the_medians_read_only_passing_runs_of_the_checks_names`).
pub(super) const CHECK_MEDIANS_SQL: &str =
    "SELECT h.name, h.workflow, h.completed_at_ms - h.started_at_ms, h.app_id, h.repo_db_id
     FROM check_history h
     WHERE h.repo_db_id = (SELECT repo_db_id FROM pull_requests WHERE pk = ?1)
       AND h.conclusion = 'SUCCESS'
       AND h.completed_at_ms >= ?2
       AND h.head_oid IS NOT ?3
       AND h.name IN (SELECT name FROM pr_checks WHERE pr_pk = ?1)";

/// The medians of `checks` (NEX-263), in their order: one read of the
/// repo's successful runs on other heads, by name.
fn check_medians(
    conn: &Connection,
    pk: i64,
    head: Option<&str>,
    fetched_at_ms: i64,
    checks: &[CheckRecord],
) -> Result<Vec<Option<CheckMedian>>> {
    use crate::stats::{Measure, Sample};
    use std::collections::HashMap;
    let since = fetched_at_ms - super::write::CHECK_HISTORY_DAYS * 86_400_000;
    let mut stmt = conn
        .prepare_cached(CHECK_MEDIANS_SQL)
        .map_err(|e| Error::cache("prepare check medians", e))?;
    // An Actions job is keyed by its workflow; another app's check by its
    // app too, with no app as one more app (NEX-396). Runs stored before
    // gic read apps keep counting for Actions jobs.
    let app = |workflow: &Option<String>, app: Option<i64>| app.filter(|_| workflow.is_none());
    let mut by: HashMap<(String, Option<String>, Option<i64>), Vec<Sample>> = HashMap::new();
    let rows = stmt
        .query_map(params![pk, since, head], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                // The schema holds it above 0.
                r.get::<_, i64>(4)?.unsigned_abs(),
            ))
        })
        .map_err(|e| Error::cache("read check medians", e))?;
    for row in rows {
        let (name, workflow, value, app_id, repo_db_id) =
            row.map_err(|e| Error::cache("read check medians", e))?;
        let app = app(&workflow, app_id);
        by.entry((name, workflow, app))
            .or_default()
            .push(Sample { repo_db_id, value });
    }
    checks
        .iter()
        .map(|c| {
            if c.kind != CheckKind::Run {
                return Ok(None);
            }
            let key_app = app(&c.workflow, c.app_id.and_then(|id| i64::try_from(id).ok()));
            let Some(runs) = by.get(&(c.name.clone(), c.workflow.clone(), key_app)) else {
                return Ok(None);
            };
            // One rule for every number (NEX-440, #669).
            let m = Measure::of(
                crate::time_left::RULE,
                crate::time_left::SOURCE,
                runs.iter().copied(),
            )
            .map_err(|e| Error::Internal(e.to_string()))?;
            Ok(m.value.map(|ms| CheckMedian {
                ms,
                p90_ms: m.p90,
                runs: u32::try_from(m.n).unwrap_or(u32::MAX),
            }))
        })
        .collect()
}

/// The push runs of the default branch that "passed when run again" counts
/// (#669, `run_again`): of one repo, from a time, of the workflows named
/// in the JSON array `?3`. A run whose first attempt passed or was
/// cancelled says nothing about it: only a failed first attempt and one
/// not known come back. It walks the repo's runs by `runs_by_commit`
/// (`the_run_again_read_walks_one_repos_runs`).
pub(super) const RUN_AGAIN_SQL: &str =
    "SELECT workflow_id, name, attempt, status, conclusion, first_conclusion, created_at_ms
     FROM workflow_runs
     WHERE repo_db_id = ?1 AND event = 'push' AND created_at_ms >= ?2
       AND name IN (SELECT value FROM json_each(?3))
       AND (first_conclusion IS NULL
            OR first_conclusion IN ('failure', 'timed_out', 'startup_failure'))";

/// For each workflow of `checks` that fails, what its push runs on the
/// repo's default branch say about running again (#669), in the order of
/// `run_again::failing_workflows`. One read of the repo's runs, only when
/// a workflow fails; `RunAgain::NotRead` when gic never read the repo's
/// push runs list.
fn run_again(
    conn: &Connection,
    pk: i64,
    checks: &[CheckRecord],
    events_known: bool,
) -> Result<Vec<(String, crate::run_again::RunAgain)>> {
    use crate::run_again::{MainRun, RunAgain, Window, failing_workflows};
    let (newest, _) = crate::checks::worst_first(checks, events_known);
    let workflows = failing_workflows(&newest);
    if workflows.is_empty() {
        return Ok(Vec::new());
    }
    // The repo, its default branch, where its push list starts and when
    // it last answered.
    type PushList = (i64, Option<String>, Option<i64>, Option<i64>);
    let list: Option<PushList> = conn
        .prepare_cached(
            "SELECT p.repo_db_id, s.branch, coalesce(s.push_kept_ms, s.push_since_ms),
                    s.push_read_ms
             FROM pull_requests p LEFT JOIN landed_sync s ON s.repo_db_id = p.repo_db_id
             WHERE p.pk = ?1",
        )
        .and_then(|mut s| {
            s.query_row([pk], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read the push runs list", e))?;
    let Some((repo, Some(branch), Some(start_ms), Some(read_ms))) = list else {
        return Ok(workflows
            .into_iter()
            .map(|w| (w, RunAgain::NotRead))
            .collect());
    };
    let window = Window::before(branch, start_ms, read_ms);
    let names = serde_json::to_string(&workflows)
        .map_err(|e| Error::Internal(format!("workflow names: {e}")))?;
    let runs = conn
        .prepare_cached(RUN_AGAIN_SQL)
        .and_then(|mut s| {
            s.query_map(params![repo, window.from_ms, names], |r| {
                Ok(MainRun {
                    // The schema holds both above 0.
                    workflow_id: r.get::<_, i64>(0)?.unsigned_abs(),
                    name: r.get(1)?,
                    attempt: u32::try_from(r.get::<_, i64>(2)?).unwrap_or(u32::MAX),
                    status: r.get(3)?,
                    conclusion: r.get(4)?,
                    first_conclusion: r.get(5)?,
                    created_at_ms: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read the runs run again", e))?;
    Ok(workflows
        .into_iter()
        .map(|w| {
            let a = RunAgain::of(&runs, &w, window.clone());
            (w, a)
        })
        .collect())
}

/// The push runs of a repo's default branch that main CI's usual time
/// reads (#669, `main_ci_time`): of one repo, created from a time. It
/// walks the repo's runs by `runs_by_commit`
/// (`the_main_ci_time_read_walks_one_repos_runs`).
pub(super) const MAIN_CI_TIME_SQL: &str =
    "SELECT run_id, workflow_id, head_sha, created_at_ms, attempt, status,
            first_started_ms, first_ended_ms, first_conclusion
     FROM workflow_runs
     WHERE repo_db_id = ?1 AND event = 'push' AND created_at_ms >= ?2";

/// How long main CI usually takes on repo `repo_db_id` (#669), for the
/// merged PR whose `landing` waits on it: one read of the repo's push runs
/// list and its runs in the window.
pub(super) fn main_ci_time(
    conn: &Connection,
    repo_db_id: u64,
    landing: Option<&crate::landed::PrLanding>,
    now_ms: i64,
) -> Result<crate::main_ci_time::Expected> {
    use crate::main_ci_time::Expected;
    let Some((runs, list)) = push_runs(conn, repo_db_id)? else {
        return Ok(Expected::NotRead);
    };
    let waiting = landing.and_then(waiting_of);
    Expected::of(&runs, list, waiting.as_ref(), now_ms).map_err(|e| Error::Internal(e.to_string()))
}

/// The commit main CI runs on for a `landing`: its newest, or the tip of
/// the push it came inside. `None`: nothing landed.
fn waiting_of(landing: &crate::landed::PrLanding) -> Option<crate::main_ci_time::Waiting> {
    let tip = landing.commits.first()?;
    Some(crate::main_ci_time::Waiting {
        ci_oid: tip.ci_on.clone().unwrap_or_else(|| tip.oid.clone()),
        landed_at_ms: tip.landed_at_ms,
    })
}

/// How long the repo `r` keeps CI history, as one number for
/// `retention`: its setting, or below 0 what a run proves (rule 118).
macro_rules! ci_kept {
    () => {
        "coalesce(r.ci_retention_days, -r.ci_kept_days)"
    };
}
const CI_KEPT: &str = ci_kept!();

/// A repo's push runs list and its runs in the window that main CI's
/// usual time measures (#669): two reads, of `landed_sync` and by
/// `MAIN_CI_TIME_SQL`. `None`: the list was never read.
pub(super) fn push_runs(
    conn: &Connection,
    repo_db_id: u64,
) -> Result<
    Option<(
        Vec<crate::main_ci_time::PushRun>,
        crate::main_ci_time::PushList,
    )>,
> {
    use crate::main_ci_time::{PushList, PushRun};
    let repo = to_i64(repo_db_id, "repo ID")?;
    type Stored = (Option<i64>, Option<i64>, Option<i64>);
    let stored: Option<Stored> = conn
        .prepare_cached(&format!(
            "SELECT coalesce(s.push_kept_ms, s.push_since_ms), s.push_read_ms, {CI_KEPT}
             FROM landed_sync s LEFT JOIN repos r ON r.repo_db_id = s.repo_db_id
             WHERE s.repo_db_id = ?1"
        ))
        .and_then(|mut s| {
            s.query_row([repo], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read the push runs list", e))?;
    let Some((start_ms, read_ms, days)) = stored else {
        return Ok(None);
    };
    let list = PushList {
        start_ms,
        read_ms,
        retention: retention(days)?,
    };
    let Some(from_ms) = list.from_ms() else {
        return Ok(None);
    };
    let runs = conn
        .prepare_cached(MAIN_CI_TIME_SQL)
        .and_then(|mut s| {
            s.query_map(params![repo, from_ms], |r| {
                Ok(PushRun {
                    repo_db_id,
                    // The schema holds both above 0, and the attempt too.
                    run_id: r.get::<_, i64>(0)?.unsigned_abs(),
                    workflow_id: r.get::<_, i64>(1)?.unsigned_abs(),
                    head_sha: r.get(2)?,
                    created_at_ms: r.get(3)?,
                    attempt: u32::try_from(r.get::<_, i64>(4)?).unwrap_or(u32::MAX),
                    status: r.get(5)?,
                    first_started_ms: r.get(6)?,
                    first_ended_ms: r.get(7)?,
                    first_conclusion: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read the push runs of main CI", e))?;
    Ok(Some((runs, list)))
}

/// The merged PRs of a repo that the review wait reads (#891,
/// `review_wait`): of one repo, merged in the read's window. It walks
/// `review_wait_prs_time` (`the_review_wait_read_walks_one_repos_prs`).
pub(super) const REVIEW_WAIT_SQL: &str =
    "SELECT number, created_at_ms, merged_at_ms, author_login, switches_json, switches_total,
            reviews_json, reviews_total
     FROM review_wait_prs INDEXED BY review_wait_prs_time
     WHERE repo_db_id = ?1 AND merged_at_ms >= ?2 AND merged_at_ms <= ?3";

/// A repo's last review wait read (#891), by its key.
pub(super) const REVIEW_WAIT_READ_SQL: &str =
    "SELECT branch, read_ms, whole, from_ms, to_ms FROM review_wait_reads
     WHERE repo_db_id = ?1";

/// When the repo's last review wait read started (#891). `None`: never.
pub(super) fn review_wait_read_ms(conn: &Connection, repo_db_id: u64) -> Result<Option<i64>> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    conn.prepare_cached("SELECT read_ms FROM review_wait_reads WHERE repo_db_id = ?1")
        .and_then(|mut s| s.query_row([repo], |r| r.get(0)).optional())
        .map_err(|e| Error::cache("read the review wait read", e))
}

/// How long the merged PRs of repo `repo_db_id` into `branch` waited for
/// a first review (#891): one read of its last read and its PRs in the
/// window.
pub(super) fn review_wait(
    conn: &Connection,
    repo_db_id: u64,
    branch: &str,
) -> Result<crate::review_wait::Wait> {
    use crate::review_wait::{MergedPr, Read, Review, StoredPr, Switch, Wait};
    let repo = to_i64(repo_db_id, "repo ID")?;
    type Stored = (String, i64, i64, Option<i64>, Option<i64>);
    let stored: Option<Stored> = conn
        .prepare_cached(REVIEW_WAIT_READ_SQL)
        .and_then(|mut s| {
            s.query_row([repo], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read the review wait read", e))?;
    let Some((stored_branch, read_ms, whole, from_ms, to_ms)) = stored else {
        return Ok(Wait::NotRead);
    };
    let window = from_ms
        .zip(to_ms)
        .map(|(from_ms, to_ms)| crate::stats::Window { from_ms, to_ms });
    let read = Read {
        branch: stored_branch,
        window,
        whole: whole == 1,
        read_ms,
    };
    let prs = match window.filter(|_| read.whole && read.branch == branch) {
        None => Vec::new(),
        Some(w) => {
            let bad = |what: &'static str| move |_| corrupt(what, "JSON");
            let rows = conn
                .prepare_cached(REVIEW_WAIT_SQL)
                .and_then(|mut s| {
                    s.query_map(params![repo, w.from_ms, w.to_ms], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, i64>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, i64>(7)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(|e| Error::cache("read the review waits", e))?;
            let mut prs = Vec::with_capacity(rows.len());
            for (number, created, merged, author, switches, s_total, reviews, r_total) in rows {
                let switches: Vec<serde_json::Value> =
                    serde_json::from_str(&switches).map_err(bad("review wait events"))?;
                let switches = switches
                    .iter()
                    .map(|v| {
                        let ready = match v["kind"].as_str() {
                            Some("ready") => true,
                            Some("draft") => false,
                            _ => return Err(corrupt("review wait event", "kind")),
                        };
                        let at_ms = v["at_ms"]
                            .as_i64()
                            .ok_or_else(|| corrupt("review wait event", "time"))?;
                        Ok(Switch { ready, at_ms })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let reviews: Vec<serde_json::Value> =
                    serde_json::from_str(&reviews).map_err(bad("review wait reviews"))?;
                let reviews = reviews
                    .iter()
                    .map(|v| {
                        Ok(Review {
                            login: v["login"].as_str().map(str::to_owned),
                            kind: json_kind(&v["kind"])
                                .ok_or_else(|| corrupt("review wait review", "kind"))?,
                            state: v["state"]
                                .as_str()
                                .ok_or_else(|| corrupt("review wait review", "state"))?
                                .to_owned(),
                            at_ms: v["at_ms"].as_i64(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                prs.push(StoredPr {
                    repo_db_id,
                    pr: MergedPr {
                        // The schema holds them at 0 or above.
                        number: number.unsigned_abs(),
                        created_at_ms: created,
                        merged_at_ms: merged,
                        author,
                        switches,
                        switches_total: s_total.unsigned_abs(),
                        reviews,
                        reviews_total: r_total.unsigned_abs(),
                    },
                });
            }
            prs
        }
    };
    Wait::of(&prs, Some(&read), branch).map_err(|e| Error::Internal(e.to_string()))
}

/// The finished check runs stored for `heads` of a repo (NEX-386), from
/// `check_history`: one read per head, by the primary key's repo.
pub(super) fn check_runs(
    conn: &Connection,
    repo_db_id: u64,
    heads: &[String],
) -> Result<Vec<crate::origin::StoredRun>> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT check_key, name, workflow, conclusion, app_id FROM check_history
             WHERE repo_db_id = ?1 AND head_oid = ?2",
        )
        .map_err(|e| Error::cache("prepare check runs", e))?;
    let mut out = Vec::new();
    for head in heads {
        let rows = stmt
            .query_map(params![repo, head], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    // The schema holds it above 0.
                    r.get::<_, Option<i64>>(4)?.map(i64::unsigned_abs),
                ))
            })
            .map_err(|e| Error::cache("read check runs", e))?;
        for row in rows {
            let (key, name, workflow, conclusion, app_id) =
                row.map_err(|e| Error::cache("read check runs", e))?;
            let run_id = key
                .strip_prefix("run:")
                .and_then(|id| id.parse().ok())
                .ok_or_else(|| corrupt("check key", &key))?;
            out.push(crate::origin::StoredRun {
                head: head.clone(),
                run_id,
                name,
                workflow,
                app_id,
                conclusion,
            });
        }
    }
    Ok(out)
}

/// What the last detail fetch stored (NEX-26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetailView {
    /// Start of the fetch that stored this.
    pub fetched_at_ms: i64,
    /// The host's `updatedAt` of the PR this fetch saw (NEX-94). `None`:
    /// stored before gic kept it.
    pub pr_updated_at_ms: Option<i64>,
    /// When the stored checks were last seen: older than `fetched_at_ms`
    /// when a later answer for the same head had none (NEX-75).
    pub checks_at_ms: i64,
    /// The head commit this snapshot (its checks) belongs to; `None` for
    /// snapshots from before NEX-53.
    pub head_sha: Option<String>,
    /// The PR's base commit this fetch saw (`baseRefOid`, NEX-382): the
    /// commit list follows it. `None`: stored before gic read it.
    pub base_oid: Option<String>,
    /// The CI state the row showed with these checks: `Some(None)` for no
    /// rollup, `None` for a snapshot stored before gic kept it.
    pub ci_state: Option<Option<CiState>>,
    pub checks: Vec<CheckRecord>,
    /// Per check, in `checks`' order: how long it takes when it passes
    /// (NEX-263). `None`: not a run, or under `MEDIAN_FROM` runs known.
    /// Empty in the details of `next_inputs`, which reads none: not read,
    /// never "no median".
    pub check_medians: Vec<Option<CheckMedian>>,
    /// Per workflow of `checks` that fails, by its name: what the repo's
    /// push runs on the default branch say about running it again (#669,
    /// `run_again`). Empty when none fails, and in the details of
    /// `next_inputs` and the standings, which read none: a failing
    /// workflow missing here is not read, never "no answer".
    pub run_again: Vec<(String, crate::run_again::RunAgain)>,
    /// The host's count; more than `checks.len()` when the list was cut.
    pub checks_total: u64,
    /// The checks carry their event (NEX-89); `false` on checks stored
    /// before, which cannot be told apart.
    pub events_known: bool,
    /// What GitHub said about merging (NEX-79); `None`: not asked.
    pub merge: Option<crate::merge::MergeFacts>,
    pub reviews: Vec<ReviewRecord>,
    /// Each latest approval or change request (NEX-151). `None`: not
    /// asked (a snapshot from before NEX-151).
    pub opinions: Option<super::write::Opinionated>,
    pub requested_reviewers: Vec<String>,
    pub requested_total: u64,
    pub threads: Vec<ThreadRecord>,
    pub threads_total: u64,
    /// The commit each thread was written on, by its node ID (NEX-33):
    /// `None` when GitHub named none. A thread missing here was stored
    /// before gic asked: not known.
    pub thread_commits: std::collections::BTreeMap<String, Option<String>>,
    /// The merge commit the host gave (NEX-51). `None`: not asked (a
    /// snapshot from before NEX-51); `Some(None)`: the host gave none.
    pub merge_oid: Option<Option<String>>,
    /// The layers of the PR's stack, as this fetch got them (NEX-39).
    /// `None`: not asked, or not in a stack.
    pub stack_layers: Option<crate::stack::Layers>,
    /// The conversation's last comments (NEX-161). `None`: not asked (a
    /// snapshot from before NEX-161), which is not "no comments"; also
    /// not read by `next_inputs`, which reads `asks` instead (NEX-372).
    pub conversation: Option<super::write::Conversation>,
    /// The PR's life line facts (NEX-263). `None`: not asked (a snapshot
    /// from before NEX-263).
    pub life: Option<crate::life::Life>,
    /// Whether a word asks the account, as the write found it (NEX-372,
    /// `next::asks::Digest`). `None`: the reviews' text was not read (a
    /// snapshot from before NEX-372).
    pub asks: Option<crate::next::asks::Digest>,
    /// The viewer's unsent review (#676), as this read saw it. Outer
    /// `None`: not asked (a snapshot from before #676, or a read that did
    /// not ask), which is not "none"; inner `None`: the viewer has none.
    pub pending_review: Option<Option<super::write::PendingReviewRecord>>,
}

impl PrDetailView {
    /// The PR's base as this read saw it, with the read's start
    /// (NEX-382). `None`: stored before gic read it.
    pub fn seen_base(&self) -> Option<crate::xray::SeenBase<'_>> {
        self.base_oid.as_deref().map(|oid| crate::xray::SeenBase {
            oid,
            at_ms: self.fetched_at_ms,
        })
    }

    /// The reviews the PR view lists (NEX-294): each reviewer once, their
    /// opinion if they gave one, else their latest review; opinions of
    /// reviewers `latestReviews` did not list come last. The new marks
    /// count these (NEX-315).
    pub fn reviews_shown(&self) -> Vec<&ReviewRecord> {
        let opinions: &[ReviewRecord] = self.opinions.as_ref().map_or(&[], |o| &o.reviews);
        let same = |a: &ReviewRecord, b: &ReviewRecord| {
            a.author_login.is_some() && a.author_login == b.author_login
        };
        let mut shown: Vec<&ReviewRecord> = self
            .reviews
            .iter()
            .map(|r| opinions.iter().find(|o| same(o, r)).unwrap_or(r))
            .collect();
        for o in opinions {
            if !shown.iter().any(|s| std::ptr::eq(*s, o) || same(s, o)) {
                shown.push(o);
            }
        }
        shown
    }
}

/// Whether the approval check (NEX-89) answered for the head of the row
/// `p` and for the CI the row shows (#658): the check found the same
/// rollup. A read right after a push can come before GitHub made the
/// suites, and one that found another rollup says nothing of this one: a
/// workflow just approved has none waiting and did not run yet. Only a
/// row that keeps a rollup GitHub no longer gives (NEX-75) takes a check
/// that found none: the list read none after it saw the state, and the
/// check came after that state too. One rule for what shows and what is
/// due.
macro_rules! approval_answered {
    () => {
        "(p.waiting_head = p.head_sha
          AND (p.waiting_rollup = CASE WHEN p.ci_known = 0 THEN 'unknown'
                                       ELSE coalesce(p.ci_state, 'none') END
               OR (p.waiting_rollup = 'none' AND p.ci_state IS NOT NULL
                   AND p.ci_at_ms < p.detail_fetched_at_ms
                   AND p.waiting_at_ms >= p.ci_at_ms)))"
    };
}

/// What the stored checks of the PR row `p` say while its rollup is
/// pending (#876): `running`, `waiting`, or NULL (they do not say). The
/// rule of `checks::Runs::of`, over each check's `checks::outcome`; a
/// test compares the two. Only checks read for the row's head, and no
/// earlier than the row's CI, decide: an older read can say "waits" of a
/// run that runs now. A check's state counts as `Pending` or `Unknown`
/// (it keeps a head from `waiting`) unless it is one `outcome` knows as
/// finished, running or waiting.
macro_rules! runs_of_head {
    () => {
        "CASE WHEN p.ci_known = 1 AND p.ci_state = 'pending' THEN (
           SELECT CASE
             WHEN max(c.kind = 'run' AND c.status IS 'IN_PROGRESS') THEN 'running'
             WHEN count(*) >= d.checks_total
              AND max(c.kind = 'run'
                      AND c.status IN ('QUEUED', 'WAITING', 'PENDING', 'REQUESTED'))
              AND NOT max(NOT coalesce(
                    (c.kind = 'run'
                     AND (c.status IN ('IN_PROGRESS', 'QUEUED', 'WAITING', 'PENDING', 'REQUESTED')
                          OR (c.status = 'COMPLETED'
                              AND c.conclusion IN ('SUCCESS', 'FAILURE', 'TIMED_OUT',
                                                   'STARTUP_FAILURE', 'ACTION_REQUIRED',
                                                   'CANCELLED', 'SKIPPED', 'NEUTRAL',
                                                   'STALE'))))
                    OR (c.kind = 'status' AND c.conclusion IN ('SUCCESS', 'FAILURE', 'ERROR')),
                    0))
             THEN 'waiting' END
           FROM pr_detail_state d JOIN pr_checks c ON c.pr_pk = d.pr_pk
           WHERE d.pr_pk = p.pk AND d.head_oid = p.head_sha
             AND coalesce(d.checks_at_ms, d.fetched_at_ms)
                 >= coalesce(p.ci_at_ms, p.detail_fetched_at_ms))
         END"
    };
}

/// `runs_of_head!` for one PR row, by its `pk` (?1): its query plan is
/// tested (#876).
#[cfg(test)]
pub(super) const RUNS_OF_HEAD_SQL: &str = concat!(
    "SELECT ",
    runs_of_head!(),
    " FROM pull_requests p WHERE p.pk = ?1"
);

/// The columns `linked_ci` reads, of the PR row `p` (which may be absent)
/// and its repo `r`: the CI a linked PR shows comes from them (#714).
macro_rules! linked_ci_columns {
    () => {
        concat!(
            "coalesce(p.ci_at_ms, p.detail_fetched_at_ms), p.ci_state, p.ci_known,
    CASE WHEN p.waiting_head IS p.head_sha THEN p.waiting_count END,
    CASE WHEN ",
            approval_answered!(),
            " THEN 1 ELSE 0 END, p.head_at_ms, ",
            ci_kept!(),
            ",
    p.head_sha, p.waiting_head, p.waiting_rollup, p.waiting_count, p.waiting_at_ms,
    p.updated_at_ms"
        )
    };
}
pub(super) const LINKED_CI: &str = linked_ci_columns!();

/// What the links said of a PR's head (#766): the head commit, and the
/// rollup in the words of `waiting_rollup`.
pub(super) struct Linked {
    head: Option<String>,
    rollup: &'static str,
}

impl Linked {
    /// From the head at column `head`, and the rollup's state and
    /// `known` at `state` and `known`.
    pub(super) fn of(
        row: &Row<'_>,
        head: usize,
        state: usize,
        known: usize,
    ) -> rusqlite::Result<Self> {
        let state: Option<String> = row.get(state)?;
        let state = state.as_deref().and_then(CiState::parse);
        Ok(Self {
            head: row.get(head)?,
            rollup: super::write::rollup_word(state, row.get(known)?),
        })
    }

    pub(super) fn new(head: Option<String>, rollup: Option<Option<CiState>>) -> Self {
        Self {
            head,
            rollup: super::write::rollup_word(rollup.flatten(), rollup.is_some()),
        }
    }
}

/// `LINKED_CI` from column `at` on (#714): the row, when its CI was read
/// at or after `since_ms`: the newer read decides. Else the approval check
/// of the head the links name, when it found the links' rollup (#766),
/// as the row's own view takes it. A check that found no checks and none
/// waiting less than `SETTLES_MS` after the PR's update came perhaps
/// before GitHub made the suites (#713): it answers nothing, since no
/// later check comes for a PR outside the sections. `None`: no row, its
/// CI not read, or read before the links with no check of their head.
pub(super) fn linked_ci(
    row: &Row<'_>,
    at: usize,
    since_ms: i64,
    links: &Linked,
) -> rusqlite::Result<Option<LinkedRow>> {
    let read: Option<i64> = row.get(at)?;
    if read.is_none_or(|read| read < since_ms) {
        let head: Option<String> = row.get(at + 7)?;
        let checked: Option<String> = row.get(at + 8)?;
        let found: Option<String> = row.get(at + 9)?;
        let same = links.head.is_some() && checked == links.head;
        if !same || found.as_deref() != Some(links.rollup) {
            return Ok(None);
        }
        let waiting: Option<i64> = row.get(at + 10)?;
        let checked_at: Option<i64> = row.get(at + 11)?;
        let updated: Option<i64> = row.get(at + 12)?;
        let early =
            matches!((checked_at, updated), (Some(c), Some(u)) if c < u + super::SETTLES_MS);
        if links.rollup == "none" && waiting == Some(0) && early {
            return Ok(None);
        }
        let state = match links.rollup {
            "unknown" | "none" => None,
            s => Some(s.to_owned()),
        };
        return Ok(Some(LinkedRow {
            state,
            known: links.rollup != "unknown",
            waiting,
            answered: true,
            // The row's head time is of its own head.
            head_at_ms: row
                .get::<_, Option<i64>>(at + 5)?
                .filter(|_| head == links.head),
            retention_days: row.get(at + 6)?,
        }));
    }
    Ok(Some(LinkedRow {
        state: row.get(at + 1)?,
        known: row.get(at + 2)?,
        waiting: row.get(at + 3)?,
        answered: row.get(at + 4)?,
        head_at_ms: row.get(at + 5)?,
        retention_days: row.get(at + 6)?,
    }))
}

pub(super) struct LinkedRow {
    state: Option<String>,
    known: bool,
    waiting: Option<i64>,
    answered: bool,
    head_at_ms: Option<i64>,
    retention_days: Option<i64>,
}

impl LinkedRow {
    pub(super) fn into_ci(self) -> Result<crate::ci::HeadCi> {
        let waiting = waiting_count(self.waiting)?;
        Ok(crate::ci::HeadCi {
            state: self
                .state
                .map(|v| CiState::parse(&v).ok_or_else(|| corrupt("CI state", &v)))
                .transpose()?,
            known: self.known,
            waiting,
            waiting_not_known: waiting_not_known(self.answered, waiting),
            head_at_ms: self.head_at_ms,
            retention: retention(self.retention_days)?,
        })
    }
}

fn waiting_count(n: Option<i64>) -> Result<Option<u64>> {
    n.map(|n| u64::try_from(n).map_err(|_| corrupt("waiting count", &n.to_string())))
        .transpose()
}

/// Why the waiting workflows are not known; `None`: they are.
fn waiting_not_known(answered: bool, waiting: Option<u64>) -> Option<crate::ci::Why> {
    match (answered, waiting) {
        (false, _) => Some(crate::ci::Why::NotChecked),
        (true, None) => Some(crate::ci::Why::NotCounted),
        (true, Some(_)) => None,
    }
}

fn retention(days: Option<i64>) -> Result<crate::ci::Retention> {
    use crate::ci::Retention;
    let Some(days) = days else {
        return Ok(Retention::default());
    };
    let n =
        u32::try_from(days.unsigned_abs()).map_err(|_| corrupt("retention", &days.to_string()))?;
    Ok(if days < 0 {
        Retention::at_least(n)
    } else {
        Retention::of(n)
    })
}

/// Give each PR of `prs`' link groups its own stored row's CI (#714).
fn link_rows<'a>(conn: &Connection, prs: impl Iterator<Item = &'a mut PrSummary>) -> Result<()> {
    let mut linked: Vec<(&mut crate::links::LinkingPr, i64)> = prs
        .filter_map(|pr| pr.details.as_mut()?.links.as_mut())
        .flat_map(|(links, read_ms)| {
            let read_ms = *read_ms;
            links
                .issues
                .iter_mut()
                .filter(|i| i.is_group())
                .flat_map(move |i| i.prs.iter_mut().map(move |p| (p, read_ms)))
        })
        .collect();
    if linked.is_empty() {
        return Ok(());
    }
    let keys: Vec<(&str, i64, Option<&str>, Option<&str>)> = linked
        .iter()
        .map(|(p, read)| {
            let rollup = p.ci.map(|c| c.map(CiState::as_str).unwrap_or("none"));
            (p.node_id.as_str(), *read, p.head_oid.as_deref(), rollup)
        })
        .collect();
    let keys = serde_json::to_string(&keys).expect("strings and integers serialize");
    let rows: Vec<(usize, Option<LinkedRow>)> = conn
        .prepare_cached(concat!(
            "SELECT j.key, j.value ->> 1, j.value ->> 2, j.value ->> 3, ",
            linked_ci_columns!(),
            " FROM json_each(?1) j
             CROSS JOIN pull_requests p ON p.node_id = j.value ->> 0
             JOIN repos r ON r.repo_db_id = p.repo_db_id"
        ))
        .and_then(|mut s| {
            s.query_map([keys], |r| {
                let rollup: Option<String> = r.get(3)?;
                let rollup = rollup.map(|w| CiState::parse(&w));
                let links = Linked::new(r.get(2)?, rollup);
                Ok((
                    r.get::<_, i64>(0)? as usize,
                    linked_ci(r, 4, r.get(1)?, &links)?,
                ))
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read linked PRs' CI", e))?;
    for (at, row) in rows {
        linked[at].0.row = row.map(LinkedRow::into_ci).transpose()?;
    }
    Ok(())
}

/// A PR row as the reads take it. `$body` is the PR's body from
/// `pr_bodies` (no row: empty), or `NULL` for a read that drops the
/// body: a list of agent PRs holds megabytes of it.
macro_rules! pr_columns {
    ($body:literal) => {
        concat!(
            "p.repo_db_id, p.number, r.full_name, p.title, p.author_login,
    p.author_kind, p.state, p.is_draft, p.labels_json, p.comments_count,
    p.created_at_ms, p.updated_at_ms, p.fetched_at_ms, p.review_decision, p.ci_state,
    p.head_sha, p.detail_fetched_at_ms, ",
            $body,
            ", p.my_review_known, p.my_review_oid,
    p.my_review_at_ms, p.base_ref, p.ci_known, coalesce(p.ci_at_ms, p.detail_fetched_at_ms),
    p.head_at_ms, ",
            ci_kept!(),
            ", p.review_known,
    CASE WHEN p.waiting_head IS p.head_sha THEN p.waiting_count END,
    p.stack_known, p.stack_number, p.stack_size, p.stack_position, p.stack_base,
    p.read_by_viewer, p.approvals, p.changes_requested,
    CASE WHEN p.size_head = p.head_sha THEN p.additions END,
    CASE WHEN p.size_head = p.head_sha THEN p.deletions END,
    CASE WHEN p.size_head = p.head_sha THEN p.changed_files END,
    CASE WHEN p.mergeable_head = p.head_sha THEN p.mergeable END,
    CASE WHEN p.mergeable_head = p.head_sha THEN p.mergeable_at_ms END,
    (SELECT json_array(l.areas_json, l.listed, l.total, l.fetched_at_ms) FROM pr_file_lists l
      WHERE l.pr_pk = p.pk AND l.head_oid = p.head_sha AND l.base_ref = p.base_ref),
    p.head_ref, p.bot_approvals, p.bot_changes_requested,
    CASE WHEN p.asked_updated_ms = p.updated_at_ms THEN p.asked_at_ms END,
    (SELECT json_array(s.commits, s.forced, s.forced_more, s.review_state, s.dismissed_from,
                       s.dismissed_by_push) FROM review_since s
      WHERE s.pr_pk = p.pk AND s.head_oid = p.head_sha AND s.review_oid = p.my_review_oid
        AND s.updated_ms = p.updated_at_ms),
    (SELECT json_array(l.read_ms, json(l.links_json)) FROM issue_links l
      WHERE l.pr_pk = p.pk AND l.updated_ms = p.updated_at_ms),
    CASE WHEN ",
            approval_answered!(),
            " THEN 1 ELSE 0 END, ",
            runs_of_head!(),
            ",
    CASE WHEN p.auto_merge_head = p.head_sha THEN p.auto_merge END,
    CASE WHEN p.auto_merge_head = p.head_sha THEN p.auto_merge_enabled_ms END,
    CASE WHEN p.auto_merge_head = p.head_sha THEN p.auto_merge_at_ms END,
    p.labels_whole, p.author_association"
        )
    };
}
const COLUMNS: &str =
    pr_columns!("coalesce((SELECT b.body FROM pr_bodies b WHERE b.pr_pk = p.pk), '')");
/// `COLUMNS` without the body (always `NULL`), for reads that drop it.
const LIST_COLUMNS: &str = pr_columns!("NULL");
/// How many columns `COLUMNS` and `LIST_COLUMNS` hold: a read's extra
/// column comes next.
const COLUMN_COUNT: usize = 55;

pub(super) fn section(
    conn: &Connection,
    host: &Host,
    section_key: &str,
    limit: usize,
) -> Result<SectionView> {
    // One read transaction: the status and the rows are one sync's, even
    // while another process writes (NEX-107).
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let (sync, prs) = section_rows(&tx, host, section_key, limit)?;
    let view = SectionView {
        key: section_key.to_owned(),
        sync,
        prs,
    };
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(view)
}

/// Each section's size (NEX-405), in the order of `keys`: its status and
/// its first `limit` rows per repo, author and labels, in the list's
/// order, so a tab counts what the list shows when it opens. One read
/// transaction.
pub(super) fn section_sizes(
    conn: &Connection,
    keys: &[String],
    limit: usize,
) -> Result<Vec<SectionSize>> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut out = Vec::with_capacity(keys.len());
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT r.full_name, s.author, s.kind, s.labels, count(*) FROM (
                   SELECT p.repo_db_id AS repo, p.author_login AS author,
                          p.author_kind AS kind, p.labels_json AS labels
                   FROM section_members m
                   JOIN pull_requests p ON p.pk = m.pr_pk
                   WHERE m.section_key = ?1
                   ORDER BY p.updated_at_ms DESC, p.pk DESC
                   LIMIT ?2
                 ) s
                 JOIN repos r ON r.repo_db_id = s.repo
                 GROUP BY s.repo, s.author, s.kind, s.labels
                 ORDER BY r.full_name, s.author, s.kind, s.labels",
            )
            .map_err(|e| Error::cache("prepare section sizes", e))?;
        for key in keys {
            let sync = sync_status(&tx, key)?;
            let rows_of = rows_of(&mut stmt, params![key, limit])?;
            out.push(SectionSize {
                key: key.clone(),
                sync,
                rows_of,
            });
        }
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(out)
}

/// A size's rows from a statement of repo, author, kind, labels (as
/// stored) and count.
pub(super) fn rows_of<P: rusqlite::Params>(
    stmt: &mut rusqlite::Statement<'_>,
    values: P,
) -> Result<Vec<crate::scope::RowsOf>> {
    stmt.query_map(values, |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })
    .map_err(|e| Error::cache("read sizes", e))?
    .map(|row| {
        let (repo, author, kind, labels, n) = row.map_err(|e| Error::cache("read a size", e))?;
        Ok(crate::scope::RowsOf {
            repo,
            author,
            kind: stored_kind(kind.as_deref())?,
            labels: (parse_labels(&labels)?.into_iter())
                .map(|l| l.name)
                .collect(),
            n: usize::try_from(n).map_err(|_| corrupt("a size", &n.to_string()))?,
        })
    })
    .collect()
}

/// What a people term asks of a landed commit `c` (NEX-320): the author
/// as `LandedRow::author` reads it (its PR's when the landed sync read
/// the PR or the PR is stored, else the commit's) and its kind (only a
/// PR's author has one), and who landed it.
const LANDED_AUTHOR: &str = "(CASE
    WHEN c.pr_number IS NULL THEN c.author_login
    WHEN c.pr_title IS NOT NULL THEN c.pr_author
    ELSE coalesce((SELECT coalesce(q.author_login, '') FROM pull_requests q
                   WHERE q.repo_db_id = c.repo_db_id AND q.number = c.pr_number),
                  c.author_login) END)";
const LANDED_KIND: &str = "(CASE
    WHEN c.pr_number IS NULL THEN NULL
    WHEN c.pr_title IS NOT NULL THEN c.pr_author_kind
    ELSE (SELECT q.author_kind FROM pull_requests q
          WHERE q.repo_db_id = c.repo_db_id AND q.number = c.pr_number) END)";

/// Where a statement's rows hold each person a scope can ask for.
struct PeopleColumns<'a> {
    author: &'a str,
    actor: &'a str,
    kind: &'a str,
}

const EVENT_PEOPLE: PeopleColumns<'static> = PeopleColumns {
    author: "NULL",
    actor: "e.actor_login",
    kind: "e.actor_kind",
};
const LANDED_PEOPLE: PeopleColumns<'static> = PeopleColumns {
    author: LANDED_AUTHOR,
    actor: "e.actor_login",
    kind: LANDED_KIND,
};
const PR_PEOPLE: PeopleColumns<'static> = PeopleColumns {
    author: "p.author_login",
    actor: "NULL",
    kind: "p.author_kind",
};

/// The people terms of the TUI's scope that apply in a view (NEX-320), as
/// one SQL condition that is never NULL: `Scope::holds_who`, where the
/// counts are. Each value goes into `args`, as parameter `base` and on.
/// `None`: no term decides there. Search asks it of each matched row,
/// and Activity and Landed with few login terms; with more, they decide
/// once per person (`people_in`, #757). A test holds the two rules equal.
fn people_sql(
    scope: Option<&crate::scope::Scope>,
    people: crate::scope::People,
    columns: &PeopleColumns<'_>,
    base: usize,
    args: &mut Vec<String>,
) -> Option<String> {
    use crate::scope::{Match, Person};
    let mut all = Vec::new();
    for group in scope?.people(people) {
        let column = match group.person {
            Person::Author => columns.author,
            Person::Actor => columns.actor,
            Person::Kind => columns.kind,
        };
        let mut any = |list: &[Match<'_>]| {
            let each: Vec<String> = list
                .iter()
                .map(|m| {
                    let i = base + args.len();
                    args.push(m.text.to_owned());
                    // SQLite's lower() folds ASCII only, as logins are.
                    match (group.person, m.case_sensitive) {
                        (Person::Kind, _) => format!("{column} = ?{i}"),
                        (_, true) => format!("instr({column}, ?{i}) > 0"),
                        (_, false) => format!("instr(lower({column}), ?{i}) > 0"),
                    }
                })
                .collect();
            each.join(" OR ")
        };
        if !group.shows.is_empty() {
            all.push(format!("coalesce({}, 0)", any(&group.shows)));
        }
        if !group.hides.is_empty() {
            all.push(format!("NOT coalesce({}, 0)", any(&group.hides)));
        }
    }
    (!all.is_empty()).then(|| format!("({})", all.join(" AND ")))
}

/// Who a row of a view is, as one text: the JSON list of the fields in
/// `fields` (author, actor, kind; `null` when not known). SQLite writes
/// it, in the read of the people and in the statements, so the two
/// match.
fn who_key(columns: &PeopleColumns<'_>, fields: [bool; 3]) -> String {
    let all = [columns.author, columns.actor, columns.kind];
    let used: Vec<&str> = (all.iter().zip(fields))
        .filter_map(|(c, used)| used.then_some(*c))
        .collect();
    format!("json_array({})", used.join(", "))
}

/// A read of the people a view's statements can see, by the fields the
/// terms ask: `feed_who_sql`, `landed_who_sql`.
type WhoRead = fn([bool; 3]) -> String;

/// The people terms of the TUI's scope that apply in a view (NEX-320), as
/// a condition that is never NULL from parameter `n` on, and its values.
/// "1" and no values: no term decides there, or every row passes.
///
/// With fewer than `list_from` login terms, each row asks each term in
/// SQL (`people_sql`). With more, that costs about 1 ms per term for
/// 10,000 rows (#757), so the rule decides once per person the rows
/// name: `read` (given the fields the terms ask) lists the `who_key` of
/// every row a statement of the view can see, with `values`;
/// `Scope::holds_who` decides each in Rust; and the condition holds for
/// the keys that pass, a JSON list in parameter `n`. The read costs
/// about as much as one count of the rows, so few terms do not gain.
/// One text, not a row value: SQLite looks a row value up in a list
/// slowly outside WHERE (48 ms for 10,000 rows, not 3), and the counts
/// ask it in a column.
fn people_in(
    tx: &Connection,
    scope: Option<&crate::scope::Scope>,
    (people, columns): (crate::scope::People, &PeopleColumns<'_>),
    (read, values): (WhoRead, &[rusqlite::types::Value]),
    (n, list_from): (usize, usize),
) -> Result<(String, Vec<String>)> {
    use crate::scope::Person;
    let all = || ("1".to_owned(), Vec::new());
    let Some(scope) = scope else {
        return Ok(all());
    };
    let (mut fields, mut logins) = ([false; 3], 0);
    for group in scope.people(people) {
        let i = match group.person {
            Person::Author => 0,
            Person::Actor => 1,
            Person::Kind => 2,
        };
        fields[i] = true;
        if group.person != Person::Kind {
            logins += group.shows.len() + group.hides.len();
        }
    }
    if logins < list_from {
        let mut args = Vec::new();
        let sql = people_sql(Some(scope), people, columns, n, &mut args);
        return Ok(sql.map_or_else(all, |sql| (sql, args)));
    }
    let fail = |e| Error::cache("read the people", e);
    let mut stmt = tx.prepare_cached(&read(fields)).map_err(fail)?;
    let keys: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(values), |r| r.get(0))
        .map_err(fail)?
        .collect::<rusqlite::Result<_>>()
        .map_err(fail)?;
    let mut pass = Vec::new();
    for key in &keys {
        let found: Vec<Option<String>> =
            serde_json::from_str(key).map_err(|_| corrupt("a person", key))?;
        let mut found = found.into_iter();
        let mut next = |used: bool| if used { found.next().flatten() } else { None };
        let (author, actor, kind) = (next(fields[0]), next(fields[1]), next(fields[2]));
        let who = crate::scope::Who {
            author: author.as_deref(),
            actor: actor.as_deref(),
            kind: stored_kind(kind.as_deref())?,
            // No view that reads here has labels (`People::label`).
            labels: crate::scope::Labels::NONE,
        };
        if scope.holds_who(people, who) {
            pass.push(key);
        }
    }
    if pass.len() == keys.len() {
        return Ok(all());
    }
    let list = serde_json::to_string(&pass).map_err(|e| Error::Internal(e.to_string()))?;
    let key = who_key(columns, fields);
    Ok((
        format!("({key} IN (SELECT value FROM json_each(?{n})))"),
        vec![list],
    ))
}

/// The synced repos of a world, for `ci::branches`.
struct BranchRows {
    /// Each repo's newest landings in reach.
    repos: Vec<Vec<crate::landed::LandedRow>>,
    /// Each repo's last successful sync, in the same order.
    synced: Vec<Option<i64>>,
    /// Whether a repo never synced.
    never: bool,
    /// The stalest sync.
    oldest: Option<i64>,
    /// Repos whose last landed sync failed, and repos never synced (no
    /// sync row), as the landed feed counts them (NEX-406).
    failing: usize,
    unsynced: usize,
    /// Each repo's name, the tip time a quiet landed sync stored, and
    /// when it read it (#908), in the same order. `None`: none stored,
    /// or the last sync failed.
    tips: Vec<Option<StoredTip>>,
}

/// A quiet repo's tip as a landed sync stored it (#908): the repo's
/// name, the tip's commit time and when the sync read it.
type StoredTip = (String, i64, i64);

/// Each synced repo of `world`. `facts`: what the read transaction
/// read before (NEX-378).
fn branch_rows(
    tx: &Connection,
    world: &[u64],
    now_ms: i64,
    facts: &mut RowFacts,
) -> Result<BranchRows> {
    let from = now_ms - crate::landed::REACH.as_millis() as i64;
    let (mut out, in_sync) = branch_state(tx, world)?;
    for repo in &in_sync {
        let mut read = |limit: usize| {
            landed_rows(
                tx,
                "WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2",
                "LIMIT ?3",
                params![repo, from, limit as i64],
                facts,
                Streaks::Branch { now_ms },
            )
        };
        let mut rows = read(crate::ci::BRANCH_ROWS)?;
        if crate::ci::read_deeper(&rows, now_ms) {
            rows = read(crate::ci::BRANCH_ROWS_DEEP)?;
        }
        out.repos.push(rows);
    }
    Ok(out)
}

/// The landed sync state of each repo of `world`, without rows, and the
/// repos that have a landed sync row, in `world`'s order.
fn branch_state(tx: &Connection, world: &[u64]) -> Result<(BranchRows, Vec<i64>)> {
    let mut in_sync = Vec::new();
    let mut synced = Vec::new();
    let mut tips = Vec::new();
    let mut never = false;
    let mut oldest: Option<i64> = None;
    let (mut failing, mut unsynced) = (0, 0);
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT s.last_success_ms, s.last_error IS NOT NULL, s.tip_at_ms,
                   s.tip_read_ms, r.full_name
                 FROM landed_sync s JOIN repos r ON r.repo_db_id = s.repo_db_id
                 WHERE s.repo_db_id = ?1",
            )
            .map_err(|e| Error::cache("prepare landed state", e))?;
        type State = (Option<i64>, bool, Option<i64>, Option<i64>, String);
        for id in world {
            let repo = to_i64(*id, "repo ID")?;
            let state: Option<State> = stmt
                .query_row([repo], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .optional()
                .map_err(|e| Error::cache("read landed state", e))?;
            match &state {
                Some((_, true, ..)) => failing += 1,
                Some((Some(_), false, ..)) => {}
                // A new repo's landings alone are no sync (#1009).
                Some((None, false, ..)) | None => unsynced += 1,
            }
            let Some((at, failed, tip_at, tip_read, name)) = state else {
                never = true;
                continue;
            };
            in_sync.push(repo);
            synced.push(at);
            // A failed last sync may not have mapped a new push: its
            // stored tip time is no reason any more.
            let tip = tip_at.zip(tip_read).filter(|_| !failed);
            tips.push(tip.map(|(t, read)| (name, t, read)));
            match at {
                Some(at) => oldest = Some(oldest.map_or(at, |o| o.min(at))),
                None => never = true,
            }
        }
    }
    Ok((
        BranchRows {
            repos: Vec::with_capacity(in_sync.len()),
            synced,
            never,
            oldest,
            failing,
            unsynced,
            tips,
        },
        in_sync,
    ))
}

/// The `:ci` board (NEX-31, NEX-162): my open PRs from `:next`'s author
/// search, with their stored details, and the default branches of
/// `world` from their newest landed commits. One read transaction, so
/// every part is one moment's. `scope`: the TUI's; my PRs it leaves out
/// are only counted (NEX-321).
pub(super) fn ci_board(
    conn: &Connection,
    host: &Host,
    world: &[u64],
    scope: Option<&crate::scope::Scope>,
    limit: usize,
    now_ms: i64,
) -> Result<crate::ci::CiBoard> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let key = crate::next::Source::Mine.section().key;
    let (mine_sync, mut prs) = section_rows(&tx, host, &key, limit)?;
    let all = prs.len();
    if let Some(scope) = scope {
        prs.retain(|p| scope.holds_pr(p));
    }
    let mine_total = prs.len();
    let mut details = std::collections::HashMap::new();
    for pr in &prs {
        if let Some(d) = get_pr_in(&tx, host, &pr.id, now_ms)?.and_then(|v| v.detail) {
            details.insert(pr.id.clone(), d);
        }
    }
    let (mine, mine_unknown, queue) = crate::ci::mine(prs, &details, now_ms);
    let BranchRows {
        repos,
        synced,
        never,
        oldest,
        failing,
        unsynced,
        tips,
    } = branch_rows(&tx, world, now_ms, &mut RowFacts::default())?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    let branches = repos.len();
    // #908: no landing in reach, and a quiet sync read the tip's time
    // lately: an older read may tell a renamed or moved branch.
    let shown_from = now_ms - crate::landed::TIP_SHOWN.as_millis() as i64;
    let quiet = repos
        .iter()
        .zip(tips)
        .filter(|(rows, _)| rows.is_empty())
        .filter_map(|(_, tip)| tip)
        .filter(|(_, _, read)| *read >= shown_from)
        .map(|(repo, tip_at_ms, _)| crate::ci::QuietBranch { repo, tip_at_ms })
        .collect();
    let branch_synced_at_ms = repos
        .iter()
        .zip(synced)
        .filter_map(|(rows, at)| Some((rows.first()?.repo.clone(), at)))
        .collect();
    let (red, retried, branches_unknown) = crate::ci::branches(repos, now_ms);
    Ok(crate::ci::CiBoard {
        outside: 0,
        mine_outside: all - mine_total,
        mine,
        mine_sync,
        mine_total,
        mine_unknown,
        red,
        retried,
        branches,
        branches_unknown,
        quiet,
        landed_synced_at_ms: if never { None } else { oldest },
        branch_synced_at_ms,
        failing_repos: failing,
        unsynced_repos: unsynced,
        queue,
    })
}

/// The default branches of `world` now: those red (NEX-292), red the
/// longest first, as `ci_board`'s `red`, from the same rows by the same
/// rule, without the board's other parts, each with its own repo's last
/// sync; and what each says (#662). A branch with no settled CI is left
/// out.
pub(super) fn mains(conn: &Connection, world: &[u64], now_ms: i64) -> Result<crate::ci::AllMains> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let BranchRows { repos, synced, .. } =
        branch_rows(&tx, world, now_ms, &mut RowFacts::default())?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    let synced_at: std::collections::HashMap<String, Option<i64>> = repos
        .iter()
        .zip(synced)
        .filter_map(|(rows, at)| Some((rows.first()?.repo.clone(), at)))
        .collect();
    let states = crate::ci::main_states(&repos, now_ms);
    let ids = repos
        .iter()
        .filter_map(|rows| rows.first())
        .map(|r| (r.repo.clone(), r.repo_db_id))
        .collect();
    let (red, _, _) = crate::ci::branches(repos, now_ms);
    let red = red
        .iter()
        .map(|b| {
            let at = synced_at.get(&b.tip.repo).copied().flatten();
            (b.tip.repo_db_id, crate::ci::RedMain::of(b, at))
        })
        .collect();
    Ok(crate::ci::AllMains { red, states, ids })
}

/// What the sync schedule needs from `sync_state`, shared by processes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScheduleState {
    pub last_attempt_at_ms: Option<i64>,
    /// No automatic sync before this time: a process claimed the slot.
    pub next_due_at_ms: Option<i64>,
    /// No sync at all before this time: backoff or the host's rate limit.
    pub next_allowed_at_ms: Option<i64>,
    /// When the last good sync started.
    pub last_synced_at_ms: Option<i64>,
}

pub(super) fn schedule_state(conn: &Connection, section_key: &str) -> Result<ScheduleState> {
    // Read the section and account hold from one snapshot. A section
    // need not have a row yet; its first request still shares the limit.
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin schedule read", e))?;
    let mut state = tx
        .query_row(
            "SELECT last_attempt_at_ms, next_due_at_ms, next_allowed_at_ms, last_synced_at_ms
         FROM sync_state WHERE scope = ?1",
            [super::write::section_scope(section_key)],
            |r| {
                Ok(ScheduleState {
                    last_attempt_at_ms: r.get(0)?,
                    next_due_at_ms: r.get(1)?,
                    next_allowed_at_ms: r.get(2)?,
                    last_synced_at_ms: r.get(3)?,
                })
            },
        )
        .optional()
        .map(Option::unwrap_or_default)
        .map_err(|e| Error::cache("read sync schedule", e))?;
    state.next_allowed_at_ms = match (state.next_allowed_at_ms, world_hold(&tx)?) {
        (Some(ours), Some(account)) => Some(ours.max(account)),
        (ours, account) => ours.or(account),
    };
    tx.commit()
        .map_err(|e| Error::cache("end schedule read", e))?;
    Ok(state)
}

/// The latest stored wait that holds the world sync (NEX-183): its own
/// rate limit, or a section's. The landed step reads GraphQL, the bucket
/// of the section search. A section's wait after another failure is a
/// backoff, not a limit (`session::rate_hold`).
/// The `[changes] repos` GitHub did not find, with when gic looked
/// (NEX-312), by name. A name that finds a stored repo now (`repo_id`:
/// another read stored it since) is left out: its row is old news until
/// the next world sync removes it.
pub(super) fn config_not_found(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut stmt = conn
        .prepare("SELECT full_name, checked_at_ms FROM config_repos_not_found ORDER BY full_name")
        .map_err(|e| Error::cache("read the config repos not found", e))?;
    let rows: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read the config repos not found", e))?;
    let mut out = Vec::with_capacity(rows.len());
    for (name, at) in rows {
        if repo_id(conn, &name)?.is_none() {
            out.push((name, at));
        }
    }
    Ok(out)
}

pub(super) fn world_hold(conn: &Connection) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT max(next_allowed_at_ms) FROM sync_state
         WHERE scope = 'events'
            OR ((scope LIKE 'section:%' OR scope LIKE 'issues:%')
                AND coalesce(last_error_code, ?1) = ?1)",
        [crate::ErrorCode::RateLimited.as_str()],
        |r| r.get(0),
    )
    .map_err(|e| Error::cache("read the event sync's wait", e))
}

pub(super) fn sync_status(conn: &Connection, section_key: &str) -> Result<Option<SyncStatus>> {
    sync_status_of(conn, &super::write::section_scope(section_key))
}

/// The sync status of any `sync_state` scope: a section's, or an issue
/// tab's (`issues:<key>`, NEX-421).
pub(super) fn sync_status_of(conn: &Connection, scope: &str) -> Result<Option<SyncStatus>> {
    let row = conn
        .query_row(
            "SELECT last_attempt_at_ms, last_synced_at_ms, last_complete, last_total,
                    last_error_code, last_error, next_allowed_at_ms,
                    hidden_count, hidden_why, hidden_hint, last_synced_end_ms, waiting_error,
                    last_read_all, asks_error, since_error, links_error
             FROM sync_state WHERE scope = ?1",
            [scope],
            |r| {
                Ok((
                    (
                        r.get::<_, Option<i64>>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<bool>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                    ),
                    (
                        r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, Option<i64>>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, Option<bool>>(12)?,
                        r.get::<_, Option<String>>(13)?,
                    ),
                    (
                        r.get::<_, Option<String>>(14)?,
                        r.get::<_, Option<String>>(15)?,
                    ),
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read section state", e))?;
    let Some((
        (attempt, synced, complete, total, code, message, next_allowed),
        (hidden_count, hidden_why, hidden_hint, synced_end, waiting_error, read_all, asks_error),
        (since_error, links_error),
    )) = row
    else {
        return Ok(None);
    };
    let hidden = match (hidden_count, hidden_why, hidden_hint) {
        (Some(n), Some(why), Some(hint)) => Some(crate::provider::Hidden {
            count: u64::try_from(n).map_err(|_| corrupt("hidden count", &n.to_string()))?,
            why,
            hint,
        }),
        _ => None,
    };
    let attempt = match (attempt, synced, &code) {
        (Some(a), _, _) => a,
        // Only a sync claim so far (`claim_sync`): never attempted.
        (None, None, None) => return Ok(None),
        _ => return Err(corrupt("section state", "no attempt time")),
    };
    // A walk that stopped after some pages (review of #799) left rows the
    // stored sync did not see, under that sync's time and total: the rows
    // are no longer one whole read.
    let (complete, read_all) = match synced {
        Some(at) if complete == Some(true) || read_all == Some(true) => {
            if grown_since(conn, scope, at)? {
                (complete.map(|_| false), read_all.map(|_| false))
            } else {
                (complete, read_all)
            }
        }
        _ => (complete, read_all),
    };
    Ok(Some(SyncStatus {
        last_attempt_at_ms: attempt,
        last_synced_at_ms: synced,
        last_synced_end_ms: synced_end,
        complete,
        read_all,
        total: total
            .map(|t| u64::try_from(t).map_err(|_| corrupt("section total", &t.to_string())))
            .transpose()?,
        last_error: match (code, message) {
            (Some(code), Some(message)) => Some(SyncError { code, message }),
            (None, None) => None,
            _ => return Err(corrupt("section error", "code without message")),
        },
        next_allowed_at_ms: next_allowed,
        hidden,
        waiting_error,
        asks_error,
        since_error,
        links_error,
    }))
}

/// Whether a list holds a row that came after its stored sync at
/// `synced_ms`: a page of a later walk that did not end.
fn grown_since(conn: &Connection, scope: &str, synced_ms: i64) -> Result<bool> {
    let (sql, key) = if let Some(key) = scope.strip_prefix("section:") {
        (
            "SELECT EXISTS (SELECT 1 FROM section_members
                            WHERE section_key = ?1 AND first_seen_ms > ?2)",
            key,
        )
    } else if let Some(key) = scope.strip_prefix("issues:") {
        (
            "SELECT EXISTS (SELECT 1 FROM issue_members
                            WHERE tab_key = ?1 AND first_seen_ms > ?2)",
            key,
        )
    } else {
        return Ok(false);
    };
    conn.prepare_cached(sql)
        .and_then(|mut s| s.query_row(rusqlite::params![key, synced_ms], |r| r.get(0)))
        .map_err(|e| Error::cache("read a list's new rows", e))
}

/// A section's sync status and rows.
fn section_rows(
    conn: &Connection,
    host: &Host,
    section_key: &str,
    limit: usize,
) -> Result<(Option<SyncStatus>, Vec<PrSummary>)> {
    let sync = sync_status(conn, section_key)?;
    let prs = list_section(conn, host, section_key, limit)?;
    Ok((sync, prs))
}

fn list_section(
    conn: &Connection,
    host: &Host,
    section_key: &str,
    limit: usize,
) -> Result<Vec<PrSummary>> {
    // `pk` breaks ties so the order is the same on every read.
    let sql = format!(
        "SELECT {LIST_COLUMNS}, m.last_seen_ms FROM section_members m
         JOIN pull_requests p ON p.pk = m.pr_pk
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE m.section_key = ?1
         ORDER BY p.updated_at_ms DESC, p.pk DESC
         LIMIT ?2"
    );
    let mut stmt = conn
        .prepare_cached(&sql)
        .map_err(|e| Error::cache("prepare section list", e))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map(params![section_key, limit], |row| {
            Ok((raw(row), row.get::<_, i64>(COLUMN_COUNT)?))
        })
        .map_err(|e| Error::cache("read section", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (raw, seen) = row.map_err(|e| Error::cache("read section row", e))?;
        let mut pr = raw?.into_summary(host)?;
        pr.seen_ms = Some(seen);
        out.push(pr);
    }
    Ok(out)
}

/// Local search (NEX-32): the PRs whose title, body or review comments
/// hold every term of `input`, and the landed commits whose headline
/// does; best first, at most `limit` of each, with the totals. One read
/// transaction. See `crate::search` for how terms match.
///
/// Under `scope` (NEX-325), only rows of the repos and people it holds,
/// and how many matches it hides; a search that names a full repo
/// outside it asks for that repo, and the scope does not apply.
pub(super) fn search(
    conn: &Connection,
    host: &Host,
    input: &str,
    limit: usize,
    now_ms: i64,
    scope: Option<&crate::scope::Scope>,
) -> Result<crate::search::Found> {
    use crate::search::{Found, Query};
    let query = Query::parse(input, now_ms).map_err(Error::Usage)?;
    if query.is_empty() {
        return Ok(Found::default());
    }
    let scope = scope.filter(|s| !s.asks_outside(query.full_repos()));
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let held = scope.map(|s| held_repos(&tx, s)).transpose()?;
    let held = held.as_deref().zip(scope);
    let (hits, total, outside) = search_prs(&tx, host, &query, limit, held)?;
    let (commits, commits_total, commits_outside) = search_commits(&tx, &query, limit, held)?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Found {
        hits,
        total,
        commits,
        commits_total,
        outside,
        commits_outside,
        age: Default::default(),
    })
}

/// How old what a search reads is: `sections` and the landings of `world`,
/// by the CI board's rule.
pub(super) fn search_age(
    conn: &Connection,
    sections: &[String],
    world: &[u64],
) -> Result<crate::search::Age> {
    let mut oldest = Vec::new();
    for key in sections {
        oldest.extend(sync_status(conn, key)?.and_then(|s| s.last_synced_at_ms));
    }
    let synced = oldest.len();
    let (landed, _) = branch_state(conn, world)?;
    let read = landed.synced.iter().flatten().count();
    oldest.extend(landed.oldest);
    Ok(crate::search::Age {
        oldest_ms: oldest.into_iter().min(),
        sections: sections.len(),
        synced,
        repos: world.len(),
        unread: world.len() - read,
        failing: landed.failing,
    })
}

/// The stored repos `scope` holds, as a JSON list of their IDs for
/// `json_each`. The scope matches names, so it is applied here, not in
/// SQL; a cache holds hundreds of repos, not more.
fn held_repos(tx: &Connection, scope: &crate::scope::Scope) -> Result<String> {
    let fail = |e| Error::cache("read repos", e);
    let mut stmt = tx
        .prepare("SELECT repo_db_id, full_name FROM repos")
        .map_err(fail)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(fail)?;
    let mut held = Vec::new();
    for row in rows {
        let (id, name) = row.map_err(fail)?;
        if scope.holds(&name) {
            held.push(id.to_string());
        }
    }
    Ok(format!("[{}]", held.join(",")))
}

/// Whether a matched row is in the scope: its repo `r`, an SQL condition
/// over the held repos' JSON list, and its people (NEX-320). The values
/// go into `args`; always without a scope.
fn inside_sql(
    held: Option<(&str, &crate::scope::Scope)>,
    columns: &PeopleColumns<'_>,
    args: &mut Vec<String>,
) -> String {
    let Some((held, scope)) = held else {
        return "1".to_owned();
    };
    args.push(held.to_owned());
    let repo = format!(
        "(r.repo_db_id IN (SELECT value FROM json_each(?{})))",
        args.len()
    );
    let people = crate::scope::People::SEARCH;
    match people_sql(Some(scope), people, columns, 1, args) {
        Some(people) => format!("({repo} AND {people})"),
        None => repo,
    }
}

/// Whether a matched PR `p` passes the scope's label terms (NEX-320), as a
/// condition that is never NULL; its value goes into `args`. "1": no label
/// term, or every match passes.
///
/// Decided in Rust, by `Scope::holds_labels` as in the lists, and once per
/// label list, as `people_in` decides people (#757). In SQL each label of
/// the scope cost about 30 ms for 10,000 matches (review of #990), and
/// `lower()` folds ASCII only. `matched` reads the key and the label list
/// of every match, with the values in `args` so far. The condition names
/// the keys that fail, not their lists: a list is behind the body in its
/// row, and the statement then need not read it again.
fn labels_in(
    tx: &Connection,
    scope: Option<&crate::scope::Scope>,
    matched: &str,
    args: &mut Vec<String>,
) -> Result<String> {
    use crate::scope::Labels;
    let Some(scope) = scope.filter(|s| s.has_labels()) else {
        return Ok("1".to_owned());
    };
    let fail = |e| Error::cache("read the labels of the matches", e);
    let mut fails: Vec<i64> = Vec::new();
    let mut decided: std::collections::HashMap<String, bool> = Default::default();
    {
        let mut stmt = tx.prepare(matched).map_err(fail)?;
        let mut rows = stmt
            .query(rusqlite::params_from_iter(args.iter()))
            .map_err(fail)?;
        while let Some(row) = rows.next().map_err(fail)? {
            let list: String = row.get(1).map_err(fail)?;
            let holds = match decided.get(&list) {
                Some(holds) => *holds,
                None => {
                    let holds = scope.holds_labels(Labels::Stored(&parse_labels(&list)?));
                    decided.insert(list, holds);
                    holds
                }
            };
            if !holds {
                fails.push(row.get(0).map_err(fail)?);
            }
        }
    }
    if fails.is_empty() {
        return Ok("1".to_owned());
    }
    args.push(serde_json::to_string(&fails).map_err(|e| Error::Internal(e.to_string()))?);
    Ok(format!(
        "(p.pk NOT IN (SELECT value FROM json_each(?{})))",
        args.len()
    ))
}

/// For each term, the keys of the rows that hold it in one of `sources`;
/// the keys that hold every term. A source is an index and the query
/// that names a key for its matches, with `{i}` for the index and `{p}`
/// for the term's parameter. The terms' parameters go into `args`.
fn every_term(
    terms: &[crate::search::Term],
    args: &mut Vec<String>,
    sources: &[(&str, bool, &str)],
) -> String {
    let mut sets = Vec::new();
    for t in terms {
        let mut words = None;
        let mut trigram = None;
        if let Some(w) = &t.words {
            args.push(w.clone());
            words = Some(args.len());
        }
        if let Some(g) = &t.trigram {
            args.push(g.clone());
            trigram = Some(args.len());
        }
        let either: Vec<String> = sources
            .iter()
            .filter_map(|(index, is_words, query)| {
                let p = if *is_words { words } else { trigram }?;
                Some(query.replace("{i}", index).replace("{p}", &p.to_string()))
            })
            .collect();
        sets.push(format!("SELECT k FROM ({})", either.join(" UNION ")));
    }
    sets.join(" INTERSECT ")
}

/// What a search's qualifiers ask of a PR (`p`, its repo `r`) or a
/// landed commit (`c`, its landing event `e`, its repo `r`), as one SQL
/// condition (NEX-159). Text goes into `args`; numbers are our own
/// parsed integers. A value the cache does not know is SQL `NULL`, so it
/// passes neither a qualifier nor its negation (`NOT NULL` is `NULL`).
fn qualifiers_sql(query: &crate::search::Query, commit: bool, args: &mut Vec<String>) -> String {
    use crate::search::{Needle, Test};
    let text = |column: &str, needles: &[Needle], args: &mut Vec<String>| {
        let any: Vec<String> = needles
            .iter()
            .map(|n| {
                args.push(n.text.clone());
                // SQLite's lower() folds ASCII only, as logins and repo
                // names are.
                if n.case_sensitive {
                    format!("coalesce(instr({column}, ?{}), 0) > 0", args.len())
                } else {
                    format!("coalesce(instr(lower({column}), ?{}), 0) > 0", args.len())
                }
            })
            .collect();
        format!("({})", any.join(" OR "))
    };
    // A full `repo:owner/name` and `org:` take a whole name, as in the
    // `/` filter (NEX-269); a part of a repo's name matches as text.
    let whole = |column: &str, needles: &[Needle], part: bool, args: &mut Vec<String>| {
        let any: Vec<String> = needles
            .iter()
            .map(|n| {
                args.push(n.text.clone());
                let i = args.len();
                match (
                    part && !crate::filter::full_repo_name(&n.text),
                    n.case_sensitive,
                ) {
                    (true, true) => format!("coalesce(instr({column}, ?{i}), 0) > 0"),
                    (true, false) => format!("coalesce(instr(lower({column}), ?{i}), 0) > 0"),
                    (false, true) => format!("({column} = ?{i})"),
                    (false, false) => format!("(lower({column}) = ?{i})"),
                }
            })
            .collect();
        format!("({})", any.join(" OR "))
    };
    let mut all = Vec::new();
    for q in &query.qualifiers {
        let sql = match &q.test {
            // Its PR's author when the landed sync read it (NEX-162), as
            // `:landed` shows it.
            Test::Author(n) if commit => text("coalesce(c.pr_author, c.author_login)", n, args),
            Test::Author(n) => text("p.author_login", n, args),
            Test::Repo(n) => whole("r.full_name", n, true, args),
            Test::Org(n) => whole(
                "substr(r.full_name, 1, instr(r.full_name, '/') - 1)",
                n,
                false,
                args,
            ),
            // GitHub linked no PR, or gic does not know: no side.
            Test::Number(n) if commit => format!(
                "(CASE c.pr_state WHEN 'pr' THEN c.pr_number = {n} \
                 WHEN 'none' THEN 0 END)"
            ),
            Test::Number(n) => format!("(p.number = {n})"),
            Test::Since(ms) if commit => format!("(e.occurred_at_ms >= {ms})"),
            Test::Since(ms) => format!("(p.updated_at_ms >= {ms})"),
            Test::Is(values) => {
                let any: Vec<&str> = values
                    .iter()
                    .map(|v| match (*v, commit) {
                        ("pr", c) => {
                            if c {
                                "0"
                            } else {
                                "1"
                            }
                        }
                        ("commit", c) => {
                            if c {
                                "1"
                            } else {
                                "0"
                            }
                        }
                        // A landed commit has no PR state.
                        (_, true) => "NULL",
                        ("draft", false) => "(p.is_draft = 1)",
                        ("open", false) => "(p.state = 'open')",
                        ("closed", false) => "(p.state = 'closed')",
                        _ => "(p.state = 'merged')",
                    })
                    .collect();
                format!("({})", any.join(" OR "))
            }
        };
        all.push(if q.negate {
            format!("(NOT {sql})")
        } else {
            sql
        });
    }
    if all.is_empty() {
        "1".to_owned()
    } else {
        all.join(" AND ")
    }
}

/// The PR hits in the scope, best first; how many match in it, and how
/// many outside it.
fn search_prs(
    tx: &Connection,
    host: &Host,
    query: &crate::search::Query,
    limit: usize,
    held: Option<(&str, &crate::scope::Scope)>,
) -> Result<(Vec<crate::search::Hit>, usize, usize)> {
    use crate::search::{self, Field, Hit};
    let terms = query.terms.as_slice();
    const OWN: &str = "SELECT rowid AS k FROM {i} WHERE {i} MATCH ?{p}";
    const COMMENTS: &str = "SELECT t.pr_pk AS k FROM {i}
         JOIN review_comments c ON c.comment_db_id = {i}.rowid
         JOIN review_threads t ON t.thread_node_id = c.thread_node_id
         WHERE {i} MATCH ?{p}";
    const COMMITS: &str = "SELECT c.pr_pk AS k FROM {i}
         JOIN pr_commits c ON c.commit_pk = {i}.rowid
         WHERE {i} MATCH ?{p}";
    let mut args: Vec<String> = Vec::new();
    let hits = every_term(
        terms,
        &mut args,
        &[
            ("pr_fts", true, OWN),
            ("pr_trigram", false, OWN),
            ("comment_fts", true, COMMENTS),
            ("comment_trigram", false, COMMENTS),
            ("pr_commit_fts", true, COMMITS),
            ("pr_commit_trigram", false, COMMITS),
        ],
    );
    // Only qualifiers: every PR, then the qualifiers choose (NEX-159).
    let hits = if terms.is_empty() {
        "SELECT pk FROM pull_requests".to_owned()
    } else {
        hits
    };
    let quals = qualifiers_sql(query, false, &mut args);
    let matched = format!(
        "WITH hits(pk) AS MATERIALIZED ({hits})
         SELECT p.pk, p.labels_json FROM hits JOIN pull_requests p ON p.pk = hits.pk
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE {quals}"
    );
    let labels = labels_in(tx, held.map(|(_, s)| s), &matched, &mut args)?;
    let inside = format!("({labels} AND {})", inside_sql(held, &PR_PEOPLE, &mut args));
    // Every term as a word or prefix in the title or body: these rank by
    // bm25, title first.
    let all_words = terms
        .iter()
        .map(|t| t.words.clone())
        .collect::<Option<Vec<_>>>()
        .filter(|w| !w.is_empty())
        .map(|w| w.join(" "));
    let fail = |e| Error::cache("search", e);
    let ranked = match &all_words {
        Some(w) => {
            args.push(w.clone());
            format!(
                "SELECT rowid AS pk, bm25(pr_fts, 10.0, 1.0) AS score
                 FROM pr_fts WHERE pr_fts MATCH ?{}",
                args.len()
            )
        }
        None => "SELECT NULL AS pk, NULL AS score WHERE 0".to_owned(),
    };
    args.push(limit.min(i64::MAX as usize).to_string());
    // With no term, every hit holds every term as a word.
    let no_terms = u8::from(terms.is_empty());
    // Rows in the scope come first; one outside it is read only to
    // carry the counts when none in it match (NEX-325), and dropped.
    let sql = format!(
        "WITH hits(pk) AS MATERIALIZED ({hits}),
              matched(pk, inside) AS MATERIALIZED (
                SELECT p.pk, {inside} FROM hits JOIN pull_requests p ON p.pk = hits.pk
                JOIN repos r ON r.repo_db_id = p.repo_db_id
                WHERE {quals}),
              ranked(pk, score) AS MATERIALIZED ({ranked})
         SELECT {COLUMNS}, ranked.score IS NOT NULL OR {no_terms}, p.pk,
                (SELECT count(*) FROM matched WHERE inside),
                (SELECT count(*) FROM matched WHERE NOT inside), matched.inside,
                (SELECT fetched_at_ms FROM pr_detail_state WHERE pr_pk = p.pk)
         FROM matched JOIN pull_requests p ON p.pk = matched.pk
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         LEFT JOIN ranked ON ranked.pk = p.pk
         ORDER BY matched.inside DESC, ranked.score IS NULL, ranked.score,
                  p.updated_at_ms DESC, p.pk DESC
         LIMIT CAST(?{} AS INTEGER)",
        args.len()
    );
    let mut stmt = tx.prepare(&sql).map_err(fail)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(&args), |row| {
            let inside = row.get::<_, bool>(COLUMN_COUNT + 4)?;
            Ok((
                inside.then(|| raw(row)),
                row.get::<_, bool>(COLUMN_COUNT)?,
                row.get::<_, i64>(COLUMN_COUNT + 1)?,
                row.get::<_, i64>(COLUMN_COUNT + 2)?,
                row.get::<_, i64>(COLUMN_COUNT + 3)?,
                row.get::<_, Option<i64>>(COLUMN_COUNT + 5)?,
            ))
        })
        .map_err(fail)?;
    // Every row carries the counts: the matches are found once.
    let (mut total, mut outside) = (0, 0);
    let mut hits = Vec::new();
    let mut pks = Vec::new();
    // When each hit's comments and commit messages were read (#693).
    let mut details = Vec::new();
    for row in rows {
        let (raw, words, pk, all, out, detail_at) = row.map_err(fail)?;
        (total, outside) = (all, out);
        // Outside the scope: the rest are too.
        let Some(raw) = raw else { break };
        let (pr, body) = raw?.into_summary_and_body(host)?;
        let (field, snippet) = search::snippet(&pr.title, &body, terms);
        hits.push(Hit {
            read_at_ms: pr.fetched_at_ms,
            pr,
            field,
            snippet,
            words,
            by: None,
            oid: None,
        });
        pks.push(pk);
        details.push(detail_at);
    }
    drop(stmt);
    // A hit whose title and body show no term: the first comment that
    // does, else the first commit message. The IN lists hold our own
    // integer keys.
    for (sql, field) in [
        (
            "SELECT t.pr_pk, c.body, c.author_login FROM review_comments c
             JOIN review_threads t ON t.thread_node_id = c.thread_node_id
             WHERE t.pr_pk IN ({pks})
             ORDER BY c.created_at_ms, c.comment_db_id",
            Field::Comment,
        ),
        (
            "SELECT pr_pk, message, oid FROM pr_commits
             WHERE pr_pk IN ({pks}) ORDER BY commit_pk",
            Field::Commit,
        ),
    ] {
        let bare: Vec<String> = hits
            .iter()
            .zip(&pks)
            .filter(|(h, _)| h.field.is_none())
            .map(|(_, pk)| pk.to_string())
            .collect();
        // No term: no snippet to look for (NEX-159).
        if bare.is_empty() || terms.is_empty() {
            break;
        }
        let mut stmt = tx
            .prepare(&sql.replace("{pks}", &bare.join(",")))
            .map_err(fail)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(fail)?;
        for row in rows {
            let (pk, text, who) = row.map_err(fail)?;
            let Some(at) = pks.iter().position(|&p| p == pk) else {
                continue;
            };
            let hit = &mut hits[at];
            if hit.field.is_some() {
                continue;
            }
            if let Some(snippet) = search::snippet_of(&text, terms) {
                hit.field = Some(field);
                hit.snippet = snippet;
                match field {
                    Field::Commit => hit.oid = who,
                    _ => hit.by = who.map(|a| crate::text::clean(&a)),
                }
            }
        }
    }
    // A hit that rests on a comment or a commit message is as old as the
    // last detail read (#693): only that read stores them, and each list
    // sync after it moves the row's time. A snippet from one says so. For
    // the others, ask the PR's own indexes: a PR that does not hold every
    // term in its title and body needs a comment or a commit for one.
    // With no term, no text matched: the row's time stands.
    let older: Vec<(usize, i64)> = hits
        .iter()
        .zip(&details)
        .enumerate()
        .filter_map(|(i, (hit, at))| Some((i, (*at)?)).filter(|(_, at)| *at < hit.read_at_ms))
        .collect();
    if !terms.is_empty() && !older.is_empty() {
        let own_text = |i: usize| !matches!(hits[i].field, Some(Field::Comment | Field::Commit));
        let ask: Vec<String> = older
            .iter()
            .filter(|(i, _)| own_text(*i))
            .map(|(i, _)| pks[*i].to_string())
            .collect();
        let mut own = std::collections::HashSet::new();
        if !ask.is_empty() {
            let mut args: Vec<String> = Vec::new();
            let every = every_term(
                terms,
                &mut args,
                &[("pr_fts", true, OWN), ("pr_trigram", false, OWN)],
            );
            let mut stmt = tx
                .prepare(&format!(
                    "SELECT k FROM ({every}) WHERE k IN ({})",
                    ask.join(",")
                ))
                .map_err(fail)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(&args), |r| r.get::<_, i64>(0))
                .map_err(fail)?;
            for pk in rows {
                own.insert(pk.map_err(fail)?);
            }
        }
        for (i, at) in older {
            if !own.contains(&pks[i]) {
                hits[i].read_at_ms = at;
            }
        }
    }
    Ok((
        hits,
        usize::try_from(total).unwrap_or_default(),
        usize::try_from(outside).unwrap_or_default(),
    ))
}

/// The landed commit hits in the scope, best first; how many match in
/// it, and how many outside it.
fn search_commits(
    tx: &Connection,
    query: &crate::search::Query,
    limit: usize,
    held: Option<(&str, &crate::scope::Scope)>,
) -> Result<(Vec<crate::search::CommitHit>, usize, usize)> {
    use crate::search::{self, CommitHit};
    use crate::text::clean;
    const OWN: &str = "SELECT rowid AS k FROM {i} WHERE {i} MATCH ?{p}";
    let terms = query.terms.as_slice();
    let mut args: Vec<String> = Vec::new();
    let hits = every_term(
        terms,
        &mut args,
        &[("landed_fts", true, OWN), ("landed_trigram", false, OWN)],
    );
    // Only qualifiers: every landed commit, then the qualifiers choose.
    let hits = if terms.is_empty() {
        "SELECT rowid FROM landed_commits".to_owned()
    } else {
        hits
    };
    let quals = qualifiers_sql(query, true, &mut args);
    // A landed commit has no stored labels: no label term asks here.
    let inside = inside_sql(held, &LANDED_PEOPLE, &mut args);
    let no_terms = u8::from(terms.is_empty());
    let all_words = terms
        .iter()
        .map(|t| t.words.clone())
        .collect::<Option<Vec<_>>>()
        .filter(|w| !w.is_empty())
        .map(|w| w.join(" "));
    let ranked = match &all_words {
        Some(w) => {
            args.push(w.clone());
            format!(
                "SELECT rowid AS k, bm25(landed_fts) AS score
                 FROM landed_fts WHERE landed_fts MATCH ?{}",
                args.len()
            )
        }
        None => "SELECT NULL AS k, NULL AS score WHERE 0".to_owned(),
    };
    args.push(limit.min(i64::MAX as usize).to_string());
    let sql = format!(
        "WITH hits(k) AS MATERIALIZED ({hits}),
              matched(k, inside) AS MATERIALIZED (
                SELECT c.rowid, {inside} FROM hits JOIN landed_commits c ON c.rowid = hits.k
                JOIN events e ON e.event_key = c.event_key
                JOIN repos r ON r.repo_db_id = c.repo_db_id
                WHERE {quals}),
              ranked(k, score) AS MATERIALIZED ({ranked})
         SELECT r.full_name, c.oid, c.headline, c.pr_number, c.author_login,
                e.occurred_at_ms, ranked.score IS NOT NULL OR {no_terms},
                (SELECT count(*) FROM matched WHERE inside),
                (SELECT count(*) FROM matched WHERE NOT inside), matched.inside,
                c.pr_title IS NOT NULL, c.pr_author, c.pr_author_kind, c.pr_state,
                c.pr_author_association
         FROM matched JOIN landed_commits c ON c.rowid = matched.k
         JOIN events e ON e.event_key = c.event_key
         JOIN repos r ON r.repo_db_id = c.repo_db_id
         LEFT JOIN ranked ON ranked.k = matched.k
         ORDER BY matched.inside DESC, ranked.score IS NULL, ranked.score,
                  e.occurred_at_ms DESC, c.position
         LIMIT CAST(?{} AS INTEGER)",
        args.len()
    );
    let fail = |e| Error::cache("search commits", e);
    let mut stmt = tx.prepare(&sql).map_err(fail)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(&args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, bool>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, bool>(9)?,
                (
                    r.get::<_, bool>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(14)?,
                ),
                r.get::<_, String>(13)?,
            ))
        })
        .map_err(fail)?;
    let (mut total, mut outside) = (0, 0);
    let mut commits = Vec::new();
    for row in rows {
        let (repo, oid, headline, pr, author, at, words, all, out, inside, facts, pr_state) =
            row.map_err(fail)?;
        (total, outside) = (all, out);
        // Outside the scope: the rest are too.
        if !inside {
            break;
        }
        commits.push(CommitHit {
            repo: clean(&repo),
            snippet: search::snippet_of(&headline, terms).unwrap_or_default(),
            headline: clean(&headline),
            oid,
            pr: match (pr_state.as_str(), pr) {
                ("pr", Some(n)) => crate::landed::PrLink::Pr(positive(n, "PR number")?),
                ("none", _) => crate::landed::PrLink::None,
                _ => crate::landed::PrLink::Unknown,
            },
            author: author.map(|a| clean(&a)),
            // The PR's facts, as `landed` reads them (`pr_title` marks a read).
            pr_author_association: facts.3,
            pr_author: match (facts.0, facts.1, facts.2) {
                (true, who, kind) => Some((who.map(|a| clean(&a)), stored_kind(kind.as_deref())?)),
                (false, ..) => None,
            },
            landed_at_ms: at,
            words,
        });
    }
    Ok((
        commits,
        usize::try_from(total).unwrap_or_default(),
        usize::try_from(outside).unwrap_or_default(),
    ))
}

/// How much of `:next`'s inputs a read takes (#963).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NextRead {
    /// All that `:next` is derived from. With `Some`, each PR's standing
    /// as of then too (#883, `next_standings`), and each issue's, its
    /// fix's (#962, `next_issue_standings`); a sync does not ask.
    All(Option<i64>),
    /// Only what the sync's detail reads use (`next::replies_to_read`):
    /// the rows of my PRs and of others' PRs I reviewed, and the details
    /// of the reviewed ones. No rows that ask my review, no links, no
    /// issues. The whole read reads the details of every row, and a sync
    /// ran it twice before the session's read that draws.
    SyncDetails,
}

/// The keys and detail states of `:next`'s PRs, in one statement
/// (#963). `?1` is a JSON list of `[repo ID, number]`. Each row: the
/// key's place in that list, the PR's `pk`, whether it has a detail, and
/// `DetailState`'s columns, without the conversation (`:next` reads the
/// digest of its words, `asks_json`, NEX-372). A key from `json_each` is
/// no bound value: STAT4 samples do not make SQLite prepare it again
/// (`FOLLOWED_PRS_SQL`). Plan, fresh or with statistics: `SCAN j`, then
/// `SEARCH p USING INDEX sqlite_autoindex_pull_requests_2 (repo_db_id=?
/// AND number=?)` and `SEARCH d USING INTEGER PRIMARY KEY (rowid=?)`.
pub(super) const NEXT_DETAILS_SQL: &str = "SELECT j.key, p.pk, d.pr_pk IS NOT NULL,
            d.fetched_at_ms, d.checks_total, d.threads_total, d.requested_total,
            d.requested_json, d.reviews_json, d.head_oid, d.merge_known, d.merge_oid,
            coalesce(d.checks_at_ms, d.fetched_at_ms), d.events_known, d.merge_json,
            d.pr_updated_at_ms, d.stack_json, d.opinions_json,
            NULL, d.life_json, d.ci_state, d.base_oid, d.asks_json, d.pending_review_json
     FROM json_each(?1) j
     CROSS JOIN pull_requests p ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
     LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk";

/// The checks of `:next`'s PRs with a detail, in one statement (#963):
/// `?1` is a JSON list of their `pk`s. Each row: the `pk`, then
/// `check_record`'s columns. In no order: `next_details` sorts each PR's
/// as `DETAIL_CHECKS_SQL` does (an `ORDER BY` over all rows cost 12 to
/// 77 ms at the limit). Plan: `SCAN j`, then `SEARCH c USING PRIMARY
/// KEY (pr_pk=?)`.
pub(super) const NEXT_CHECKS_SQL: &str =
    "SELECT c.pr_pk, c.check_key, c.kind, c.name, c.workflow, c.status, c.conclusion,
            c.started_at_ms, c.completed_at_ms, c.url, c.event, c.attempt, c.description,
            c.app_id, c.is_required
     FROM json_each(?1) j CROSS JOIN pr_checks c ON c.pr_pk = j.value";

/// The review threads of `:next`'s PRs with a detail, in one statement
/// (#963), as `NEXT_CHECKS_SQL`: the `pk`, then `thread_row`'s columns.
/// Plan: `SCAN j`, then `SEARCH t USING INDEX review_threads_pr
/// (pr_pk=?)`.
pub(super) const NEXT_THREADS_SQL: &str =
    "SELECT t.pr_pk, t.thread_node_id, t.path, t.line, t.original_line, t.start_line,
            t.diff_side, t.is_resolved, t.is_outdated, t.comments_total,
            t.viewer_can_resolve, t.viewer_can_unresolve, t.commit_known, t.commit_oid
     FROM json_each(?1) j CROSS JOIN review_threads t ON t.pr_pk = j.value";

/// What `next::thread_facts` reads of the comments of the threads of
/// `:next`'s PRs that need them (#963): `?1` is a JSON list of the PRs'
/// `pk`s. Each row: the thread's node ID, the comment's ID, author,
/// author's kind, written time, state and sent time. Never the body or
/// the diff hunk. In no order, as `NEXT_CHECKS_SQL`. Plan: `SCAN j`,
/// `SEARCH t USING INDEX review_threads_pr (pr_pk=?)`, then `SEARCH c
/// USING INDEX review_comments_thread (thread_node_id=?)`.
pub(super) const NEXT_COMMENTS_SQL: &str =
    "SELECT c.thread_node_id, c.comment_db_id, c.author_login, c.author_kind,
            c.created_at_ms, c.state, c.published_at_ms
     FROM json_each(?1) j
     CROSS JOIN review_threads t ON t.pr_pk = j.value
     CROSS JOIN review_comments c ON c.thread_node_id = t.thread_node_id";

#[cfg(test)]
thread_local! {
    /// How many PRs `next_details` read the stored details of, on this
    /// thread: the cache's reader (`Cache::next_detail_reads`).
    pub(super) static NEXT_DETAIL_KEYS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// A `:next` PR's `pk` and its stored detail, `None` when it has none
/// (`next_details`).
type NextFound = (i64, Option<PrDetailView>);

/// The stored details of `:next`'s PRs (#963), in one statement per kind
/// of fact for all of them, never one per PR: keys and states, checks,
/// threads, and comments for the PRs whose `bool` is true. Each holds
/// what `NextDetail` says: with that `bool`, each comment's facts
/// (`Comments::Facts`); without, no comment (`Comments::NotRead`).
/// Returns, in `wanted`'s order, each PR's `pk` and detail: `None` for a
/// PR that is not stored, `Some((pk, None))` for one with no detail.
fn next_details(
    conn: &Connection,
    wanted: &[(&PrSummary, bool)],
) -> Result<Vec<Option<NextFound>>> {
    use std::collections::HashMap;
    #[cfg(test)]
    NEXT_DETAIL_KEYS.with(|n| n.set(n.get() + wanted.len() as i32));
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let found = next_states(conn, wanted.iter().map(|(pr, _)| *pr))?;
    let with_detail: Vec<i64> = (found.iter().flatten())
        .filter(|(_, state)| state.is_some())
        .map(|(pk, _)| *pk)
        .collect();
    let with_words: Vec<i64> = (wanted.iter().zip(&found))
        .filter_map(|((_, words), f)| match f {
            Some((pk, Some(_))) if *words => Some(*pk),
            _ => None,
        })
        .collect();
    let mut checks: HashMap<i64, Vec<CheckRecord>> = HashMap::new();
    let mut threads: HashMap<i64, Vec<ThreadRow>> = HashMap::new();
    let mut said: HashMap<String, Vec<CommentRecord>> = HashMap::new();
    if !with_detail.is_empty() {
        let pks = serde_json::to_string(&with_detail).expect("integers serialize");
        let rows = conn
            .prepare_cached(NEXT_CHECKS_SQL)
            .and_then(|mut s| {
                s.query_map([pks.as_str()], |r| {
                    Ok((r.get::<_, i64>(0)?, check_record(r, 1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| Error::cache("read checks", e))?;
        for (pk, check) in rows {
            checks.entry(pk).or_default().push(check);
        }
        let rows = conn
            .prepare_cached(NEXT_THREADS_SQL)
            .and_then(|mut s| {
                s.query_map([pks.as_str()], |r| {
                    Ok((r.get::<_, i64>(0)?, thread_row(r, 1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| Error::cache("read threads", e))?;
        for (pk, thread) in rows {
            threads.entry(pk).or_default().push(thread);
        }
    }
    if !with_words.is_empty() {
        let pks = serde_json::to_string(&with_words).expect("integers serialize");
        let rows = conn
            .prepare_cached(NEXT_COMMENTS_SQL)
            .and_then(|mut s| {
                s.query_map([pks.as_str()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(3)?,
                        CommentRecord {
                            db_id: r.get::<_, i64>(1)? as u64,
                            author_login: r.get(2)?,
                            author_kind: gic_proto::AuthorKind::Unknown,
                            // Not read (`Comments::Facts`).
                            body: String::new(),
                            created_at_ms: r.get(4)?,
                            published_at_ms: r.get(6)?,
                            diff_hunk: String::new(),
                            author_association: None,
                            state: r.get(5)?,
                            minimized: None,
                            minimized_reason: None,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| Error::cache("read comments", e))?;
        for (node, kind, mut comment) in rows {
            comment.author_kind = stored_kind(kind.as_deref())?;
            said.entry(node).or_default().push(comment);
        }
    }
    let mut out = Vec::with_capacity(wanted.len());
    for (&(_, words), f) in wanted.iter().zip(found) {
        let Some((pk, state)) = f else {
            out.push(None);
            continue;
        };
        let Some(state) = state else {
            out.push(Some((pk, None)));
            continue;
        };
        // In the order of the reads of one PR (`DETAIL_CHECKS_SQL`,
        // `DETAIL_THREADS_SQL`, `DETAIL_COMMENTS_SQL`). Text compares by
        // its bytes, as SQLite's BINARY collation; a missing line sorts
        // first, as NULL does.
        let mut its_checks = checks.remove(&pk).unwrap_or_default();
        its_checks.sort_by(|a, b| (&a.name, &a.key).cmp(&(&b.name, &b.key)));
        let mut rows = threads.remove(&pk).unwrap_or_default();
        rows.sort_by(|a, b| {
            (&a.path, a.line.or(a.original_line), &a.node_id).cmp(&(
                &b.path,
                b.line.or(b.original_line),
                &b.node_id,
            ))
        });
        let mut its_threads = Vec::with_capacity(rows.len());
        let mut thread_commits = std::collections::BTreeMap::new();
        for t in rows {
            // NEX-33: a row stored before step 42 was not asked.
            if t.commit_known {
                thread_commits.insert(t.node_id.clone(), t.commit_oid.clone());
            }
            let mut comments = match words {
                true => said.remove(&t.node_id).unwrap_or_default(),
                false => Vec::new(),
            };
            comments.sort_by_key(|c| (c.created_at_ms, c.db_id));
            its_threads.push(thread_record(t, comments)?);
        }
        let detail = detail_view(state, its_checks, its_threads, thread_commits)?;
        out.push(Some((pk, Some(detail))));
    }
    Ok(out)
}

/// A `:next` PR's `pk` and its stored detail's state, `None` when it
/// has no detail (`next_states`).
type NextState = (i64, Option<DetailState>);

/// Each PR's `pk` and its stored detail's state (`NEXT_DETAILS_SQL`),
/// in one statement for all of them, in `prs`' order: `None` for a PR
/// that is not stored, `Some((pk, None))` for one with no detail.
fn next_states<'a>(
    conn: &Connection,
    prs: impl ExactSizeIterator<Item = &'a PrSummary>,
) -> Result<Vec<Option<NextState>>> {
    let mut found: Vec<Option<NextState>> = Vec::with_capacity(prs.len());
    found.resize_with(prs.len(), || None);
    let keys = prs
        .map(|pr| {
            Ok([
                to_i64(pr.id.repo_db_id, "repo ID")?,
                to_i64(pr.id.number, "PR number")?,
            ])
        })
        .collect::<Result<Vec<[i64; 2]>>>()?;
    let keys = serde_json::to_string(&keys).expect("integers serialize");
    let rows = conn
        .prepare_cached(NEXT_DETAILS_SQL)
        .and_then(|mut s| {
            s.query_map([keys], |r| {
                let state = match r.get::<_, bool>(2)? {
                    true => Some(detail_state(r, 3)?),
                    false => None,
                };
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, state))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read details", e))?;
    for (at, pk, state) in rows {
        let Some(i) = usize::try_from(at).ok().filter(|&i| i < found.len()) else {
            return Err(Error::Internal(format!("a detail read gave key {at}")));
        };
        found[i] = Some((pk, state));
    }
    Ok(found)
}

/// The stored details of PRs as their standings at `now_ms` read them
/// (#962), for `:next`'s issue rows: without checks and threads where
/// the standing reads neither (`standing::reads_checks`), so one
/// statement reads them all (`next_states`); the few it reads go
/// through `next_details` whole, without comments, as before. Returns,
/// in `prs`' order, what `next_details` does. At the limit, 1,000 fixes
/// with 64 checks each, the whole read cost about 56 ms (#962).
fn standing_details(
    conn: &Connection,
    prs: &[&PrSummary],
    now_ms: i64,
) -> Result<Vec<Option<NextFound>>> {
    if prs.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(prs.len());
    for found in next_states(conn, prs.iter().copied())? {
        out.push(match found {
            None => None,
            Some((pk, None)) => Some((pk, None)),
            Some((pk, Some(state))) => {
                let bare = detail_view(state, Vec::new(), Vec::new(), Default::default())?;
                Some((pk, Some(bare)))
            }
        });
    }
    let mut whole: Vec<usize> = Vec::new();
    for (i, (&pr, found)) in prs.iter().zip(&out).enumerate() {
        let detail = found.as_ref().and_then(|(_, d)| d.as_ref());
        let facts = crate::standing::Facts {
            summary: pr,
            detail,
            landing: None,
            merged_at_ms: None,
            now_ms,
        };
        if detail.is_some() && crate::standing::reads_checks(&facts) {
            whole.push(i);
        }
    }
    let wanted: Vec<(&PrSummary, bool)> = whole.iter().map(|&i| (prs[i], false)).collect();
    for (i, found) in whole.into_iter().zip(next_details(conn, &wanted)?) {
        out[i] = found;
    }
    Ok(out)
}

/// What `:next` needs (NEX-64): each built-in search's rows and sync, and
/// the stored details of my PRs. One read transaction, so the rows and
/// the details are one moment's. `read` says how much (`NextRead`).
pub(super) fn next_inputs(
    conn: &Connection,
    host: &Host,
    limit: usize,
    read: NextRead,
) -> Result<crate::next::Inputs> {
    use crate::next::{Comments, Inputs, NextDetail, Source};
    let standings_at = match read {
        NextRead::All(at) => at,
        NextRead::SyncDetails => None,
    };
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let mut inputs = Inputs::default();
    for source in Source::ALL {
        if read == NextRead::SyncDetails && source == Source::ReviewRequested {
            continue;
        }
        let key = source.section().key;
        let (sync, rows) = section_rows(&tx, host, &key, limit)?;
        inputs.syncs.push((source, sync));
        match source {
            Source::ReviewRequested => inputs.review_requested = rows,
            Source::Mine => inputs.mine = rows,
            Source::Reviewed => inputs.reviewed = rows,
        }
    }
    // Only the detail: the PR view's read also parses the body and reads
    // the files and their overlap, which `:next` drops. Each PR once,
    // with what its searches use (#963): the comments' facts for my PRs
    // and others' PRs I reviewed (their threads, NEX-343); none for the
    // PRs that ask my review (my unsent review there, #676, and their
    // standing, which reads no comment). The sync's read reads only the
    // reviewed ones.
    let mine: &[PrSummary] = match read {
        NextRead::All(_) => &inputs.mine,
        NextRead::SyncDetails => &[],
    };
    let mut wanted: Vec<(&PrSummary, bool)> = Vec::new();
    let mut place: std::collections::HashMap<&PrId, usize> = std::collections::HashMap::new();
    let with_words = mine.iter().chain(&inputs.reviewed).map(|p| (p, true));
    let without = inputs.review_requested.iter().map(|p| (p, false));
    for (pr, words) in with_words.chain(without) {
        match place.get(&pr.id).copied() {
            Some(i) => wanted[i].1 |= words,
            None => {
                place.insert(&pr.id, wanted.len());
                wanted.push((pr, words));
            }
        }
    }
    let found = next_details(&tx, &wanted)?;
    // What the landings of ended PRs share, read once (as Following).
    let mut row_facts = RowFacts::default();
    if let Some(now_ms) = standings_at {
        let stored: Vec<NextStored<'_>> = (wanted.iter().zip(&found))
            .filter_map(|(&(pr, _), f)| f.as_ref().map(|(pk, d)| (pr, *pk, d.as_ref())))
            .collect();
        let standings = next_standings(&tx, &stored, now_ms, &mut row_facts)?;
        for (&(pr, ..), standing) in stored.iter().zip(standings) {
            if let Some(standing) = standing {
                inputs.standings.insert(pr.id.clone(), standing);
            }
        }
    }
    for (&(pr, words), found) in wanted.iter().zip(found) {
        let Some((_, detail)) = found else {
            continue;
        };
        if let Some(detail) = detail {
            let comments = match words {
                true => Comments::Facts,
                false => Comments::NotRead,
            };
            inputs
                .details
                .insert(pr.id.clone(), NextDetail { detail, comments });
        }
    }
    if read == NextRead::SyncDetails {
        tx.commit().map_err(|e| Error::cache("end read", e))?;
        return Ok(inputs);
    }
    link_rows(
        &tx,
        inputs
            .review_requested
            .iter_mut()
            .chain(&mut inputs.mine)
            .chain(&mut inputs.reviewed),
    )?;
    // YOUR ISSUES (NEX-426), in the same moment as the PR rows.
    inputs.issues = next_issues_in(&tx, host, limit)?;
    if let Some(now_ms) = standings_at {
        let queue: std::collections::HashSet<&PrId> = (inputs.review_requested.iter())
            .chain(&inputs.mine)
            .chain(&inputs.reviewed)
            .map(|p| &p.id)
            .collect();
        inputs.issues.standings = next_issue_standings(
            &tx,
            host,
            &inputs.issues,
            (&queue, &inputs.standings),
            now_ms,
            &mut row_facts,
        )?;
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(inputs)
}

/// Where YOUR ISSUES' issues stand (#962): each one as its fix
/// (`fix_pr`, Following's rule for an issue), and the fix by `:next`'s
/// rule for a PR (`next_standings`), in the read that holds the issues.
/// A fix that is a row of the queue (`queue`: its rows' IDs and the
/// standings read for them) has its row's standing, or none when its row
/// has none: it is never read twice. Only the fixes that are no row of
/// the queue are read here, together, never one statement per fix: their
/// rows in one statement, their details in one statement per kind
/// (`next_details`), the landings of the merged ones as the queue's
/// (`next_standings`).
/// A fix that is not stored stands as Landed knows it (`landed_only`), as
/// in Following; their landings are read together too
/// (`pr_landings_in`). As in Following, the standing rests on the read
/// of the issue's closing PRs until the row ends (`issue_standing`). Only an
/// open issue in place can be a row (`issues::live`), each one once: at
/// most the rows of the two searches. No standing: not known, or no PR
/// closes the issue.
fn next_issue_standings(
    tx: &Connection,
    host: &Host,
    issues: &crate::next::issues::IssueInputs,
    queue: (
        &std::collections::HashSet<&PrId>,
        &std::collections::HashMap<PrId, crate::standing::Standing>,
    ),
    now_ms: i64,
    facts: &mut RowFacts<'_>,
) -> Result<std::collections::HashMap<gic_proto::IssueId, crate::standing::Standing>> {
    use std::collections::{HashMap, HashSet};
    let (rows, standings) = queue;
    let mut seen = HashSet::new();
    let mut fixes: Vec<(&crate::cache::StoredIssue, PrId)> = Vec::new();
    for issue in issues.assigned.iter().chain(&issues.mentioned) {
        if crate::next::issues::live(issue)
            && seen.insert(&issue.id)
            && let Some(pr) = fix_pr(host, issue)
        {
            fixes.push((issue, pr));
        }
    }
    let unread = fixes.iter().map(|(_, pr)| pr);
    let stored = followed_prs(tx, host, unread.filter(|pr| !rows.contains(pr)))?;
    let stored: Vec<&StoredPr> = stored.values().collect();
    let prs: Vec<&PrSummary> = stored.iter().map(|s| &s.pr).collect();
    let found = standing_details(tx, &prs, now_ms)?;
    let with_details: Vec<NextStored<'_>> = (stored.iter().zip(&found))
        .map(|(s, f)| (&s.pr, s.pk, f.as_ref().and_then(|(_, d)| d.as_ref())))
        .collect();
    let standings_read = next_standings(tx, &with_details, now_ms, facts)?;
    let mut read: HashMap<&PrId, Option<crate::standing::Standing>> =
        (stored.iter().map(|s| &s.pr.id))
            .zip(standings_read)
            .collect();
    // Not stored: what Landed knows of it, each fix once.
    let mut landed_ids: Vec<&PrId> = Vec::new();
    let mut asked = HashSet::new();
    for (_, pr) in &fixes {
        if !rows.contains(pr) && !read.contains_key(pr) && asked.insert(pr) {
            landed_ids.push(pr);
        }
    }
    let landed: Vec<(&PrId, Option<&str>)> = landed_ids.iter().map(|id| (*id, None)).collect();
    let landings = pr_landings_in(tx, &landed, facts)?;
    for (id, landing) in landed_ids.into_iter().zip(landings) {
        read.insert(id, landed_only_of(landing, now_ms).map(|l| l.standing));
    }
    let mut out = HashMap::new();
    for (issue, pr) in &fixes {
        let standing = match rows.contains(pr) {
            true => standings.get(pr).cloned(),
            false => read.get(pr).cloned().flatten(),
        };
        // As Following's row (`FollowedRow::ended`). `:next` does not
        // read when the fix ended, so a fix 30 days past its end is not
        // told apart here (`past_end` false).
        let at = standing.as_ref().map(|s| (s.stage, s.ended()));
        let ended = crate::followed::issue_ended(Some(*issue), false, at);
        if let Some(standing) = issue_standing(standing, issue.fixes_at_ms, ended, now_ms) {
            out.insert(issue.id.clone(), standing);
        }
    }
    Ok(out)
}

/// YOUR ISSUES' inputs alone (NEX-426): what the sync's issue reads use
/// (`IssueInputs::details_to_read`), without `:next`'s PRs (#963).
pub(super) fn next_issues(
    conn: &Connection,
    host: &Host,
    limit: usize,
) -> Result<crate::next::issues::IssueInputs> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let issues = next_issues_in(&tx, host, limit)?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(issues)
}

/// The two issue searches and the stored details of the mentioned
/// issues, inside a transaction the caller holds.
fn next_issues_in(
    tx: &Connection,
    host: &Host,
    limit: usize,
) -> Result<crate::next::issues::IssueInputs> {
    let mut issues = crate::next::issues::IssueInputs::default();
    for source in crate::next::IssueSource::ALL {
        let tab = super::issues::tab(tx, host, &source.tab().key, limit)?;
        issues.syncs.push((source, tab.sync));
        match source {
            crate::next::IssueSource::Assigned => issues.assigned = tab.issues,
            crate::next::IssueSource::Mentioned => issues.mentioned = tab.issues,
        }
    }
    for issue in &issues.mentioned {
        if let Some(d) = super::issues::detail(tx, &issue.id)? {
            issues.details.insert(issue.id.clone(), d);
        }
    }
    Ok(issues)
}

/// A stored PR that `:next` reads a standing of: its row, its `pk`, and
/// the detail `next_details` read, `None` when it has none.
type NextStored<'a> = (&'a PrSummary, i64, Option<&'a PrDetailView>);

/// `:next`'s rows' standings as of `now_ms` (#883), in `prs`' order:
/// `standing::of` on the facts that Following reads for each PR
/// (`standing_facts`), so a row that is not followed stands as it would
/// if it were. Each detail is the one `next_details` read already (it
/// holds all that `Words::Standing` holds); it is not read again.
/// - Open: only with a stored detail of the row's head. With none, or
///   one of an older head (`standing::of` drops it), `None`: not known,
///   where Following reads one from the row alone.
/// - Ended: always, as Following: a merged PR's standing rests on its
///   landing, and a closed one's on its row, or on its landing when a
///   push landed it (`journey::landed`). The landings of all ended
///   rows are read together (`pr_landings_in`), never one per PR (#962).
fn next_standings(
    conn: &Connection,
    prs: &[NextStored<'_>],
    now_ms: i64,
    facts: &mut RowFacts<'_>,
) -> Result<Vec<Option<crate::standing::Standing>>> {
    use std::borrow::Cow;
    // The ended rows' details, as a standing reads them
    // (`standing_facts_of`): a copy only where `ended_detail` changes it.
    // `None`: open.
    let mut ended: Vec<Option<Option<Cow<'_, PrDetailView>>>> = Vec::with_capacity(prs.len());
    for &(pr, pk, detail) in prs {
        ended.push(match (pr.state, detail) {
            (PrState::Open, _) => None,
            (_, Some(d)) if reopened(conn, pr, pk, d)? => {
                let mut d = d.clone();
                drop_end(&mut d);
                Some(Some(Cow::Owned(d)))
            }
            (_, d) => Some(d.map(Cow::Borrowed)),
        });
    }
    let mut at: Vec<usize> = Vec::new();
    let mut wanted: Vec<(&PrId, Option<&str>)> = Vec::new();
    for (i, (&(pr, ..), detail)) in prs.iter().zip(&ended).enumerate() {
        if pr.state != PrState::Open {
            let detail = detail.as_ref().and_then(|d| d.as_deref());
            at.push(i);
            wanted.push((&pr.id, merge_of(pr.state, detail)));
        }
    }
    let mut landings: Vec<Option<crate::landed::PrLanding>> = vec![None; prs.len()];
    for (i, landing) in at.into_iter().zip(pr_landings_in(conn, &wanted, facts)?) {
        landings[i] = landing_of_ended(prs[i].0.state, landing);
    }
    let mut out = Vec::with_capacity(prs.len());
    for ((&(pr, _, read), detail), landing) in prs.iter().zip(ended).zip(landings) {
        let stand = |detail: Option<&PrDetailView>, landing: Option<&crate::landed::PrLanding>| {
            crate::standing::of(&crate::standing::Facts {
                summary: pr,
                detail,
                landing,
                merged_at_ms: None,
                now_ms,
            })
        };
        out.push(match detail {
            None => {
                let head = pr.details.as_ref().and_then(|d| d.head_sha.as_deref());
                let of_head =
                    |d: &&PrDetailView| d.head_sha.is_some() && d.head_sha.as_deref() == head;
                read.filter(of_head).map(|d| stand(Some(d), None))
            }
            Some(detail) => Some(stand(detail.as_deref(), landing.as_ref())),
        });
    }
    Ok(out)
}

/// The PRs fetched most recently, with their node IDs, at most `limit`:
/// the sample of `doctor --verify` (NEX-92).
pub(super) fn recent_prs(
    conn: &Connection,
    host: &Host,
    limit: usize,
) -> Result<Vec<(String, PrSummary)>> {
    let sql = format!(
        "SELECT {LIST_COLUMNS}, p.node_id FROM pull_requests p
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         ORDER BY p.fetched_at_ms DESC, p.pk DESC
         LIMIT ?1"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| Error::cache("prepare recent PRs", e))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map([limit], |row| {
            Ok((raw(row), row.get::<_, String>(COLUMN_COUNT)?))
        })
        .map_err(|e| Error::cache("read recent PRs", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (raw, node_id) = row.map_err(|e| Error::cache("read recent PR", e))?;
        out.push((node_id, raw?.into_summary(host)?));
    }
    Ok(out)
}

/// The stable ID of a cached PR by `owner/repo` (as last seen, any case)
/// and number. A name is only a way in: rows stay keyed by ID. If two repos
/// carried the name, the one fetched last wins.
pub(super) fn find_pr(
    conn: &Connection,
    host: &Host,
    full_name: &str,
    number: u64,
) -> Result<Option<PrId>> {
    // Old names resolve too (ADR 0006, NEX-53); a repo that has the name
    // now wins over one that had it before.
    let repo: Option<i64> = conn
        .query_row(
            "SELECT p.repo_db_id FROM pull_requests p
             JOIN repos r ON r.repo_db_id = p.repo_db_id
             JOIN repo_names n ON n.repo_db_id = p.repo_db_id
             WHERE n.full_name = ?1 COLLATE NOCASE AND p.number = ?2
             ORDER BY r.full_name = ?1 COLLATE NOCASE DESC, n.last_seen_ms DESC
             LIMIT 1",
            params![full_name, to_i64(number, "PR number")?],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("find pull request", e))?;
    Ok(repo.map(|repo| PrId {
        host: host.clone(),
        repo_db_id: repo as u64,
        number,
    }))
}

/// Narrow facts for prefetch scheduling. No body or detail is parsed.
#[derive(Debug, Default)]
pub struct PrefetchPlan {
    /// Missing or changed details, or an unstored PR by number, in wanted order.
    pub picks: Vec<(PrefetchWant, PrefetchRead)>,
    /// The selected row's stable ID, node ID and complete detail read time.
    pub selected: Option<(PrId, String, i64)>,
}

/// A PR the prefetch may read (NEX-94): a list row's PR by stable ID,
/// or a landed or activity row's PR by repo and number (NEX-381).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrefetchWant {
    Id(PrId),
    /// `repo` is `owner/name`, as the row shows it.
    Number {
        repo: String,
        number: u64,
    },
}

/// How the prefetch reads the PR it picked (NEX-94).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefetchRead {
    /// The stored PR's detail, by its node ID.
    Detail { id: PrId, node_id: String },
    /// The cache does not hold the PR: read it by repo and number, as
    /// `find` does (NEX-381).
    Number,
}

/// Up to `DETAIL_BATCH` of `wants` stored with no detail, or with a
/// detail older than its list row, in wanted order, and how to read each:
/// what the prefetch fetches next (NEX-94, #551). A PR wanted by number
/// that the cache does not hold is fetched by number (NEX-381), alone: it
/// ends a batch. One by ID that it does not hold is passed over: a list
/// row is always stored. A PR in `skip` (another fetch reads it) is
/// passed over too, also one wanted by number, whose ID shows only here.
/// Both times are the host's, so the local clock does not count. Older
/// also means for another head, or read with another CI state than the
/// row shows: a finished check does not move `updatedAt`, and the preview
/// names checks only for the state the row shows. A whole `get_pr` parsed each body and
/// loaded each thread, about 10 times a key while the session waited
/// (report 50).
pub(super) fn prefetch_pick(
    conn: &Connection,
    host: &Host,
    wants: &[PrefetchWant],
    skip: &[PrId],
) -> Result<Vec<(PrefetchWant, PrefetchRead)>> {
    prefetch_plan(conn, host, wants, skip, None).map(|plan| plan.picks)
}

pub(super) fn prefetch_plan(
    conn: &Connection,
    host: &Host,
    wants: &[PrefetchWant],
    skip: &[PrId],
    selected: Option<&PrefetchWant>,
) -> Result<PrefetchPlan> {
    let mut plan = PrefetchPlan::default();
    let err = |e| Error::cache("read a PR to prefetch", e);
    let mut stmt = conn
        .prepare_cached(
            "SELECT p.node_id, p.updated_at_ms, d.pr_updated_at_ms,
                    d.pr_pk IS NOT NULL
                      AND (d.head_oid IS NOT p.head_sha
                           OR (d.ci_state IS NOT NULL
                               AND d.ci_state <> coalesce(p.ci_state, ''))),
                    d.fetched_at_ms
             FROM pull_requests p
             JOIN repos r ON r.repo_db_id = p.repo_db_id
             LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
        )
        .map_err(err)?;
    for want in wants {
        let id = match want {
            PrefetchWant::Id(id) if &id.host == host => id.clone(),
            PrefetchWant::Id(_) => continue,
            PrefetchWant::Number { repo, number } => match find_pr(conn, host, repo, *number)? {
                Some(id) => id,
                // A read by number goes alone, and ends a batch of
                // details: the rows keep their order (NEX-381).
                None if plan.picks.is_empty() => {
                    plan.picks.push((want.clone(), PrefetchRead::Number));
                    break;
                }
                None => break,
            },
        };
        if skip.contains(&id) {
            continue;
        }
        let row = stmt
            .query_row(
                params![
                    to_i64(id.repo_db_id, "repo ID")?,
                    to_i64(id.number, "PR number")?
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(err)?;
        if let Some((node_id, updated, seen, other, fetched)) = row {
            if selected == Some(want) {
                plan.selected = fetched.map(|at| (id.clone(), node_id.clone(), at));
            }
            if !(other || seen.is_none_or(|seen| updated > seen)) {
                continue;
            }
            let picked = |(_, read): &(PrefetchWant, PrefetchRead)| matches!(read, PrefetchRead::Detail { id: p, .. } if *p == id);
            if !plan.picks.iter().any(picked) {
                plan.picks
                    .push((want.clone(), PrefetchRead::Detail { id, node_id }));
            }
            if plan.picks.len() == crate::provider::DETAIL_BATCH {
                break;
            }
        }
    }
    Ok(plan)
}

/// Those of `ids` whose detail can differ from the host's now (#1018): not
/// read yet, older than the PR's last update, for another head or CI
/// state than the row shows, with checks that run, or read more than
/// `next::DETAIL_EVERY` ago. A time far ahead is from before a clock
/// step. A PR the cache does not hold is due too.
pub(super) fn details_due(
    conn: &Connection,
    host: &Host,
    ids: Vec<PrId>,
    now_ms: i64,
) -> Result<std::collections::HashSet<PrId>> {
    let err = |e| Error::cache("read which details are due", e);
    let mut stmt = conn
        .prepare_cached(
            "SELECT d.pr_updated_at_ms >= p.updated_at_ms
                AND d.head_oid IS p.head_sha
                AND (d.ci_state IS NULL OR d.ci_state = coalesce(p.ci_state, ''))
                AND coalesce(p.ci_state, '') NOT IN ('pending', 'expected')
                AND NOT EXISTS (SELECT 1 FROM pr_checks c WHERE c.pr_pk = p.pk
                  AND CASE c.kind WHEN 'run' THEN c.status <> 'COMPLETED'
                      ELSE c.conclusion IN ('PENDING', 'EXPECTED') END)
                AND d.fetched_at_ms > ?3 - ?4 AND d.fetched_at_ms <= ?3 + ?5
             FROM pull_requests p JOIN pr_detail_state d ON d.pr_pk = p.pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
        )
        .map_err(err)?;
    let mut due = std::collections::HashSet::new();
    for id in ids {
        if &id.host != host {
            continue;
        }
        let fresh = stmt
            .query_row(
                params![
                    to_i64(id.repo_db_id, "repo ID")?,
                    to_i64(id.number, "PR number")?,
                    now_ms,
                    crate::next::DETAIL_EVERY.as_millis() as i64,
                    crate::time::CLOCK_STEP_MS
                ],
                |r| r.get::<_, Option<bool>>(0),
            )
            .optional()
            .map_err(err)?
            .flatten();
        if fresh != Some(true) {
            due.insert(id);
        }
    }
    Ok(due)
}

#[cfg(test)]
thread_local! {
    /// How many times each PR read ran on this thread, by name: the
    /// cache's reader (`Cache::pr_reads`, #932).
    pub(super) static PR_READS: std::cell::RefCell<std::collections::BTreeMap<&'static str, i32>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

/// Count one run of the PR read `_what` (#932): only test builds count.
fn counted(_what: &'static str) {
    #[cfg(test)]
    PR_READS.with(|m| *m.borrow_mut().entry(_what).or_default() += 1);
}

pub(super) fn get_pr(
    conn: &Connection,
    host: &Host,
    id: &PrId,
    now_ms: i64,
) -> Result<Option<PrView>> {
    if &id.host != host {
        return Ok(None);
    }
    counted("get_pr");
    // One read transaction: the row, its node ID and its detail describe the
    // same moment, even while another process writes (ADR 0017).
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    // The cache fills its standing in the read of the PR (NEX-438), and
    // what was checked on its head (#672).
    let view = match get_pr_in(&tx, host, id, now_ms)? {
        None => None,
        Some(v) => {
            let (commits, owners) = checked_inputs(&tx, id)?;
            let mut v = v
                .with_standing(now_ms)
                .with_checked(commits.as_ref(), owners.as_ref());
            // How long main CI usually takes (#669): only at that stage.
            if v.standing.as_ref().map(|s| s.stage) == Some(crate::standing::Stage::MainCi) {
                v.main_ci_time = Some(main_ci_time(
                    &tx,
                    id.repo_db_id,
                    v.landing.as_ref(),
                    now_ms,
                )?);
            }
            // How long merged PRs waited for review (#891): only while
            // it waits for one.
            let details = v.summary.details.as_ref();
            let decision = details.and_then(|d| d.review().flatten());
            if let Some(s) = &v.standing
                && crate::review_wait::waits(s.stage, decision)
            {
                v.review_wait = Some(match details.and_then(|d| d.base_ref.as_deref()) {
                    Some(base) => review_wait(&tx, id.repo_db_id, base)?,
                    None => crate::review_wait::Wait::NotRead,
                });
            }
            Some(v)
        }
    };
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(view)
}

/// What the checked facts of a PR read besides its view (#672): its
/// commits as the x-ray stored them, and its repo's CODEOWNERS as
/// `xray path` stored it. `None`: not stored.
fn checked_inputs(
    conn: &Connection,
    id: &PrId,
) -> Result<(
    Option<crate::checked::HeadCommits>,
    Option<crate::checked::StoredOwners>,
)> {
    use crate::checked::{HeadCommits, OwnersText, StoredOwners};
    let repo = to_i64(id.repo_db_id, "repo ID")?;
    let number = to_i64(id.number, "PR number")?;
    let list = conn
        .prepare_cached(
            "SELECT l.pr_pk, l.head_oid, l.listed, l.total, v.base_oid FROM pr_commit_lists l
             JOIN pull_requests p ON p.pk = l.pr_pk
             LEFT JOIN pr_version_reads v ON v.pr_pk = l.pr_pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
        )
        .and_then(|mut s| {
            s.query_row(params![repo, number], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read a PR's commit list", e))?;
    let commits = match list {
        None => None,
        Some((pk, head, listed, total, base)) => {
            let oids = conn
                .prepare_cached(
                    "SELECT oid FROM pr_commit_list_commits WHERE pr_pk = ?1 ORDER BY position",
                )
                .and_then(|mut s| {
                    s.query_map([pk], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(|e| Error::cache("read a PR's commits", e))?;
            let complete = listed >= total && oids.len() as i64 == listed;
            Some(HeadCommits {
                head,
                base,
                oids,
                complete,
            })
        }
    };
    let owners = conn
        .prepare_cached(
            "SELECT branch, owners, owners_text, owner_errors, fetched_at_ms FROM path_facts
             WHERE repo_db_id = ?1",
        )
        .and_then(|mut s| {
            s.query_row([repo], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read a repo's CODEOWNERS", e))?;
    let owners = match owners {
        None => None,
        Some((branch, kind, text, errors, fetched_at_ms)) => Some(StoredOwners {
            branch,
            errors: errors
                .map(|e| {
                    serde_json::from_str::<Vec<u32>>(&e)
                        .map_err(|_| corrupt("CODEOWNERS error lines", &e))
                })
                .transpose()?,
            fetched_at_ms,
            file: match (kind.as_str(), text) {
                ("none", _) => OwnersText::None,
                ("text", Some(text)) => OwnersText::Text(text),
                ("too_large" | "binary", _) => OwnersText::Unreadable,
                _ => return Err(corrupt("CODEOWNERS state", &kind)),
            },
        }),
    };
    Ok((commits, owners))
}

/// One summary, without the body, full file lists or parsed comments.
pub(super) fn get_pr_summary(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<PrSummary>> {
    if &id.host != host {
        return Ok(None);
    }
    counted("get_pr_summary");
    let (repo, number) = (
        to_i64(id.repo_db_id, "repo ID")?,
        to_i64(id.number, "PR number")?,
    );
    let sql = format!(
        "SELECT {LIST_COLUMNS} FROM pull_requests p
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE p.repo_db_id = ?1 AND p.number = ?2"
    );
    // Cached: the open PR's refresh reads it every 15 s (#932).
    conn.prepare_cached(&sql)
        .and_then(|mut s| {
            s.query_row(params![repo, number], |row| Ok(raw(row)))
                .optional()
        })
        .map_err(|e| Error::cache("read PR summary", e))?
        .map(|row| row?.into_summary(host))
        .transpose()
}

/// What the reads of a PR's commits, files and blobs need to name it
/// (#932): its ref, its node ID, its head and the base its detail saw.
/// One statement, not the whole view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrHandle {
    pub pr_ref: PrRef,
    pub node_id: String,
    /// The head, as `PrSummary::details` gives it: `None` before a
    /// detail read.
    pub head_sha: Option<String>,
    /// The base commit the stored detail saw, and the start of that
    /// read: `PrDetailView::seen_base`.
    pub base: Option<(String, i64)>,
}

impl PrHandle {
    /// The base the stored detail saw, as `PrDetailView::seen_base`.
    pub fn seen_base(&self) -> Option<crate::xray::SeenBase<'_>> {
        self.base
            .as_ref()
            .map(|(oid, at_ms)| crate::xray::SeenBase {
                oid: oid.as_str(),
                at_ms: *at_ms,
            })
    }
}

/// A PR's summary and one more fact of it (#932). `None`: the PR is not
/// stored, or is of another host.
pub type WithSummary<T> = Option<(PrSummary, T)>;

/// What a PR's stored base drift is, without its counts (#932): what
/// `PrView::drift` is, as the open PR's drift read decides on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftKind {
    /// `Drift::NotRead`.
    NotRead {
        failed: Option<crate::drift::Failure>,
    },
    /// `Drift::Read`.
    Read,
}

/// One PR's handle (#932), in one statement. `None`: not stored, or of
/// another host, as `get_pr`.
pub(super) fn pr_handle(conn: &Connection, host: &Host, id: &PrId) -> Result<Option<PrHandle>> {
    if &id.host != host {
        return Ok(None);
    }
    counted("pr_handle");
    let repo = to_i64(id.repo_db_id, "repo ID")?;
    let number = to_i64(id.number, "PR number")?;
    // The head as `into_summary` gives it: only with a detail time.
    let row = conn
        .prepare_cached(
            "SELECT r.full_name, p.node_id,
                    CASE WHEN p.detail_fetched_at_ms IS NOT NULL THEN p.head_sha END,
                    d.base_oid, d.fetched_at_ms
             FROM pull_requests p
             JOIN repos r ON r.repo_db_id = p.repo_db_id
             LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
        )
        .and_then(|mut s| {
            s.query_row(params![repo, number], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read a PR's handle", e))?;
    Ok(row.map(
        |(full_name, node_id, head_sha, base_oid, fetched)| PrHandle {
            pr_ref: PrRef {
                host: host.clone(),
                full_name,
                number: id.number,
            },
            node_id,
            head_sha,
            base: base_oid.zip(fetched),
        },
    ))
}

/// `f` on a PR's summary (no body) and its `pk`, in one read
/// transaction (#932): the read `what` of one fact beside the summary.
/// `None`: not stored, or of another host, as `get_pr`.
fn with_summary<T>(
    conn: &Connection,
    host: &Host,
    id: &PrId,
    what: &'static str,
    f: impl FnOnce(&Connection, &PrSummary, i64) -> Result<T>,
) -> Result<WithSummary<T>> {
    if &id.host != host {
        return Ok(None);
    }
    counted(what);
    let (repo, number) = (
        to_i64(id.repo_db_id, "repo ID")?,
        to_i64(id.number, "PR number")?,
    );
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let sql = format!(
        "SELECT {LIST_COLUMNS}, p.pk FROM pull_requests p
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE p.repo_db_id = ?1 AND p.number = ?2"
    );
    // Cached: the open PR's refresh runs four of these every 15 s.
    let row = tx
        .prepare_cached(&sql)
        .and_then(|mut s| {
            s.query_row(params![repo, number], |row| {
                Ok((raw(row), row.get::<_, i64>(COLUMN_COUNT)?))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read PR summary", e))?;
    let read = match row {
        None => None,
        Some((raw, pk)) => {
            let summary = raw?.into_summary(host)?;
            // Each fact in the same read as the summary.
            let conn: &Connection = &tx;
            let fact = f(conn, &summary, pk)?;
            Some((summary, fact))
        }
    };
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(read)
}

/// A PR's summary and its stored changes since my review, as
/// `PrView::since_review` (#932).
pub(super) fn pr_since_review(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<WithSummary<Option<crate::review::SinceReview>>> {
    with_summary(conn, host, id, "pr_since_review", |conn, summary, pk| {
        since_review(conn, pk, summary.details.as_ref())
    })
}

/// A PR's summary, and how many files its stored list holds and how
/// many GitHub counts, when a list is stored for its head and base: as
/// `PrView::files` (`files.len()`, `total`), without the files (#932).
pub(super) fn pr_file_count(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<WithSummary<Option<(u64, u64)>>> {
    with_summary(conn, host, id, "pr_file_count", |conn, _, pk| {
        file_count(conn, pk)
    })
}

/// A PR's summary and what its stored base drift is (#932), as
/// `PrView::drift` without the counts.
pub(super) fn pr_drift_kind(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<WithSummary<Option<DriftKind>>> {
    with_summary(conn, host, id, "pr_drift_kind", |conn, summary, pk| {
        let Some(target) = crate::drift::Target::of(summary) else {
            return Ok(None);
        };
        Ok(Some(match drift_row(conn, pk, &target)? {
            DriftRow::NotRead(failed) => DriftKind::NotRead { failed },
            DriftRow::Read { .. } => DriftKind::Read,
        }))
    })
}

/// A merged PR with no landing, as the read of its first release asks for
/// it (#42), by the facts its standing rests on.
pub(super) fn first_release_target(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<crate::first_release::Target>> {
    let found = with_summary(conn, host, id, "first_release", |conn, summary, pk| {
        let facts = &mut RowFacts::default();
        let (detail, landing) = standing_facts(conn, id, summary, pk, Words::Standing, facts)?;
        let (Some(detail), Some(landing)) = (detail, landing) else {
            return Ok(None);
        };
        let merged_at_ms = detail.life.as_ref().and_then(|l| l.merged_at_ms);
        let (Some(Some(merge_oid)), Some(merged_at_ms)) = (detail.merge_oid, merged_at_ms) else {
            return Ok(None);
        };
        if !landing.commits.is_empty() {
            return Ok(None);
        }
        let repo = to_i64(id.repo_db_id, "repo ID")?;
        let repo_node_id = conn
            .prepare_cached("SELECT node_id FROM repos WHERE repo_db_id = ?1")
            .and_then(|mut s| s.query_row([repo], |r| r.get(0)))
            .map_err(|e| Error::cache("read a repo", e))?;
        Ok(Some(crate::first_release::Target {
            id: id.clone(),
            repo_node_id,
            merge_oid,
            merged_at_ms,
            stored: landing.first_release,
        }))
    })?;
    Ok(found.and_then(|(_, target)| target))
}

/// The stored first releases of merged PRs (#42): `?1` is a JSON list of
/// `[repo ID, number, merge commit]`. A row for another merge commit is
/// not this PR's.
const FIRST_RELEASES_SQL: &str = "
SELECT p.repo_db_id, p.number, f.answer, f.tag, f.tag_at_ms, f.tag_is_pre, f.pre_tag,
       f.pre_at_ms, f.read_at_ms
FROM json_each(?1) j
CROSS JOIN pull_requests p ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
CROSS JOIN pr_first_release f ON f.pr_pk = p.pk AND f.merge_oid = j.value ->> 2";

/// `FIRST_RELEASES_SQL` by repo and number.
fn first_releases(
    conn: &Connection,
    wanted: &[(&PrId, &str)],
) -> Result<std::collections::HashMap<(u64, u64), crate::first_release::FirstRelease>> {
    use crate::first_release::{Answer, FirstRelease, Named};
    let mut out = std::collections::HashMap::new();
    if wanted.is_empty() {
        return Ok(out);
    }
    let keys = (wanted.iter())
        .map(|(id, merge)| {
            let (repo, number) = (id.repo_db_id, id.number);
            Ok((
                to_i64(repo, "repo ID")?,
                to_i64(number, "PR number")?,
                *merge,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let keys = serde_json::to_string(&keys).map_err(|e| Error::Internal(e.to_string()))?;
    let named = |r: &rusqlite::Row<'_>, at: usize| -> rusqlite::Result<Option<Named>> {
        let name: Option<String> = r.get(at)?;
        let at_ms = r.get(at + 1)?;
        Ok(name.map(|name| Named { name, at_ms }))
    };
    let rows = conn
        .prepare_cached(FIRST_RELEASES_SQL)
        .and_then(|mut s| {
            s.query_map([keys], |r| {
                Ok((
                    (r.get::<_, i64>(0)?, r.get::<_, i64>(1)?),
                    (r.get::<_, String>(2)?, named(r, 3)?, r.get::<_, bool>(5)?),
                    (named(r, 6)?, r.get::<_, i64>(8)?),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read first releases", e))?;
    for ((repo, number), (answer, tag, pre), (prerelease, read_at_ms)) in rows {
        let answer = match (answer.as_str(), tag) {
            ("released", Some(release)) => Answer::Released { release, pre },
            ("not_yet", None) => Answer::NotYet,
            ("no_releases", None) => Answer::NoReleases,
            ("not_known", None) => Answer::NotKnown,
            _ => return Err(corrupt("first release", &answer)),
        };
        out.insert(
            (positive(repo, "repo ID")?, positive(number, "PR number")?),
            FirstRelease {
                answer,
                prerelease,
                read_at_ms,
            },
        );
    }
    Ok(out)
}

/// A PR's summary and whether it waits for a review (#932): whether
/// `get_pr` fills `PrView::review_wait`. Its standing comes from the
/// facts a standing rests on (`Words::Standing`), as Following reads
/// them, as of `now_ms`.
pub(super) fn pr_waits_for_review(
    conn: &Connection,
    host: &Host,
    id: &PrId,
    now_ms: i64,
) -> Result<WithSummary<bool>> {
    with_summary(
        conn,
        host,
        id,
        "pr_waits_for_review",
        |conn, summary, pk| {
            // Only an open PR can be in review, and a PR approved or sent
            // back waits on its author: `review_wait::waits` is false
            // whatever the standing, so its facts are not read.
            let decision = summary.details.as_ref().and_then(|d| d.review().flatten());
            if summary.state != PrState::Open
                || matches!(
                    decision,
                    Some(ReviewDecision::Approved | ReviewDecision::ChangesRequested)
                )
            {
                return Ok(false);
            }
            let (detail, landing) = standing_facts(
                conn,
                id,
                summary,
                pk,
                Words::Standing,
                &mut RowFacts::default(),
            )?;
            let standing = crate::standing::of(&crate::standing::Facts {
                summary,
                detail: detail.as_ref(),
                landing: landing.as_ref(),
                merged_at_ms: None,
                now_ms,
            });
            Ok(crate::review_wait::waits(standing.stage, decision))
        },
    )
}

/// Each stored PR of the census, by repo ID and number.
pub(super) type CensusStored =
    std::collections::HashMap<(u64, u64), (PrSummary, Option<PrDetailView>)>;

/// The stored summary (no body) and detail of every PR the stored census
/// lists, as the PR view reads them (#661: an end in the detail of a PR
/// whose fetch said open is of an earlier close), keyed by repo ID and
/// number. For Shipped's standing (NEX-440). One statement: one per row
/// parsed `LIST_COLUMNS` 1,300 times, about 100 ms.
pub(super) fn census_summaries_and_details(conn: &Connection, host: &Host) -> Result<CensusStored> {
    let sql = format!(
        "SELECT {LIST_COLUMNS}, p.pk FROM census_prs c
         CROSS JOIN pull_requests p ON p.repo_db_id = c.repo_db_id AND p.number = c.number
         JOIN repos r ON r.repo_db_id = p.repo_db_id"
    );
    let mut q = conn
        .prepare(&sql)
        .map_err(|e| Error::cache("read census PR summaries", e))?;
    let found = q
        .query_map([], |row| Ok((raw(row), row.get::<_, i64>(COLUMN_COUNT)?)))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read census PR summaries", e))?;
    let mut out = std::collections::HashMap::with_capacity(found.len());
    for (raw, pk) in found {
        let summary = raw?.into_summary(host)?;
        let mut detail = pr_detail(conn, pk)?;
        if summary.state != PrState::Open
            && let Some(life) = detail.as_mut().and_then(|d| d.life.as_mut())
            && fetched_open(conn, pk)?
        {
            (life.merged_at_ms, life.closed_at_ms) = (None, None);
        }
        out.insert(
            (summary.id.repo_db_id, summary.id.number),
            (summary, detail),
        );
    }
    Ok(out)
}

fn pr_head(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<(PrSummary, String, i64, String)>> {
    let sql = format!(
        "SELECT {COLUMNS}, p.pk, p.node_id FROM pull_requests p
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE p.repo_db_id = ?1 AND p.number = ?2"
    );
    let raw = conn
        .query_row(
            &sql,
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |row| {
                Ok((
                    raw(row),
                    row.get::<_, i64>(COLUMN_COUNT)?,
                    row.get::<_, String>(COLUMN_COUNT + 1)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read pull request", e))?;
    raw.map(|(raw, pk, node_id)| {
        let (summary, body) = raw?.into_summary_and_body(host)?;
        Ok((summary, body, pk, node_id))
    })
    .transpose()
}

/// Read only what a preview uses, in one account-scoped snapshot.
pub(super) fn get_pr_preview(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<PrPreview>> {
    if &id.host != host {
        return Ok(None);
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin preview read", e))?;
    let preview = pr_head(&tx, host, id)?
        .map(|(summary, body, pk, _)| {
            Ok::<_, Error>(PrPreview {
                summary,
                doc: std::sync::Arc::new(crate::markdown::Doc::parse(&body)),
                detail: pr_detail(&tx, pk)?.map(std::sync::Arc::new),
            })
        })
        .transpose()?;
    tx.commit()
        .map_err(|e| Error::cache("end preview read", e))?;
    Ok(preview)
}

fn get_pr_in(conn: &Connection, host: &Host, id: &PrId, now_ms: i64) -> Result<Option<PrView>> {
    match pr_head(conn, host, id)? {
        None => Ok(None),
        Some((summary, body, pk, node_id)) => {
            let since_review = since_review(conn, pk, summary.details.as_ref())?;
            let (detail, mut landing) = standing_facts(
                conn,
                id,
                &summary,
                pk,
                Words::Read,
                &mut RowFacts::default(),
            )?;
            // How often the repo releases, beside "not released" (#669):
            // only for a change that landed. Following does not read it.
            // While no release holds it, what waits on its branch too
            // (NEX-407), from the same list.
            if let Some(l) = landing.as_mut().filter(|l| !l.commits.is_empty()) {
                let repo = to_i64(id.repo_db_id, "repo ID")?;
                let state = tag_state(conn, repo)?;
                let tags = release_tags(conn, repo)?;
                l.rhythm = Some(rhythm_of(repo, &tags, &state)?);
                if l.waits_for_release() {
                    l.unreleased = Some(branch_unreleased(conn, repo, &tags, &state, now_ms)?);
                }
            }
            // Parsed here, off the UI loop (NEX-161, NEX-243).
            let doc = std::sync::Arc::new(crate::markdown::Doc::parse(&body));
            let code = std::sync::Arc::new(bodies_code(detail.as_ref()));
            let files = file_list(conn, pk)?;
            let overlap = match &files {
                Some(own) if summary.state == PrState::Open => {
                    Some(pr_overlap(conn, host, pk, &summary, own)?)
                }
                _ => None,
            };
            let drift = base_drift(conn, pk, &summary, files.as_ref())?;
            Ok(Some(PrView {
                summary,
                body,
                doc,
                code,
                node_id,
                detail,
                since_review,
                landing,
                files: files.map(std::sync::Arc::new),
                overlap,
                drift,
                // `get_pr` fills it; `ci_board` keeps only the detail.
                standing: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            }))
        }
    }
}

/// What a PR's standing rests on besides its row (`standing::of`): its
/// detail and, once it landed, its landing. The PR view and Following read them
/// by this one rule.
fn standing_facts(
    conn: &Connection,
    id: &PrId,
    summary: &PrSummary,
    pk: i64,
    words: Words,
    facts: &mut RowFacts<'_>,
) -> Result<(Option<PrDetailView>, Option<crate::landed::PrLanding>)> {
    let detail = pr_detail_with(conn, pk, words)?;
    standing_facts_of(conn, id, summary, pk, detail, facts)
}

/// `standing_facts` on a `detail` read already: the detail as a
/// standing reads it (`ended_detail`), and the landing of a PR that
/// landed (`landing_of_ended`).
fn standing_facts_of(
    conn: &Connection,
    id: &PrId,
    summary: &PrSummary,
    pk: i64,
    detail: Option<PrDetailView>,
    facts: &mut RowFacts<'_>,
) -> Result<(Option<PrDetailView>, Option<crate::landed::PrLanding>)> {
    let detail = ended_detail(conn, summary, pk, detail)?;
    let landing = match summary.state {
        PrState::Open => None,
        state => {
            let merge = merge_of(state, detail.as_ref());
            landing_of_ended(state, pr_landing_in(conn, id, merge, facts)?)
        }
    };
    Ok((detail, landing))
}

/// The merge commit of an ended PR, to find its landing by: GitHub gives
/// none for a PR that it did not merge.
fn merge_of(state: PrState, detail: Option<&PrDetailView>) -> Option<&str> {
    (detail?.merge_oid.as_ref()?.as_deref()).filter(|_| state == PrState::Merged)
}

/// The landing that an ended PR's standing rests on. A merged one's always:
/// with no commit it says why. A closed one's only with a commit
/// (`journey::landed`): else the PR was closed without one.
pub(super) fn landing_of_ended(
    state: PrState,
    landing: crate::landed::PrLanding,
) -> Option<crate::landed::PrLanding> {
    crate::journey::landed(state, Some(&landing)).then_some(landing)
}

/// A PR's detail as its standing reads it (`standing_facts`, `:next`'s
/// `next_standings`): the fetch said open, and the PR ended since (#661):
/// an end in the detail is of an earlier close, before a reopen.
fn ended_detail(
    conn: &Connection,
    summary: &PrSummary,
    pk: i64,
    mut detail: Option<PrDetailView>,
) -> Result<Option<PrDetailView>> {
    if let Some(d) = detail.as_mut()
        && reopened(conn, summary, pk, d)?
    {
        drop_end(d);
    }
    Ok(detail)
}

/// Whether `ended_detail` drops the end in a PR's `detail`: it ended,
/// the detail holds its life, and the stored fetch said open (#661).
fn reopened(
    conn: &Connection,
    summary: &PrSummary,
    pk: i64,
    detail: &PrDetailView,
) -> Result<bool> {
    Ok(summary.state != PrState::Open && detail.life.is_some() && fetched_open(conn, pk)?)
}

/// `ended_detail`'s change to a `reopened` detail.
fn drop_end(detail: &mut PrDetailView) {
    if let Some(life) = detail.life.as_mut() {
        (life.merged_at_ms, life.closed_at_ms) = (None, None);
    }
}

/// How long a change of mine stays followed after its merge or close
/// (`docs/specs/follow.md`, section 2).
pub const FOLLOWED_AFTER_END_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// What is followed, in one read (NEX-438, `docs/specs/follow.md`,
/// section 2): my PRs by themselves (stored PRs whose author is the
/// account, open, or ended in the last 30 days), and the changes of
/// `choices` on this host, each with its standing as of `now_ms`. At most
/// `followed::LIMIT` followed: the ended ones leave first, the oldest end
/// first; `held_out` counts the rest. Muted rows are in it, with no
/// standing, and count toward neither. A row whose stage waits on a
/// review, main CI or a release has how long that usually takes
/// (`FollowedRow::waits`, #669, #903), from one measure of its repo.
pub(super) fn followed(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<crate::followed::FollowedView> {
    followed_read(conn, host, login, choices, now_ms, true)
}

/// `followed`; with `waits`, each row's `FollowedRow::waits` too.
fn followed_read(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
    waits: bool,
) -> Result<crate::followed::FollowedView> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let mut needs = waits.then(std::collections::HashMap::new);
    let mut view = followed_rows(
        &tx,
        host,
        login,
        choices,
        now_ms,
        &mut Vec::new(),
        needs.as_mut(),
    )?;
    if let Some(needs) = &needs {
        followed_waits(&tx, &mut view.rows, needs, now_ms)?;
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(view)
}

/// What `gic status` reads of what is followed (NEX-440), in one read:
/// the view without `waits`, which the line never shows, and when the
/// last good read of `:next`'s search for my PRs started. `None`: it
/// never read whole, so no read says what is mine.
pub(super) fn followed_for_status(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<(crate::followed::FollowedView, Option<i64>)> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let view = followed_rows(&tx, host, login, choices, now_ms, &mut Vec::new(), None)?;
    let mine = crate::next::Source::Mine.section().key;
    let mine_read_ms = sync_status(&tx, &mine)?.and_then(|s| s.last_synced_at_ms);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok((view, mine_read_ms))
}

/// What a followed row waits on (#669, #903): the stage, the repo it
/// waits in (an issue's fix's), at `main_ci` the commit that waits and the
/// branch, and in review the base.
struct WaitNeed {
    repo_db_id: u64,
    stage: crate::standing::Stage,
    waiting: Option<crate::main_ci_time::Waiting>,
    branch: Option<String>,
    /// The branch the PR targets, as stored. `None`: not known.
    base: Option<String>,
}

impl WaitNeed {
    /// What row `f` waits on, as `followed_pr` read it in repo
    /// `repo_db_id`: only a stage that waits on main CI or a release, or
    /// on a review (`review_wait::waits`, as `get_pr` decides it), and
    /// not after its path ended.
    fn of(repo_db_id: u64, f: &FollowedPr, now_ms: i64) -> Option<Self> {
        use crate::standing::Stage;
        let stage = f.standing.as_ref()?.stage;
        let details = f.pr.details.as_ref();
        let decision = details.and_then(|d| d.review().flatten());
        let waits = matches!(stage, Stage::MainCi | Stage::Unreleased)
            || crate::review_wait::waits(stage, decision);
        (waits && !f.past_end(now_ms)).then(|| Self {
            repo_db_id,
            stage,
            waiting: f.waiting.clone(),
            branch: f.branch.clone(),
            base: details.and_then(|d| d.base_ref.clone()),
        })
    }
}

/// Each row's `waits` (#669, #903): its repo's main CI time at `main_ci`,
/// its repo's release rhythm while `unreleased`, its repo's review wait
/// into its base while it waits for review. Each repo is measured once,
/// for all its rows that need it (the review wait once per repo and
/// base): bounded reads per repo, never per row.
fn followed_waits(
    conn: &Connection,
    rows: &mut [crate::followed::FollowedRow],
    needs: &std::collections::HashMap<crate::follows::Key, WaitNeed>,
    now_ms: i64,
) -> Result<()> {
    use crate::followed::{Waits, What};
    use crate::follows::Key;
    use crate::main_ci_time::{Expected, PushRun};
    use crate::standing::Stage;
    use std::collections::HashMap;
    use std::collections::hash_map::Entry;
    let mut main_ci: HashMap<u64, (Vec<PushRun>, Expected)> = HashMap::new();
    let mut rhythm: HashMap<u64, crate::release_rhythm::Rhythm> = HashMap::new();
    // Keyed on the base in `needs`: a lookup allocates no key.
    let mut review: HashMap<(u64, &str), crate::review_wait::Wait> = HashMap::new();
    for row in rows {
        let key = match &row.what {
            What::Pr(id, _) => Key::Pr(id.clone()),
            What::Issue(id, _) => Key::Issue(id.clone()),
        };
        let Some(need) = needs.get(&key) else {
            continue;
        };
        let repo = need.repo_db_id;
        row.waits = match need.stage {
            Stage::MainCi => {
                let (runs, expected) = match main_ci.entry(repo) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(match push_runs(conn, repo)? {
                        Some((runs, list)) => {
                            let e = Expected::of(&runs, list, None, now_ms)
                                .map_err(|e| Error::Internal(e.to_string()))?;
                            (runs, e)
                        }
                        None => (Vec::new(), Expected::NotRead),
                    }),
                };
                Some(Waits::MainCi {
                    expected: Box::new(expected.waiting(runs, need.waiting.as_ref())),
                    branch: need.branch.clone(),
                })
            }
            Stage::Unreleased => {
                let rhythm = match rhythm.entry(repo) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(repo_rhythm(conn, to_i64(repo, "repo ID")?)?),
                };
                Some(Waits::Release(rhythm.clone()))
            }
            // `WaitNeed::of` takes this stage only while it waits for a
            // review. With no stored base, not read: as `get_pr`.
            Stage::Review => Some(Waits::Review(Box::new(match &need.base {
                Some(base) => match review.entry((repo, base.as_str())) {
                    Entry::Occupied(e) => e.into_mut().clone(),
                    Entry::Vacant(e) => e.insert(review_wait(conn, repo, base)?).clone(),
                },
                None => crate::review_wait::Wait::NotRead,
            }))),
            _ => None,
        };
    }
    Ok(())
}

/// What a read found of one followed change for the log's pass
/// (`follow_log::Found`): an issue's is its fix's. `None`: an issue that
/// is read and not muted, with no fix whose facts were read: the pass
/// keeps a row for it all the same, so the prune keeps the issue (review
/// of #890).
pub(super) type ChangeFacts = (crate::follows::Key, Option<crate::follow_log::Found>);

/// `followed`, inside a transaction the caller holds: the log's pass reads
/// it in its own write. The facts of each row it reads a standing for go
/// to `facts` (not muted, not held out unread). No row has its `waits`.
pub(super) fn followed_in(
    tx: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
    facts: &mut Vec<ChangeFacts>,
) -> Result<crate::followed::FollowedView> {
    followed_rows(tx, host, login, choices, now_ms, facts, None)
}

/// `followed_in`; what each row read waits on goes to `needs`, when asked
/// (`WaitNeed`).
fn followed_rows(
    tx: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
    facts: &mut Vec<ChangeFacts>,
    mut needs: Option<&mut std::collections::HashMap<crate::follows::Key, WaitNeed>>,
) -> Result<crate::followed::FollowedView> {
    use crate::followed::{FollowedRow, FollowedView, What};
    use crate::follows::Key;
    use crate::standing::Follow;
    let limit = crate::followed::LIMIT;
    let set = followed_set(tx, host, login, choices, now_ms)?;
    // What the rows' landings share, read once for the whole read (#897).
    let mut row_facts = RowFacts::default();
    // A follow of a PR in `mine` (#865): it holds once the PR is no longer
    // followed by itself.
    let chose_follow = |key: &Key| {
        choices.iter().any(|(text, c)| {
            c.how == crate::follows::How::Follow && Key::parse(text).as_ref() == Some(key)
        })
    };
    // A standing is read for at most twice the limit; the rest is held
    // out unread.
    let mut read = 0;
    let mut unread = 0u64;
    let mut kept = Vec::new();
    for (key, follow, _) in set {
        if follow != Follow::Muted {
            if read == 2 * limit {
                unread += 1;
                continue;
            }
            read += 1;
        }
        kept.push((key, follow));
    }
    // The stored rows of the PRs it reads, in one statement (#963).
    let mut stored = followed_prs(
        tx,
        host,
        kept.iter().filter_map(|(key, _)| match key {
            Key::Pr(id) => Some(id),
            Key::Issue(_) => None,
        }),
    )?;
    let mut rows = Vec::new();
    for (key, mut follow) in kept {
        let muted = follow == Follow::Muted;
        let row = match key {
            Key::Pr(id) => {
                let found = stored.remove(&(id.repo_db_id, id.number));
                let (pr, standing, past_end, title) =
                    match followed_pr_of(tx, &id, found, now_ms, !muted, &mut row_facts)? {
                        Some(f) => {
                            // 30 days after its end its path ended (one rule
                            // with `*`, #865): mine is then no longer followed
                            // by itself. A mute of it does nothing, a follow of
                            // it holds, a chosen one stays.
                            let past_end = f.past_end(now_ms);
                            if past_end && follow != Follow::Chosen {
                                if follow == Follow::Auto && chose_follow(&Key::Pr(id.clone())) {
                                    follow = Follow::Chosen;
                                } else {
                                    continue;
                                }
                            }
                            if let Some(need) =
                                needs.as_mut().zip(WaitNeed::of(id.repo_db_id, &f, now_ms))
                            {
                                need.0.insert(Key::Pr(id.clone()), need.1);
                            }
                            if let Some(found) = f.found {
                                facts.push((Key::Pr(id.clone()), Some(found)));
                            }
                            (Some(Box::new(f.pr)), f.standing, past_end, None)
                        }
                        // Not stored: what Landed knows of it (#897), by the
                        // same end.
                        None => match landed_only(tx, &id, now_ms, &mut row_facts)? {
                            Some(l) => {
                                let past_end = l.past_end(now_ms);
                                if past_end && follow != Follow::Chosen {
                                    if follow == Follow::Auto && chose_follow(&Key::Pr(id.clone()))
                                    {
                                        follow = Follow::Chosen;
                                    } else {
                                        continue;
                                    }
                                }
                                let standing = (!muted).then_some(l.standing);
                                (None, standing, past_end, l.title)
                            }
                            None => (None, None, false, None),
                        },
                    };
                let repo = match &pr {
                    Some(pr) => pr.pr_ref.full_name.clone(),
                    None => repo_name(tx, id.repo_db_id)?.unwrap_or_default(),
                };
                FollowedRow {
                    what: What::Pr(id, pr),
                    repo,
                    follow,
                    past_end,
                    standing,
                    title,
                    waits: None,
                    fix_row: None,
                }
            }
            Key::Issue(id) => {
                let issue = super::issues::issue(tx, host, &id)?;
                let fix = issue.as_ref().and_then(|i| fix_pr(host, i));
                let mut logged = false;
                let mut fix_row = None;
                let (standing, past_end) = match fix {
                    Some(pr) if !muted => {
                        let f = followed_pr(tx, host, &pr, now_ms, true, &mut row_facts)?;
                        if let Some(found) = f.as_ref().and_then(|f| f.found.clone()) {
                            facts.push((Key::Issue(id.clone()), Some(found)));
                            logged = true;
                        }
                        match f {
                            Some(f) => {
                                if let Some(need) =
                                    needs.as_mut().zip(WaitNeed::of(pr.repo_db_id, &f, now_ms))
                                {
                                    need.0.insert(Key::Issue(id.clone()), need.1);
                                }
                                let past_end = f.past_end(now_ms);
                                fix_row = Some(Box::new(f.pr));
                                (f.standing, past_end)
                            }
                            // A fix that is not stored: what Landed knows.
                            None => match landed_only(tx, &pr, now_ms, &mut row_facts)? {
                                Some(l) => {
                                    let past_end = l.past_end(now_ms);
                                    (Some(l.standing), past_end)
                                }
                                None => (None, false),
                            },
                        }
                    }
                    _ => (None, false),
                };
                if !muted && !logged {
                    facts.push((Key::Issue(id.clone()), None));
                }
                let repo = match &issue {
                    Some(i) => i.record.repo.full_name.clone(),
                    None => repo_name(tx, id.repo_db_id)?.unwrap_or_default(),
                };
                let fixes_at_ms = issue.as_ref().and_then(|i| i.fixes_at_ms);
                let mut row = FollowedRow {
                    what: What::Issue(id, issue.map(Box::new)),
                    repo,
                    follow,
                    past_end,
                    standing,
                    title: None,
                    waits: None,
                    fix_row,
                };
                let ended = row.ended();
                row.standing = issue_standing(row.standing.take(), fixes_at_ms, ended, now_ms);
                row
            }
        };
        rows.push(row);
    }
    let held_out = hold_out(&mut rows) + unread;
    let key = |r: &FollowedRow| match &r.what {
        What::Pr(id, _) => Key::Pr(id.clone()),
        What::Issue(id, _) => Key::Issue(id.clone()),
    };
    rows.sort_by_cached_key(key);
    Ok(FollowedView {
        rows,
        read_at_ms: Some(now_ms),
        held_out: Some(held_out),
        problem: None,
    })
}

/// An issue's standing: its fix's, `fix`. Which PR the fix is rests on
/// the read of the closing PRs at `fixes_at_ms` (#900): until the row
/// ends (`ended`), the standing is as old as that read too. An end stays
/// an end. The one rule of Following and of `:next`'s issue rows (#962).
fn issue_standing(
    fix: Option<crate::standing::Standing>,
    fixes_at_ms: Option<i64>,
    ended: bool,
    now_ms: i64,
) -> Option<crate::standing::Standing> {
    match fixes_at_ms.filter(|_| !ended) {
        Some(at) => fix.map(|s| s.resting_on(at, crate::standing::FIXES_OLD_MS, now_ms)),
        None => fix,
    }
}

/// The PR an issue follows (`docs/specs/follow.md`, section 4): its
/// fix, the PR that `issues::fix_of` shows. `None`: no PR shows. The one
/// rule of Following and of `:next`'s issue rows (#962).
fn fix_pr(host: &Host, issue: &crate::cache::StoredIssue) -> Option<PrId> {
    let fixes = issue.record.fixes.as_ref()?;
    let crate::issues::Fix::Pr { at, .. } = crate::issues::fix_of(Some(fixes)) else {
        return None;
    };
    let fix = fixes.prs.get(at)?;
    Some(PrId {
        host: host.clone(),
        repo_db_id: fix.repo.db_id,
        number: fix.number,
    })
}

/// What is followed and how, before any row is read: my PRs
/// (`my_prs`) and the choices, on this host, in the order of the read's
/// room: mine as `my_prs` gave them (the open first), then the chosen
/// ones. One set for the Following read and the world sync's (#871).
fn followed_set(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<Vec<(crate::follows::Key, crate::standing::Follow, Option<i64>)>> {
    use crate::follows::Key;
    let window = now_ms - FOLLOWED_AFTER_END_MS;
    let mine = my_prs(conn, host, login, window, 2 * crate::followed::LIMIT)?;
    // Another host's key names nothing in this cache.
    let on_host = |k: &Key| match k {
        Key::Pr(id) => id.host == *host,
        Key::Issue(id) => id.host == *host,
    };
    let mut set: Vec<_> = (crate::follows::set(&mine, choices).into_iter())
        .filter(|(k, ..)| on_host(k))
        .collect();
    let rank: std::collections::HashMap<&PrId, usize> =
        mine.iter().enumerate().map(|(i, id)| (id, i)).collect();
    set.sort_by_key(|(k, ..)| match k {
        Key::Pr(id) => rank.get(id).copied().unwrap_or(usize::MAX),
        Key::Issue(_) => usize::MAX,
    });
    Ok(set)
}

/// The PRs that are followed and not muted (#928), as many as `followed`
/// reads (twice the limit): mine by themselves and those the follow file
/// chose. An issue's fix is not one of them.
pub(super) fn followed_pr_ids(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<Vec<PrId>> {
    use crate::follows::Key;
    use crate::standing::Follow;
    let set = followed_set(conn, host, login, choices, now_ms)?;
    Ok(set
        .into_iter()
        .filter(|(_, follow, _)| *follow != Follow::Muted)
        .take(2 * crate::followed::LIMIT)
        .filter_map(|(key, ..)| match key {
            Key::Pr(id) => Some(id),
            Key::Issue(_) => None,
        })
        .collect())
}

/// Followed open PRs with no detail of what their list row shows (#670):
/// no detail, one of another head, or one from before the PR's last
/// update. A merge queue and a draft's end stand only in the detail.
/// Newest update first.
pub(super) fn follow_details_behind(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<Vec<crate::followed::Behind>> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let ids = followed_pr_ids(&tx, host, login, choices, now_ms)?;
    let mut out = Vec::new();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT p.node_id, p.updated_at_ms FROM pull_requests p
                 LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk
                 WHERE p.repo_db_id = ?1 AND p.number = ?2 AND p.state = 'open'
                   AND (d.pr_updated_at_ms IS NULL
                        OR d.pr_updated_at_ms < p.updated_at_ms
                        OR (p.head_sha IS NOT NULL AND d.head_oid IS NOT p.head_sha))",
            )
            .map_err(|e| Error::cache("prepare the followed details", e))?;
        for id in ids {
            let key = params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ];
            let row: Option<(String, i64)> = stmt
                .query_row(key, |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(|e| Error::cache("read a followed PR's detail time", e))?;
            if let Some((node_id, updated_at_ms)) = row {
                out.push(crate::followed::Behind {
                    id,
                    node_id,
                    updated_at_ms,
                });
            }
        }
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    out.sort_by_key(|b| std::cmp::Reverse(b.updated_at_ms));
    Ok(out)
}

/// The issues that are followed, not muted and not ended (#900), as
/// `followed` reads them (twice the limit, in the set's order), with how
/// each is followed: the world sync reads their closing PRs again. A row
/// ends by `FollowedRow::ended`, with its fix's stage read as
/// `followed_repos` reads it. A read only: the reader thread runs it, and
/// the claim asks `issue_ended` again for the issues it takes.
pub(super) fn followed_issue_ids(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<Vec<(gic_proto::IssueId, crate::standing::Follow)>> {
    use crate::follows::Key;
    use crate::standing::Follow;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let set = followed_set(&tx, host, login, choices, now_ms)?;
    let mut row_facts = RowFacts::default();
    let mut ids = Vec::new();
    let read = (set.into_iter())
        .filter(|(_, follow, _)| *follow != Follow::Muted)
        .take(2 * crate::followed::LIMIT);
    for (key, follow, _) in read {
        let Key::Issue(id) = key else {
            continue;
        };
        if !issue_ended(&tx, host, id.clone(), follow, now_ms, &mut row_facts)? {
            ids.push((id, follow));
        }
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(ids)
}

/// Whether the row of followed issue `id` has ended (`FollowedRow::ended`),
/// as `followed_repos` reads it (`issue_probe`), in the caller's
/// transaction.
pub(super) fn issue_ended(
    tx: &Connection,
    host: &Host,
    id: gic_proto::IssueId,
    follow: crate::standing::Follow,
    now_ms: i64,
    row_facts: &mut RowFacts<'_>,
) -> Result<bool> {
    let (row, stage) = issue_probe(tx, host, id, follow, now_ms, row_facts)?;
    Ok(row.ended_at(stage))
}

/// A followed issue as the world sync reads it (#871): its row, with no
/// standing, and its fix's stage and whether that ended, as `followed`
/// reads them. `None`: no fix, or its standing is not known. An open fix
/// has not ended, at any of its stages (#900): its standing is not
/// computed, and `Review` stands for its stage; `ended_at` asks only
/// whether the stage ended or lost the fix, and no open stage does.
fn issue_probe(
    tx: &Connection,
    host: &Host,
    id: gic_proto::IssueId,
    follow: crate::standing::Follow,
    now_ms: i64,
    row_facts: &mut RowFacts<'_>,
) -> Result<(
    crate::followed::FollowedRow,
    Option<(crate::standing::Stage, bool)>,
)> {
    use crate::followed::{FollowedRow, What};
    let issue = super::issues::issue(tx, host, &id)?;
    let probe = FollowedRow {
        what: What::Issue(id, issue.map(Box::new)),
        repo: String::new(),
        follow,
        past_end: false,
        standing: None,
        title: None,
        waits: None,
        fix_row: None,
    };
    let (stage, past_end) = match probe.fix_pr() {
        Some(fix) => {
            let pr = PrId {
                host: host.clone(),
                repo_db_id: fix.repo.db_id,
                number: fix.number,
            };
            // As `followed_repos` does for a PR: an open one has not
            // ended, so no standing is computed.
            if pr_state(tx, &pr)? == Some(PrState::Open) {
                let open = (crate::standing::Stage::Review, false);
                return Ok((
                    FollowedRow {
                        past_end: false,
                        ..probe
                    },
                    Some(open),
                ));
            }
            match followed_pr(tx, host, &pr, now_ms, true, row_facts)? {
                Some(f) if f.may_land(now_ms) => {
                    (Some((crate::standing::Stage::Review, false)), false)
                }
                Some(f) => (
                    f.standing.as_ref().map(|s| (s.stage, s.ended())),
                    f.past_end(now_ms),
                ),
                None => match landed_only(tx, &pr, now_ms, row_facts)? {
                    Some(l) => (
                        Some((l.standing.stage, l.standing.ended())),
                        l.past_end(now_ms),
                    ),
                    None => (None, false),
                },
            }
        }
        None => (None, false),
    };
    Ok((FollowedRow { past_end, ..probe }, stage))
}

/// My PRs, at most `room`: open, or whose last change is after `since`,
/// by the host's update or by gic's read of its state (a state read
/// changes no `updated_at_ms`, #661). The open first, then the newest;
/// then those only Landed knows (#897). A rough cut: `followed` decides
/// the 30 days by the end itself.
fn my_prs(
    conn: &Connection,
    host: &Host,
    login: &str,
    since: i64,
    room: usize,
) -> Result<Vec<PrId>> {
    let room = i64::try_from(room).unwrap_or(i64::MAX);
    let mut stmt = conn
        .prepare_cached(
            "SELECT repo_db_id, number FROM pull_requests
             WHERE author_login = ?1 COLLATE NOCASE
               AND (state = 'open'
                    OR max(updated_at_ms, coalesce(state_read_ms, 0)) >= ?2)
             ORDER BY state = 'open' DESC, updated_at_ms DESC, pk DESC
             LIMIT ?3",
        )
        .map_err(|e| Error::cache("prepare my PRs", e))?;
    let rows = stmt
        .query_map(params![login, since, room], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| Error::cache("read my PRs", e))?;
    let mut found = Vec::new();
    for row in rows {
        found.push(row.map_err(|e| Error::cache("read my PR", e))?);
    }
    // My PRs no section stored (#897): a landing in the window whose PR's
    // author is me, as Landed read it. A stored PR is its own read: its
    // author decides, above. The newest first, in the room left.
    let left = room - i64::try_from(found.len()).unwrap_or(room);
    if left > 0 {
        let mut stmt = conn
            .prepare_cached(
                "SELECT c.repo_db_id, c.pr_number, max(e.occurred_at_ms) AS at
                 FROM events e
                 JOIN landed_commits c ON c.event_key = e.event_key
                 WHERE e.occurred_at_ms >= ?2
                   AND c.pr_state = 'pr' AND c.pr_author = ?1 COLLATE NOCASE
                   AND NOT EXISTS (SELECT 1 FROM pull_requests p
                                   WHERE p.repo_db_id = c.repo_db_id
                                     AND p.number = c.pr_number)
                 GROUP BY c.repo_db_id, c.pr_number
                 ORDER BY at DESC, c.repo_db_id, c.pr_number
                 LIMIT ?3",
            )
            .map_err(|e| Error::cache("prepare my landed PRs", e))?;
        let rows = stmt
            .query_map(params![login, since, left], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| Error::cache("read my landed PRs", e))?;
        for row in rows {
            found.push(row.map_err(|e| Error::cache("read my landed PR", e))?);
        }
    }
    let mut out = Vec::with_capacity(found.len());
    for (repo, number) in found {
        let u = |v: i64, what| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
        out.push(PrId {
            host: host.clone(),
            repo_db_id: u(repo, "repo ID")?,
            number: u(number, "PR number")?,
        });
    }
    Ok(out)
}

/// A followed PR as stored.
struct FollowedPr {
    pr: PrSummary,
    /// `None`: not asked (a muted row).
    standing: Option<crate::standing::Standing>,
    /// What the log's pass stores of it (`follow_log::Found`). `None`: no
    /// standing was read.
    found: Option<crate::follow_log::Found>,
    /// When it merged or closed: the host's time, else when gic read the
    /// state that ended it (gic's clock, #661: a state read stores no
    /// host time). `None`: open, or not known.
    ended_ms: Option<i64>,
    /// Its last change: the host's update, or gic's read of its state.
    last_ms: i64,
    /// The commit its main CI runs on (#669). `None`: nothing landed, or
    /// no standing was read.
    waiting: Option<crate::main_ci_time::Waiting>,
    /// The branch it landed on, as stored. `None`: not stored.
    branch: Option<String>,
}

impl FollowedPr {
    /// Whether it ended over 30 days before `now_ms`
    /// (`docs/specs/follow.md`, section 2): then mine is no longer followed
    /// by itself, and its path ended. An end not known counts from its last
    /// change, which is never before it: a PR last changed over 30 days ago
    /// ended before that. The one rule of `followed` and of `*`
    /// (`mine_to_follow`, #865).
    fn past_end(&self, now_ms: i64) -> bool {
        let window = now_ms - FOLLOWED_AFTER_END_MS;
        self.pr.state != PrState::Open
            && self
                .ended_ms
                .map_or(self.last_ms < window, |at| at < window)
    }

    /// Whether it was closed in the last hour and no landing is known: a
    /// push can have landed it, and Landed asks for that long
    /// (`LINKS_AGAIN_FOR`).
    fn may_land(&self, now_ms: i64) -> bool {
        let again = crate::landed::LINKS_AGAIN_FOR.as_millis() as i64;
        let stage = self.standing.as_ref().map(|s| s.stage);
        stage == Some(crate::standing::Stage::Closed)
            && self.ended_ms.unwrap_or(self.last_ms) > now_ms - again
    }
}

/// Whether `*` on PR `id` mutes it (#865): mine, and followed by itself
/// as of `now_ms`, by the rule of `followed`. Its author is the stored
/// PR's, else Landed's (#897). `None`: no stored fact says who wrote it,
/// so it is neither mine nor another's (review of the #897 design).
pub(super) fn mine_to_follow(
    conn: &Connection,
    host: &Host,
    login: &str,
    id: &PrId,
    now_ms: i64,
) -> Result<Option<bool>> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let mine = |author: Option<&str>, past_end: bool| {
        author.map(|a| a.eq_ignore_ascii_case(login) && !past_end)
    };
    let mut row_facts = RowFacts::default();
    let found = match followed_pr(&tx, host, id, now_ms, false, &mut row_facts)? {
        Some(f) => mine(f.pr.author_login.as_deref(), f.past_end(now_ms)),
        None => (landed_only(&tx, id, now_ms, &mut row_facts)?)
            .and_then(|l| mine(l.author.as_deref(), l.past_end(now_ms))),
    };
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(found)
}

/// A PR that is not stored, as Landed knows it (#897): no section held
/// it, but a landing names it, its author and its title. Its standing is
/// its landing's alone (`standing::of_landing`); its end is when it
/// landed, the host's time.
struct LandedOnly {
    standing: crate::standing::Standing,
    ended_ms: i64,
    /// Host text. `None`: Landed did not read the PR's facts.
    title: Option<String>,
    /// `None`: not known.
    author: Option<String>,
}

impl LandedOnly {
    /// 30 days after it landed (`FollowedPr::past_end`'s rule).
    fn past_end(&self, now_ms: i64) -> bool {
        self.ended_ms < now_ms - FOLLOWED_AFTER_END_MS
    }
}

/// What Landed knows of PR `id`, which is not stored. `None`: no landing
/// names it.
fn landed_only(
    conn: &Connection,
    id: &PrId,
    now_ms: i64,
    facts: &mut RowFacts<'_>,
) -> Result<Option<LandedOnly>> {
    let landing = pr_landing_in(conn, id, None, facts)?;
    Ok(landed_only_of(landing, now_ms))
}

/// `landed_only` on the PR's landing, read by its number alone
/// (`pr_landing_in` with no merge commit, or `pr_landings_in`).
fn landed_only_of(landing: crate::landed::PrLanding, now_ms: i64) -> Option<LandedOnly> {
    let tip = landing.commits.first()?;
    let facts = tip.pr_facts.as_ref();
    Some(LandedOnly {
        ended_ms: tip.landed_at_ms,
        title: facts.map(|f| f.title.clone()),
        author: facts.and_then(|f| f.author_login.clone()),
        standing: crate::standing::of_landing(&landing, now_ms),
    })
}

/// The rows of Following's stored PRs, without their bodies: `LIST_COLUMNS`,
/// then `pk` and `state_read_ms`. The keys are a JSON list of
/// `[repo ID, number]`. One statement for all rows (#963): a statement
/// with `p.repo_db_id = ?1 AND p.number = ?2`, joined with `repos`, used
/// the planner's STAT4 samples for its bound values, so SQLite prepared
/// it again on each run (97.5 µs against 8 µs). A key from `json_each` is
/// no bound value.
pub(super) const FOLLOWED_PRS_SQL: &str = concat!(
    "SELECT ",
    pr_columns!("NULL"),
    ", p.pk, p.state_read_ms FROM json_each(?1) j
     CROSS JOIN pull_requests p ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
     JOIN repos r ON r.repo_db_id = p.repo_db_id"
);

/// A stored PR as Following reads it (`FOLLOWED_PRS_SQL`).
struct StoredPr {
    pr: PrSummary,
    pk: i64,
    state_read_ms: Option<i64>,
}

/// The stored PRs of `ids`, by repo ID and number. A PR that is not
/// stored has no entry.
fn followed_prs<'a>(
    conn: &Connection,
    host: &Host,
    ids: impl Iterator<Item = &'a PrId>,
) -> Result<std::collections::HashMap<(u64, u64), StoredPr>> {
    let keys: Vec<[i64; 2]> = ids
        .map(|id| {
            [
                to_i64(id.repo_db_id, "repo ID").unwrap_or(-1),
                to_i64(id.number, "PR number").unwrap_or(-1),
            ]
        })
        .collect();
    let mut out = std::collections::HashMap::with_capacity(keys.len());
    if keys.is_empty() {
        return Ok(out);
    }
    let keys = serde_json::to_string(&keys).expect("integers serialize");
    let found = conn
        .prepare_cached(FOLLOWED_PRS_SQL)
        .and_then(|mut s| {
            s.query_map([keys], |row| {
                Ok((
                    raw(row),
                    row.get::<_, i64>(COLUMN_COUNT)?,
                    row.get::<_, Option<i64>>(COLUMN_COUNT + 1)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read followed PRs", e))?;
    for (raw, pk, state_read_ms) in found {
        let pr = raw?.into_summary(host)?;
        let key = (pr.id.repo_db_id, pr.id.number);
        out.insert(
            key,
            StoredPr {
                pr,
                pk,
                state_read_ms,
            },
        );
    }
    Ok(out)
}

/// A stored PR, without its body, and its standing as of `now_ms` when
/// `standing`. `None`: not stored.
fn followed_pr(
    conn: &Connection,
    host: &Host,
    id: &PrId,
    now_ms: i64,
    standing: bool,
    facts: &mut RowFacts<'_>,
) -> Result<Option<FollowedPr>> {
    let row = followed_prs(conn, host, std::iter::once(id))?.remove(&(id.repo_db_id, id.number));
    followed_pr_of(conn, id, row, now_ms, standing, facts)
}

/// `followed_pr` on the PR's row read already (`followed_prs`). `None`:
/// not stored.
fn followed_pr_of(
    conn: &Connection,
    id: &PrId,
    row: Option<StoredPr>,
    now_ms: i64,
    standing: bool,
    facts: &mut RowFacts<'_>,
) -> Result<Option<FollowedPr>> {
    let Some(StoredPr {
        pr,
        pk,
        state_read_ms,
    }) = row
    else {
        return Ok(None);
    };
    let last_ms = pr.updated_at_ms.max(state_read_ms.unwrap_or(0));
    if !standing && pr.state == PrState::Open {
        return Ok(Some(FollowedPr {
            pr,
            standing: None,
            found: None,
            ended_ms: None,
            last_ms,
            waiting: None,
            branch: None,
        }));
    }
    let (detail, landing) = standing_facts(conn, id, &pr, pk, Words::Standing, facts)?;
    let life = detail.as_ref().and_then(|d| d.life.as_ref());
    let host_end = match pr.state {
        PrState::Open => None,
        PrState::Merged => life.and_then(|l| l.merged_at_ms).or_else(|| {
            let tip = landing.as_ref()?.commits.first()?;
            Some(tip.landed_at_ms)
        }),
        PrState::Closed => life.and_then(|l| l.closed_at_ms),
    };
    let ended_ms = match pr.state {
        PrState::Open => None,
        _ => host_end.or(state_read_ms),
    };
    let standing = standing.then(|| {
        crate::standing::of(&crate::standing::Facts {
            summary: &pr,
            detail: detail.as_ref(),
            landing: landing.as_ref(),
            merged_at_ms: None,
            now_ms,
        })
    });
    let found = standing.as_ref().map(|s| crate::follow_log::Found {
        pr: id.clone(),
        facts: crate::follow_log::facts(&pr, detail.as_ref(), landing.as_ref(), s, now_ms),
        decision: crate::follow_log::decision(&pr),
        open: pr.state == PrState::Open,
        standing: s.clone(),
        landing: (landing.as_ref()).and_then(|l| crate::follow_log::Landing::of(l, now_ms)),
    });
    let waiting = landing.as_ref().and_then(waiting_of);
    let branch = landing.and_then(|l| l.branch);
    Ok(Some(FollowedPr {
        pr,
        standing,
        found,
        ended_ms,
        last_ms,
        waiting,
        branch,
    }))
}

/// The stored repos of what is followed and has not ended (NEX-438): of
/// each row not muted, its own repo and an issue's fix's. A repo that is
/// not stored is left out: a world sync reads a repo by its stored name,
/// and the world holds stored repos only.
///
/// The same repos as `followed_repos_of(followed(..))`, without each row's
/// standing (#871): a PR's stage is read only where its end needs it.
/// - An open PR: its path has not ended (its stage is a draft, review
///   or queue, none an end).
/// - One not stored: what Landed knows of it (#897), as `followed`; with
///   no landing, not known, so not ended.
/// - One closed in the last hour: not ended. Landed can learn until then
///   that a push landed it (`LINKS_AGAIN_FOR`), and only from its repo.
/// - Another closed one, a merged one, and an issue's fix: its standing, as `followed` reads
///   it: 30 days after its end, its stage.
///
/// Over `followed::LIMIT`, the limit holds the ended rows out first
/// (`hold_out`), and an ended row keeps no repo: while at most the limit
/// have not ended, it changes no repo, and this read holds. Past that,
/// the limit chooses among rows by their standings, so the whole read
/// decides, as `followed`. A standing is read for at most twice the
/// limit, in the set's order, as there.
pub(super) fn followed_repos(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<Vec<u64>> {
    use crate::followed::{FollowedRow, What};
    use crate::follows::Key;
    use crate::standing::Follow;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let set = followed_set(&tx, host, login, choices, now_ms)?;
    let mut row_facts = RowFacts::default();
    let limit = crate::followed::LIMIT;
    let mut read = 0;
    let mut rows = Vec::new();
    for (key, follow, _) in set {
        if follow == Follow::Muted {
            continue;
        }
        // Held out unread, as in `followed_rows`.
        if read == 2 * limit {
            continue;
        }
        read += 1;
        let row = |what, past_end| FollowedRow {
            what,
            repo: String::new(),
            follow,
            past_end,
            standing: None,
            title: None,
            waits: None,
            fix_row: None,
        };
        let (row, stage) = match key {
            Key::Pr(id) => match pr_state(&tx, &id)? {
                // Not stored: what Landed knows of it (#897), as `followed`.
                None => match landed_only(&tx, &id, now_ms, &mut row_facts)? {
                    Some(l) => {
                        let past_end = l.past_end(now_ms);
                        let end = (l.standing.stage, l.standing.ended());
                        (row(What::Pr(id, None), past_end), Some(end))
                    }
                    None => (row(What::Pr(id, None), false), None),
                },
                Some(PrState::Open) => (row(What::Pr(id, None), false), None),
                Some(PrState::Closed | PrState::Merged) => {
                    match followed_pr(&tx, host, &id, now_ms, true, &mut row_facts)? {
                        Some(f) if f.may_land(now_ms) => (row(What::Pr(id, None), false), None),
                        Some(f) => {
                            let end = f.standing.as_ref().map(|s| (s.stage, s.ended()));
                            (row(What::Pr(id, None), f.past_end(now_ms)), end)
                        }
                        None => (row(What::Pr(id, None), false), None),
                    }
                }
            },
            Key::Issue(id) => issue_probe(&tx, host, id, follow, now_ms, &mut row_facts)?,
        };
        if !row.ended_at(stage) {
            rows.push(row);
        }
    }
    if rows.len() > limit {
        // The limit chooses among rows that have not ended: by their
        // standings, so the whole read decides, in its own snapshot.
        tx.commit().map_err(|e| Error::cache("end read", e))?;
        let mut view = followed_read(conn, host, login, choices, now_ms, false)?;
        (view.rows).retain(|r| r.follow != Follow::Muted && !r.ended());
        return followed_repos_of(conn, &view.rows);
    }
    let repos = followed_repos_of(&tx, &rows);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    repos
}

/// The stored repos of `rows`: of each, its own repo and an issue's
/// fix's, in order.
fn followed_repos_of(conn: &Connection, rows: &[crate::followed::FollowedRow]) -> Result<Vec<u64>> {
    let mut repos: Vec<u64> = (rows.iter())
        .flat_map(|r| {
            let own = match &r.what {
                crate::followed::What::Pr(id, _) => id.repo_db_id,
                crate::followed::What::Issue(id, _) => id.repo_db_id,
            };
            [Some(own), r.fix_pr().map(|f| f.repo.db_id)]
        })
        .flatten()
        .collect();
    repos.sort_unstable();
    repos.dedup();
    let mut stored = Vec::with_capacity(repos.len());
    for id in repos {
        if repo_name(conn, id)?.is_some() {
            stored.push(id);
        }
    }
    Ok(stored)
}

/// A page of the change log for a reader (`gic next --following`, ADR
/// 0036): the news after `after` (a sequence), oldest first, or with no
/// cursor the news gic saw since `since_ms`; at most `limit`. Silent
/// events are left out, and the page's `next` goes past them.
pub(super) fn change_log(
    conn: &Connection,
    after: Option<i64>,
    since_ms: i64,
    limit: usize,
) -> Result<crate::follow_log::LogPage> {
    use crate::follow_log::{Kind, LogPage, Logged, StoredStanding};
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let meta = |key: &str| -> Result<Option<String>> {
        tx.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| Error::cache("read meta", e))
    };
    let log_id = meta("change_log_id")?;
    let passed_ms: Option<i64> = meta("change_log_passed_ms")?.and_then(|v| v.parse().ok());
    let gone: i64 = (meta("change_events_gone_seq")?)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // The log's high-water mark: the highest seq ever given, also of an
    // event the prune removed since, never below its removed mark. A
    // cursor gic hands out is then never `cursor_gone` at once (review of
    // #909).
    let newest: i64 = tx
        .query_row(
            "SELECT max(coalesce((SELECT seq FROM sqlite_sequence
                                   WHERE name = 'change_events'), 0),
                        coalesce((SELECT max(seq) FROM change_events), 0))",
            [],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the log's newest event", e))?;
    let newest = newest.max(gone);
    let since = if after.is_some() { i64::MIN } else { since_ms };
    let room = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    // seq, key, pr, kind, subject, host_ms, seen_ms.
    type Raw = (i64, String, String, String, String, Option<i64>, i64);
    let raw: Vec<Raw> = {
        let mut stmt = tx
            .prepare_cached(
                "SELECT e.seq, e.key, e.pr, e.kind, e.subject, e.host_ms, e.seen_ms
                 FROM change_events e
                 WHERE e.silent = 0 AND e.seq > ?1 AND e.seen_ms >= ?2
                 ORDER BY e.seq LIMIT ?3",
            )
            .map_err(|e| Error::cache("prepare the log's page", e))?;
        stmt.query_map(params![after.unwrap_or(0), since, room], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .and_then(|rows| rows.collect())
        .map_err(|e| Error::cache("read the log's page", e))?
    };
    let mut rows = Vec::with_capacity(raw.len());
    for (seq, key, pr, kind, subject, host_ms, seen_ms) in raw {
        let change = crate::follows::Key::parse(&key).ok_or_else(|| corrupt("change key", &key))?;
        let pr_id: PrId = pr.parse().map_err(|_| corrupt("PR key", &pr))?;
        let kind = Kind::parse(&kind).ok_or_else(|| corrupt("event kind", &kind))?;
        let (json, passed, followed): (Option<String>, i64, bool) = tx
            .query_row(
                "SELECT standing_json, passed_ms, gone_ms IS NULL FROM changes WHERE key = ?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| Error::cache("read a change of the log", e))?;
        let standing = match json {
            Some(j) => Some(
                serde_json::from_str::<StoredStanding>(&j)
                    .map_err(|_| corrupt("stored standing", &j))?,
            ),
            None => None,
        };
        rows.push(Logged {
            seq,
            change,
            repo: repo_name(&tx, pr_id.repo_db_id)?,
            pr: pr_id,
            kind,
            subject,
            host_ms,
            seen_ms,
            standing,
            // A change the last pass found has the standing that pass saw:
            // it writes one that changed.
            standing_read_ms: match (followed, passed_ms) {
                (true, Some(at)) => at.max(passed),
                _ => passed,
            },
            followed,
        });
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = match (more, rows.last()) {
        (true, Some(last)) => last.seq,
        _ => newest.max(after.unwrap_or(0)),
    };
    Ok(LogPage {
        log_id,
        rows,
        more,
        next,
        gone,
        passed_ms,
    })
}

/// A stored PR's state; `None`: not stored.
fn pr_state(conn: &Connection, id: &PrId) -> Result<Option<PrState>> {
    let state: Option<String> = conn
        .prepare_cached("SELECT state FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2")
        .and_then(|mut s| {
            s.query_row(
                params![
                    to_i64(id.repo_db_id, "repo ID").unwrap_or(-1),
                    to_i64(id.number, "PR number").unwrap_or(-1)
                ],
                |r| r.get(0),
            )
            .optional()
        })
        .map_err(|e| Error::cache("read a followed PR's state", e))?;
    state
        .map(|s| PrState::parse(&s).ok_or_else(|| corrupt("PR state", &s)))
        .transpose()
}

/// A repo's `owner/name` as stored; `None`: not stored.
fn repo_name(conn: &Connection, repo_db_id: u64) -> Result<Option<String>> {
    conn.prepare_cached("SELECT full_name FROM repos WHERE repo_db_id = ?1")
        .and_then(|mut s| {
            s.query_row([to_i64(repo_db_id, "repo ID").unwrap_or(-1)], |r| r.get(0))
                .optional()
        })
        .map_err(|e| Error::cache("read a repo's name", e))
}

/// Keep at most `followed::LIMIT` followed rows: the ended ones leave
/// first, the oldest end first (`Standing::since_ms`), then the oldest
/// change. Muted rows stay and count toward neither. Returns how many
/// left.
pub(super) fn hold_out(rows: &mut Vec<crate::followed::FollowedRow>) -> u64 {
    use crate::standing::Follow;
    let limit = crate::followed::LIMIT;
    let since = |r: &crate::followed::FollowedRow| r.standing.as_ref().and_then(|s| s.since_ms);
    let mut followed: Vec<usize> = (0..rows.len())
        .filter(|&i| rows[i].follow != Follow::Muted)
        .collect();
    let out = followed.len().saturating_sub(limit);
    if out == 0 {
        return 0;
    }
    // Kept first: not ended, then the newest.
    followed.sort_by_key(|&i| (rows[i].ended(), std::cmp::Reverse(since(&rows[i]))));
    let gone: std::collections::HashSet<usize> = followed[limit..].iter().copied().collect();
    let mut i = 0;
    rows.retain(|_| {
        let keep = !gone.contains(&i);
        i += 1;
        keep
    });
    out as u64
}

/// Whether the stored fetch of a PR said open, while its state is another
/// one (`state_fetched`, #661).
fn fetched_open(conn: &Connection, pk: i64) -> Result<bool> {
    conn.prepare_cached("SELECT state_fetched IS 'open' FROM pull_requests WHERE pk = ?1")
        .and_then(|mut s| s.query_row([pk], |r| r.get(0)))
        .map_err(|e| Error::cache("read what a PR's fetch said", e))
}

/// A merged PR's landed commits (NEX-51): by its number, or by the merge
/// commit the host gave.
/// The landed rows of PR `?2` of repo `?1`, and its merge commit `?3`,
/// picked by two lookups (#865): `landed_by_pr` and the key. As one `OR`
/// beside the joins, SQLite read every landed row of the repo. It uses
/// the partial index only when the lookup holds `pr_state = 'pr'` word for
/// word (`a_landing_is_read_by_its_indexes`).
pub(super) const PR_LANDING_FILTER: &str = "WHERE c.rowid IN (
             SELECT rowid FROM landed_commits
             WHERE repo_db_id = ?1 AND pr_state = 'pr' AND pr_number = ?2
             UNION ALL
             SELECT rowid FROM landed_commits WHERE repo_db_id = ?1 AND oid = ?3)";

pub(super) fn pr_landing(
    conn: &Connection,
    id: &PrId,
    merge: Option<&str>,
) -> Result<crate::landed::PrLanding> {
    pr_landing_in(conn, id, merge, &mut RowFacts::default())
}

/// `pr_landing`, with the facts its rows share kept in `facts` for the
/// next PR of the same transaction: every revert of the cache, each
/// repo's releases and runs (#897: a Following read of 500 PRs read them
/// 500 times).
pub(super) fn pr_landing_in(
    conn: &Connection,
    id: &PrId,
    merge: Option<&str>,
    facts: &mut RowFacts<'_>,
) -> Result<crate::landed::PrLanding> {
    let repo = to_i64(id.repo_db_id, "repo ID")?;
    let commits = landed_rows(
        conn,
        PR_LANDING_FILTER,
        "",
        params![repo, to_i64(id.number, "PR number")?, merge],
        facts,
        Streaks::All,
    )?;
    let sync = conn
        .prepare_cached(LANDED_SYNCS_SQL)
        .and_then(|mut s| {
            let repos = format!("[{repo}]");
            s.query_row([repos], |r| Ok(landed_sync_row(r)?.1))
                .optional()
        })
        .map_err(|e| Error::cache("read landed sync", e))?
        .unwrap_or_default();
    // The newest commit's rollup: no landed row holds it.
    let rollup = match commits.first() {
        Some(tip) => conn
            .query_row(
                "SELECT rollup_read_ms IS NOT NULL, rollup_state FROM landed_commits
                 WHERE repo_db_id = ?1 AND oid = ?2",
                params![repo, tip.oid],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .map_err(|e| Error::cache("read a landing's rollup", e))
            .map(|(read, state)| crate::landed::Rollup::of(read, state.as_deref()))?,
        None => crate::landed::Rollup::NotRead,
    };
    let first_release = match merge.filter(|_| commits.is_empty()) {
        Some(merge) => first_releases(conn, &[(id, merge)])?.into_values().next(),
        None => None,
    };
    Ok(crate::landed::PrLanding {
        first_release,
        commits,
        branch: sync.branch,
        synced: sync.read_ms.is_some(),
        read_ms: sync.read_ms,
        whole: sync.whole,
        releases_read_ms: sync.releases_read_ms,
        rollup,
        rhythm: None,
        unreleased: None,
    })
}

/// `PR_LANDING_FILTER` for many PRs at once (#962): `?1` is a JSON list
/// of `[repo ID, number]`, `?2` one of `[repo ID, merge commit]`. A key
/// from `json_each` is no bound value: STAT4 samples do not make SQLite
/// prepare it again on each run (`FOLLOWED_PRS_SQL`), as they do the
/// one-PR filter's. The PR half holds `pr_state = 'pr'` word for word, as
/// `PR_LANDING_FILTER` does. Plan: `SCAN j`, then `SEARCH l USING
/// COVERING INDEX landed_by_pr (repo_db_id=? AND pr_number=?)`; `SCAN
/// j`, then `SEARCH l USING COVERING INDEX
/// sqlite_autoindex_landed_commits_1 (repo_db_id=? AND oid=?)`.
pub(super) const PR_LANDINGS_FILTER: &str = "WHERE c.rowid IN (
             SELECT l.rowid FROM json_each(?1) j
             CROSS JOIN landed_commits l
               ON l.repo_db_id = j.value ->> 0 AND l.pr_state = 'pr'
                  AND l.pr_number = j.value ->> 1
             UNION ALL
             SELECT l.rowid FROM json_each(?2) j
             CROSS JOIN landed_commits l
               ON l.repo_db_id = j.value ->> 0 AND l.oid = j.value ->> 1)";

/// The landed sync of each repo of `?1`, a JSON list of repo IDs, as
/// `pr_landing_in` reads it.
const LANDED_SYNCS_SQL: &str =
    "SELECT s.repo_db_id, s.branch, s.last_success_ms, s.tags_success_ms,
            max(e.complete_since_ms, coalesce(
              (SELECT u.occurred_at_ms + 1 FROM events u
               LEFT JOIN landed_events l ON l.event_key = u.event_key
               WHERE u.repo_db_id = s.repo_db_id
                 AND u.git_ref = 'refs/heads/' || s.branch
                 AND u.kind IN ('push', 'pr_merge', 'merge_queue_merge', 'force_push')
                 AND (l.state IS NULL OR l.state = 'unreached')
               ORDER BY u.occurred_at_ms DESC LIMIT 1), 0)),
            min(s.last_success_ms, e.last_success_ms)
     FROM json_each(?1) j CROSS JOIN landed_sync s ON s.repo_db_id = j.value
     LEFT JOIN event_sync e ON e.repo_db_id = s.repo_db_id";

/// A row of `LANDED_SYNCS_SQL`, as `PrLanding` holds it.
#[derive(Clone, Default)]
struct LandedSync {
    branch: Option<String>,
    read_ms: Option<i64>,
    releases_read_ms: Option<i64>,
    whole: Option<(i64, i64)>,
}

fn landed_sync_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, LandedSync)> {
    let (from, to): (Option<i64>, Option<i64>) = (r.get(4)?, r.get(5)?);
    let sync = LandedSync {
        branch: r.get(1)?,
        read_ms: r.get(2)?,
        releases_read_ms: r.get(3)?,
        whole: from.zip(to),
    };
    Ok((r.get(0)?, sync))
}

/// The rollup of each commit of `?1`, a JSON list of `[repo ID, oid]`,
/// as `pr_landing_in` reads a tip's.
const LANDED_ROLLUPS_SQL: &str =
    "SELECT l.repo_db_id, l.oid, l.rollup_read_ms IS NOT NULL, l.rollup_state
     FROM json_each(?1) j
     CROSS JOIN landed_commits l ON l.repo_db_id = j.value ->> 0 AND l.oid = j.value ->> 1";

/// `pr_landing_in` for each PR of `wanted` (its ID and merge commit), in
/// `wanted`'s order, each equal to its own read (#962). One statement per
/// kind of fact for all of them, never one per PR: the landed rows
/// (`PR_LANDINGS_FILTER`, then `landed_rows`' reads for all rows), the
/// repos' landed syncs and the tips' rollups. A row goes to each PR that
/// its own read picks: the PR's number, or its merge commit. A PR's rows
/// keep the order of its own read, as `LANDED_ORDER` is a total order
/// (it ends with the row ID).
pub(super) fn pr_landings_in(
    conn: &Connection,
    wanted: &[(&PrId, Option<&str>)],
    facts: &mut RowFacts<'_>,
) -> Result<Vec<crate::landed::PrLanding>> {
    use crate::landed::{LandedRow, PrLanding, PrLink, Rollup};
    use std::collections::HashMap;
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_pr: HashMap<(u64, u64), Vec<usize>> = HashMap::new();
    let mut by_merge: HashMap<(u64, &str), Vec<usize>> = HashMap::new();
    let mut prs: Vec<[i64; 2]> = Vec::new();
    let mut merges: Vec<(i64, &str)> = Vec::new();
    let mut repos: Vec<i64> = Vec::new();
    for (i, &(id, merge)) in wanted.iter().enumerate() {
        let repo = to_i64(id.repo_db_id, "repo ID")?;
        let number = to_i64(id.number, "PR number")?;
        let at = by_pr.entry((id.repo_db_id, id.number)).or_default();
        if at.is_empty() {
            prs.push([repo, number]);
        }
        at.push(i);
        if let Some(merge) = merge {
            let at = by_merge.entry((id.repo_db_id, merge)).or_default();
            if at.is_empty() {
                merges.push((repo, merge));
            }
            at.push(i);
        }
        repos.push(repo);
    }
    repos.sort_unstable();
    repos.dedup();
    let prs = serde_json::to_string(&prs).expect("integers serialize");
    let merges = serde_json::to_string(&merges).map_err(|e| Error::Internal(e.to_string()))?;
    let rows = landed_rows(
        conn,
        PR_LANDINGS_FILTER,
        "",
        params![prs, merges],
        facts,
        Streaks::All,
    )?;
    let mut commits: Vec<Vec<LandedRow>> = vec![Vec::new(); wanted.len()];
    for row in rows {
        let mut to: Vec<usize> = Vec::new();
        if let PrLink::Pr(n) = row.pr {
            to.extend(by_pr.get(&(row.repo_db_id, n)).into_iter().flatten());
        }
        let on_merge = by_merge.get(&(row.repo_db_id, row.oid.as_str()));
        to.extend(on_merge.into_iter().flatten());
        to.sort_unstable();
        to.dedup();
        if let Some((last, others)) = to.split_last() {
            for &i in others {
                commits[i].push(row.clone());
            }
            commits[*last].push(row);
        }
    }
    let repos = serde_json::to_string(&repos).expect("integers serialize");
    let syncs: HashMap<i64, LandedSync> = conn
        .prepare_cached(LANDED_SYNCS_SQL)
        .and_then(|mut s| s.query_map([repos], landed_sync_row)?.collect())
        .map_err(|e| Error::cache("read landed sync", e))?;
    // The newest commit's rollup: no landed row holds it.
    let mut tips: Vec<(u64, &str)> = (commits.iter())
        .filter_map(|c| c.first())
        .map(|t| (t.repo_db_id, t.oid.as_str()))
        .collect();
    tips.sort_unstable();
    tips.dedup();
    let mut rollups: HashMap<(u64, String), Rollup> = HashMap::new();
    if !tips.is_empty() {
        let keys = (tips.iter())
            .map(|&(repo, oid)| Ok((to_i64(repo, "repo ID")?, oid)))
            .collect::<Result<Vec<_>>>()?;
        let keys = serde_json::to_string(&keys).map_err(|e| Error::Internal(e.to_string()))?;
        let found = conn
            .prepare_cached(LANDED_ROLLUPS_SQL)
            .and_then(|mut s| {
                s.query_map([keys], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| Error::cache("read a landing's rollup", e))?;
        for (repo, oid, read, state) in found {
            let repo = positive(repo, "repo ID")?;
            rollups.insert((repo, oid), Rollup::of(read, state.as_deref()));
        }
    }
    let firsts = {
        let asked: Vec<(&PrId, &str)> = (wanted.iter().zip(&commits))
            .filter(|(_, commits)| commits.is_empty())
            .filter_map(|(&(id, merge), _)| Some((id, merge?)))
            .collect();
        first_releases(conn, &asked)?
    };
    let mut out = Vec::with_capacity(wanted.len());
    for (&(id, merge), commits) in wanted.iter().zip(commits) {
        let repo = to_i64(id.repo_db_id, "repo ID")?;
        let sync = syncs.get(&repo).cloned().unwrap_or_default();
        let rollup = match commits.first() {
            Some(tip) => (rollups.get(&(tip.repo_db_id, tip.oid.clone())).copied())
                .ok_or_else(|| Error::Internal("a landing's tip has no landed row".into()))?,
            None => Rollup::NotRead,
        };
        let first_release = merge
            .filter(|_| commits.is_empty())
            .and_then(|_| firsts.get(&(id.repo_db_id, id.number)).cloned());
        out.push(PrLanding {
            first_release,
            commits,
            branch: sync.branch,
            synced: sync.read_ms.is_some(),
            read_ms: sync.read_ms,
            whole: sync.whole,
            releases_read_ms: sync.releases_read_ms,
            rollup,
            rhythm: None,
            unreleased: None,
        });
    }
    Ok(out)
}

/// How often a repo releases (#669), from its stored releases: the reads
/// `tag_state` and `release_tags` that Landed uses too.
fn repo_rhythm(conn: &Connection, repo: i64) -> Result<crate::release_rhythm::Rhythm> {
    let state = tag_state(conn, repo)?;
    let tags = release_tags(conn, repo)?;
    rhythm_of(repo, &tags, &state)
}

/// The release rhythm of repo `repo`'s stored releases `tags`. It reads
/// no chain place (`base_seq`): a repo whose lines go by branch point
/// takes each release's from GitHub, in the reach too (final review of
/// #979), as the chain prune removes rows while a release on them is
/// still in the window.
pub(super) fn rhythm_of(
    repo: i64,
    tags: &[crate::landed::StoredTag],
    state: &crate::landed::TagState,
) -> Result<crate::release_rhythm::Rhythm> {
    let id = u64::try_from(repo).map_err(|_| corrupt("repo ID", &repo.to_string()))?;
    Ok(crate::release_rhythm::of(
        tags.iter().map(|t| (id, t)),
        state,
    ))
}

/// What is stored about commit `oid` of a repo (NEX-234 part 2): the
/// merged PRs whose merge commit it is, what its landing links, and where
/// it stands (`LandedRow::placement`, #662).
pub(super) fn stored_commit(
    conn: &Connection,
    repo_db_id: u64,
    oid: &str,
) -> Result<crate::xray::line::StoredCommit> {
    use crate::landed::PrLink;
    use crate::xray::line::{CommitPr, CommitPrs, Linked, Stands, StoredCommit};
    let repo = to_i64(repo_db_id, "repo ID")?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let landed = landed_rows(
        &tx,
        "WHERE c.repo_db_id = ?1 AND c.oid = ?2",
        "",
        params![repo, oid],
        &mut RowFacts::default(),
        Streaks::All,
    )?;
    let row = landed.first();
    // Each is the PR the commit landed, by the host's merge commit.
    type Merged = (i64, String, Option<String>, Option<String>, i64, i64);
    let merged: Vec<Merged> = tx
        .prepare_cached(
            "SELECT number, title, author_login, author_kind, merged_at_ms, fetched_at_ms
             FROM merged_prs WHERE repo_db_id = ?1 AND merge_oid = ?2 ORDER BY number",
        )
        .and_then(|mut s| {
            s.query_map(params![repo, oid], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read the merged PRs of a commit", e))?;
    let read_at = merged.iter().map(|m| m.5).min();
    let merged = merged
        .into_iter()
        .map(|(number, title, author, kind, at, _)| {
            Ok(CommitPr {
                number: u64::try_from(number)
                    .map_err(|_| corrupt("PR number", &number.to_string()))?,
                title: Some(title),
                author,
                author_kind: stored_kind(kind.as_deref())?,
                merged: true,
                merged_at_ms: Some(at),
                merge_oid: Some(oid.to_owned()),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let prs = read_at.map(|at| {
        let prs = CommitPrs {
            prs: merged,
            more: false,
        };
        (prs, at)
    });
    let linked = row.and_then(|r| {
        let linked = match r.pr {
            PrLink::Pr(number) => Linked::Pr {
                number,
                title: r.pr_facts.as_ref().map(|f| f.title.clone()),
            },
            PrLink::None => Linked::None,
            PrLink::Unknown => return None,
        };
        Some((linked, r.fetched_at_ms))
    });
    let stands = match row {
        Some(r) => Some(Stands {
            placement: r.placement(),
            reverted_by: r.reverted_by.clone(),
            releases_at_ms: tag_state(&tx, repo)?.synced_ms,
        }),
        None => None,
    };
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(StoredCommit {
        prs,
        linked,
        stands,
    })
}

/// The stored changes, only if they are for the review commit and head the
/// PR row holds now. A stale pair is never shown.
fn since_review(
    conn: &Connection,
    pk: i64,
    details: Option<&PrDetailsView>,
) -> Result<Option<crate::review::SinceReview>> {
    use crate::review::{ReviewedAt, SinceReview};
    let (Some(Some(mine)), Some(head)) = (
        details.map(|d| &d.my_review),
        details.and_then(|d| d.head_sha.as_ref()),
    ) else {
        return Ok(None);
    };
    let Some(mine) = mine.as_ref() else {
        return Ok(None);
    };
    let row = conn
        .query_row(
            "SELECT reviewed_at_ms, commits_json, force_pushes, reviewed_found, files_json,
                    files_complete
             FROM review_changes
             WHERE pr_pk = ?1 AND reviewed_oid = ?2 AND head_oid = ?3",
            params![pk, mine.commit_oid, head],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read review changes", e))?;
    let Some((at, commits, pushes, found, files, complete)) = row else {
        return Ok(None);
    };
    let json = |what: &str, text: &str| corrupt(what, text);
    Ok(Some(SinceReview {
        reviewed: ReviewedAt {
            commit_oid: mine.commit_oid.clone(),
            submitted_at_ms: at,
        },
        head_oid: head.clone(),
        new_commits: commits
            .map(|c| serde_json::from_str(&c).map_err(|_| json("commit list", "JSON")))
            .transpose()?,
        force_pushes: u64::try_from(pushes)
            .map_err(|_| json("force push count", &pushes.to_string()))?,
        reviewed_found: found,
        files: serde_json::from_str(&files).map_err(|_| json("file list", "JSON"))?,
        files_complete: complete,
    }))
}

/// A PR's stored diff, or `None` if it was never fetched.
pub(super) fn get_pr_diff(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<crate::diff::PrDiff>> {
    use crate::diff::{FileDiff, FileStatus, PrDiff};
    if &id.host != host {
        return Ok(None);
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let head = tx
        .query_row(
            "SELECT d.pr_pk, d.head_oid, d.base_oid, d.files_total, d.fetched_at_ms, d.base_ref,
               d.blob_oids_known
             FROM pr_diffs d JOIN pull_requests p ON p.pk = d.pr_pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read diff", e))?;
    let Some((pk, head_oid, base_oid, total, fetched_at_ms, base_ref, blob_oids_known)) = head
    else {
        return Ok(None);
    };
    let mut stmt = tx
        .prepare_cached(
            "SELECT path, previous_path, status, additions, deletions, patch, blob_oid
             FROM pr_diff_files WHERE pr_pk = ?1 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare diff files", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(|e| Error::cache("read diff files", e))?;
    let count = |v: i64, what: &str| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
    let mut files = Vec::new();
    for row in rows {
        let (path, previous_path, status, adds, dels, patch, blob_oid) =
            row.map_err(|e| Error::cache("read diff file", e))?;
        files.push(FileDiff {
            path,
            previous_path,
            status: FileStatus::parse(&status),
            additions: count(adds, "additions")?,
            deletions: count(dels, "deletions")?,
            patch,
            blob_oid,
        });
    }
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Some(PrDiff {
        head_oid,
        base_oid,
        base_ref,
        files,
        files_total: count(total, "file count")?,
        fetched_at_ms,
        blob_oids_known,
    }))
}

/// A PR's stored Viewed marks (NEX-156), or `None` if never read.
pub(super) fn get_pr_viewed(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<Option<crate::diff::ViewedFiles>> {
    use crate::diff::{Viewed, ViewedFiles};
    if &id.host != host {
        return Ok(None);
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let head = tx
        .query_row(
            "SELECT v.pr_pk, v.head_oid, v.complete, v.fetched_at_ms
             FROM pr_viewed v JOIN pull_requests p ON p.pk = v.pr_pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read viewed marks", e))?;
    let Some((pk, head_oid, complete, fetched_at_ms)) = head else {
        return Ok(None);
    };
    let mut stmt = tx
        .prepare_cached("SELECT path, state FROM pr_viewed_files WHERE pr_pk = ?1 ORDER BY path")
        .map_err(|e| Error::cache("prepare viewed marks", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| Error::cache("read viewed marks", e))?;
    let mut files = Vec::new();
    for row in rows {
        let (path, state) = row.map_err(|e| Error::cache("read a viewed mark", e))?;
        let state = Viewed::from_stored(&state).ok_or_else(|| corrupt("viewed state", &state))?;
        files.push((path, state));
    }
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Some(ViewedFiles {
        head_oid,
        files,
        complete,
        fetched_at_ms,
    }))
}

/// Stored blobs among `oids` (NEX-72); an oid not stored is left out.
pub(super) fn get_blobs(
    conn: &Connection,
    oids: &[String],
) -> Result<Vec<(String, crate::diff::Blob)>> {
    use crate::diff::Blob;
    let mut stmt = conn
        .prepare_cached("SELECT kind, text FROM blobs WHERE oid = ?1")
        .map_err(|e| Error::cache("prepare blobs", e))?;
    let mut out = Vec::new();
    for oid in oids {
        let row = stmt
            .query_row([oid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .optional()
            .map_err(|e| Error::cache("read blob", e))?;
        let blob = match row {
            None => continue,
            Some((kind, text)) => match (kind.as_str(), text) {
                ("text", Some(t)) => Blob::Text(t),
                ("binary", None) => Blob::Binary,
                ("too_large", None) => Blob::TooLarge,
                (k, _) => return Err(corrupt("blob kind", k)),
            },
        };
        out.push((oid.clone(), blob));
    }
    Ok(out)
}

/// See `Cache::unseen_members`.
pub(super) fn unseen_members(
    conn: &Connection,
    section_key: &str,
    started_ms: i64,
    limit: usize,
) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT p.node_id FROM section_members m
               JOIN pull_requests p ON p.pk = m.pr_pk
             WHERE m.section_key = ?1 AND m.last_seen_ms < ?2
             ORDER BY m.last_seen_ms DESC, p.node_id
             LIMIT ?3",
        )
        .map_err(|e| Error::cache("prepare unseen members", e))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt
        .query_map(params![section_key, started_ms, limit], |r| r.get(0))
        .map_err(|e| Error::cache("read unseen members", e))?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| Error::cache("read unseen member", e))
}

pub(super) const LEFT_STATES_SQL: &str = "
SELECT p.node_id FROM pull_requests p INDEXED BY pr_state_due
WHERE p.state <> 'merged'
  AND (CASE WHEN p.state = 'open' THEN coalesce(p.state_next_ms, 0)
            ELSE coalesce(p.state_next_ms, p.fetched_at_ms + ?4) END <= ?1
       OR p.state_next_ms > ?2)
  AND NOT EXISTS (SELECT 1 FROM section_members m WHERE m.pr_pk = p.pk)
ORDER BY p.state_next_ms, p.fetched_at_ms DESC
LIMIT ?3";

/// See `Cache::left_states_due`. An open PR is due at once, a closed one
/// a day after its fetch: it can be opened again. Every stored row is
/// asked for, however old its fetch: the daily prune bounds what is
/// stored, and a row it keeps because the change log holds it as
/// followed (#867) must not keep a stale state (review of #890). A next
/// time further ahead than any wait is from before a backward clock step
/// (NEX-91).
pub(super) fn left_states_due(conn: &Connection, now_ms: i64, limit: usize) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare_cached(LEFT_STATES_SQL)
        .map_err(|e| Error::cache("prepare the PR states due", e))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let latest = now_ms + crate::session::STATE_ENDED_MS + crate::time::CLOCK_STEP_MS;
    let rows = stmt
        .query_map(
            params![now_ms, latest, limit, crate::session::STATE_ENDED_MS],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the PR states due", e))?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| Error::cache("read a PR state due", e))
}

/// The repos with a PR in a section: the part of my world that renews its
/// stay (NEX-106).
/// Repos the cache knows, at most this many, by name.
pub const VALUE_REPOS: usize = 1_000;
/// Logins (PR authors and event actors), newest first, at most this many.
pub const VALUE_LOGINS: usize = 500;
/// PRs, at most this many: the ones opened last, then the newest updated.
pub const VALUE_PRS: usize = 200;
/// Label names of stored PRs, at most this many: the ones on the newest
/// updated PRs first (NEX-179).
pub const VALUE_LABELS: usize = 500;

/// Event actors of this many days count as logins: older ones cost a
/// scan of every stored event (55 ms on a busy cache, NEX-159).
pub const VALUE_ACTOR_DAYS: i64 = 30;

/// What the `:` bar and the `/` filter complete values from (NEX-159,
/// NEX-179). One read transaction; the session sends the result, so a
/// key never reads.
pub(super) fn completion_values(conn: &Connection, now_ms: i64) -> Result<crate::complete::Values> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let since = now_ms - VALUE_ACTOR_DAYS * crate::ci::DAY_MS;
    let strings = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<Vec<String>> {
        let mut stmt = tx
            .prepare_cached(sql)
            .map_err(|e| Error::cache("prepare completion values", e))?;
        let rows = stmt
            .query_map(args, |r| r.get::<_, String>(0))
            .map_err(|e| Error::cache("read completion values", e))?;
        rows.map(|r| r.map_err(|e| Error::cache("read completion value", e)))
            .collect()
    };
    let repos = strings(
        "SELECT full_name FROM repos ORDER BY full_name COLLATE NOCASE LIMIT ?1",
        &[&i64::try_from(VALUE_REPOS).unwrap_or(i64::MAX)],
    )?;
    let logins = strings(
        "SELECT login FROM (
           SELECT author_login AS login, updated_at_ms AS at FROM pull_requests
            WHERE author_login IS NOT NULL
           UNION ALL
           SELECT actor_login, occurred_at_ms FROM events
            WHERE occurred_at_ms >= ?2 AND actor_login IS NOT NULL)
         GROUP BY login ORDER BY max(at) DESC, login LIMIT ?1",
        &[&i64::try_from(VALUE_LOGINS).unwrap_or(i64::MAX), &since],
    )?;
    let labels = strings(
        "SELECT json_extract(l.value, '$.name') AS name
           FROM pull_requests p, json_each(p.labels_json) l
          WHERE p.labels_json <> '[]'
          GROUP BY name ORDER BY max(p.updated_at_ms) DESC, name LIMIT ?1",
        &[&i64::try_from(VALUE_LABELS).unwrap_or(i64::MAX)],
    )?;
    let mut stmt = tx
        .prepare_cached(
            "SELECT r.full_name, p.number, p.title FROM pull_requests p
               JOIN repos r ON r.repo_db_id = p.repo_db_id
             ORDER BY p.last_opened_ms IS NULL, p.last_opened_ms DESC, p.updated_at_ms DESC
             LIMIT ?1",
        )
        .map_err(|e| Error::cache("prepare completion PRs", e))?;
    let prs = stmt
        .query_map([i64::try_from(VALUE_PRS).unwrap_or(i64::MAX)], |r| {
            Ok((
                format!("{}#{}", r.get::<_, String>(0)?, r.get::<_, i64>(1)?),
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| Error::cache("read completion PRs", e))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| Error::cache("read completion PR", e))?;
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(crate::complete::Values {
        repos,
        logins,
        prs,
        labels,
    })
}

/// The paths the cache holds for `repo` (any case; NEX-352): from the
/// file lists of its stored PRs (open, closed or merged), its merged PRs
/// (`merged_pr_files`) and its commits, each once,
/// in byte order, at most `keep`: the ones in the most stored file lists
/// first. `true` with them when the repo has more, so the bar can say
/// that it shows only part. A path with a character `text::clean`
/// changes is left out: the bar shows a line as it is. `None`: the
/// cache does not hold the repo (NEX-393).
pub(super) fn repo_paths(
    conn: &Connection,
    repo: &str,
    keep: usize,
) -> Result<Option<(Vec<String>, bool)>> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let Some(id) = repo_id(&tx, repo)? else {
        return Ok(None);
    };
    let mut stmt = tx
        .prepare_cached(
            "SELECT path FROM (
               SELECT f.path FROM pull_requests p
                 JOIN pr_file_list_files f ON f.pr_pk = p.pk
                WHERE p.repo_db_id = ?1
               UNION ALL
               SELECT path FROM merged_pr_files WHERE repo_db_id = ?1
               UNION ALL
               SELECT path FROM commit_files WHERE repo_db_id = ?1)
             GROUP BY path ORDER BY count(*) DESC, path LIMIT ?2",
        )
        .map_err(|e| Error::cache("prepare repo paths", e))?;
    let mut paths = stmt
        .query_map(
            rusqlite::params![
                i64::try_from(id).unwrap_or(i64::MAX),
                // One more than kept: it tells a cut list from a whole one.
                i64::try_from(keep.saturating_add(1)).unwrap_or(i64::MAX)
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(|e| Error::cache("read repo paths", e))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| Error::cache("read repo path", e))?;
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    let cut = paths.len() > keep;
    paths.truncate(keep);
    paths.retain(|p| crate::text::clean(p) == *p);
    paths.sort_unstable();
    Ok(Some((paths, cut)))
}

pub(super) fn section_repos(conn: &Connection) -> Result<Vec<u64>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT DISTINCT p.repo_db_id FROM section_members m
               JOIN pull_requests p ON p.pk = m.pr_pk
             ORDER BY 1",
        )
        .map_err(|e| Error::cache("prepare section repos", e))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(|e| Error::cache("read section repos", e))?;
    rows.map(|r| {
        let id = r.map_err(|e| Error::cache("read section repo", e))?;
        positive(id, "repo ID")
    })
    .collect()
}

/// The repos of my world (NEX-48): every repo with a PR in a section, and
/// every repo that was in my world since `since_ms` (NEX-60).
pub(super) fn world_repos(conn: &Connection, since_ms: i64) -> Result<Vec<u64>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT p.repo_db_id FROM section_members m
               JOIN pull_requests p ON p.pk = m.pr_pk
             UNION
             SELECT repo_db_id FROM world WHERE last_in_world_ms >= ?1
             ORDER BY 1",
        )
        .map_err(|e| Error::cache("prepare world repos", e))?;
    let rows = stmt
        .query_map([since_ms], |r| r.get::<_, i64>(0))
        .map_err(|e| Error::cache("read world repos", e))?;
    rows.map(|r| {
        let id = r.map_err(|e| Error::cache("read world repo", e))?;
        positive(id, "repo ID")
    })
    .collect()
}

/// The repos of my world, as `world_repos`, with their names: the TUI's
/// scope keeps those it holds (NEX-321). `None`: the cache has no name.
pub(super) fn world_named(conn: &Connection, since_ms: i64) -> Result<Vec<(u64, Option<String>)>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT w.id, r.full_name FROM (
               SELECT p.repo_db_id AS id FROM section_members m
                 JOIN pull_requests p ON p.pk = m.pr_pk
               UNION
               SELECT repo_db_id FROM world WHERE last_in_world_ms >= ?1) w
             LEFT JOIN repos r ON r.repo_db_id = w.id
             ORDER BY 1",
        )
        .map_err(|e| Error::cache("prepare world repos", e))?;
    let rows = stmt
        .query_map([since_ms], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| Error::cache("read world repos", e))?;
    rows.map(|r| {
        let (id, name) = r.map_err(|e| Error::cache("read world repo", e))?;
        Ok((positive(id, "repo ID")?, name))
    })
    .collect()
}

/// Repos of my world (as `world_repos`) that never had an event sync
/// (NEX-162): they joined since the last one.
pub(super) fn unsynced_world(conn: &Connection, since_ms: i64) -> Result<u64> {
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM (
               SELECT p.repo_db_id AS id FROM section_members m
                 JOIN pull_requests p ON p.pk = m.pr_pk
               UNION
               SELECT repo_db_id FROM world WHERE last_in_world_ms >= ?1)
             WHERE id NOT IN (SELECT repo_db_id FROM event_sync)",
            [since_ms],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("count unsynced world repos", e))?;
    Ok(n.max(0) as u64)
}

/// Of these names (`owner/name`, the config's repos), those whose events
/// were never read (NEX-337): not looked up yet, or looked up and not
/// synced.
pub(super) fn unsynced_names(conn: &Connection, names: &[String]) -> Result<u64> {
    let mut n = 0;
    for name in names {
        let synced = match repo_id(conn, name)? {
            None => false,
            Some(id) => conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM event_sync WHERE repo_db_id = ?1)",
                    [to_i64(id, "repo ID")?],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| Error::cache("read a repo's event sync", e))?,
        };
        n += u64::from(!synced);
    }
    Ok(n)
}

/// The start of the newest event read that succeeded, of any repo
/// (NEX-353). `None`: no repo's events were read yet.
pub(super) fn last_event_success(conn: &Connection) -> Result<Option<i64>> {
    conn.query_row("SELECT max(last_success_ms) FROM event_sync", [], |r| {
        r.get(0)
    })
    .map_err(|e| Error::cache("read the last event sync", e))
}

pub(super) fn failing_repos(conn: &Connection, world: &[u64]) -> Result<usize> {
    let world = serde_json::to_string(world).expect("integers serialize");
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM json_each(?1) w
             LEFT JOIN event_sync e ON e.repo_db_id = w.value
             LEFT JOIN landed_sync l ON l.repo_db_id = w.value
             WHERE e.last_error IS NOT NULL OR l.last_error IS NOT NULL",
            [world],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("count the failing repos", e))?;
    usize::try_from(n).map_err(|_| corrupt("failing repos", &n.to_string()))
}

pub(super) fn last_event_attempt(conn: &Connection) -> Result<Option<i64>> {
    conn.query_row("SELECT max(last_attempt_ms) FROM event_sync", [], |r| {
        r.get(0)
    })
    .map_err(|e| Error::cache("read the last event attempt", e))
}

/// A cached repo's ID by `owner/repo` (any case), fetched last if two
/// repos carried the name.
pub(super) fn repo_id(conn: &Connection, full_name: &str) -> Result<Option<u64>> {
    Ok(named_repo(conn, full_name)?.map(|r| r.db_id))
}

/// A cached repo found by a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedRepo {
    pub db_id: u64,
    /// Its name now.
    pub full_name: String,
    /// When the host last gave the repo for the name asked.
    pub seen_at_ms: i64,
}

impl NamedRepo {
    /// It was found by a name it no longer has.
    pub fn renamed(&self, asked: &str) -> bool {
        !self.full_name.eq_ignore_ascii_case(asked)
    }
}

/// See [`super::Cache::named_repo`]. A repo that has the name now wins
/// over one that had it.
pub(super) fn named_repo(conn: &Connection, full_name: &str) -> Result<Option<NamedRepo>> {
    let found: Option<(i64, String, i64)> = conn
        .query_row(
            "SELECT r.repo_db_id, r.full_name, n.last_seen_ms FROM repos r
             JOIN repo_names n ON n.repo_db_id = r.repo_db_id
             WHERE n.full_name = ?1 COLLATE NOCASE
             ORDER BY r.full_name = ?1 COLLATE NOCASE DESC, n.last_seen_ms DESC
             LIMIT 1",
            [full_name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("find repo", e))?;
    found
        .map(|(id, full_name, seen_at_ms)| {
            Ok(NamedRepo {
                db_id: positive(id, "repo ID")?,
                full_name,
                seen_at_ms,
            })
        })
        .transpose()
}

/// The name that the rows of the repo asked for hold: its name now, also
/// when it was asked for by an old one. A repo gic does not know keeps the
/// name asked for.
fn name_now(conn: &Connection, asked: Option<&str>) -> Result<Option<String>> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    let found = named_repo(conn, asked)?;
    Ok(Some(
        found.map_or_else(|| asked.to_owned(), |r| r.full_name),
    ))
}

/// Which part of the store a feed reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    /// From this host time on.
    pub since_ms: Option<i64>,
    /// Only rows stored after this insertion cursor ("since I last
    /// looked").
    pub after: Option<i64>,
    /// Each repo's mark (NEX-336): its rows stored after the cursor are
    /// new. A repo with none has no new rows.
    pub marks: std::collections::BTreeMap<u64, i64>,
    /// The time of the read: the heatmap's four weeks end here (NEX-263).
    pub now_ms: i64,
    /// The TUI's scope, whose people terms the rows and every count
    /// follow (NEX-320); its repos are the world's. Never the CLI's.
    pub people: Option<std::sync::Arc<crate::scope::Scope>>,
}

/// The activity feed's window and filters (NEX-49), for its rows and its
/// counts. `coalesce` keeps the window a range that the planner searches
/// on `events_time`; `?1 IS NULL OR …` made it read every event (NEX-219).
/// ?9 lists the repos synced now (the world): a repo that left it keeps
/// its stored events for a while, but its sync state no longer says how
/// far they can be trusted, so they do not show (NEX-272, founder
/// 2026-11-01), as in landed.
const FEED_FILTER: &str = "e.occurred_at_ms >= coalesce(?1, -9223372036854775808)
    AND (?7 IS NULL OR e.seq > ?7)
    AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
    AND (?3 IS NULL OR e.actor_login = ?3 COLLATE NOCASE)
    AND e.repo_db_id IN (SELECT value FROM json_each(?9))";

/// ?5 lists the kinds asked for; empty: all but the hidden ones (?6).
const FEED_WANTED: &str = "(CASE WHEN json_array_length(?5) = 0
      THEN e.kind NOT IN (SELECT value FROM json_each(?6))
      ELSE e.kind IN (SELECT value FROM json_each(?5)) END)";

/// The `who_key` of `fields` of each event a statement of the feed can
/// see (#757), with the feed's values: from ?1 on (the rows, counts, `hid`; the heatmap's
/// start goes in ?1), and after the lowest mark in ?8 (`held`), of the
/// world in ?9.
pub(super) fn feed_who_sql(fields: [bool; 3]) -> String {
    let who = who_key(&EVENT_PEOPLE, fields);
    format!(
        "SELECT {who} FROM events e
         WHERE e.occurred_at_ms >= ?1 AND e.repo_db_id IN (SELECT value FROM json_each(?9))
         UNION
         SELECT {who} FROM events e INDEXED BY events_seq
         WHERE e.seq > (SELECT min(value) FROM json_each(?8))
           AND e.repo_db_id IN (SELECT value FROM json_each(?9))"
    )
}

/// From this many login terms on, the feed decides its people once per
/// person (`people_in`, #757). 10,000 events, best of 300 runs, the
/// count, rows and heatmap together: 2 terms 15.1 ms per row against
/// 16.5 ms per person, 3 terms 19.5 against 18.7, 12 terms 42.7 against
/// 20.1.
pub(super) const FEED_LIST_FROM: usize = 3;

/// The people of the TUI's scope in a statement of the feed (NEX-320): a
/// condition from parameter 10 on, "1" without one, and its values.
/// `values`: the feed's nine, ?1 the start of every statement;
/// `list_from`: `FEED_LIST_FROM`.
pub(super) fn feed_people(
    tx: &Connection,
    scope: Option<&crate::scope::Scope>,
    values: &[rusqlite::types::Value],
    list_from: usize,
) -> Result<(String, Vec<String>)> {
    let people = (crate::scope::People::EVENTS, &EVENT_PEOPLE);
    people_in(tx, scope, people, (feed_who_sql, values), (10, list_from))
}

/// The feed's rows, newest first, at most ?4. `people`: `feed_people`.
pub(super) fn feed_rows_sql(people: &str) -> String {
    format!(
        "SELECT e.event_key, e.repo_db_id, e.kind, e.git_ref, e.before_oid, e.after_oid,
                e.actor_login, e.actor_db_id, e.occurred_at, e.occurred_at_ms, r.full_name,
                e.seq, e.actor_kind
         FROM events e JOIN repos r ON r.repo_db_id = e.repo_db_id
         WHERE {FEED_FILTER} AND {FEED_WANTED} AND {people} AND ?4 >= 0
         ORDER BY e.occurred_at_ms DESC, CAST(substr(e.event_key, 10) AS INTEGER) DESC
         LIMIT ?4"
    )
}

/// A row stored after its repo's mark: ?8 maps repo IDs to marks, as a
/// JSON object (NEX-336). The test against the lowest mark comes first:
/// it is cheap, and few rows pass it.
const AFTER_MARK: &str = "e.seq > (SELECT min(value) FROM json_each(?8))
    AND e.seq > json_extract(?8, '$.\"' || e.repo_db_id || '\"')";

/// Every row in the window, the feed's total, its rows stored after
/// their repo's mark, and the rows the scope's people hide, in one pass
/// (NEX-219). The cheap test of `seq` comes first: the kinds test is
/// most of the time of a 90-day count.
///
/// With people, each row asks them once, in a subquery that its LIMIT
/// keeps apart: SQLite would put the condition back into each count.
pub(super) fn feed_counts_sql(people: &str) -> String {
    let rows = format!(
        "FROM events e JOIN repos r ON r.repo_db_id = e.repo_db_id
         WHERE {FEED_FILTER}"
    );
    if people == "1" {
        return format!(
            "SELECT count(*),
                    count(*) FILTER (WHERE {FEED_WANTED}),
                    count(*) FILTER (WHERE {AFTER_MARK} AND {FEED_WANTED}),
                    0
             {rows}"
        );
    }
    format!(
        "SELECT count(*) FILTER (WHERE inside),
                count(*) FILTER (WHERE inside AND wanted),
                count(*) FILTER (WHERE inside AND wanted AND new),
                count(*) FILTER (WHERE NOT inside AND wanted)
         FROM (SELECT {people} AS inside, {FEED_WANTED} AS wanted, {AFTER_MARK} AS new
               {rows} LIMIT -1)"
    )
}

/// Per repo, the first row stored after its mark (?8) that `--actor`
/// (?3), `--type` (?5) or the scope's people (NEX-320) hid, in the
/// feed's window, repo and world (NEX-336): leaving the feed must not
/// move the mark past it. A row with no actor is hidden by `--actor` too.
/// The kinds hidden by default (?6) never stop a mark: no feed without
/// `--type` shows them.
pub(super) fn feed_hid_sql(people: &str) -> String {
    format!(
        "SELECT e.repo_db_id, min(e.seq)
         FROM events e JOIN repos r ON r.repo_db_id = e.repo_db_id
         WHERE e.occurred_at_ms >= coalesce(?1, -9223372036854775808)
           AND (?7 IS NULL OR e.seq > ?7)
           AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
           AND e.repo_db_id IN (SELECT value FROM json_each(?9))
           AND {AFTER_MARK}
           AND e.kind NOT IN (SELECT value FROM json_each(?6))
           AND NOT coalesce(
             (?3 IS NULL OR e.actor_login = ?3 COLLATE NOCASE) AND {FEED_WANTED}
             AND {people}, 0)
         GROUP BY e.repo_db_id"
    )
}

/// Whether the scope's people hide an event after its repo's mark (?8),
/// in the feed's repo and world (NEX-320): no window and no `--type`, as a
/// saved mark has none. The kinds hidden by default (?6) stop no mark.
/// By `seq` from the lowest mark.
pub(super) fn feed_held_sql(people: &str) -> String {
    format!(
        "SELECT EXISTS (
           SELECT 1 FROM events e INDEXED BY events_seq
           JOIN repos r ON r.repo_db_id = e.repo_db_id
           WHERE {AFTER_MARK}
             AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
             AND e.repo_db_id IN (SELECT value FROM json_each(?9))
             AND e.kind NOT IN (SELECT value FROM json_each(?6))
             AND NOT {people})"
    )
}

/// A feed of stored events (NEX-49): newest first, with the sync state
/// that says how far it can be trusted. The state covers only `world`
/// (the repos synced now) and the filtered repo (NEX-60).
pub(super) fn event_feed(
    conn: &Connection,
    f: &crate::events::Filter,
    w: Window,
    world: &[u64],
    limit: usize,
) -> Result<crate::events::Feed> {
    use crate::events::{EventRecord, Feed, FeedRow, HIDDEN_KINDS};
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let asked = f;
    let f = &crate::events::Filter {
        repo: name_now(&tx, f.repo.as_deref())?,
        ..f.clone()
    };
    let json = |v: &dyn erased::Json| v.json().map_err(|e| Error::Internal(e.to_string()));
    let kinds = json(&f.kinds)?;
    let hidden = json(&HIDDEN_KINDS)?;
    let world_ids: Vec<i64> = world
        .iter()
        .map(|id| to_i64(*id, "repo ID"))
        .collect::<Result<_>>()?;
    let world_json = json(&world_ids)?;
    let limit_i = i64::try_from(limit).unwrap_or(i64::MAX);
    let marks = (!w.marks.is_empty()).then(|| json(&w.marks)).transpose()?;
    // The statements share their numbers: ?1 to ?9, then the people's.
    let feed_values =
        |since: Option<i64>, limit: i64, after: Option<i64>, marks: &Option<String>| {
            use rusqlite::types::Value;
            let text = |v: &Option<String>| v.clone().map_or(Value::Null, Value::Text);
            let int = |v: Option<i64>| v.map_or(Value::Null, Value::Integer);
            vec![
                int(since),
                text(&f.repo),
                text(&f.actor),
                Value::Integer(limit),
                Value::Text(kinds.clone()),
                Value::Text(hidden.clone()),
                int(after),
                text(marks),
                Value::Text(world_json.clone()),
            ]
        };
    // The people read every row from the earlier of the window and the
    // heatmap on, and after the marks.
    let heat_ms = heat_first_hour(w.now_ms) * crate::landed::HOUR_MS;
    let first_ms = w.since_ms.map_or(heat_ms, |s| s.min(heat_ms));
    let who = feed_values(Some(first_ms), limit_i, None, &marks);
    let (people, people_args) = feed_people(&tx, w.people.as_deref(), &who, FEED_LIST_FROM)?;
    let values = |since: Option<i64>, limit: i64, after: Option<i64>, marks: &Option<String>| {
        let mut out = feed_values(since, limit, after, marks);
        out.extend(
            people_args
                .iter()
                .cloned()
                .map(rusqlite::types::Value::Text),
        );
        rusqlite::params_from_iter(out)
    };
    let mut stmt = tx
        .prepare(&feed_rows_sql(&people))
        .map_err(|e| Error::cache("prepare feed", e))?;
    let rows = stmt
        .query_map(values(w.since_ms, limit_i, w.after, &None), |r| {
            Ok((
                (
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ),
                (
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ),
            ))
        })
        .map_err(|e| Error::cache("read feed", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (
            (key, repo, kind, git_ref, before, after),
            (login, actor, at, at_ms, name, seq, actor_kind),
        ) = row.map_err(|e| Error::cache("read feed row", e))?;
        let repo = positive(repo, "repo ID")?;
        out.push(FeedRow {
            event: EventRecord {
                key,
                repo_db_id: repo,
                kind,
                git_ref,
                before_oid: before,
                after_oid: after,
                actor_login: login,
                actor_db_id: actor.map(|a| positive(a, "actor ID")).transpose()?,
                actor_kind: stored_kind(actor_kind.as_deref())?,
                occurred_at: at,
                occurred_at_ms: at_ms,
            },
            repo: name,
            seq,
            new: w.marks.get(&repo).is_some_and(|m| seq > *m),
            pr: None,
            commits: None,
            pr_size: None,
            pr_size_later: false,
            pr_title: None,
            pr_branch: false,
            on_default: false,
            pr_merged: false,
        });
    }
    drop(stmt);
    link_events(&tx, &mut out)?;
    event_sizes(&tx, &mut out)?;
    event_titles_and_merges(&tx, &mut out)?;
    event_default_branch(&tx, &mut out)?;
    let (all, total, new_count, out_of_scope): (i64, i64, i64, i64) = tx
        .query_row(
            &feed_counts_sql(&people),
            // The same numbers as the rows; the counts leave out ?4.
            values(w.since_ms, limit_i, w.after, &marks),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| Error::cache("count feed", e))?;
    // With no kinds asked, a row is either wanted or of a hidden kind:
    // `kind` is NOT NULL.
    let hidden_n = if f.kinds.is_empty() {
        (all - total).max(0) as u64
    } else {
        0
    };
    let total = total.max(0) as u64;
    let new_count = new_count.max(0) as u64;
    // Only a feed narrowed by `--actor`, `--type` or the scope's people
    // hides rows that can stop a mark.
    let hid = match &marks {
        Some(_) if f.actor.is_some() || !f.kinds.is_empty() || !people_args.is_empty() => {
            let mut stmt = tx
                .prepare(&feed_hid_sql(&people))
                .map_err(|e| Error::cache("prepare hidden events", e))?;
            let rows = stmt
                .query_map(values(w.since_ms, limit_i, w.after, &marks), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })
                .map_err(|e| Error::cache("read hidden events", e))?;
            rows.map(|r| {
                let (repo, seq) = r.map_err(|e| Error::cache("read hidden event", e))?;
                Ok((positive(repo, "repo ID")?, seq))
            })
            .collect::<Result<_>>()?
        }
        _ => std::collections::BTreeMap::new(),
    };
    let held = match &marks {
        Some(_) if !people_args.is_empty() => tx
            .query_row(
                &feed_held_sql(&people),
                values(None, limit_i, None, &marks),
                |r| r.get(0),
            )
            .map_err(|e| Error::cache("read held marks", e))?,
        _ => false,
    };
    // The last sequence number given out, and which cache gave it (NEX-66).
    let (cursor, cache_id): (i64, String) = tx
        .query_row(
            "SELECT (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'event_seq'),
                    (SELECT value FROM meta WHERE key = 'cache_id')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| Error::cache("read event cursor", e))?;
    let state = event_sync_state(&tx, &world_json, f.repo.as_deref())?;
    let history = match w.since_ms {
        Some(since) => history(&tx, &world_json, f.repo.as_deref(), since)?,
        None => crate::events::History::default(),
    };
    let heat = event_heat(
        &tx,
        &people,
        |since| values(Some(since), 0, None, &None),
        w.now_ms,
        &state,
    )?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Feed {
        outside: 0,
        events_outside: out_of_scope.max(0) as u64,
        held,
        asked: crate::events::RepoAsked::Read,
        filter: asked.clone(),
        rows: out,
        total,
        hidden: hidden_n,
        repos: state.repos,
        failing: state.failing,
        unsynced: state.unsynced,
        synced_at_ms: state.synced_at_ms,
        complete_since_ms: state.complete_since_ms,
        history,
        since_ms: w.since_ms,
        last_looked: None,
        looked_at_ms: None,
        new_count,
        hid,
        cursor,
        cache_id,
        look_lost: false,
        problem: None,
        sync_ended_ms: None,
        heat,
    })
}

/// The feed's rows per hour from ?1 on, for the heatmap (`event_heat`).
pub(super) fn feed_heat_sql(people: &str) -> String {
    use crate::landed::HOUR_MS;
    format!(
        "SELECT e.occurred_at_ms / {HOUR_MS}, count(*)
         FROM events e JOIN repos r ON r.repo_db_id = e.repo_db_id
         WHERE {FEED_FILTER} AND {FEED_WANTED} AND {people}
         GROUP BY 1"
    )
}

/// The first hour of the heatmap at `now_ms`: `HEAT_DAYS` back.
fn heat_first_hour(now_ms: i64) -> i64 {
    now_ms.div_euclid(crate::landed::HOUR_MS) - crate::events::HEAT_DAYS * 24 + 1
}

/// The heatmap's hours (NEX-263): the feed's events per hour over the
/// last `HEAT_DAYS`, by its filter (`FEED_FILTER`, `FEED_WANTED`) with
/// its own window and no insertion cursor, over the repos synced now
/// (`world_json`), whose sync state says which hours are read: a repo
/// that left my world keeps its stored events for a while, but its hours
/// are no longer checked. In the feed's transaction, so the counts and
/// the rows agree. An hour is read as landed's are (`window_hours`):
/// every repo synced after its end (the newest hour: after its start),
/// and the history complete from its start.
/// `people`: `feed_people`; `values`: the statement's, from a time on.
fn event_heat<P: rusqlite::Params>(
    conn: &Connection,
    people: &str,
    values: impl Fn(i64) -> P,
    now_ms: i64,
    state: &SyncState,
) -> Result<crate::events::Heat> {
    use crate::landed::HOUR_MS;
    let last = now_ms.div_euclid(HOUR_MS);
    let first = heat_first_hour(now_ms);
    let since_ms = first * HOUR_MS;
    let mut counts = vec![0u32; usize::try_from(last - first + 1).unwrap_or(0)];
    let mut stmt = conn
        .prepare_cached(&feed_heat_sql(people))
        .map_err(|e| Error::cache("prepare event heat", e))?;
    let found = stmt
        .query_map(values(since_ms), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| Error::cache("count event heat", e))?;
    for row in found {
        let (h, n) = row.map_err(|e| Error::cache("count event heat", e))?;
        // An event the host dates after this clock's hour is not in the
        // four weeks shown.
        if let Some(c) = usize::try_from(h - first)
            .ok()
            .and_then(|i| counts.get_mut(i))
        {
            *c = u32::try_from(n).unwrap_or(u32::MAX);
        }
    }
    let hours = counts
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let h = first + i as i64;
            let (start, end) = (h * HOUR_MS, (h + 1) * HOUR_MS);
            let synced = state
                .synced_at_ms
                .is_some_and(|s| end <= s || (h == last && start <= s));
            let complete = state.complete_since_ms.is_some_and(|c| c <= start);
            (synced && complete).then_some(n)
        })
        .collect();
    Ok(crate::events::Heat {
        first_ms: since_ms,
        hours,
    })
}

/// Each repo's event history against `since_ms` (NEX-162), over the
/// repos synced now (`world_json`), narrowed to `repo`.
fn history(
    conn: &Connection,
    world_json: &str,
    repo: Option<&str>,
    since_ms: i64,
) -> Result<crate::events::History> {
    let scope = "FROM repos r LEFT JOIN event_sync s ON s.repo_db_id = r.repo_db_id
         WHERE r.repo_db_id IN (SELECT value FROM json_each(?1))
           AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)";
    let (repos, done): (i64, i64) = conn
        .query_row(
            &format!("SELECT count(*), count(*) FILTER (WHERE s.complete_since_ms <= ?3) {scope}"),
            params![world_json, repo, since_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| Error::cache("read event history", e))?;
    // No complete history first, then the one that starts last.
    let behind = conn
        .query_row(
            &format!(
                "SELECT r.full_name, s.complete_since_ms {scope}
                   AND (s.complete_since_ms IS NULL OR s.complete_since_ms > ?3)
                 ORDER BY s.complete_since_ms IS NOT NULL, s.complete_since_ms DESC,
                          r.full_name
                 LIMIT 1"
            ),
            params![world_json, repo, since_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read event history", e))?;
    Ok(crate::events::History {
        repos: repos.max(0) as u64,
        done: done.max(0) as u64,
        behind,
        reading: false,
    })
}

/// How far the event history of my world can be trusted.
struct SyncState {
    repos: u64,
    failing: u64,
    unsynced: u64,
    synced_at_ms: Option<i64>,
    complete_since_ms: Option<i64>,
}

/// The state of the repos synced now (`world_json`), narrowed to `repo`.
/// A repo of my world with no sync row has never synced: it counts in
/// `unsynced`, and the feed is not "synced" until it has (NEX-144), as in
/// the landed feed.
fn event_sync_state(conn: &Connection, world_json: &str, repo: Option<&str>) -> Result<SyncState> {
    let (repos, failing, unsynced, never, synced, complete_never, complete): (
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
        i64,
        Option<i64>,
    ) = conn
        .query_row(
            "SELECT count(s.repo_db_id),
                    count(*) FILTER (WHERE s.last_error IS NOT NULL),
                    count(*) FILTER (WHERE s.repo_db_id IS NULL),
                    count(*) FILTER (WHERE s.repo_db_id IS NOT NULL AND s.last_success_ms IS NULL),
                    min(s.last_success_ms),
                    count(*) FILTER (WHERE s.complete_since_ms IS NULL),
                    max(s.complete_since_ms)
             FROM repos r
             LEFT JOIN event_sync s ON s.repo_db_id = r.repo_db_id
             WHERE r.repo_db_id IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)",
            params![world_json, repo],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(|e| Error::cache("read event sync state", e))?;
    Ok(SyncState {
        repos: repos.max(0) as u64,
        failing: failing.max(0) as u64,
        unsynced: unsynced.max(0) as u64,
        synced_at_ms: if never == 0 && unsynced == 0 {
            synced
        } else {
            None
        },
        complete_since_ms: if complete_never == 0 { complete } else { None },
    })
}

/// An agent's page of events, in insertion order, at most ?7 + 1. With
/// no cursor the window is a range, as in the feed (NEX-219). With one
/// the page walks `seq` from the cursor and stops at the limit, whatever
/// the planner's statistics say: with statistics of a big table it read
/// every stored event by time or by repo and sorted them (2.5 → 22.5 ms a
/// poll at 108,000 events, #258 review).
pub(super) fn event_page_sql(after: bool) -> String {
    let (index, window) = if after {
        (
            "INDEXED BY events_seq",
            "e.seq > ?2 AND e.occurred_at_ms >= coalesce(?1, -9223372036854775808)",
        )
    } else {
        (
            "",
            "e.occurred_at_ms >= coalesce(?1, -9223372036854775808) AND ?2 IS NULL",
        )
    };
    format!(
        "SELECT e.event_key, e.repo_db_id, e.kind, e.git_ref, e.before_oid, e.after_oid,
                e.actor_login, e.actor_db_id, e.occurred_at, e.occurred_at_ms, r.full_name,
                e.seq, e.actor_kind
         FROM events e {index} JOIN repos r ON r.repo_db_id = e.repo_db_id
         WHERE {window} {EVENT_PAGE_FILTER}"
    )
}

/// ?8 lists the repos of my world, as ?9 in `FEED_FILTER`: the page holds
/// the rows the TUI's feed shows (#653).
const EVENT_PAGE_FILTER: &str = "
       AND e.repo_db_id IN (SELECT value FROM json_each(?8))
       AND (?3 IS NULL OR r.full_name = ?3 COLLATE NOCASE)
       AND (?4 IS NULL OR e.actor_login = ?4 COLLATE NOCASE)
       AND (CASE WHEN json_array_length(?5) = 0
              THEN e.kind NOT IN (SELECT value FROM json_each(?6))
              ELSE e.kind IN (SELECT value FROM json_each(?5)) END)
     ORDER BY e.seq ASC
     LIMIT ?7 + 1";

/// At most `limit` + 1 events of an agent's page, in insertion order
/// after `after`, with no links. `world`: the repos of my world, as JSON.
/// `marks`: each repo's mark, whose later events are new.
fn event_page_rows(
    conn: &Connection,
    f: &crate::events::Filter,
    world: &str,
    since_ms: Option<i64>,
    after: Option<i64>,
    marks: &std::collections::BTreeMap<u64, i64>,
    limit: usize,
) -> Result<Vec<crate::events::FeedRow>> {
    use crate::events::{EventRecord, FeedRow, HIDDEN_KINDS};
    let json = |v: &dyn erased::Json| v.json().map_err(|e| Error::Internal(e.to_string()));
    let limit_i = i64::try_from(limit).unwrap_or(i64::MAX);
    conn.prepare_cached(&event_page_sql(after.is_some()))
        .map_err(|e| Error::cache("prepare event page", e))?
        .query_map(
            params![
                since_ms,
                after,
                f.repo,
                f.actor,
                json(&f.kinds)?,
                json(&HIDDEN_KINDS)?,
                limit_i,
                world
            ],
            |r| {
                let row = FeedRow {
                    event: EventRecord {
                        key: r.get(0)?,
                        repo_db_id: r.get::<_, i64>(1)? as u64,
                        kind: r.get(2)?,
                        git_ref: r.get(3)?,
                        before_oid: r.get(4)?,
                        after_oid: r.get(5)?,
                        actor_login: r.get(6)?,
                        actor_db_id: r.get::<_, Option<i64>>(7)?.map(|a| a as u64),
                        actor_kind: gic_proto::AuthorKind::Unknown,
                        occurred_at: r.get(8)?,
                        occurred_at_ms: r.get(9)?,
                    },
                    repo: r.get(10)?,
                    seq: r.get(11)?,
                    new: false,
                    pr: None,
                    commits: None,
                    pr_size: None,
                    pr_size_later: false,
                    pr_title: None,
                    pr_branch: false,
                    on_default: false,
                    pr_merged: false,
                };
                Ok((row, r.get::<_, Option<String>>(12)?))
            },
        )
        .map_err(|e| Error::cache("read event page", e))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| Error::cache("read event page row", e))?
        .into_iter()
        .map(|(mut row, kind)| {
            row.event.actor_kind = stored_kind(kind.as_deref())?;
            row.new = marks
                .get(&row.event.repo_db_id)
                .is_some_and(|m| row.seq > *m);
            Ok(row)
        })
        .collect()
}

/// One page of events for an agent (NEX-62), in insertion order after
/// `after`: a row stored late still comes after the cursor, and a page
/// never skips a row. `since_ms` filters by host time, as asked. `pick`
/// (NEX-414): only the rows that pass it fill the page, so the page reads
/// on until `limit` rows pass or no event is left, in one transaction.
/// Only the repos of `world` have rows: a repo that left keeps its stored
/// events, but they do not show (NEX-272, #653). An agent whose cursor
/// passed them while it was away does not get them when it is back.
pub(super) fn event_page(
    conn: &Connection,
    f: &crate::events::Filter,
    since_ms: Option<i64>,
    after: Option<i64>,
    world: &[u64],
    limit: usize,
    pick: Option<&crate::events::Pick>,
) -> Result<crate::events::EventPage> {
    use crate::events::EventPage;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let f = &crate::events::Filter {
        repo: name_now(&tx, f.repo.as_deref())?,
        ..f.clone()
    };
    let world_ids: Vec<i64> = world
        .iter()
        .map(|id| to_i64(*id, "repo ID"))
        .collect::<Result<_>>()?;
    let world_json =
        serde_json::to_string(&world_ids).map_err(|e| Error::Internal(e.to_string()))?;
    let (mut rows, more) = match pick {
        None => {
            let none = std::collections::BTreeMap::new();
            let mut rows = event_page_rows(&tx, f, &world_json, since_ms, after, &none, limit)?;
            let more = rows.len() > limit;
            rows.truncate(limit);
            link_events(&tx, &mut rows)?;
            (rows, more)
        }
        Some(pick) => picked_events(&tx, f, &world_json, since_ms, after, limit, pick)?,
    };
    event_sizes(&tx, &mut rows)?;
    let meta = |key: &str| -> Result<Option<String>> {
        tx.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| Error::cache("read meta", e))
    };
    let newest: i64 = meta("event_seq")?
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Internal("the cache has no event sequence".into()))?;
    let gone: i64 = meta("events_gone_seq")?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let cache_id =
        meta("cache_id")?.ok_or_else(|| Error::Internal("the cache has no ID".into()))?;
    let state = event_sync_state(&tx, &world_json, f.repo.as_deref())?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(EventPage {
        // A full page goes on after its last row; a page with every match
        // goes on after everything stored now.
        next: match (more, rows.last()) {
            (true, Some(last)) => last.seq,
            _ => newest.max(after.unwrap_or(0)),
        },
        rows,
        more,
        cache_id,
        gone,
        repos: state.repos,
        failing: state.failing,
        unsynced: state.unsynced,
        synced_at_ms: state.synced_at_ms,
        complete_since_ms: state.complete_since_ms,
    })
}

/// The first `limit` events that pass `pick`, with their links, and
/// whether another one passes. The rows are tested as Activity's `/`
/// tests them: with their PR and its title (NEX-339).
fn picked_events(
    conn: &Connection,
    f: &crate::events::Filter,
    world: &str,
    since_ms: Option<i64>,
    after: Option<i64>,
    limit: usize,
    pick: &crate::events::Pick,
) -> Result<(Vec<crate::events::FeedRow>, bool)> {
    const STEP: usize = crate::events::FEED_LIMIT;
    let mut at = after;
    let mut kept = Vec::new();
    loop {
        let mut rows = event_page_rows(conn, f, world, since_ms, at, &pick.marks, STEP)?;
        let last_step = rows.len() <= STEP;
        rows.truncate(STEP);
        at = rows.last().map(|r| r.seq).or(at);
        link_events(conn, &mut rows)?;
        event_titles_and_merges(conn, &mut rows)?;
        // No time on events: `now` does not change the answer.
        kept.extend(rows.into_iter().filter(|r| pick.query.matches(r, 0)));
        let more = kept.len() > limit;
        if more || last_step {
            kept.truncate(limit);
            return Ok((kept, more));
        }
    }
}

/// What each event links to (NEX-162). A landing on a default branch: the
/// PR of its tip as the landed sync stored it, and how many commits it
/// put there. Another push: the one PR whose stored head or commits hold
/// the event's `after`. Two PRs with that commit (a stack) link none, and
/// a landing the host said has no PR is never linked by commit.
fn link_events(conn: &Connection, rows: &mut [crate::events::FeedRow]) -> Result<()> {
    use std::collections::{BTreeSet, HashMap};
    // Three statements for any number of rows, not three per row: a feed
    // of 2,000 rows took 18 ms that way (NEX-219).
    let json = |v: &dyn erased::Json| v.json().map_err(|e| Error::Internal(e.to_string()));
    let linked: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.event
                .after_oid
                .as_ref()
                .is_some_and(|o| !o.bytes().all(|b| b == b'0'))
        })
        .map(|(i, _)| i)
        .collect();
    if linked.is_empty() {
        return Ok(());
    }
    let keys: Vec<&str> = linked.iter().map(|&i| rows[i].event.key.as_str()).collect();
    let mut landed: HashMap<String, (i64, Option<String>, Option<i64>)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT c.event_key, count(*), max(CASE WHEN c.position = 0 THEN c.pr_state END),
                        max(CASE WHEN c.position = 0 THEN c.pr_number END)
                 FROM landed_commits c JOIN landed_events l ON l.event_key = c.event_key
                 WHERE c.event_key IN (SELECT value FROM json_each(?1)) AND l.state = 'done'
                 GROUP BY c.event_key",
            )
            .map_err(|e| Error::cache("prepare event landings", e))?;
        let found = stmt
            .query_map([json(&keys)?], |r| {
                Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
            })
            .map_err(|e| Error::cache("read event landings", e))?;
        for row in found {
            let (key, link) = row.map_err(|e| Error::cache("read event landings", e))?;
            landed.insert(key, link);
        }
    }
    // The rows the landed sync did not link.
    let mut ask = Vec::new();
    for &i in &linked {
        let row = &mut rows[i];
        if let Some((count, state, number)) = landed.get(&row.event.key) {
            // A force push maps only its tip: how many commits it brought
            // is not known.
            if row.event.kind != "force_push" {
                row.commits = Some(*count as u64);
            }
            match (state.as_deref(), number) {
                (Some("pr"), Some(n)) => {
                    row.pr = Some(positive(*n, "PR number")?);
                    continue;
                }
                // The host said: no PR.
                (Some("none"), _) => continue,
                _ => {}
            }
        }
        ask.push(i);
    }
    if ask.is_empty() {
        return Ok(());
    }
    // A push the events sync read: the PR from its branch that holds its
    // commit, as the host said (founder report 2026-11-06).
    let keys: Vec<&str> = ask.iter().map(|&i| rows[i].event.key.as_str()).collect();
    let mut read: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT event_key, pr_number FROM event_pr_reads
                 WHERE event_key IN (SELECT value FROM json_each(?1)) AND pr_number IS NOT NULL",
            )
            .map_err(|e| Error::cache("prepare event PR reads", e))?;
        let found = stmt
            .query_map([json(&keys)?], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| Error::cache("read event PR reads", e))?;
        for row in found {
            let (key, number) = row.map_err(|e| Error::cache("read event PR reads", e))?;
            read.insert(key, number);
        }
    }
    let mut left = Vec::new();
    for i in ask {
        match read.get(&rows[i].event.key) {
            Some(n) => {
                rows[i].pr = Some(positive(*n, "PR number")?);
                // The read keeps only a PR whose head branch is the
                // pushed branch.
                rows[i].pr_branch = matches!(rows[i].event.kind.as_str(), "push" | "force_push");
            }
            None => left.push(i),
        }
    }
    let ask = left;
    if ask.is_empty() {
        return Ok(());
    }
    let commit_of = |row: &crate::events::FeedRow| -> Result<(i64, String)> {
        Ok((
            to_i64(row.event.repo_db_id, "repo ID")?,
            row.event.after_oid.clone().unwrap_or_default(),
        ))
    };
    // Each (repo, commit) with the one PR that holds it; two PRs (a
    // stack) link none. CROSS JOIN keeps the asked commits outside: the
    // planner otherwise reads every PR of the repo for each.
    // With the PR's stored head branch, to tell its own branch's pushes
    // from a push of its commit to another branch (NEX-314).
    type Linked = HashMap<(i64, String), (u64, Option<String>)>;
    let only = |sql: &str, wanted: &BTreeSet<(i64, String)>| -> Result<Linked> {
        let mut stmt = conn
            .prepare_cached(sql)
            .map_err(|e| Error::cache("prepare event PRs", e))?;
        let found = stmt
            .query_map([json(&wanted)?], |r| {
                Ok((
                    (r.get(0)?, r.get(1)?),
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| Error::cache("read event PR", e))?;
        let mut out = HashMap::new();
        for row in found {
            let (commit, prs, number, head_ref) =
                row.map_err(|e| Error::cache("read event PR", e))?;
            if prs == 1 {
                out.insert(commit, (positive(number, "PR number")?, head_ref));
            }
        }
        Ok(out)
    };
    let wanted = ask
        .iter()
        .map(|&i| commit_of(&rows[i]))
        .collect::<Result<BTreeSet<_>>>()?;
    let by_head = only(
        "SELECT j.value ->> 0, j.value ->> 1, count(DISTINCT p.number), max(p.number),
                max(p.head_ref)
         FROM json_each(?1) j
         CROSS JOIN pull_requests p
           ON p.repo_db_id = j.value ->> 0 AND p.head_sha = j.value ->> 1
         GROUP BY 1, 2",
        &wanted,
    )?;
    let wanted: BTreeSet<_> = wanted
        .into_iter()
        .filter(|c| !by_head.contains_key(c))
        .collect();
    let by_commit = if wanted.is_empty() {
        HashMap::new()
    } else {
        only(
            "SELECT j.value ->> 0, j.value ->> 1, count(DISTINCT p.number), max(p.number),
                    max(p.head_ref)
             FROM json_each(?1) j
             CROSS JOIN pr_commits c ON c.oid = j.value ->> 1
             CROSS JOIN pull_requests p ON p.pk = c.pr_pk AND p.repo_db_id = j.value ->> 0
             GROUP BY 1, 2",
            &wanted,
        )?
    };
    let mut left = Vec::new();
    for i in ask {
        let commit = commit_of(&rows[i])?;
        let linked = by_head.get(&commit).or_else(|| by_commit.get(&commit));
        rows[i].pr = linked.map(|(n, _)| *n);
        // Its own branch only when the PR's stored head branch is the
        // pushed one: a PR's head can also be main's new tip.
        rows[i].pr_branch = matches!(rows[i].event.kind.as_str(), "push" | "force_push")
            && linked.is_some_and(|(_, head)| {
                head.as_deref()
                    .is_some_and(|h| rows[i].event.git_ref.strip_prefix("refs/heads/") == Some(h))
            });
        if rows[i].pr.is_none() {
            left.push(i);
        }
    }
    link_by_branch(conn, rows, &left)
}

/// The stored PRs of each asked `[repo, branch]` that is not its repo's
/// default branch (`link_by_branch`), with when each ended. A PR whose
/// fetch said open (`state_fetched`, #661) with no end time was still
/// open at its `updatedAt`. The end in its detail is then of an earlier
/// close, before a reopen.
pub(super) const BRANCH_PRS_SQL: &str = "
SELECT j.value ->> 0, j.value ->> 1, p.number,
       coalesce(p.state_fetched, p.state) = 'open'
         AND (p.state = 'open' OR m.merged_at_ms IS NULL),
       p.created_at_ms, p.updated_at_ms,
       CASE WHEN p.state <> 'open'
         THEN coalesce(m.merged_at_ms, CASE WHEN p.state_fetched IS NULL
                                         THEN d.life_json ->> '$.closed' END) END
FROM json_each(?1) j
JOIN landed_sync s ON s.repo_db_id = j.value ->> 0 AND s.branch <> j.value ->> 1
CROSS JOIN pull_requests p ON p.repo_db_id = j.value ->> 0 AND p.head_ref = j.value ->> 1
LEFT JOIN merged_prs m
  ON p.state = 'merged' AND m.repo_db_id = p.repo_db_id AND m.number = p.number
LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk";

/// A stored PR whose head branch a push names (`link_by_branch`).
struct BranchPr {
    number: i64,
    open: bool,
    created_ms: i64,
    updated_ms: i64,
    /// When it was merged or closed, as GitHub said: from the merged PRs
    /// of the landed sync, or from the PR's detail (GitHub sets
    /// `closedAt` at a merge too). `None`: not known.
    ended_ms: Option<i64>,
}

/// Whether a stored PR on a push's branch is that push's PR: it was
/// open on the branch at the push's time `at` (all times are GitHub's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fits {
    /// Not that push's PR.
    No,
    /// Opened at or before the push, and open at the push: read open
    /// at or after it, or merged or closed at or after it.
    Yes,
    /// Opened at or before the push, and can have ended before it: read
    /// open before the push, or ended at a time not known.
    Maybe,
}

impl BranchPr {
    fn fits(&self, at: i64) -> Fits {
        // A PR opened after the push did not exist then.
        if self.created_ms > at {
            return Fits::No;
        }
        // A PR read open before the push can have ended since.
        if self.open {
            return if self.updated_ms >= at {
                Fits::Yes
            } else {
                Fits::Maybe
            };
        }
        match self.ended_ms {
            Some(end) if end >= at => Fits::Yes,
            Some(_) => Fits::No,
            // `updatedAt` is never before the end: updated before the
            // push, it ended before the push.
            None if self.updated_ms < at => Fits::No,
            None => Fits::Maybe,
        }
    }
}

/// Link the pushes in `ask` that no commit links to the stored PR of
/// their branch (NEX-281): a force push rewrites the commits a PR held.
/// The branch name is the only link, so a wrong link is easy and worse
/// than none:
/// - only a `push` or `force_push` to a branch, never a landing (an event
///   the landed sync mapped) and never the repo's default branch, nor
///   any branch of a repo whose default branch is not known: a deploy PR
///   from `main` would take every push to `main`;
/// - only a PR of the same repo whose head branch is in that repo
///   (`head_ref` is stored only then) and has that exact name;
/// - only a PR that was open on the branch at the push: opened at or
///   before it, and open when read at or after the push, or merged or
///   closed at or after it;
/// - only when exactly one PR fits, and no other PR may fit (one read
///   open before the push, or one that ended at a time not known). Else
///   no link.
fn link_by_branch(
    conn: &Connection,
    rows: &mut [crate::events::FeedRow],
    ask: &[usize],
) -> Result<()> {
    use std::collections::{BTreeSet, HashMap, HashSet};
    let json = |v: &dyn erased::Json| v.json().map_err(|e| Error::Internal(e.to_string()));
    let branch_of = |row: &crate::events::FeedRow| -> Option<(u64, String)> {
        if !matches!(row.event.kind.as_str(), "push" | "force_push") {
            return None;
        }
        let name = row.event.git_ref.strip_prefix("refs/heads/")?;
        Some((row.event.repo_db_id, name.to_owned()))
    };
    let ask: Vec<usize> = ask
        .iter()
        .copied()
        .filter(|&i| branch_of(&rows[i]).is_some())
        .collect();
    if ask.is_empty() {
        return Ok(());
    }
    // A landing in any state: its PR comes from the landed sync or not
    // at all.
    let keys: Vec<&str> = ask.iter().map(|&i| rows[i].event.key.as_str()).collect();
    let landings: HashSet<String> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT event_key FROM landed_events
                 WHERE event_key IN (SELECT value FROM json_each(?1))",
            )
            .map_err(|e| Error::cache("prepare landings of pushes", e))?;
        let found = stmt
            .query_map([json(&keys)?], |r| r.get(0))
            .map_err(|e| Error::cache("read landings of pushes", e))?;
        found
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| Error::cache("read landings of pushes", e))?
    };
    let ask: Vec<usize> = ask
        .into_iter()
        .filter(|&i| !landings.contains(&rows[i].event.key))
        .collect();
    let wanted: BTreeSet<(i64, String)> = ask
        .iter()
        .filter_map(|&i| branch_of(&rows[i]))
        .map(|(repo, name)| Ok((to_i64(repo, "repo ID")?, name)))
        .collect::<Result<_>>()?;
    if wanted.is_empty() {
        return Ok(());
    }
    // One read per branch, through `pr_head_ref`.
    let mut stmt = conn
        .prepare_cached(BRANCH_PRS_SQL)
        .map_err(|e| Error::cache("prepare branch PRs", e))?;
    let found = stmt
        .query_map([json(&wanted)?], |r| {
            Ok((
                (r.get::<_, i64>(0)?, r.get::<_, String>(1)?),
                BranchPr {
                    number: r.get(2)?,
                    open: r.get(3)?,
                    created_ms: r.get(4)?,
                    updated_ms: r.get(5)?,
                    ended_ms: r.get(6)?,
                },
            ))
        })
        .map_err(|e| Error::cache("read branch PRs", e))?;
    let mut prs: HashMap<(i64, String), Vec<BranchPr>> = HashMap::new();
    for row in found {
        let (branch, pr) = row.map_err(|e| Error::cache("read branch PRs", e))?;
        prs.entry(branch).or_default().push(pr);
    }
    for i in ask {
        let Some((repo, name)) = branch_of(&rows[i]) else {
            continue;
        };
        let Some(found) = prs.get(&(to_i64(repo, "repo ID")?, name)) else {
            continue;
        };
        let at = rows[i].event.occurred_at_ms;
        let fits: Vec<(Fits, i64)> = found
            .iter()
            .map(|p| (p.fits(at), p.number))
            .filter(|(f, _)| *f != Fits::No)
            .collect();
        if let [(Fits::Yes, n)] = fits.as_slice() {
            rows[i].pr = Some(positive(*n, "PR number")?);
            // Linked by its branch, which is the PR's head branch.
            rows[i].pr_branch = true;
        }
    }
    Ok(())
}

/// Read PR sizes in a few batches, in the feed's read transaction. A
/// stored commit can link an old push to a PR, but cannot give it
/// today's size. The size at the event's head, first:
/// - a landing's merged PR, as the landed sync read it (rule 56);
/// - the PR list's cache, at the event's head or for its landing;
/// - a push's PR read at the event's head (rule 57).
///
/// Else a push that is no landing takes the newest size read after it:
/// the PR's size at a later head (`pr_size_later`).
fn event_sizes(conn: &Connection, rows: &mut [crate::events::FeedRow]) -> Result<()> {
    use crate::events::FeedRow;
    let wanted: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            Some((
                i,
                row.event.repo_db_id,
                row.pr?,
                &row.event.key,
                row.event.after_oid.as_deref()?,
            ))
        })
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(&wanted).map_err(|e| Error::Internal(e.to_string()))?;
    // Each statement gives the row, its counts and when they were read.
    let sized = |sql: &str| -> Result<Vec<(usize, Option<super::Size>, i64)>> {
        let mut stmt = conn
            .prepare_cached(sql)
            .map_err(|e| Error::cache("prepare event sizes", e))?;
        let found = stmt
            .query_map([&json], |r| {
                Ok((
                    r.get::<_, i64>(0)? as usize,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                ))
            })
            .map_err(|e| Error::cache("read event sizes", e))?;
        let mut out = Vec::new();
        for row in found {
            let (i, additions, deletions, files, at) =
                row.map_err(|e| Error::cache("read event size row", e))?;
            let size = match (additions, deletions, files) {
                (Some(a), Some(d), Some(f)) => Some(super::Size {
                    additions: size_part(a)?,
                    deletions: size_part(d)?,
                    changed_files: size_part(f)?,
                }),
                _ => None,
            };
            out.push((i, size, at));
        }
        Ok(out)
    };
    let landed = sized(
        "SELECT j.value ->> 0, c.pr_additions, c.pr_deletions, c.pr_changed_files, 0
         FROM json_each(?1) j
         CROSS JOIN landed_commits c ON c.event_key = j.value ->> 3 AND c.position = 0
         JOIN landed_events l ON l.event_key = c.event_key AND l.state = 'done'
         WHERE c.repo_db_id = j.value ->> 1 AND c.pr_state = 'pr'
           AND c.pr_number = j.value ->> 2 AND c.oid = j.value ->> 4
           AND c.pr_additions IS NOT NULL",
    )?;
    let cached = sized(
        "SELECT j.value ->> 0, p.additions, p.deletions, p.changed_files, 0
         FROM json_each(?1) j
         CROSS JOIN pull_requests p
           ON p.repo_db_id = j.value ->> 1 AND p.number = j.value ->> 2
         WHERE p.size_head = p.head_sha
           AND (p.head_sha = j.value ->> 4 OR EXISTS (
             SELECT 1 FROM landed_commits c
             JOIN landed_events l ON l.event_key = c.event_key AND l.state = 'done'
             WHERE c.event_key = j.value ->> 3 AND c.position = 0
               AND c.repo_db_id = p.repo_db_id AND c.pr_state = 'pr'
               AND c.pr_number = p.number AND c.oid = j.value ->> 4))",
    )?;
    let read = sized(
        "SELECT j.value ->> 0, r.additions, r.deletions, r.changed_files, max(r.read_at_ms)
         FROM json_each(?1) j
         CROSS JOIN event_pr_reads r
           ON r.repo_db_id = j.value ->> 1 AND r.pr_number = j.value ->> 2
         WHERE r.head_oid = j.value ->> 4 AND r.additions IS NOT NULL
         GROUP BY 1",
    )?;
    let set = |rows: &mut [FeedRow], found: Vec<(usize, Option<super::Size>, i64)>| {
        for (i, size, _) in found {
            if rows[i].pr_size.is_none() {
                rows[i].pr_size = size;
            }
        }
    };
    set(rows, landed);
    set(rows, cached);
    set(rows, read);
    // The newest size read after the push, by the events sync or for the
    // PR list. Not for a landing: its size is its merged PR's. "After" is
    // on gic's clock, as the reads are: a read after gic stored the event
    // came after the push. GitHub's event time is on another clock (review
    // of #430).
    let mut newest: std::collections::HashMap<usize, (super::Size, i64)> =
        std::collections::HashMap::new();
    for (i, size, at) in sized(
        "SELECT j.value ->> 0, r.additions, r.deletions, r.changed_files, max(r.read_at_ms)
         FROM json_each(?1) j
         CROSS JOIN event_pr_reads r
           ON r.repo_db_id = j.value ->> 1 AND r.pr_number = j.value ->> 2
         JOIN events e ON e.event_key = j.value ->> 3
         WHERE r.additions IS NOT NULL AND r.read_at_ms > e.fetched_at_ms
           AND NOT EXISTS (SELECT 1 FROM landed_events l WHERE l.event_key = j.value ->> 3)
         GROUP BY 1",
    )?
    .into_iter()
    .chain(sized(
        "SELECT j.value ->> 0, p.additions, p.deletions, p.changed_files, p.size_at_ms
         FROM json_each(?1) j
         CROSS JOIN pull_requests p
           ON p.repo_db_id = j.value ->> 1 AND p.number = j.value ->> 2
         JOIN events e ON e.event_key = j.value ->> 3
         WHERE p.size_head = p.head_sha AND p.size_at_ms > e.fetched_at_ms
           AND NOT EXISTS (SELECT 1 FROM landed_events l WHERE l.event_key = j.value ->> 3)",
    )?) {
        let Some(size) = size else { continue };
        if rows[i].pr_size.is_none() && newest.get(&i).is_none_or(|(_, t)| at > *t) {
            newest.insert(i, (size, at));
        }
    }
    for (i, (size, _)) in newest {
        rows[i].pr_size = Some(size);
        rows[i].pr_size_later = true;
    }
    Ok(())
}

/// The linked PRs' stored titles (NEX-314), and whether each is stored
/// as merged, in the feed's read transaction: two statements for any
/// number of rows. A landing takes the title the landed sync stored with
/// it, as the PR was merged (an edit just before a squash merge is newer
/// than the PR list's read); every other row the PR list's.
fn event_titles_and_merges(conn: &Connection, rows: &mut [crate::events::FeedRow]) -> Result<()> {
    let wanted: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| Some((i, row.event.repo_db_id, row.pr?, &row.event.key)))
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(&wanted).map_err(|e| Error::Internal(e.to_string()))?;
    for sql in [
        "SELECT j.value ->> 0, c.pr_title, false
         FROM json_each(?1) j
         CROSS JOIN landed_commits c ON c.event_key = j.value ->> 3 AND c.position = 0
         JOIN landed_events l ON l.event_key = c.event_key AND l.state = 'done'
         WHERE c.repo_db_id = j.value ->> 1 AND c.pr_state = 'pr'
           AND c.pr_number = j.value ->> 2 AND c.pr_title IS NOT NULL",
        "SELECT j.value ->> 0, p.title,
                p.state = 'merged' OR EXISTS (SELECT 1 FROM merged_prs m
                  WHERE m.repo_db_id = p.repo_db_id AND m.number = p.number)
         FROM json_each(?1) j
         CROSS JOIN pull_requests p
           ON p.repo_db_id = j.value ->> 1 AND p.number = j.value ->> 2",
    ] {
        let mut stmt = conn
            .prepare_cached(sql)
            .map_err(|e| Error::cache("prepare event titles", e))?;
        let found = stmt
            .query_map([&json], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .map_err(|e| Error::cache("read event titles", e))?;
        for row in found {
            let (i, title, merged) = row.map_err(|e| Error::cache("read event title", e))?;
            let row = usize::try_from(i)
                .ok()
                .and_then(|i| rows.get_mut(i))
                .ok_or_else(|| Error::Internal("a title for a row not asked".into()))?;
            if row.pr_title.is_none() {
                row.pr_title = Some(title);
            }
            row.pr_merged |= merged;
        }
    }
    Ok(())
}

/// Which rows are on their repo's default branch, as the landed sync
/// names it (NEX-314): one statement for any number of rows.
fn event_default_branch(conn: &Connection, rows: &mut [crate::events::FeedRow]) -> Result<()> {
    let repos: std::collections::BTreeSet<u64> = rows.iter().map(|r| r.event.repo_db_id).collect();
    if repos.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(&repos).map_err(|e| Error::Internal(e.to_string()))?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT s.repo_db_id, s.branch FROM json_each(?1) j
             CROSS JOIN landed_sync s ON s.repo_db_id = j.value
             WHERE s.branch IS NOT NULL",
        )
        .map_err(|e| Error::cache("prepare default branches", e))?;
    let found = stmt
        .query_map([&json], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| Error::cache("read default branches", e))?;
    let mut branch = std::collections::HashMap::new();
    for row in found {
        let (repo, name) = row.map_err(|e| Error::cache("read default branch", e))?;
        branch.insert(positive(repo, "repo ID")?, format!("refs/heads/{name}"));
    }
    for r in rows.iter_mut() {
        r.on_default = branch.get(&r.event.repo_db_id) == Some(&r.event.git_ref);
    }
    Ok(())
}

/// JSON text for SQL `json_each`, from any serializable list.
mod erased {
    pub trait Json {
        fn json(&self) -> serde_json::Result<String>;
    }

    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> serde_json::Result<String> {
            serde_json::to_string(self)
        }
    }
}

/// Where one repo's stored events stand.
///
/// The newest time is that of `newest_key`, the newest event of the last
/// whole walk, never the newest stored event (#691): a walk stores its
/// first page before it ends, and a walk that started before the stored
/// one adds only its events. Neither is a known part. When that event
/// is gone (older than the retention), no time is known, and the next
/// walk reads all that is kept.
pub(super) fn event_state(conn: &Connection, repo_db_id: u64) -> Result<crate::events::EventState> {
    conn.query_row(
        "SELECT etag, newest_key, complete_since_ms, last_success_ms,
                (SELECT occurred_at_ms FROM events
                 WHERE event_key = event_sync.newest_key AND repo_db_id = ?1),
                older_cursor
         FROM event_sync WHERE repo_db_id = ?1",
        [to_i64(repo_db_id, "repo ID")?],
        |r| {
            Ok(crate::events::EventState {
                etag: r.get(0)?,
                newest_key: r.get(1)?,
                complete_since_ms: r.get(2)?,
                last_success_ms: r.get(3)?,
                newest_at_ms: r.get(4)?,
                older_cursor: r.get(5)?,
            })
        },
    )
    .optional()
    .map(Option::unwrap_or_default)
    .map_err(|e| Error::cache("read event state", e))
}

/// A section's PRs whose waiting workflows are due (NEX-89), at most
/// `limit`. First the heads whose shown CI is not known without the read
/// (#658), most recently updated first. Then the open heads that still
/// wait, and those whose rollup shows as it is, the one not read for the
/// longest first, so a section of many waiting heads reads all in turn.
/// With these the heads that showed no checks and none waiting to a read
/// less than `SETTLES_MS` after the PR's update (#713), once that time is
/// over at `now_ms`: the host makes the suites some seconds after a push.
pub(super) fn waiting_due(
    conn: &Connection,
    host: &Host,
    section_key: &str,
    limit: usize,
    now_ms: i64,
) -> Result<Vec<super::WaitingDue>> {
    conn.prepare_cached(concat!(
        "SELECT node_id, repo_db_id, number, hides, head_sha, settles_at, early FROM (
           SELECT p.pk, p.node_id, p.repo_db_id, p.number, p.updated_at_ms, p.head_sha,
                  p.waiting_at_ms, p.state = 'open' AS open, p.waiting_count > 0 AS waits,
                  coalesce(",
        approval_answered!(),
        ", 0) AS answered,
                  p.ci_known = 1 AND coalesce(p.ci_state, 'success') = 'success'
                  AND NOT coalesce(",
        approval_answered!(),
        ", 0) AS hides,
                  p.updated_at_ms + ?3 AS settles_at,
                  p.ci_known = 1 AND p.ci_state IS NULL AND p.waiting_head = p.head_sha
                  AND p.waiting_rollup = 'none' AND p.waiting_count = 0
                  AND p.waiting_at_ms < p.updated_at_ms + ?3
                  AND p.updated_at_ms + ?3 <= ?4 AS early
           FROM section_members m JOIN pull_requests p ON p.pk = m.pr_pk
           WHERE m.section_key = ?1 AND p.head_sha IS NOT NULL)
         WHERE hides OR (open AND (NOT answered OR waits OR early))
         ORDER BY hides DESC, CASE WHEN hides THEN 0 ELSE coalesce(waiting_at_ms, 0) END,
                  updated_at_ms DESC, pk
         LIMIT ?2"
    ))
    .and_then(|mut s| {
        s.query_map(
            params![
                section_key,
                i64::try_from(limit).unwrap_or(i64::MAX),
                super::SETTLES_MS,
                now_ms
            ],
            |r| {
                Ok(super::WaitingDue {
                    node_id: r.get(0)?,
                    id: PrId {
                        host: host.clone(),
                        repo_db_id: r.get::<_, i64>(1)? as u64,
                        number: r.get::<_, i64>(2)? as u64,
                    },
                    hides: r.get(3)?,
                    head_sha: r.get(4)?,
                    settles_at_ms: r.get(5)?,
                    early: r.get::<_, Option<bool>>(6)? == Some(true),
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()
    })
    .map_err(|e| Error::cache("read PRs with waiting workflows due", e))
}

/// Open members of a section whose review requests are due (NEX-261),
/// the newest update first, at most `limit`, with the `updated_at_ms` the
/// read is for. Due: never read, updated since (a new request moves it),
/// read more than `stale_ms` before `now_ms`, or read after `now_ms` (a
/// backward clock step).
pub(super) fn asks_due(
    conn: &Connection,
    section_key: &str,
    limit: usize,
    now_ms: i64,
    stale_ms: i64,
) -> Result<Vec<(String, i64)>> {
    conn.prepare_cached(
        "SELECT p.node_id, p.updated_at_ms FROM section_members m
         JOIN pull_requests p ON p.pk = m.pr_pk
         WHERE m.section_key = ?1 AND p.state = 'open'
           AND (p.asked_read_ms IS NULL OR p.asked_updated_ms IS NOT p.updated_at_ms
                OR p.asked_read_ms < ?3 - ?4 OR p.asked_read_ms > ?3 + ?5)
         ORDER BY p.updated_at_ms DESC, p.pk
         LIMIT ?2",
    )
    .and_then(|mut s| {
        s.query_map(
            params![
                section_key,
                i64::try_from(limit).unwrap_or(i64::MAX),
                now_ms,
                stale_ms,
                crate::time::CLOCK_STEP_MS
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()
    })
    .map_err(|e| Error::cache("read PRs with review requests due", e))
}

/// The section's open PRs whose issue links are due (NEX-261): never
/// read, read for another update, read more than `fresh_ms` ago (another
/// PR can link the issue without a change to this one), or read after
/// now (a backward clock step). Most recently updated first; node ID and
/// `updated_at_ms`.
pub(super) fn links_due(
    conn: &Connection,
    section_key: &str,
    limit: usize,
    now_ms: i64,
    fresh_ms: i64,
) -> Result<Vec<(String, i64)>> {
    conn.prepare_cached(
        "SELECT p.node_id, p.updated_at_ms FROM section_members m
         JOIN pull_requests p ON p.pk = m.pr_pk
         LEFT JOIN issue_links l ON l.pr_pk = p.pk
         WHERE m.section_key = ?1 AND p.state = 'open'
           AND (l.pr_pk IS NULL OR l.updated_ms IS NOT p.updated_at_ms
                OR l.read_ms < ?3 - ?5 OR l.read_ms > ?3 + ?4)
         ORDER BY p.updated_at_ms DESC, p.pk
         LIMIT ?2",
    )
    .and_then(|mut s| {
        s.query_map(
            params![
                section_key,
                i64::try_from(limit).unwrap_or(i64::MAX),
                now_ms,
                crate::time::CLOCK_STEP_MS,
                fresh_ms
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()
    })
    .map_err(|e| Error::cache("read PRs with issue links due", e))
}

/// The section's open PRs whose head moved since my latest review and
/// whose changes since it are due (NEX-261): never read, or read for
/// another head, review or update, or read after now (a backward clock
/// step). Most recently updated first; node ID and `updated_at_ms`.
pub(super) fn since_due(
    conn: &Connection,
    section_key: &str,
    limit: usize,
    now_ms: i64,
) -> Result<Vec<(String, i64)>> {
    conn.prepare_cached(
        "SELECT p.node_id, p.updated_at_ms FROM section_members m
         JOIN pull_requests p ON p.pk = m.pr_pk
         LEFT JOIN review_since s ON s.pr_pk = p.pk
         WHERE m.section_key = ?1 AND p.state = 'open'
           AND p.my_review_oid IS NOT NULL AND p.head_sha IS NOT NULL
           AND p.head_sha <> p.my_review_oid
           AND (s.pr_pk IS NULL OR s.updated_ms IS NOT p.updated_at_ms
                OR s.head_oid IS NOT p.head_sha OR s.review_oid IS NOT p.my_review_oid
                OR s.read_ms > ?3 + ?4)
         ORDER BY p.updated_at_ms DESC, p.pk
         LIMIT ?2",
    )
    .and_then(|mut s| {
        s.query_map(
            params![
                section_key,
                i64::try_from(limit).unwrap_or(i64::MAX),
                now_ms,
                crate::time::CLOCK_STEP_MS
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<(String, i64)>>>()
    })
    .map_err(|e| Error::cache("read PRs with changes since your review due", e))
}

fn pr_detail(conn: &Connection, pk: i64) -> Result<Option<PrDetailView>> {
    pr_detail_with(conn, pk, Words::Read)
}

/// How much a detail read of one PR takes: the PR view reads its words
/// whole, a standing reads none. `:next` reads its details in one batch
/// (`next_details`, #963).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Words {
    /// The conversation, each thread's comments, the check medians and
    /// the run-again answers: the PR view's read.
    Read,
    /// What a standing rests on alone (NEX-438): the digest of the words
    /// (`asks_json`, NEX-372), and the threads without their comments
    /// (their bodies and diff hunks), as `merge::of` reads only whether
    /// each is resolved. No medians: no view shows them. Following reads
    /// it for each followed PR after each sync.
    Standing,
}

/// A PR's detail state by its `pk`, in `DetailState`'s order. The
/// conversation only when `?2`.
const DETAIL_STATE_SQL: &str = "SELECT fetched_at_ms, checks_total, threads_total, requested_total,
            requested_json, reviews_json, head_oid, merge_known, merge_oid,
            coalesce(checks_at_ms, fetched_at_ms), events_known, merge_json,
            pr_updated_at_ms, stack_json, opinions_json,
            CASE WHEN ?2 THEN conversation_json END, life_json,
            ci_state, base_oid, asks_json, pending_review_json
     FROM pr_detail_state WHERE pr_pk = ?1";

/// A PR's checks by its `pk` (`check_record`'s columns), in the order
/// the views show them: by name, then key.
pub(super) const DETAIL_CHECKS_SQL: &str =
    "SELECT check_key, kind, name, workflow, status, conclusion, started_at_ms,
            completed_at_ms, url, event, attempt, description, app_id,
            is_required
     FROM pr_checks WHERE pr_pk = ?1 ORDER BY name, check_key";

/// A PR's review threads by its `pk` (`thread_row`'s columns): by path,
/// line, node ID.
pub(super) const DETAIL_THREADS_SQL: &str =
    "SELECT thread_node_id, path, line, original_line, start_line, diff_side,
            is_resolved, is_outdated, comments_total, viewer_can_resolve,
            viewer_can_unresolve, commit_known, commit_oid
     FROM review_threads WHERE pr_pk = ?1
     ORDER BY path, coalesce(line, original_line), thread_node_id";

/// A thread's comments, whole: the PR view's read.
pub(super) const DETAIL_COMMENTS_SQL: &str =
    "SELECT comment_db_id, author_login, author_kind, body, created_at_ms, diff_hunk,
            author_association, state, is_minimized, minimized_reason, published_at_ms
     FROM review_comments WHERE thread_node_id = ?1
     ORDER BY created_at_ms, comment_db_id";

/// A row of `pr_detail_state` as a detail read takes it
/// (`DETAIL_STATE_SQL`, `NEXT_DETAILS_SQL`).
struct DetailState {
    fetched_at_ms: i64,
    checks_total: i64,
    threads_total: i64,
    requested_total: i64,
    requested: String,
    reviews: String,
    head_sha: Option<String>,
    merge_known: bool,
    merge_oid: Option<String>,
    checks_at_ms: i64,
    events_known: bool,
    merge_json: Option<String>,
    pr_updated_at_ms: Option<i64>,
    stack_json: Option<String>,
    opinions_json: Option<String>,
    conversation_json: Option<String>,
    life_json: Option<String>,
    ci_state: Option<String>,
    base_oid: Option<String>,
    asks_json: Option<String>,
    pending_json: Option<String>,
}

/// `DetailState` from the 21 columns of `r` from `at` on.
fn detail_state(r: &Row<'_>, at: usize) -> rusqlite::Result<DetailState> {
    Ok(DetailState {
        fetched_at_ms: r.get(at)?,
        checks_total: r.get(at + 1)?,
        threads_total: r.get(at + 2)?,
        requested_total: r.get(at + 3)?,
        requested: r.get(at + 4)?,
        reviews: r.get(at + 5)?,
        head_sha: r.get(at + 6)?,
        merge_known: r.get(at + 7)?,
        merge_oid: r.get(at + 8)?,
        checks_at_ms: r.get(at + 9)?,
        events_known: r.get(at + 10)?,
        merge_json: r.get(at + 11)?,
        pr_updated_at_ms: r.get(at + 12)?,
        stack_json: r.get(at + 13)?,
        opinions_json: r.get(at + 14)?,
        conversation_json: r.get(at + 15)?,
        life_json: r.get(at + 16)?,
        ci_state: r.get(at + 17)?,
        base_oid: r.get(at + 18)?,
        asks_json: r.get(at + 19)?,
        pending_json: r.get(at + 20)?,
    })
}

/// A check from the 14 columns of `r` from `at` on
/// (`DETAIL_CHECKS_SQL`, `NEXT_CHECKS_SQL`).
fn check_record(r: &Row<'_>, at: usize) -> rusqlite::Result<CheckRecord> {
    Ok(CheckRecord {
        key: r.get(at)?,
        kind: if r.get::<_, String>(at + 1)? == "run" {
            CheckKind::Run
        } else {
            CheckKind::Status
        },
        name: r.get(at + 2)?,
        workflow: r.get(at + 3)?,
        status: r.get(at + 4)?,
        conclusion: r.get(at + 5)?,
        started_at_ms: r.get(at + 6)?,
        completed_at_ms: r.get(at + 7)?,
        url: r.get(at + 8)?,
        event: r.get(at + 9)?,
        attempt: r.get(at + 10)?,
        description: r.get(at + 11)?,
        // The schema holds it above 0.
        app_id: r.get::<_, Option<i64>>(at + 12)?.map(i64::unsigned_abs),
        is_required: r.get(at + 13)?,
    })
}

/// A row of `review_threads` as a detail read takes it
/// (`DETAIL_THREADS_SQL`, `NEXT_THREADS_SQL`).
struct ThreadRow {
    node_id: String,
    path: String,
    line: Option<i64>,
    original_line: Option<i64>,
    start_line: Option<i64>,
    diff_side: Option<String>,
    is_resolved: bool,
    is_outdated: bool,
    comments_total: i64,
    viewer_can_resolve: Option<bool>,
    viewer_can_unresolve: Option<bool>,
    commit_known: bool,
    commit_oid: Option<String>,
}

/// `ThreadRow` from the 13 columns of `r` from `at` on.
fn thread_row(r: &Row<'_>, at: usize) -> rusqlite::Result<ThreadRow> {
    Ok(ThreadRow {
        node_id: r.get(at)?,
        path: r.get(at + 1)?,
        line: r.get(at + 2)?,
        original_line: r.get(at + 3)?,
        start_line: r.get(at + 4)?,
        diff_side: r.get(at + 5)?,
        is_resolved: r.get(at + 6)?,
        is_outdated: r.get(at + 7)?,
        comments_total: r.get(at + 8)?,
        viewer_can_resolve: r.get(at + 9)?,
        viewer_can_unresolve: r.get(at + 10)?,
        commit_known: r.get(at + 11)?,
        commit_oid: r.get(at + 12)?,
    })
}

/// `t` as a thread with `comments`.
fn thread_record(t: ThreadRow, comments: Vec<CommentRecord>) -> Result<ThreadRecord> {
    let line = |v: Option<i64>| {
        v.map(|v| u64::try_from(v).map_err(|_| corrupt("thread line", &v.to_string())))
            .transpose()
    };
    let total = t.comments_total;
    Ok(ThreadRecord {
        line: line(t.line)?,
        original_line: line(t.original_line)?,
        start_line: line(t.start_line)?,
        comments_total: u64::try_from(total)
            .map_err(|_| corrupt("detail count", &total.to_string()))?,
        node_id: t.node_id,
        path: t.path,
        diff_side: t.diff_side,
        is_resolved: t.is_resolved,
        is_outdated: t.is_outdated,
        comments,
        viewer_can_resolve: t.viewer_can_resolve,
        viewer_can_unresolve: t.viewer_can_unresolve,
    })
}

fn pr_detail_with(conn: &Connection, pk: i64, words: Words) -> Result<Option<PrDetailView>> {
    let err = |what: &'static str| move |e| Error::cache(what, e);
    let Some(state) = conn
        .query_row(DETAIL_STATE_SQL, params![pk, words == Words::Read], |r| {
            detail_state(r, 0)
        })
        .optional()
        .map_err(err("read detail state"))?
    else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(DETAIL_CHECKS_SQL)
        .map_err(err("read checks"))?;
    let checks = stmt
        .query_map([pk], |r| check_record(r, 0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(err("read checks"))?;
    let mut stmt = conn
        .prepare_cached(DETAIL_THREADS_SQL)
        .map_err(err("read threads"))?;
    let rows = stmt
        .query_map([pk], |r| thread_row(r, 0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(err("read threads"))?;
    // The standing reads no comment (#968): no statement for them.
    let mut comments = (words == Words::Read)
        .then(|| conn.prepare_cached(DETAIL_COMMENTS_SQL))
        .transpose()
        .map_err(err("read comments"))?;
    let mut threads = Vec::with_capacity(rows.len());
    let mut thread_commits = std::collections::BTreeMap::new();
    for t in rows {
        // NEX-33: a row stored before step 42 was not asked.
        if t.commit_known {
            thread_commits.insert(t.node_id.clone(), t.commit_oid.clone());
        }
        let list = match comments.as_mut() {
            None => Vec::new(),
            Some(comments) => comments
                .query_map([&t.node_id], |r| {
                    Ok((
                        r.get::<_, Option<String>>(2)?,
                        CommentRecord {
                            db_id: r.get::<_, i64>(0)? as u64,
                            author_login: r.get(1)?,
                            author_kind: gic_proto::AuthorKind::Unknown,
                            body: r.get(3)?,
                            created_at_ms: r.get(4)?,
                            // NULL before step 75 (NEX-318): `sent_at_ms`
                            // then takes `created_at_ms`, as before.
                            published_at_ms: r.get(10)?,
                            diff_hunk: r.get(5)?,
                            author_association: r.get(6)?,
                            state: r.get(7)?,
                            minimized: r.get(8)?,
                            minimized_reason: r.get(9)?,
                        },
                    ))
                })
                .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
                .map_err(err("read comments"))?
                .into_iter()
                .map(|(kind, mut c)| {
                    c.author_kind = stored_kind(kind.as_deref())?;
                    Ok(c)
                })
                .collect::<Result<Vec<_>>>()?,
        };
        threads.push(thread_record(t, list)?);
    }
    let mut view = detail_view(state, checks, threads, thread_commits)?;
    // Only the checks view shows the medians. `:next` reads a detail for
    // each of my PRs and shows none: in a repo with much CI one PR's
    // medians were 12,000 rows of `check_history` (400,000 VM steps),
    // read while the session loop waited.
    if words == Words::Read {
        view.check_medians = check_medians(
            conn,
            pk,
            view.head_sha.as_deref(),
            view.fetched_at_ms,
            &view.checks,
        )?;
        // #669: as the medians, only where a view shows it.
        view.run_again = run_again(conn, pk, &view.checks, view.events_known)?;
    }
    Ok(Some(view))
}

/// The detail of `s` with its `checks` and `threads`, read already in
/// their order. No check medians and no run-again answers: only the PR
/// view's read takes them (`pr_detail_with`).
fn detail_view(
    s: DetailState,
    checks: Vec<CheckRecord>,
    threads: Vec<ThreadRecord>,
    thread_commits: std::collections::BTreeMap<String, Option<String>>,
) -> Result<PrDetailView> {
    let count = |v: i64| u64::try_from(v).map_err(|_| corrupt("detail count", &v.to_string()));
    let requested_reviewers: Vec<String> =
        serde_json::from_str(&s.requested).map_err(|_| corrupt("requested reviewers", "JSON"))?;
    let reviews: Vec<serde_json::Value> =
        serde_json::from_str(&s.reviews).map_err(|_| corrupt("reviews", "JSON"))?;
    let reviews = review_records(reviews)?;
    let opinions = s
        .opinions_json
        .map(|j| {
            let v: serde_json::Value =
                serde_json::from_str(&j).map_err(|_| corrupt("opinions", "JSON"))?;
            let list = v["reviews"]
                .as_array()
                .cloned()
                .ok_or_else(|| corrupt("opinions", "reviews"))?;
            Ok::<_, Error>(super::write::Opinionated {
                reviews: review_records(list)?,
                total: v["total"]
                    .as_u64()
                    .ok_or_else(|| corrupt("opinions", "total"))?,
            })
        })
        .transpose()?;
    let conversation = s.conversation_json.map(|j| conversation(&j)).transpose()?;
    let asks = s.asks_json.map(|j| asks(&j)).transpose()?;
    let pending_review = s.pending_json.map(|j| pending_review(&j)).transpose()?;
    let life = s
        .life_json
        .map(|j| {
            let bad = |what: &str| corrupt("life line", what);
            let v: serde_json::Value = serde_json::from_str(&j).map_err(|_| bad("JSON"))?;
            let list = v["reviews"]
                .as_array()
                .cloned()
                .ok_or_else(|| bad("reviews"))?;
            Ok::<_, Error>(crate::life::Life {
                merged_at_ms: v["merged"].as_i64(),
                closed_at_ms: v["closed"].as_i64(),
                reviews: review_records(list)?,
                reviews_total: v["total"].as_u64().ok_or_else(|| bad("total"))?,
                journey: match &v["journey"] {
                    serde_json::Value::Null => None,
                    j => Some(journey_facts(j)?),
                },
            })
        })
        .transpose()?;
    let ci_state = s
        .ci_state
        .map(|c| match c.as_str() {
            "" => Ok(None),
            v => CiState::parse(v)
                .map(Some)
                .ok_or_else(|| corrupt("detail CI state", v)),
        })
        .transpose()?;
    Ok(PrDetailView {
        head_sha: s.head_sha,
        base_oid: s.base_oid,
        ci_state,
        fetched_at_ms: s.fetched_at_ms,
        pr_updated_at_ms: s.pr_updated_at_ms,
        checks_at_ms: s.checks_at_ms,
        checks,
        check_medians: Vec::new(),
        run_again: Vec::new(),
        checks_total: count(s.checks_total)?,
        events_known: s.events_known,
        merge: s
            .merge_json
            .map(|j| serde_json::from_str(&j).map_err(|_| corrupt("merge facts", "JSON")))
            .transpose()?,
        reviews,
        opinions,
        requested_reviewers,
        requested_total: count(s.requested_total)?,
        threads,
        threads_total: count(s.threads_total)?,
        thread_commits,
        merge_oid: s.merge_known.then_some(s.merge_oid),
        stack_layers: s.stack_json.map(|j| layers(&j)).transpose()?,
        conversation,
        life,
        asks,
        pending_review,
    })
}

/// The viewer's unsent review as `pending_review_json` stores it (#676):
/// `[]` is none.
fn pending_review(j: &str) -> Result<Option<super::write::PendingReviewRecord>> {
    let bad = |what: &str| corrupt("unsent review", what);
    let v: serde_json::Value = serde_json::from_str(j).map_err(|_| bad("JSON"))?;
    let Some(p) = v.as_array().ok_or_else(|| bad("list"))?.first() else {
        return Ok(None);
    };
    Ok(Some(super::write::PendingReviewRecord {
        id: p["id"].as_str().ok_or_else(|| bad("id"))?.to_owned(),
        comments: p["comments"].as_u64().ok_or_else(|| bad("comments"))?,
        created_at_ms: p["created"].as_i64().ok_or_else(|| bad("created"))?,
        updated_at_ms: p["updated"].as_i64().ok_or_else(|| bad("updated"))?,
    }))
}

/// `:next`'s digest as `asks_json` stores it (NEX-372).
fn asks(j: &str) -> Result<crate::next::asks::Digest> {
    use crate::next::asks::{AskState, Asked, Digest};
    let bad = |what: &str| corrupt("asks", what);
    let v: serde_json::Value = serde_json::from_str(j).map_err(|_| bad("JSON"))?;
    let state = match v["state"].as_str() {
        Some("asked") => AskState::Asked(Asked {
            first_ms: v["first"].as_i64().ok_or_else(|| bad("first"))?,
            newest_ms: v["newest"].as_i64().ok_or_else(|| bad("newest"))?,
            by: v["by"]
                .as_array()
                .ok_or_else(|| bad("by"))?
                .iter()
                .map(|b| {
                    Ok((
                        b["author"].as_str().map(str::to_owned),
                        json_kind(&b["kind"]).ok_or_else(|| bad("kind"))?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        }),
        Some("no") => AskState::No,
        Some("cut") => AskState::NotKnown,
        _ => return Err(bad("state")),
    };
    Ok(Digest {
        me: v["me"].as_str().ok_or_else(|| bad("me"))?.to_owned(),
        state,
    })
}

/// A conversation as `conversation_json` stores it.
fn conversation(j: &str) -> Result<super::write::Conversation> {
    let bad = |what: &str| corrupt("conversation", what);
    let v: serde_json::Value = serde_json::from_str(j).map_err(|_| bad("JSON"))?;
    let comments = v["comments"]
        .as_array()
        .ok_or_else(|| bad("comments"))?
        .iter()
        .map(|c| {
            Ok(super::write::ConversationComment {
                db_id: c["id"].as_u64().ok_or_else(|| bad("id"))?,
                author_login: c["author"].as_str().map(str::to_owned),
                author_kind: json_kind(&c["kind"]).ok_or_else(|| bad("kind"))?,
                author_association: c["tie"].as_str().map(str::to_owned),
                body: c["body"].as_str().ok_or_else(|| bad("body"))?.to_owned(),
                created_at_ms: c["at"].as_i64().ok_or_else(|| bad("at"))?,
                minimized: c["minimized"].as_bool().ok_or_else(|| bad("minimized"))?,
                minimized_reason: c["reason"].as_str().map(str::to_owned),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // NEX-372: a read from before it has no `reviews`: not asked.
    let reviews = match v.get("reviews") {
        None | Some(serde_json::Value::Null) => None,
        Some(r) => Some(super::write::ReviewWords {
            reviews: r["items"]
                .as_array()
                .ok_or_else(|| bad("reviews"))?
                .iter()
                .map(|w| {
                    Ok(super::write::ReviewWord {
                        author_login: w["author"].as_str().map(str::to_owned),
                        author_kind: json_kind(&w["kind"]).ok_or_else(|| bad("review kind"))?,
                        state: w["state"]
                            .as_str()
                            .ok_or_else(|| bad("review state"))?
                            .to_owned(),
                        body: w["body"]
                            .as_str()
                            .ok_or_else(|| bad("review body"))?
                            .to_owned(),
                        submitted_at_ms: w["at"].as_i64().ok_or_else(|| bad("review time"))?,
                        minimized: w["minimized"]
                            .as_bool()
                            .ok_or_else(|| bad("review minimized"))?,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
            total: r["total"].as_u64().ok_or_else(|| bad("reviews total"))?,
        }),
    };
    Ok(super::write::Conversation {
        comments,
        total: v["total"].as_u64().ok_or_else(|| bad("total"))?,
        reviews,
    })
}

/// Reviews as `reviews_json` and `opinions_json` store them.
fn review_records(list: Vec<serde_json::Value>) -> Result<Vec<ReviewRecord>> {
    list.into_iter()
        .map(|v| {
            Ok(ReviewRecord {
                author_login: v["author"].as_str().map(str::to_owned),
                author_kind: json_kind(&v["kind"]).ok_or_else(|| corrupt("review", "kind"))?,
                author_association: v["tie"].as_str().map(str::to_owned),
                state: v["state"]
                    .as_str()
                    .ok_or_else(|| corrupt("review", "state"))?
                    .to_owned(),
                submitted_at_ms: v["at"].as_i64(),
                body: v["body"].as_str().map(str::to_owned),
                // Missing: stored before gic asked (#672).
                commit: match v.get("commit") {
                    None => None,
                    Some(serde_json::Value::Null) => Some(None),
                    Some(c) => Some(Some(
                        c.as_str()
                            .filter(|c| crate::xray::compare::is_oid(c))
                            .ok_or_else(|| corrupt("review", "commit"))?
                            .to_owned(),
                    )),
                },
            })
        })
        .collect()
}

/// `life_json.journey` as the detail write stored it (NEX-384).
fn journey_facts(v: &serde_json::Value) -> Result<crate::life::JourneyFacts> {
    use crate::life::{Actor, Item, ItemKind, JourneyFacts};
    let bad = |what: &str| corrupt("journey", what);
    let items = v["items"]
        .as_array()
        .ok_or_else(|| bad("items"))?
        .iter()
        .map(|i| {
            let reason = i["reason"].as_str().map(str::to_owned);
            Ok(Item {
                kind: match i["kind"].as_str() {
                    Some("ready") => ItemKind::Ready,
                    Some("draft") => ItemKind::Draft,
                    Some("queued") => ItemKind::Queued,
                    Some("unqueued") => ItemKind::Unqueued { reason },
                    Some("dismissed") => ItemKind::Dismissed {
                        previous: i["previous"].as_str().map(str::to_owned),
                        review: match &i["review"] {
                            serde_json::Value::Null => None,
                            r => review_records(vec![r.clone()])?.pop(),
                        },
                    },
                    _ => return Err(bad("item kind")),
                },
                at_ms: i["at"].as_i64().ok_or_else(|| bad("item time"))?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let merged_by = match &v["merged_by"] {
        serde_json::Value::Null => None,
        a => Some(Actor {
            login: a["login"]
                .as_str()
                .ok_or_else(|| bad("merged by"))?
                .to_owned(),
            kind: json_kind(&a["kind"]).ok_or_else(|| bad("merged by kind"))?,
        }),
    };
    Ok(JourneyFacts {
        draft: v["draft"].as_bool().ok_or_else(|| bad("draft"))?,
        items,
        items_total: v["total"].as_u64().ok_or_else(|| bad("total"))?,
        approvals: review_records(
            v["approvals"]
                .as_array()
                .cloned()
                .ok_or_else(|| bad("approvals"))?,
        )?,
        approvals_total: v["approvals_total"]
            .as_u64()
            .ok_or_else(|| bad("approvals total"))?,
        merged_by,
    })
}

/// `stack_json` as the detail write stored it (NEX-39).
fn layers(json: &str) -> Result<crate::stack::Layers> {
    #[derive(serde::Deserialize)]
    struct Stored {
        number: u64,
        size: u64,
        layers: Vec<StoredLayer>,
    }
    #[derive(serde::Deserialize)]
    struct StoredLayer {
        position: u64,
        number: u64,
        state: String,
        draft: bool,
    }
    let bad = || corrupt("stack", "JSON");
    let s: Stored = serde_json::from_str(json).map_err(|_| bad())?;
    let layers = s
        .layers
        .into_iter()
        .map(|l| {
            Ok(crate::stack::Layer {
                position: l.position,
                number: l.number,
                state: PrState::parse(&l.state).ok_or_else(bad)?,
                draft: l.draft,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(crate::stack::Layers {
        number: s.number,
        size: s.size,
        layers,
    })
}

struct Raw {
    repo_db_id: i64,
    number: i64,
    full_name: String,
    title: String,
    author_login: Option<String>,
    author_kind: Option<String>,
    state: String,
    is_draft: bool,
    labels_json: String,
    comments_count: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    fetched_at_ms: i64,
    review_decision: Option<String>,
    ci_state: Option<String>,
    head_sha: Option<String>,
    detail_fetched_at_ms: Option<i64>,
    /// `None` from `LIST_COLUMNS`.
    body: Option<String>,
    my_review_known: bool,
    my_review_oid: Option<String>,
    my_review_at_ms: Option<i64>,
    base_ref: Option<String>,
    ci_known: bool,
    ci_at_ms: Option<i64>,
    head_at_ms: Option<i64>,
    ci_retention_days: Option<i64>,
    review_known: bool,
    waiting: Option<i64>,
    stack_known: bool,
    stack_number: Option<i64>,
    stack_size: Option<i64>,
    stack_position: Option<i64>,
    stack_base: Option<String>,
    read_by_viewer: Option<bool>,
    approvals: Option<i64>,
    changes_requested: Option<i64>,
    /// NEX-160: only for the row's head; NULL otherwise.
    additions: Option<i64>,
    deletions: Option<i64>,
    changed_files: Option<i64>,
    mergeable: Option<String>,
    mergeable_at_ms: Option<i64>,
    /// NEX-173: `[areas_json, listed, total, fetched_at_ms]` of the file
    /// list for the row's head and base; NULL otherwise.
    areas: Option<String>,
    head_ref: Option<String>,
    bot_approvals: Option<i64>,
    bot_changes_requested: Option<i64>,
    asked_at_ms: Option<i64>,
    /// NEX-261: `[commits, forced, forced_more, review_state,
    /// dismissed_from, dismissed_by_push]` of the read for the row's head,
    /// my review and update; NULL otherwise.
    since: Option<String>,
    /// NEX-261: `[read_ms, links]` of the read for the row's update;
    /// NULL otherwise.
    links: Option<String>,
    /// The approval check answered for the row's head (#658).
    approval_answered: bool,
    /// `runs_of_head!`: `running`, `waiting` or NULL (#876).
    runs: Option<String>,
    /// #928: only for the row's head; NULL otherwise.
    auto_merge: Option<String>,
    auto_merge_enabled_ms: Option<i64>,
    auto_merge_at_ms: Option<i64>,
    /// #931.
    labels_whole: bool,
    /// GitHub's word, verbatim.
    author_association: Option<String>,
}

fn raw(row: &Row<'_>) -> Result<Raw> {
    let e = |e| Error::cache("read column", e);
    Ok(Raw {
        repo_db_id: row.get(0).map_err(e)?,
        number: row.get(1).map_err(e)?,
        full_name: row.get(2).map_err(e)?,
        title: row.get(3).map_err(e)?,
        author_login: row.get(4).map_err(e)?,
        author_kind: row.get(5).map_err(e)?,
        state: row.get(6).map_err(e)?,
        is_draft: row.get(7).map_err(e)?,
        labels_json: row.get(8).map_err(e)?,
        comments_count: row.get(9).map_err(e)?,
        created_at_ms: row.get(10).map_err(e)?,
        updated_at_ms: row.get(11).map_err(e)?,
        fetched_at_ms: row.get(12).map_err(e)?,
        review_decision: row.get(13).map_err(e)?,
        ci_state: row.get(14).map_err(e)?,
        head_sha: row.get(15).map_err(e)?,
        detail_fetched_at_ms: row.get(16).map_err(e)?,
        body: row.get(17).map_err(e)?,
        my_review_known: row.get(18).map_err(e)?,
        my_review_oid: row.get(19).map_err(e)?,
        my_review_at_ms: row.get(20).map_err(e)?,
        base_ref: row.get(21).map_err(e)?,
        ci_known: row.get(22).map_err(e)?,
        ci_at_ms: row.get(23).map_err(e)?,
        head_at_ms: row.get(24).map_err(e)?,
        ci_retention_days: row.get(25).map_err(e)?,
        review_known: row.get(26).map_err(e)?,
        waiting: row.get(27).map_err(e)?,
        stack_known: row.get(28).map_err(e)?,
        stack_number: row.get(29).map_err(e)?,
        stack_size: row.get(30).map_err(e)?,
        stack_position: row.get(31).map_err(e)?,
        stack_base: row.get(32).map_err(e)?,
        read_by_viewer: row.get(33).map_err(e)?,
        approvals: row.get(34).map_err(e)?,
        changes_requested: row.get(35).map_err(e)?,
        additions: row.get(36).map_err(e)?,
        deletions: row.get(37).map_err(e)?,
        changed_files: row.get(38).map_err(e)?,
        mergeable: row.get(39).map_err(e)?,
        mergeable_at_ms: row.get(40).map_err(e)?,
        areas: row.get(41).map_err(e)?,
        head_ref: row.get(42).map_err(e)?,
        bot_approvals: row.get(43).map_err(e)?,
        bot_changes_requested: row.get(44).map_err(e)?,
        asked_at_ms: row.get(45).map_err(e)?,
        since: row.get(46).map_err(e)?,
        links: row.get(47).map_err(e)?,
        approval_answered: row.get(48).map_err(e)?,
        runs: row.get(49).map_err(e)?,
        auto_merge: row.get(50).map_err(e)?,
        auto_merge_enabled_ms: row.get(51).map_err(e)?,
        auto_merge_at_ms: row.get(52).map_err(e)?,
        labels_whole: row.get(53).map_err(e)?,
        author_association: row.get(54).map_err(e)?,
    })
}

/// An `issue_links` read as `COLUMNS` gives it (NEX-261): its links and
/// the start of the read.
fn stored_links(json: &str) -> Result<(crate::links::Links, i64)> {
    let bad = || corrupt("issue links", "a JSON array");
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| bad())?;
    let [read_ms, links] = v.as_array().map(Vec::as_slice).ok_or_else(bad)? else {
        return Err(bad());
    };
    let read_ms = read_ms.as_i64().ok_or_else(bad)?;
    Ok((crate::links::from_stored(&links.to_string())?, read_ms))
}

/// A `review_since` read as `COLUMNS` gives it (NEX-261).
fn stored_since(json: &str) -> Result<crate::review::Since> {
    let bad = || corrupt("review since", "a JSON array");
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| bad())?;
    let a = v.as_array().filter(|a| a.len() == 6).ok_or_else(bad)?;
    let count = |v: &serde_json::Value| v.as_u64().ok_or_else(bad);
    let flag = |v: &serde_json::Value| match v.as_i64() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(bad()),
    };
    let commits = match &a[0] {
        serde_json::Value::Null => None,
        v => Some(count(v)?),
    };
    let dismissed = match a[3].as_str().ok_or_else(bad)? {
        "DISMISSED" => Some(crate::review::Dismissal {
            was_approval: a[4].as_str().map(|f| f == "APPROVED"),
            by_push: match &a[5] {
                serde_json::Value::Null => None,
                v => Some(flag(v)?),
            },
        }),
        _ => None,
    };
    Ok(crate::review::Since {
        commits,
        forced: count(&a[1])?,
        forced_more: flag(&a[2])?,
        dismissed,
    })
}

/// One commit's files with their patches (NEX-258, commit steps), when
/// its list was stored with them; `None` otherwise: read it again.
pub(super) fn commit_patches(
    conn: &Connection,
    repo_db_id: u64,
    oid: &str,
) -> Result<Option<crate::xray::CommitFiles>> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let list = conn
        .query_row(
            "SELECT complete, fetched_at_ms FROM commit_file_lists
             WHERE repo_db_id = ?1 AND oid = ?2 AND patches = 1",
            params![repo, oid],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read a commit's patches", e))?;
    let Some((complete, fetched_at_ms)) = list else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT path, previous_path, status, additions, deletions, patch FROM commit_files
             WHERE repo_db_id = ?1 AND oid = ?2 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare a commit's patches", e))?;
    let rows = stmt
        .query_map(params![repo, oid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read a commit's patches", e))?;
    let count = |n: i64, what: &str| u64::try_from(n).map_err(|_| corrupt(what, &n.to_string()));
    let mut files = Vec::with_capacity(rows.len());
    for (path, previous_path, status, adds, dels, patch) in rows {
        let lines = match (adds, dels) {
            (Some(a), Some(d)) => Some(crate::xray::LineCounts {
                additions: count(a, "additions")?,
                deletions: count(d, "deletions")?,
            }),
            _ => None,
        };
        files.push(crate::xray::CommitFile {
            path,
            previous_path,
            status: crate::diff::FileStatus::parse(&status),
            lines,
            patch,
        });
    }
    Ok(Some(crate::xray::CommitFiles {
        files,
        complete,
        fetched_at_ms,
        patches: true,
    }))
}

/// A stored value gic cannot read. `value` must hold no host text: the
/// log prints `Internal` messages whole (NEX-212). Name the part, or
/// give a number.
fn corrupt(what: &str, value: &str) -> Error {
    Error::Internal(format!("cache holds an invalid {what}: `{value}`"))
}

/// An author's kind as a column stores it (NEX-237): NULL is unknown.
fn stored_kind(v: Option<&str>) -> Result<gic_proto::AuthorKind> {
    match v {
        None => Ok(gic_proto::AuthorKind::Unknown),
        Some(k @ ("user" | "bot")) => Ok(gic_proto::AuthorKind::parse(k).expect("a kind")),
        Some(k) => Err(corrupt("author kind", k)),
    }
}

/// An author's kind as stored JSON holds it (NEX-237): `null` is
/// unknown; `None` for a value the cache never writes.
fn json_kind(v: &serde_json::Value) -> Option<gic_proto::AuthorKind> {
    match v {
        serde_json::Value::Null => Some(gic_proto::AuthorKind::Unknown),
        serde_json::Value::String(k) if k == "user" || k == "bot" => {
            gic_proto::AuthorKind::parse(k)
        }
        _ => None,
    }
}

/// One count of a PR's size (NEX-160).
fn size_part(v: i64) -> Result<u64> {
    u64::try_from(v).map_err(|_| corrupt("PR size", &v.to_string()))
}

/// A file list's stored areas with its counts and time (NEX-173), as
/// `COLUMNS` reads them.
fn stored_areas(json: &str) -> Result<crate::files::Areas> {
    let bad = || corrupt("change areas", "JSON");
    let (areas, listed, total, fetched_at_ms): (String, u64, u64, i64) =
        serde_json::from_str(json).map_err(|_| bad())?;
    Ok(crate::files::Areas {
        areas: crate::files::Areas::from_json(&areas).ok_or_else(bad)?,
        listed,
        total,
        fetched_at_ms,
    })
}

fn positive(v: i64, what: &str) -> Result<u64> {
    u64::try_from(v)
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| corrupt(what, &v.to_string()))
}

impl Raw {
    /// The PR's place in its stack; `None` when it is in none.
    fn stack(&self) -> Result<Option<crate::stack::Place>> {
        let Some(number) = self.stack_number else {
            return Ok(None);
        };
        let n = |v: Option<i64>, what| positive(v.unwrap_or(0), what);
        Ok(Some(crate::stack::Place {
            number: positive(number, "stack number")?,
            size: n(self.stack_size, "stack size")?,
            position: n(self.stack_position, "stack position")?,
            base_ref: self
                .stack_base
                .clone()
                .ok_or_else(|| corrupt("stack base", ""))?,
        }))
    }

    /// The summary and the body; the read must take `COLUMNS`.
    fn into_summary_and_body(mut self, host: &Host) -> Result<(PrSummary, String)> {
        let body = self
            .body
            .take()
            .ok_or_else(|| Error::Internal("a PR read without its body".into()))?;
        Ok((self.into_summary(host)?, body))
    }

    fn into_summary(self, host: &Host) -> Result<PrSummary> {
        let repo_db_id = positive(self.repo_db_id, "repo ID")?;
        let number = positive(self.number, "PR number")?;
        let state = PrState::parse(&self.state).ok_or_else(|| corrupt("state", &self.state))?;
        let stack = self.stack_known.then(|| self.stack()).transpose()?;
        let waiting = waiting_count(self.waiting)?;
        let details = match self.detail_fetched_at_ms {
            None => None,
            Some(fetched_at_ms) => Some(PrDetailsView {
                review_decision: self
                    .review_decision
                    .map(|v| {
                        ReviewDecision::parse(&v).ok_or_else(|| corrupt("review decision", &v))
                    })
                    .transpose()?,
                ci_state: self
                    .ci_state
                    .map(|v| CiState::parse(&v).ok_or_else(|| corrupt("CI state", &v)))
                    .transpose()?,
                head_sha: self.head_sha,
                base_ref: self.base_ref,
                head_ref: self.head_ref,
                fetched_at_ms,
                review_known: self.review_known,
                ci_known: self.ci_known,
                ci_at_ms: self.ci_at_ms.unwrap_or(fetched_at_ms),
                waiting,
                waiting_not_known: waiting_not_known(self.approval_answered, waiting),
                runs: match self.runs.as_deref() {
                    None => None,
                    Some("running") => Some(crate::checks::Runs::Running),
                    Some("waiting") => Some(crate::checks::Runs::Waiting),
                    Some(v) => return Err(corrupt("run statuses", v)),
                },
                head_at_ms: self.head_at_ms,
                retention: retention(self.ci_retention_days)?,
                stack,
                read_by_viewer: self.read_by_viewer,
                opinions: match (self.approvals, self.changes_requested) {
                    (Some(a), Some(c)) => {
                        let n = |v: i64| {
                            u64::try_from(v).map_err(|_| corrupt("opinion count", &v.to_string()))
                        };
                        Some(crate::review::Opinions {
                            approved: n(a)?,
                            changes_requested: n(c)?,
                            bots: match (self.bot_approvals, self.bot_changes_requested) {
                                (Some(a), Some(c)) => Some(crate::review::Bots {
                                    approved: n(a)?,
                                    changes_requested: n(c)?,
                                }),
                                _ => None,
                            },
                        })
                    }
                    _ => None,
                },
                size: match (self.additions, self.deletions, self.changed_files) {
                    (Some(a), Some(d), Some(f)) => {
                        let n = |v: i64| {
                            u64::try_from(v).map_err(|_| corrupt("PR size", &v.to_string()))
                        };
                        Some(super::write::Size {
                            additions: n(a)?,
                            deletions: n(d)?,
                            changed_files: n(f)?,
                        })
                    }
                    _ => None,
                },
                mergeable: match (self.mergeable, self.mergeable_at_ms) {
                    (Some(v), Some(at_ms)) => Some((
                        Mergeable::parse(&v).ok_or_else(|| corrupt("mergeable", &v))?,
                        at_ms,
                    )),
                    _ => None,
                },
                auto_merge: match (self.auto_merge.as_deref(), self.auto_merge_at_ms) {
                    (None, _) => None,
                    (Some("off"), Some(at_ms)) => Some((crate::merge::AutoMerge::Off, at_ms)),
                    (Some("on"), Some(at_ms)) => Some((
                        crate::merge::AutoMerge::On {
                            enabled_at_ms: self.auto_merge_enabled_ms,
                        },
                        at_ms,
                    )),
                    (Some(v), _) => return Err(corrupt("auto-merge", v)),
                },
                areas: self.areas.as_deref().map(stored_areas).transpose()?,
                asked_at_ms: self.asked_at_ms,
                since: self.since.as_deref().map(stored_since).transpose()?,
                links: self.links.as_deref().map(stored_links).transpose()?,
                my_review: self.my_review_known.then(|| {
                    self.my_review_oid.zip(self.my_review_at_ms).map(
                        |(commit_oid, submitted_at_ms)| crate::review::ReviewedAt {
                            commit_oid,
                            submitted_at_ms,
                        },
                    )
                }),
            }),
        };
        let summary = PrSummary {
            id: PrId {
                host: host.clone(),
                repo_db_id,
                number,
            },
            pr_ref: PrRef {
                host: host.clone(),
                full_name: self.full_name,
                number,
            },
            title: self.title,
            author_login: self.author_login,
            author_kind: stored_kind(self.author_kind.as_deref())?,
            author_association: self.author_association,
            state,
            is_draft: self.is_draft,
            labels: parse_labels(&self.labels_json)?,
            labels_whole: self.labels_whole,
            comments_count: u64::try_from(self.comments_count)
                .map_err(|_| corrupt("comment count", &self.comments_count.to_string()))?,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            fetched_at_ms: self.fetched_at_ms,
            details,
            seen_ms: None,
        };
        Ok(summary)
    }
}

fn parse_labels(json: &str) -> Result<Vec<Label>> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| corrupt("label list", "JSON"))?;
    let items = value
        .as_array()
        .ok_or_else(|| corrupt("label list", "JSON"))?;
    items
        .iter()
        .map(|item| {
            let field = |k: &str| item.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            Ok(Label {
                name: field("name").ok_or_else(|| corrupt("label", "name"))?,
                color: field("color").ok_or_else(|| corrupt("label", "color"))?,
            })
        })
        .collect()
}

/// Where one repo's landed data stands (NEX-50): landing events from
/// `from_ms` on that no sync mapped yet, and whether commits landed then.
pub(super) fn landed_work(
    conn: &Connection,
    repo_db_id: u64,
    from_ms: i64,
    now_ms: i64,
) -> Result<crate::landed::LandedWork> {
    use crate::landed::{LANDING_KINDS, LandedWork};
    let repo = to_i64(repo_db_id, "repo ID")?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let (node_id, full_name): (String, String) = tx
        .query_row(
            "SELECT node_id, full_name FROM repos WHERE repo_db_id = ?1",
            [repo],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| Error::cache("read repo for landed", e))?;
    let (
        branch,
        push_etag,
        queue_etag,
        push_since_ms,
        queue_since_ms,
        (tags_attempt_ms, runs_full_ms, tags_complete_from_ms, synced_before),
    ) = tx
        .query_row(
            "SELECT branch, push_etag, queue_etag, push_since_ms, queue_since_ms, tags_attempt_ms,
                    runs_full_ms, tags_complete_from_ms, last_success_ms IS NOT NULL
             FROM landed_sync WHERE repo_db_id = ?1",
            [repo],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    (r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?),
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read landed sync", e))?
        .unwrap_or_default();
    let branch: Option<String> = branch;
    let frontier: Option<String> = tx
        .query_row(
            "SELECT frontier_oid FROM landed_sync WHERE repo_db_id = ?1",
            [repo],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the landed frontier", e))?
        .flatten();
    // #908: when a quiet sync read the tip; `None` or a day old asks for it.
    let tip_read_ms: Option<i64> = tx
        .query_row(
            "SELECT tip_read_ms FROM landed_sync WHERE repo_db_id = ?1",
            [repo],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the tip read time", e))?
        .flatten();
    let kinds =
        serde_json::to_string(&LANDING_KINDS).map_err(|e| Error::Internal(e.to_string()))?;
    // Not mapped yet (`state` NULL), or not reached (NEX-175): those only
    // on the known default branch.
    let mut stmt = tx
        .prepare(
            "SELECT e.event_key, e.kind, e.git_ref, e.before_oid, e.after_oid, e.actor_login,
                    e.actor_db_id, e.occurred_at, e.occurred_at_ms
             FROM events e
             LEFT JOIN landed_events l ON l.event_key = e.event_key
             WHERE e.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
               AND e.kind IN (SELECT value FROM json_each(?3))
               AND (?4 IS NULL OR e.git_ref = 'refs/heads/' || ?4)
               AND l.state IS ?5
             ORDER BY e.occurred_at_ms DESC, CAST(substr(e.event_key, 10) AS INTEGER) DESC",
        )
        .map_err(|e| Error::cache("prepare landed work", e))?;
    let mut events = |state: Option<&str>| {
        stmt.query_map(params![repo, from_ms, kinds, branch, state], |r| {
            Ok(crate::events::EventRecord {
                key: r.get(0)?,
                repo_db_id,
                kind: r.get(1)?,
                git_ref: r.get(2)?,
                before_oid: r.get(3)?,
                after_oid: r.get(4)?,
                actor_login: r.get(5)?,
                actor_db_id: r.get::<_, Option<i64>>(6)?.map(|a| a as u64),
                // Landed work does not read it.
                actor_kind: gic_proto::AuthorKind::Unknown,
                occurred_at: r.get(7)?,
                occurred_at_ms: r.get(8)?,
            })
        })
        .map_err(|e| Error::cache("read landed work", e))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| Error::cache("read landed work row", e))
    };
    let unmapped = events(None)?;
    let unreached = if branch.is_some() {
        events(Some(crate::landed::EventState::Unreached.as_str()))?
    } else {
        Vec::new()
    };
    drop(stmt);
    let active: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM landed_commits c JOIN events e ON e.event_key = c.event_key
                            WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2)",
            params![repo, from_ms],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read landed activity", e))?;
    let landed_in_reach = tx
        .prepare(
            "SELECT c.oid, e.occurred_at_ms
             FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
             ORDER BY e.occurred_at_ms DESC, CAST(substr(e.event_key, 10) AS INTEGER) DESC,
                      c.position ASC",
        )
        .and_then(|mut s| {
            s.query_map(params![repo, from_ms], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, i64)>>>()
        })
        .map_err(|e| Error::cache("read landed commits in reach", e))?;
    let chain = tx
        .prepare("SELECT oid, seq FROM main_chain WHERE repo_db_id = ?1")
        .and_then(|mut s| {
            s.query_map([repo], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<std::collections::HashMap<String, i64>>>()
        })
        .map_err(|e| Error::cache("read the branch chain", e))?;
    let off_chain: Vec<(String, i64)> = (landed_in_reach.iter())
        .filter(|(oid, _)| !chain.contains_key(oid))
        .cloned()
        .collect();
    let landed_oids: Vec<String> = landed_in_reach.into_iter().map(|(oid, _)| oid).collect();
    let chain_top = chain.values().copied().max();
    let chain_unread = tx
        .prepare_cached(
            "SELECT oid FROM main_chain
             WHERE repo_db_id = ?1 AND reverts_known = 0 ORDER BY seq DESC LIMIT 1",
        )
        .and_then(|mut s| s.query_row([repo], |r| r.get(0)).optional())
        .map_err(|e| Error::cache("read the chain's unread commits", e))?;
    let missed = match &branch {
        Some(branch) => missed(&tx, repo, branch, from_ms, now_ms)?,
        None => None,
    };
    let tags = release_tags(&tx, repo)?;
    let rewritten_ms = rewrites(&tx)?.get(&repo).copied();
    // A stored run in reach that failed or has not finished (NEX-91).
    let runs_unsettled: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM workflow_runs
               WHERE repo_db_id = ?1 AND created_at_ms >= ?2
                 AND (status <> 'completed'
                      OR coalesce(conclusion, '') NOT IN ('success', 'neutral', 'skipped')))",
            params![repo, from_ms],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read unsettled runs", e))?;
    // #725: a landing whose runs the merge queue's list was not read after
    // (`Covered::read_after`), the oldest first. The answer waits for it.
    let (queue_runs, queue_after_ms): (bool, Option<i64>) = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM workflow_runs
               WHERE repo_db_id = ?1 AND event = 'merge_group' AND created_at_ms >= ?2),
                    (SELECT min(e.occurred_at_ms)
                     FROM landed_commits c JOIN events e ON e.event_key = c.event_key
                     WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
                       AND e.occurred_at_ms > coalesce(
                             (SELECT queue_read_ms FROM landed_sync WHERE repo_db_id = ?1),
                             0) - ?3)",
            params![repo, from_ms, crate::landed::RUNS_APPEAR_MS],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| Error::cache("read merge queue runs", e))?;
    let queue_after_ms = queue_after_ms.map(|at| at + crate::landed::RUNS_APPEAR_MS);
    // NEX-333: how each stored run in reach stands. A run that changes
    // changes its commit's rollup.
    let run_states = tx
        .prepare(
            "SELECT run_id, status, conclusion, attempt, event = 'merge_group' FROM workflow_runs
             WHERE repo_db_id = ?1 AND created_at_ms >= ?2",
        )
        .and_then(|mut s| {
            s.query_map(params![repo, from_ms], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, bool>(4)?,
                    ),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read stored runs", e))?
        .into_iter()
        .map(|(run, (status, conclusion, attempt, queue))| {
            Ok((
                positive(run, "run ID")?,
                crate::landed::RunState {
                    status,
                    conclusion,
                    attempt: u32::try_from(attempt)
                        .map_err(|_| corrupt("attempt", &attempt.to_string()))?,
                    queue,
                },
            ))
        })
        .collect::<Result<crate::landed::RunStates>>()?;
    // Merged PRs in reach whose size was not read yet, and those stored
    // before step 114, without the author's tie to the repo. A PR that
    // GitHub did not find has no size: it is not asked for again.
    let no_size = tx
        .prepare(
            "SELECT c.pr_number FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
               AND c.pr_number IS NOT NULL
               AND (c.pr_size_at_ms IS NULL
                    OR (c.pr_additions IS NOT NULL AND c.pr_title IS NOT NULL
                        AND c.pr_author_association IS NULL))
             GROUP BY c.pr_number
             ORDER BY max(e.occurred_at_ms) DESC, c.pr_number DESC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, from_ms, crate::landed::SIZES_PER_SYNC as i64],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<rusqlite::Result<Vec<i64>>>()
        })
        .map_err(|e| Error::cache("read landed PRs without a size", e))?
        .into_iter()
        .map(|n| positive(n, "PR number"))
        .collect::<Result<Vec<u64>>>()?;
    // #613: merged PRs in reach whose closing links are not stored for
    // their last update: no `landed_pr_closes` row read at or after the PR
    // row's update (any row when the cache holds no PR row; a gone PR's
    // row has no update and is never due), and no fresh `issue_links` row
    // that holds every link. Links stored before a state read alone moved
    // the row are the open PR's, not the merged one's (rule 88, #661).
    // Not while a strike's wait lasts
    // (`events::FAILED_AGAIN`), nor after the last. Landings a placed
    // release holds come first: Landed's release heads name their issues.
    let top_base = tags
        .iter()
        .filter(|t| !t.moving)
        .filter_map(|t| t.base_seq)
        .max();
    let closes_due = tx
        .prepare(
            "SELECT c.pr_number, max(coalesce(mc.seq <= ?3, 0)) AS released
             FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             LEFT JOIN main_chain mc ON mc.repo_db_id = c.repo_db_id AND mc.oid = c.oid
             LEFT JOIN pull_requests p
               ON p.repo_db_id = c.repo_db_id AND p.number = c.pr_number
             LEFT JOIN landed_pr_closes l
               ON l.repo_db_id = c.repo_db_id AND l.pr_number = c.pr_number
             LEFT JOIN landed_pr_closes_failed f
               ON f.repo_db_id = c.repo_db_id AND f.pr_number = c.pr_number
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2 AND c.pr_number IS NOT NULL
               AND (l.pr_number IS NULL OR l.updated_ms < p.updated_at_ms)
               AND (f.failures IS NULL OR (f.failures = 1 AND f.failed_at_ms <= ?5)
                    OR (f.failures = 2 AND f.failed_at_ms <= ?6))
               AND NOT EXISTS (SELECT 1 FROM issue_links il
                               WHERE il.pr_pk = p.pk AND il.updated_ms = p.updated_at_ms
                                 AND p.state_fetched IS NULL
                                 AND il.links_json ->> '$.more' = 0)
             GROUP BY c.pr_number
             ORDER BY released DESC, max(e.occurred_at_ms) DESC, c.pr_number DESC
             LIMIT ?4",
        )
        .and_then(|mut s| {
            s.query_map(
                params![
                    repo,
                    from_ms,
                    top_base,
                    crate::landed::CLOSES_PER_SYNC as i64,
                    now_ms - crate::events::FAILED_AGAIN[0].as_millis() as i64,
                    now_ms - crate::events::FAILED_AGAIN[1].as_millis() as i64,
                ],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read landed PRs without closing links", e))?
        .into_iter()
        .map(|(n, released)| Ok((positive(n, "PR number")?, released)))
        .collect::<Result<Vec<(u64, bool)>>>()?;
    // NEX-335: re-runs that passed, whose earlier attempt is not known.
    let earlier_due = tx
        .prepare(
            "SELECT run_id, attempt FROM workflow_runs
             WHERE repo_db_id = ?1 AND created_at_ms >= ?2
               AND attempt > 1 AND status = 'completed' AND conclusion = 'success'
               AND failed_attempt IS NULL AND earlier_read IS NOT attempt
             ORDER BY created_at_ms DESC, run_id DESC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, from_ms, crate::landed::RUN_FACTS_PER_SYNC as i64],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read re-runs to check", e))?
        .into_iter()
        .map(|(run, attempt)| {
            Ok((
                positive(run, "run ID")?,
                u32::try_from(attempt).map_err(|_| corrupt("attempt", &attempt.to_string()))?,
            ))
        })
        .collect::<Result<Vec<(u64, u32)>>>()?;
    // NEX-335: cancelled runs whose job count is not known.
    let jobs_due = tx
        .prepare(
            "SELECT run_id, attempt FROM workflow_runs
             WHERE repo_db_id = ?1 AND created_at_ms >= ?2
               AND status = 'completed' AND conclusion = 'cancelled' AND jobs IS NULL
               AND jobs_gone_attempt IS NOT attempt
             ORDER BY created_at_ms DESC, run_id DESC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, from_ms, crate::landed::RUN_FACTS_PER_SYNC as i64],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read cancelled runs to check", e))?
        .into_iter()
        .map(|(run, attempt)| {
            Ok((
                positive(run, "run ID")?,
                u32::try_from(attempt).map_err(|_| corrupt("attempt", &attempt.to_string()))?,
            ))
        })
        .collect::<Result<Vec<(u64, u32)>>>()?;
    // NEX-333: landings whose rollup is due. In the first hour after the
    // landing every sync while checks run, else after a quarter of its age
    // at the last read, as checks can still start (#1018: each landing of
    // a busy hour was asked every 30 s); a run that changed asks at once
    // (`landed::rollups`). Then only a rollup that did not
    // pass, after `RERUN_EVERY` or a quarter of its age at the last read
    // (`ROLLUP_SETTLE`). NEX-356: a commit GitHub said it does not have
    // waits as long after that answer: GitHub can still find it later.
    let settle = crate::landed::ROLLUP_SETTLE.as_millis() as i64;
    let rollup_due = tx
        .prepare(
            "SELECT c.oid
             FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
               AND ((c.rollup_read_ms IS NULL
                     AND (c.rollup_missing_ms IS NULL
                          OR c.rollup_missing_ms
                               <= ?3 - max(?5, (c.rollup_missing_ms - e.occurred_at_ms) / 4)))
                    OR (e.occurred_at_ms > ?3 - ?4
                        AND (c.rollup_read_ms IS NULL
                             OR c.rollup_state IN ('PENDING', 'EXPECTED')
                             OR c.rollup_read_ms
                                  <= ?3 - (c.rollup_read_ms - e.occurred_at_ms) / 4))
                    OR (c.rollup_read_ms
                          <= ?3 - max(?5, (c.rollup_read_ms - e.occurred_at_ms) / 4)
                        AND NOT ((c.rollup_state IS NULL OR c.rollup_state = 'SUCCESS')
                                 AND c.rollup_read_ms >= e.occurred_at_ms + ?4)))
             ORDER BY e.occurred_at_ms DESC, c.position ASC
             LIMIT ?6",
        )
        .and_then(|mut s| {
            s.query_map(
                params![
                    repo,
                    from_ms,
                    now_ms,
                    settle,
                    crate::landed::RERUN_EVERY.as_millis() as i64,
                    crate::landed::ROLLUPS_PER_SYNC as i64
                ],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read rollups to check", e))?;
    // NEX-333: failed rollups whose failed checks are not read. NEX-356:
    // or whose failed push workflows are not, as stored before step 66.
    // #900: or a list stored before #900, which counts a cancelled check
    // as failed (`RollupCheck::known`): read once again, so that a
    // cancelled check is told from a failed one. The newest 10 whose
    // counts cannot tell it (rule 120) come first: only the names can.
    let checks_due = tx
        .prepare(
            "SELECT c.oid FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
               AND c.rollup_state IN ('FAILURE', 'ERROR')
               AND (c.rollup_failed IS NULL OR c.rollup_failed_push IS NULL
                    OR EXISTS (SELECT 1 FROM json_each(c.rollup_failed) j
                               WHERE json_type(j.value, '$.cancelled') IS NULL)
                    OR EXISTS (SELECT 1 FROM json_each(c.rollup_failed_push) j
                               WHERE json_type(j.value, '$.cancelled') IS NULL))
             ORDER BY c.rollup_counted IS 'unclear'
                        AND row_number() OVER (PARTITION BY c.rollup_counted
                              ORDER BY e.occurred_at_ms DESC, c.position ASC) <= ?3 / 2 DESC,
                      e.occurred_at_ms DESC, c.position ASC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, from_ms, crate::landed::CHECKS_PER_SYNC as i64],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read failed rollups to name", e))?;
    // Rule 120: failed rollups with neither names nor counts.
    let counts_due = tx
        .prepare(
            "SELECT c.oid FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
               AND c.rollup_state IN ('FAILURE', 'ERROR')
               AND c.rollup_failed IS NULL AND c.rollup_counted IS NULL
             ORDER BY e.occurred_at_ms DESC, c.position ASC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, from_ms, crate::landed::ROLLUPS_PER_SYNC as i64],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read failed rollups to count", e))?;
    // Rule 121: new landings whose PR is not known.
    let again_ms = now_ms - crate::landed::LINKS_AGAIN_FOR.as_millis() as i64;
    let links_due = tx
        .prepare(
            "SELECT c.oid FROM landed_commits c JOIN events e ON e.event_key = c.event_key
             WHERE c.repo_db_id = ?1 AND e.occurred_at_ms >= ?2 AND c.pr_state = 'unknown'
             ORDER BY e.occurred_at_ms DESC, c.position ASC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, again_ms, crate::landed::LINKS_PER_SYNC as i64],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read landings with no known PR", e))?;
    // #905: the landings after a check's red whose passed checks are due.
    let chain_rollups = tx
        .prepare(
            "SELECT c.oid, c.rollup_read_ms IS NOT NULL, c.rollup_state, c.rollup_failed,
                    c.rollup_failed_push, c.rollup_passed
             FROM main_chain m
             JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
             JOIN events e ON e.event_key = c.event_key
             WHERE m.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
             ORDER BY m.seq",
        )
        .and_then(|mut s| {
            s.query_map(params![repo, from_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read the chain's rollups", e))?
        .into_iter()
        .map(|(oid, read, state, failed, push, passed)| {
            let rollup = crate::landed::Rollup::of(read, state.as_deref());
            Ok(crate::landed::ChainRollup {
                oid,
                rollup,
                failed: match rollup {
                    crate::landed::Rollup::Failure => {
                        failed_groups(failed.as_deref(), push.as_deref())?
                    }
                    _ => None,
                },
                passed: passed_list(passed.as_deref())?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let passed_due = crate::landed::passed_due(&chain_rollups);
    Ok(LandedWork {
        synced_before,
        node_id,
        full_name,
        branch,
        tip_read_ms,
        push_etag,
        queue_etag,
        push_since_ms,
        queue_since_ms,
        unmapped,
        unreached,
        frontier,
        active,
        landed_oids,
        off_chain,
        chain,
        chain_top,
        chain_unread,
        missed,
        tags,
        tags_attempt_ms,
        tags_complete_from_ms,
        rewritten_ms,
        runs_unsettled,
        run_states,
        queue_runs,
        queue_after_ms,
        runs_full_ms,
        no_size,
        closes_due,
        earlier_due,
        jobs_due,
        rollup_due,
        checks_due,
        counts_due,
        links_due,
        passed_due,
    })
}

/// The newest commits on the branch that no stored event landed, if their
/// PR is due to be asked for (rule 119): the `before` of a mapped event is
/// on the chain with no landing of its own, and a landing is below it. Not
/// while an event for it is stored: the next walk maps that one.
fn missed(
    tx: &Connection,
    repo: i64,
    branch: &str,
    from_ms: i64,
    now_ms: i64,
) -> Result<Option<crate::landed::Missed>> {
    let tip: Option<(i64, String, i64, i64, i64)> = tx
        .prepare_cached(
            "SELECT m.seq, e.occurred_at, e.occurred_at_ms, b.seq, b.at FROM events e
             JOIN landed_commits t ON t.event_key = e.event_key AND t.oid = e.after_oid
             JOIN main_chain m ON m.repo_db_id = e.repo_db_id AND m.oid = e.before_oid
             JOIN (SELECT n.seq AS seq, x.occurred_at_ms AS at FROM main_chain n
                   JOIN landed_commits l ON l.repo_db_id = n.repo_db_id AND l.oid = n.oid
                   JOIN events x ON x.event_key = l.event_key
                   WHERE n.repo_db_id = ?1) b ON b.seq < m.seq
             WHERE e.repo_db_id = ?1 AND e.git_ref = 'refs/heads/' || ?2
               AND e.occurred_at_ms BETWEEN ?3 AND ?4 AND e.kind <> 'force_push'
               AND NOT EXISTS (SELECT 1 FROM landed_commits c
                               WHERE c.repo_db_id = ?1 AND c.oid = m.oid)
               AND NOT EXISTS (SELECT 1 FROM events a
                               WHERE a.repo_db_id = ?1 AND a.git_ref = e.git_ref
                                 AND a.after_oid = m.oid)
               AND (m.missed_asked_ms IS NULL
                    OR (e.occurred_at_ms <= ?5 AND m.missed_asked_ms < e.occurred_at_ms + ?6))
             ORDER BY m.seq DESC, b.seq DESC LIMIT 1",
        )
        .and_then(|mut s| {
            s.query_row(
                params![
                    repo,
                    branch,
                    from_ms,
                    now_ms - crate::landed::MISSED_AFTER.as_millis() as i64,
                    now_ms - crate::landed::MISSED_AGAIN.as_millis() as i64,
                    crate::landed::MISSED_AGAIN.as_millis() as i64
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
        })
        .map_err(|e| Error::cache("read merges with no event", e))?;
    let Some((top, until, until_ms, below, from_ms)) = tip else {
        return Ok(None);
    };
    let oids = tx
        .prepare_cached(
            "SELECT oid FROM main_chain WHERE repo_db_id = ?1 AND seq <= ?2 AND seq > ?3
             ORDER BY seq DESC LIMIT ?4",
        )
        .and_then(|mut s| {
            s.query_map(
                params![repo, top, below, crate::landed::MISSED_PER_SYNC as i64],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<Vec<String>>>()
        })
        .map_err(|e| Error::cache("read merges with no event", e))?;
    Ok(Some(crate::landed::Missed {
        oids,
        from_ms,
        until,
        until_ms,
    }))
}

/// A repo's node ID and its pushes to a branch from `from_ms` on whose
/// PR is to be read (founder report 2026-11-06), at most `limit`. Due,
/// in this order:
/// - never read, newest first;
/// - then, oldest read first: a read with no PR that a later read on its
///   branch marked due; a failed read whose backoff ended
///   (`events::FAILED_AGAIN`); a read with no PR of a push younger than
///   `events::NO_PR_FOR`, all together once the oldest such read is
///   `events::NO_PR_AGAIN` old, so a repo costs at most one such query an
///   hour (review of #430).
///
/// None of them while its strikes' wait or its hold lasts: a hold
/// (`held_until_ms`) and the strikes wait apart (second review of #430).
///
/// A push to the default branch is a landing: the landed sync gives its
/// PR. A push to a merge queue's ref has no PR of its own.
pub(super) fn pushes_to_read(
    conn: &Connection,
    repo_db_id: u64,
    from_ms: i64,
    now_ms: i64,
    limit: usize,
) -> Result<(String, Vec<crate::events::PushToRead>)> {
    use crate::events::{FAILED_AGAIN, MERGE_QUEUE_REFS, NO_PR_AGAIN, NO_PR_FOR};
    let repo = to_i64(repo_db_id, "repo ID")?;
    let ms = |d: std::time::Duration| d.as_millis() as i64;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let node_id: String = tx
        .query_row(
            "SELECT node_id FROM repos WHERE repo_db_id = ?1",
            [repo],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the repo's node ID", e))?;
    let pushes = tx
        .prepare(
            "WITH pushes AS (
               SELECT e.event_key, e.after_oid, e.git_ref, e.occurred_at_ms, e.seq,
                      (r.read_at_ms IS NOT NULL OR coalesce(r.failures, 0) > 0) AS was_read,
                      r.read_at_ms, r.pr_number, coalesce(r.due, 0) AS due,
                      coalesce(r.failures, 0) AS failures, r.failed_at_ms, r.held_until_ms
               FROM events e
               LEFT JOIN event_pr_reads r ON r.event_key = e.event_key
               WHERE e.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
                 AND e.kind IN ('push', 'force_push')
                 AND e.git_ref GLOB 'refs/heads/?*' AND e.after_oid GLOB '*[^0]*'
                 AND substr(e.git_ref, 1, length(?8)) IS NOT ?8
                 AND e.git_ref IS NOT (SELECT 'refs/heads/' || branch FROM landed_sync
                                       WHERE repo_db_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM landed_events l WHERE l.event_key = e.event_key)
             ),
             young AS (
               SELECT * FROM pushes
               WHERE read_at_ms IS NOT NULL AND pr_number IS NULL AND failures = 0
                 AND occurred_at_ms >= ?5
             )
             SELECT event_key, after_oid, substr(git_ref, 12) FROM pushes
             WHERE (held_until_ms IS NULL OR held_until_ms <= ?9)
               AND (failures = 0 OR (failures = 1 AND failed_at_ms <= ?6)
                    OR (failures = 2 AND failed_at_ms <= ?7))
               AND (read_at_ms IS NULL OR due = 1 OR failures > 0
                    OR (event_key IN (SELECT event_key FROM young)
                        AND (SELECT min(read_at_ms) FROM young) <= ?4))
             ORDER BY was_read, coalesce(read_at_ms, failed_at_ms),
                      occurred_at_ms DESC, seq DESC
             LIMIT ?3",
        )
        .and_then(|mut s| {
            s.query_map(
                params![
                    repo,
                    from_ms,
                    i64::try_from(limit).unwrap_or(i64::MAX),
                    now_ms - ms(NO_PR_AGAIN),
                    now_ms - ms(NO_PR_FOR),
                    now_ms - ms(FAILED_AGAIN[0]),
                    now_ms - ms(FAILED_AGAIN[1]),
                    MERGE_QUEUE_REFS,
                    now_ms,
                ],
                |r| {
                    Ok(crate::events::PushToRead {
                        event_key: r.get(0)?,
                        oid: r.get(1)?,
                        branch: r.get(2)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read pushes without a PR read", e))?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok((node_id, pushes))
}

/// The repos that hold a landing whose revert link was not read (rule 23),
/// with the newest time such a landing landed, from its own index (rule
/// 90): the rows that say so, never every landing. A landing with a chain
/// row is left out: the chain row says it (read, or a gap that makes only
/// the changes below it not known, #726). A revert lands after what it
/// reverts, so the time keeps the newer changes known (#898): before, one
/// old landing made "reverted by" unknown on every row of its repo. A
/// landing whose event is not stored has no time: it could be any.
pub(super) const REVERTS_UNREAD_SQL: &str = "
SELECT c.repo_db_id, max(coalesce(e.occurred_at_ms, 9223372036854775807))
FROM landed_commits c INDEXED BY landed_reverts_unread
LEFT JOIN events e ON e.event_key = c.event_key
WHERE c.reverts_known = 0
  AND NOT EXISTS (SELECT 1 FROM main_chain m
                  WHERE m.repo_db_id = c.repo_db_id AND m.oid = c.oid)
GROUP BY c.repo_db_id";

/// When each repo's default branch was last rewritten (#902): the newest
/// force push to it that dropped commits. It dropped them when the stored
/// chain, read after it, holds its new tip and not its old one: a push
/// that only adds commits keeps the old tip below the new one (rule 90
/// keeps the chain from the oldest landing in reach). A commit that
/// landed before it and is not on the chain is one the branch lost. Its
/// own index holds only the force pushes (step 111): by `events_landings`
/// it read each push to the branch, 90 days of them, once per repo and
/// round (#1017).
pub(super) const REWRITES_SQL: &str = "
SELECT f.repo_db_id, max(f.occurred_at_ms) FROM landed_sync s
CROSS JOIN events f INDEXED BY events_force_pushes ON f.repo_db_id = s.repo_db_id
WHERE f.kind = 'force_push' AND f.git_ref = 'refs/heads/' || s.branch
  AND f.before_oid GLOB '*[^0]*'
  AND EXISTS (SELECT 1 FROM main_chain a
              WHERE a.repo_db_id = f.repo_db_id AND a.oid = f.after_oid)
  AND NOT EXISTS (SELECT 1 FROM main_chain b
                  WHERE b.repo_db_id = f.repo_db_id AND b.oid = f.before_oid)
GROUP BY f.repo_db_id";

pub(super) fn rewrites(conn: &Connection) -> Result<std::collections::HashMap<i64, i64>> {
    conn.prepare_cached(REWRITES_SQL)
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| Error::cache("read the rewrites of default branches", e))
}

/// The order of landed rows: newest landing first. The row ID last:
/// `Reach::branch_rows` picks by the same order (NEX-378).
const LANDED_ORDER: &str = "e.occurred_at_ms DESC, CAST(substr(e.event_key, 10) AS INTEGER) DESC,
                      c.position ASC, c.rowid ASC";

/// Landed commits with their CI and release, newest landing first
/// (NEX-50, NEX-51). `filter` is a `WHERE` over `landed_commits c`,
/// `events e` and `repos r`; `limit` a `LIMIT` clause or nothing.
/// `facts`: what earlier calls in the same read transaction read;
/// `streaks`: the rows that get red streaks (NEX-378).
/// The landed feed's query with its `WHERE` (and, with a limit, the
/// row pick) in `filter`.
pub(super) fn landed_select(filter: &str) -> String {
    format!(
        "SELECT r.full_name, c.oid, c.headline, c.author_login, e.occurred_at_ms, e.kind,
            e.actor_login, c.position, c.pr_state, c.pr_number, c.repo_db_id,
            s.push_since_ms, s.queue_since_ms, mc.seq, {CI_KEPT},
            coalesce(c.pr_title, p.title),
            CASE WHEN c.pr_title IS NOT NULL THEN c.pr_author ELSE p.author_login END,
            -- The size the landed sync read, else the
            -- stored PR's at its head. All three or none.
            CASE WHEN c.pr_additions IS NOT NULL THEN c.pr_additions
                 WHEN p.size_head = p.head_sha THEN p.additions END,
            CASE WHEN c.pr_additions IS NOT NULL THEN c.pr_deletions
                 WHEN p.size_head = p.head_sha THEN p.deletions END,
            CASE WHEN c.pr_additions IS NOT NULL THEN c.pr_changed_files
                 WHEN p.size_head = p.head_sha THEN p.changed_files END,
            c.reverts_known, c.reverts_oid, t.pr_state, t.pr_number,
            t.oid IS NOT NULL OR tm.oid IS NOT NULL,
            CASE WHEN c.pr_title IS NOT NULL THEN c.pr_author_kind ELSE p.author_kind END,
            e.fetched_at_ms,
            -- NEX-335: the tip of the push a commit came inside.
            t0.oid,
            -- NEX-333: GitHub's rollup of the commit and of the tip.
            c.rollup_read_ms IS NOT NULL, c.rollup_state, c.rollup_failed,
            t0.rollup_read_ms IS NOT NULL, t0.rollup_state, t0.rollup_failed,
            -- NEX-356: the failed push workflows of each.
            c.rollup_failed_push, t0.rollup_failed_push,
            -- NEX-380: when it was mapped.
            c.mapped_seq,
            -- #676: a person reviewed its PR, read with its facts.
            CASE WHEN c.pr_title IS NOT NULL THEN c.pr_person_reviewed END,
            -- #987: the history below the chain is still to be read.
            s.frontier_oid IS NOT NULL,
            -- From the row that gives the title.
            CASE WHEN c.pr_title IS NOT NULL THEN c.pr_author_association
                 ELSE p.author_association END,
            -- Rule 120: what the counts of its checks, and the tip's, say.
            c.rollup_counted, t0.rollup_counted
     FROM landed_commits c
     JOIN events e ON e.event_key = c.event_key
     LEFT JOIN landed_commits t0
       ON c.position > 0 AND e.kind IN ('push', 'pr_merge')
          AND t0.event_key = c.event_key AND t0.position = 0
     JOIN repos r ON r.repo_db_id = c.repo_db_id
     LEFT JOIN landed_sync s ON s.repo_db_id = c.repo_db_id
     LEFT JOIN main_chain mc ON mc.repo_db_id = c.repo_db_id AND mc.oid = c.oid
     LEFT JOIN pull_requests p ON p.repo_db_id = c.repo_db_id AND p.number = c.pr_number
     -- Revert links (NEX-69): only to a commit on the stored branch.
     LEFT JOIN landed_commits t ON t.repo_db_id = c.repo_db_id AND t.oid = c.reverts_oid
     LEFT JOIN main_chain tm ON tm.repo_db_id = c.repo_db_id AND tm.oid = c.reverts_oid
     {filter}
     ORDER BY {LANDED_ORDER}"
    )
}

fn landed_rows<P: rusqlite::Params>(
    conn: &Connection,
    filter: &str,
    limit: &str,
    values: P,
    facts: &mut RowFacts,
    streaks: Streaks,
) -> Result<Vec<crate::landed::LandedRow>> {
    use crate::landed::{Ci, LandedRow, PrLink, RevertLink, WorkflowRun, ci_of};
    // With a limit, pick the rows from the three tables the filter
    // names, then join the other eight for those rows only (NEX-378):
    // the joins ran for every row before the limit (on the busy cache,
    // 9,000 rows for the 30-day window's 500).
    let filter = if limit.is_empty() {
        filter.to_owned()
    } else {
        format!(
            "WHERE c.rowid IN (
               SELECT c.rowid FROM landed_commits c
               JOIN events e ON e.event_key = c.event_key
               JOIN repos r ON r.repo_db_id = c.repo_db_id
               {filter}
               ORDER BY {LANDED_ORDER}
               {limit})"
        )
    };
    // Cached: the `:ci` board runs it once per branch (NEX-378).
    let mut stmt = conn
        .prepare_cached(&landed_select(&filter))
        .map_err(|e| Error::cache("prepare landed feed", e))?;
    let pr_link = |state: Option<String>, number: Option<i64>| -> Result<PrLink> {
        Ok(match (state.as_deref(), number) {
            (Some("pr"), Some(n)) => PrLink::Pr(positive(n, "PR number")?),
            (Some("none"), _) => PrLink::None,
            _ => PrLink::Unknown,
        })
    };
    type Raw = (
        (String, String, String, Option<String>, i64, String),
        (
            Option<String>,
            i64,
            String,
            Option<i64>,
            i64,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
        // The repo's CI retention, when gic fetched the landing's event,
        // the tip of the push it came inside (NEX-335), when it was
        // mapped (NEX-380), and whether the chain goes on below (#987).
        (Option<i64>, i64, Option<String>, i64, bool),
        PrPart,
        RevertPart,
        // The rollup of the commit, and of the tip (NEX-333).
        (StoredRollup, StoredRollup),
    );
    // Read, state, failed checks, failed push workflows, counts (rule 120).
    type StoredRollup = (
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    // The PR's title, author and size (NEX-162), whether a person
    // reviewed it (#676), and the author's tie to the repo.
    type PrPart = (
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<bool>,
        Option<String>,
    );
    // What the commit reverts: read, its target, the target's PR, and
    // whether the target is on the branch.
    type RevertPart = (bool, Option<String>, Option<String>, Option<i64>, bool);
    let raw: Vec<Raw> = stmt
        .query_map(values, |r| {
            Ok((
                (
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ),
                (
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                ),
                (r.get(14)?, r.get(26)?, r.get(27)?, r.get(36)?, r.get(38)?),
                (
                    r.get(15)?,
                    r.get(16)?,
                    r.get(17)?,
                    r.get(18)?,
                    r.get(19)?,
                    r.get(25)?,
                    r.get(37)?,
                    r.get(39)?,
                ),
                (r.get(20)?, r.get(21)?, r.get(22)?, r.get(23)?, r.get(24)?),
                (
                    (r.get(28)?, r.get(29)?, r.get(30)?, r.get(34)?, r.get(40)?),
                    (r.get(31)?, r.get(32)?, r.get(33)?, r.get(35)?, r.get(41)?),
                ),
            ))
        })
        .map_err(|e| Error::cache("read landed feed", e))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| Error::cache("read landed row", e))?;
    // The runs of every row and the commits that revert them, in one
    // statement each, not one per row (NEX-219).
    // With the tip of each push a row came inside (NEX-335).
    let commits: Vec<(i64, &str)> = raw
        .iter()
        .flat_map(
            |((_, oid, ..), (.., repo_id, _, _, _), (_, _, tip, _, _), _, _, _)| {
                std::iter::once((*repo_id, oid.as_str()))
                    .chain(tip.as_deref().map(|t| (*repo_id, t)))
            },
        )
        .collect();
    let commits = serde_json::to_string(&commits).map_err(|e| Error::Internal(e.to_string()))?;
    // Each run, and whether gic saw an earlier attempt of it fail.
    let mut runs_of: std::collections::HashMap<(i64, String), Vec<(WorkflowRun, bool)>> =
        Default::default();
    // NEX-335: a run cancelled before any job started is no result, as in
    // GitHub's rollup. The Actions time counts it (#663).
    let mut cut_of: std::collections::HashMap<(i64, String), Vec<WorkflowRun>> = Default::default();
    // #870: runs whose attempt before the stored one gic knows the end of
    // (`earlier_read`), so whether a re-run that passed passed on retry
    // is known.
    let mut earlier_known: std::collections::HashSet<u64> = Default::default();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT w.repo_db_id, w.run_id, w.workflow_id, w.name, w.event, w.head_sha,
                        w.status, w.conclusion, w.attempt, w.created_at_ms, w.started_at_ms,
                        w.updated_at_ms, w.failed_attempt,
                        w.conclusion IS 'cancelled' AND w.jobs IS 0,
                        w.earlier_read IS w.attempt
                 FROM json_each(?1) j
                 CROSS JOIN workflow_runs w
                   ON w.repo_db_id = j.value ->> 0 AND w.head_sha = j.value ->> 1
                 ORDER BY w.run_id",
            )
            .map_err(|e| Error::cache("prepare landed runs", e))?;
        let found = stmt
            .query_map([&commits], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    WorkflowRun {
                        run_id: r.get::<_, i64>(1)? as u64,
                        workflow_id: r.get::<_, i64>(2)? as u64,
                        name: r.get(3)?,
                        event: r.get(4)?,
                        head_sha: r.get(5)?,
                        status: r.get(6)?,
                        conclusion: r.get(7)?,
                        attempt: r.get::<_, i64>(8)? as u32,
                        attempt_given: false,
                        created_at_ms: r.get(9)?,
                        started_at_ms: r.get(10)?,
                        updated_at_ms: r.get(11)?,
                    },
                    r.get::<_, Option<i64>>(12)?.is_some(),
                    r.get::<_, bool>(13)?,
                    r.get::<_, bool>(14)?,
                ))
            })
            .map_err(|e| Error::cache("read landed runs", e))?;
        for row in found {
            let (repo_id, run, failed, cut, earlier) =
                row.map_err(|e| Error::cache("read landed run", e))?;
            if earlier {
                earlier_known.insert(run.run_id);
            }
            if cut {
                let key = (repo_id, run.head_sha.clone());
                cut_of.entry(key).or_default().push(run);
                continue;
            }
            runs_of
                .entry((repo_id, run.head_sha.clone()))
                .or_default()
                .push((run, failed));
        }
    }
    let reverts_now = facts.reverts(conn)?;
    let rewrites = facts.rewrites(conn)?;
    let several = facts.several(conn)?;
    // Each repo's two runs lists.
    let mut lists: std::collections::HashMap<i64, RunLists> = Default::default();
    let mut rows = Vec::with_capacity(raw.len());
    let mut red_asked: Vec<RedAsk> = Vec::new();
    for (
        (repo, oid, headline, author, at, kind),
        (actor, pos, state, number, repo_id, push, queue, seq),
        (retention_days, fetched, tip, mapped_seq, chain_goes_on),
        (
            pr_title,
            pr_author,
            additions,
            deletions,
            changed_files,
            author_kind,
            person_reviewed,
            association,
        ),
        (known, target, t_state, t_number, on_branch),
        (own_rollup, tip_rollup),
    ) in raw
    {
        // NEX-335: GitHub runs push workflows only on a push's newest
        // commit (doc 34). A commit inside the push with no run and no
        // check of its own takes the tip's CI, and says so: its state,
        // time and retries. Other CI apps do the same (NEX-333).
        let key = (repo_id, oid.clone());
        let own = runs_of.get(&key).filter(|r| !r.is_empty());
        let rollup_of =
            |(read, state, ..): &StoredRollup| crate::landed::Rollup::of(*read, state.as_deref());
        let on_tip = tip.and_then(|t| {
            let runs = runs_of.get(&(repo_id, t.clone())).filter(|r| !r.is_empty());
            crate::landed::takes_tip(
                own.is_some(),
                rollup_of(&own_rollup),
                runs.is_some(),
                rollup_of(&tip_rollup),
            )
            .then_some((t, runs))
        });
        let ci_on = on_tip.as_ref().map(|(t, _)| t.clone());
        let rollup = if ci_on.is_some() {
            tip_rollup
        } else {
            own_rollup
        };
        let stored = match on_tip {
            Some((_, runs)) => runs,
            None => own,
        }
        .cloned()
        .unwrap_or_default();
        // #900: a cancelled check is no failure (founder, 2026-11-30).
        let (others, on_push) = (
            stored_list(rollup.2.as_deref())?,
            stored_list(rollup.3.as_deref())?,
        );
        let checks = crate::landed::Checks::of(
            others.as_deref(),
            on_push.as_deref(),
            !stored.is_empty(),
            crate::landed::Counted::from_stored(rollup.4.as_deref()),
        );
        let (others, on_push) = (others.unwrap_or_default(), on_push.unwrap_or_default());
        let cancelled_checks =
            crate::landed::cancelled_checks(&others, &on_push, !stored.is_empty());
        let failed_checks = crate::landed::shown_checks(others, on_push, !stored.is_empty());
        let retried: std::collections::HashSet<u64> = stored
            .iter()
            .filter(|(_, failed)| *failed)
            .map(|(r, _)| r.run_id)
            .collect();
        let runs: Vec<WorkflowRun> = stored.into_iter().map(|(r, _)| r).collect();
        let (push_list, queue_list) = match lists.entry(repo_id) {
            std::collections::hash_map::Entry::Occupied(e) => *e.get(),
            std::collections::hash_map::Entry::Vacant(e) => *e.insert(run_lists(conn, repo_id)?),
        };
        let covered = crate::landed::Covered::at(at, push_list, queue_list);
        let refs: Vec<&WorkflowRun> = runs.iter().collect();
        let ci = crate::landed::ci_with(
            ci_of(&refs, covered.whole()),
            crate::landed::newest_runs(&refs)
                .iter()
                .any(|r| r.conclusion.as_deref() == Some("cancelled")),
            rollup_of(&rollup),
            checks,
        );
        // Passed on retry (NEX-162): the newest run passed, and gic stored
        // an earlier attempt of the same run, on this commit, as failed.
        let passed_on_retry: Vec<String> = crate::landed::newest_runs(&refs)
            .into_iter()
            .filter(|r| r.conclusion.as_deref() == Some("success") && retried.contains(&r.run_id))
            .map(|r| r.name.clone())
            .collect();
        // #870: a re-run that passed whose earlier attempt gic has not
        // read yet (the landed sync reads it, NEX-335): passed on retry or
        // not is not known.
        let retry_not_known = crate::landed::newest_runs(&refs).into_iter().any(|r| {
            r.conclusion.as_deref() == Some("success")
                && r.attempt > 1
                && !retried.contains(&r.run_id)
                && !earlier_known.contains(&r.run_id)
        });
        let of = ci_on.clone().unwrap_or_else(|| oid.clone());
        let cut = cut_of.get(&(repo_id, of)).into_iter().flatten();
        let timing = crate::landed::CiTiming::of(&refs, &cut.collect::<Vec<_>>(), at, covered);
        // NEX-316: the checks its CI names, for `check:`.
        let mut checks: Vec<String> = crate::landed::newest_runs(&refs)
            .into_iter()
            .map(|r| r.name.clone())
            .chain(failed_checks.iter().map(|c| c.name.clone()))
            .collect();
        checks.sort();
        checks.dedup();
        // Why it did not pass (NEX-335): the cancelled workflows, then
        // the cancelled checks of the rollup (#900).
        let cancelled: Vec<String> = if ci == Ci::Cancelled {
            let mut names: Vec<String> = crate::landed::newest_runs(&refs)
                .into_iter()
                .filter(|r| r.conclusion.as_deref() == Some("cancelled"))
                .map(|r| r.name.clone())
                .collect();
            for c in cancelled_checks {
                if !names.contains(&c) {
                    names.push(c);
                }
            }
            names
        } else {
            Vec::new()
        };
        let mut failed: Vec<String> = Vec::new();
        if ci == Ci::Fail {
            let mut newest: std::collections::HashMap<u64, &WorkflowRun> = Default::default();
            for r in &runs {
                let e = newest.entry(r.workflow_id).or_insert(r);
                if (r.created_at_ms, r.run_id) > (e.created_at_ms, e.run_id) {
                    *e = r;
                }
            }
            let mut red_runs: Vec<&WorkflowRun> = newest
                .into_values()
                .filter(|r| {
                    matches!(
                        r.conclusion.as_deref(),
                        Some("failure" | "timed_out" | "startup_failure")
                    )
                })
                .collect();
            red_runs.sort_by(|a, b| a.name.cmp(&b.name).then(a.workflow_id.cmp(&b.workflow_id)));
            failed = red_runs.iter().map(|r| r.name.clone()).collect();
            // What changed since each was green (NEX-68): only on the
            // chain, and on the tip's own row. Read after the rows, for
            // the rows the caller shows (NEX-378).
            if let Some(at_seq) = seq.filter(|_| ci_on.is_none()) {
                red_asked.push(RedAsk {
                    row: rows.len(),
                    key: key.clone(),
                    at_seq,
                    workflows: red_runs
                        .iter()
                        .map(|r| (r.workflow_id, r.name.clone()))
                        .collect(),
                    checks: failed_checks.iter().map(|c| c.name.clone()).collect(),
                    // Both lists must be complete, as for a commit's CI.
                    complete_ms: match (push, queue) {
                        (Some(p), Some(q)) => Some(p.max(q)),
                        _ => None,
                    },
                });
            }
        }
        let (reverts, reverts_also) = match (known, target) {
            (false, _) => (RevertLink::Unknown, Vec::new()),
            (true, Some(t)) if on_branch => (
                RevertLink::Commit {
                    oid: t,
                    pr: pr_link(t_state, t_number)?,
                },
                Vec::new(),
            ),
            (true, Some(_)) => (RevertLink::None, Vec::new()),
            // None, or several (#831): the list's commits on the branch.
            (true, None) => {
                let mut on = several.get(&key).cloned().unwrap_or_default().into_iter();
                match on.next() {
                    Some((oid, pr)) => (RevertLink::Commit { oid, pr }, on.collect()),
                    None => (RevertLink::None, Vec::new()),
                }
            }
        };
        let of_repo = reverts_now.of(repo_id);
        let (tags, held, stable_tags) = match facts.releases.entry(repo_id) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let tags = release_tags(conn, repo_id)?;
                let stable = crate::landed::stable_tags(&tags);
                e.insert((tags, tag_state(conn, repo_id)?, stable))
            }
        };
        // Off the chain, and landed before a force push that dropped
        // commits: the branch lost it. Not known while a walk has
        // not read the chain down to it.
        let rewritten =
            seq.is_none() && !chain_goes_on && rewrites.get(&repo_id).is_some_and(|f| at < *f);
        let place = Place {
            repo: repo_id,
            oid: &oid,
            seq,
            landed_ms: at,
            fetched_ms: fetched,
            rewritten,
        };
        let places = place.read(conn, of_repo, tags, held, stable_tags.as_deref())?;
        let (placed, released_after_ms) = places.any;
        // The same rules among the stable releases only (#904).
        let stable = places.stable.map(|(p, released_after_ms)| {
            Box::new(crate::landed::Stable {
                released_after_ms,
                release: p.release,
                revert: p.revert,
                only_prereleases: held.only_prereleases,
            })
        });
        let (release, revert, reverted_by) = (placed.release, placed.revert, placed.by);
        let reverted_at_ms = (of_repo.of.get(&oid))
            .filter(|r| !r.undone)
            .and_then(|r| r.landed_ms);
        rows.push(LandedRow {
            revert,
            retention: retention(retention_days)?,
            reverts,
            reverts_also,
            reverted_by,
            repo,
            oid,
            headline,
            author_login: author,
            landed_at_ms: at,
            kind,
            actor_login: actor,
            position: u32::try_from(pos).map_err(|_| Error::Internal("bad position".into()))?,
            pr: match (state.as_str(), number) {
                ("pr", Some(n)) => PrLink::Pr(positive(n, "PR number")?),
                ("none", _) => PrLink::None,
                _ => PrLink::Unknown,
            },
            ci,
            failed,
            red: Vec::new(),
            pr_facts: match (number, pr_title) {
                (Some(_), Some(title)) => Some(crate::landed::PrFacts {
                    title,
                    author_login: pr_author,
                    author_kind: stored_kind(author_kind.as_deref())?,
                    author_association: association,
                    person_reviewed,
                }),
                _ => None,
            },
            size: match (number, additions, deletions, changed_files) {
                (Some(_), Some(a), Some(d), Some(f)) => Some(super::write::Size {
                    additions: size_part(a)?,
                    deletions: size_part(d)?,
                    changed_files: size_part(f)?,
                }),
                _ => None,
            },
            ci_on,
            cancelled,
            passed_on_retry,
            retry_not_known,
            checks,
            timing,
            failed_checks,
            release,
            seq,
            rewritten,
            released_after_ms,
            stable,
            fetched_at_ms: fetched,
            repo_db_id: positive(repo_id, "repo ID")?,
            mapped_seq,
            // Set by the feed, which knows my marks (NEX-380).
            new: false,
            closes: Vec::new(),
            followed: None,
            reverted_at_ms,
        });
    }
    // The red streaks (NEX-68): of every red row, or of the two rows of
    // each branch that `ci::branch` and a repo's tip read.
    let shown: Option<std::collections::HashSet<usize>> = match streaks {
        Streaks::All => None,
        Streaks::Branch { now_ms } => {
            let mut first: std::collections::HashMap<u64, usize> = Default::default();
            let mut settled: std::collections::HashMap<u64, usize> = Default::default();
            for (i, r) in rows.iter().enumerate() {
                first.entry(r.repo_db_id).or_insert(i);
                if matches!(r.ci_at(now_ms), Ci::Pass | Ci::Fail) {
                    settled.entry(r.repo_db_id).or_insert(i);
                }
            }
            Some(first.into_values().chain(settled.into_values()).collect())
        }
    };
    for ask in red_asked {
        if shown.as_ref().is_some_and(|rows| !rows.contains(&ask.row)) {
            continue;
        }
        let row = ask.row;
        rows[row].red = red_streaks(conn, facts, ask)?;
    }
    // The issues each landing's PR closes (NEX-422), in one read.
    let keys: Vec<(u64, u64)> = rows
        .iter()
        .filter_map(|r| match r.pr {
            PrLink::Pr(n) => Some((r.repo_db_id, n)),
            _ => None,
        })
        .collect();
    if !keys.is_empty() {
        let closes = super::issues::closes_by_pr(conn, &keys)?;
        for r in &mut rows {
            if let PrLink::Pr(n) = r.pr
                && let Some(c) = closes.get(&(r.repo_db_id, n))
            {
                r.closes = c.clone();
            }
        }
    }
    Ok(rows)
}

/// One repo's workflow results on its chain, by workflow ID and chain
/// number (NEX-68).
type Results =
    std::collections::HashMap<u64, std::collections::BTreeMap<i64, crate::landed::Finished>>;

/// Which rows of `landed_rows` get their red streaks (NEX-378).
#[derive(Debug, Clone, Copy)]
enum Streaks {
    /// Every red row on the chain.
    All,
    /// Branches' rows: only each repo's newest row and its newest row
    /// with settled CI at `now_ms`, the only rows `ci::branch` and a
    /// repo's tip (`RepoReleases::tip`) read. The others' streaks cost a
    /// read each and are never shown.
    Branch { now_ms: i64 },
}

/// What a red row's streaks need (NEX-68), asked in `landed_rows`.
struct RedAsk {
    /// The row's index.
    row: usize,
    /// Its repo and commit.
    key: (i64, String),
    /// Its chain number.
    at_seq: i64,
    /// Its red workflows, by ID and name, sorted by name.
    workflows: Vec<(u64, String)>,
    /// The failed checks GitHub's rollup names.
    checks: Vec<String>,
    /// From when both runs lists are complete.
    complete_ms: Option<i64>,
}

/// A red row's streaks: each red workflow's, then each failed check's
/// that the runs do not name. A commit can be a row of the window and of
/// its branch in one read: its streaks are read once (NEX-378).
fn red_streaks(
    conn: &Connection,
    facts: &mut RowFacts,
    ask: RedAsk,
) -> Result<Vec<crate::landed::RedWorkflow>> {
    if let Some(known) = facts.red.get(&ask.key) {
        return Ok(known.clone());
    }
    let repo = ask.key.0;
    let mut red = Vec::new();
    let before = facts.main_before(conn, repo, ask.at_seq)?;
    let results = facts.results(conn, repo)?;
    for (workflow, name) in &ask.workflows {
        let Some(runs) = results.get(workflow) else {
            continue;
        };
        red.push(red_workflow(
            conn,
            repo,
            name,
            runs,
            ask.at_seq,
            ask.complete_ms,
            After::Runs(*workflow),
            &before,
        )?);
    }
    // NEX-356: a check the runs do not name (Buildkite, CodSpeed) is red
    // since the stored rollups say.
    let rollups = facts.rollups(conn, repo)?;
    for check in &ask.checks {
        if red.iter().any(|w| w.name == *check) {
            continue;
        }
        let r = rollups.of(check, ask.at_seq);
        red.push(red_workflow(
            conn,
            repo,
            check,
            &r.results,
            ask.at_seq,
            r.from_ms,
            After::Rollups {
                not_named: &r.not_named,
                named: &r.named,
            },
            &before,
        )?);
    }
    facts.red.insert(ask.key, red.clone());
    Ok(red)
}

/// One landing in `REACH` (NEX-378).
#[derive(Debug, Clone)]
pub(super) struct Reached {
    pub(super) rowid: i64,
    pub(super) oid: String,
    /// Its place on the stored chain; `None`: not on it.
    pub(super) seq: Option<i64>,
    pub(super) pr_state: Word,
    pub(super) pr_number: Option<i64>,
    pub(super) at_ms: i64,
    /// The landed rows' order after the time (`LANDED_ORDER`).
    pub(super) event_order: i64,
    pub(super) position: i64,
    pub(super) rollup_read: bool,
    pub(super) rollup_state: Option<String>,
    pub(super) rollup_failed: Option<String>,
    pub(super) rollup_failed_push: Option<String>,
    /// What the counts of its checks say (rule 120).
    pub(super) rollup_counted: Option<crate::landed::Counted>,
    /// The checks its rollup passed (#905); `None`: not read.
    pub(super) rollup_passed: Option<String>,
    /// When gic fetched its event.
    pub(super) fetched_at_ms: i64,
    /// The host runs push workflows on it: a push's tip, or a merge queue's.
    pub(super) has_runs: bool,
    /// In the feed's window and scope; and whether its people show it, as
    /// SQL says, asked only of one in the window (`None`: not asked, or
    /// neither, as no count counts it).
    pub(super) in_base: bool,
    pub(super) shown: Option<bool>,
    /// Its mapping number (NEX-380).
    pub(super) mapped_seq: i64,
    /// The row of the tip of the push it came inside (NEX-335).
    pub(super) tip: Option<i64>,
}

impl Reached {
    fn pr(&self) -> Result<crate::landed::PrLink> {
        use crate::landed::PrLink;
        Ok(match (&*self.pr_state, self.pr_number) {
            ("pr", Some(n)) => PrLink::Pr(positive(n, "PR number")?),
            ("none", _) => PrLink::None,
            _ => PrLink::Unknown,
        })
    }
}

/// One repo's landings in `REACH`.
pub(super) struct RepoReach {
    pub(super) name: String,
    /// From when both runs lists are complete.
    pub(super) runs_from_ms: Option<i64>,
    /// How long the host keeps its CI history (`ci::Retention`).
    pub(super) retention_days: Option<i64>,
    /// In the order of the landed commits' key (repo, commit).
    pub(super) landings: Vec<Reached>,
    /// Those of the window, or on the chain, from before `REACH`.
    pub(super) older: Vec<Reached>,
}

impl RepoReach {
    fn in_window(&self) -> impl Iterator<Item = &Reached> {
        self.in_base().filter(|l| l.shown == Some(true))
    }

    fn in_base(&self) -> impl Iterator<Item = &Reached> {
        (self.landings.iter().chain(&self.older)).filter(|l| l.in_base)
    }
}

/// `Reach::read`'s landings: `base` and `people`, conditions with `n` values,
/// as columns; then the repos and from when.
pub(super) fn reach_sql(base: &str, people: &str, n: usize) -> String {
    format!(
        "SELECT c.repo_db_id, c.rowid, c.oid, m.seq, c.pr_state, c.pr_number,
                e.occurred_at_ms, CAST(substr(e.event_key, 10) AS INTEGER), c.position,
                c.rollup_read_ms IS NOT NULL, c.rollup_state, c.rollup_failed,
                c.rollup_failed_push, e.fetched_at_ms,
                c.position = 0 OR e.kind = 'merge_queue_merge', ({base}) IS TRUE,
                CASE WHEN ({base}) THEN ({people}) END,
                c.mapped_seq, t0.rowid, c.rollup_passed, c.rollup_counted
         FROM json_each(?{}) j
         CROSS JOIN repos r ON r.repo_db_id = j.value
         CROSS JOIN landed_commits c ON c.repo_db_id = r.repo_db_id
         JOIN events e ON e.event_key = c.event_key
         LEFT JOIN landed_commits t0
           ON c.position > 0 AND e.kind IN ('push', 'pr_merge')
              AND t0.event_key = c.event_key AND t0.position = 0
         LEFT JOIN main_chain m ON m.repo_db_id = c.repo_db_id AND m.oid = c.oid
         WHERE e.occurred_at_ms >= ?{} OR m.seq IS NOT NULL",
        n + 1,
        n + 2
    )
}

/// Every landing in `REACH` of the repos in scope, read once per feed
/// read (NEX-378): Health walks them, and each branch's newest rows are
/// picked from them. Before, Health read them in two statements (on the
/// chain and off it) and each branch in a statement of its own. The
/// window's Actions times and the releases' commits are of them too (#704).
pub(super) struct Reach {
    pub(super) repos: std::collections::BTreeMap<i64, RepoReach>,
}

impl Reach {
    /// `base` and `people`: the feed's conditions over `landed_commits c`,
    /// `events e` and `repos r`, with their values.
    fn read(
        tx: &Connection,
        repos: &[u64],
        (base, people, values): (&str, &str, &[rusqlite::types::Value]),
        (since_ms, now_ms): (i64, i64),
    ) -> Result<Self> {
        let ids = serde_json::to_string(repos).map_err(|e| Error::Internal(e.to_string()))?;
        let from_ms = now_ms.saturating_sub(crate::landed::REACH.as_millis() as i64);
        let mut out = std::collections::BTreeMap::new();
        {
            let mut stmt = tx
                .prepare_cached(&format!(
                    "SELECT r.repo_db_id, r.full_name, s.push_since_ms, s.queue_since_ms,
                            {CI_KEPT}
                     FROM json_each(?1) j
                     CROSS JOIN repos r ON r.repo_db_id = j.value
                     LEFT JOIN landed_sync s ON s.repo_db_id = r.repo_db_id"
                ))
                .map_err(|e| Error::cache("prepare reach repos", e))?;
            let rows = stmt
                .query_map([&ids], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                })
                .map_err(|e| Error::cache("read reach repos", e))?;
            for row in rows {
                let (repo, name, push, queue, retention_days) =
                    row.map_err(|e| Error::cache("read reach repo", e))?;
                out.insert(
                    repo,
                    RepoReach {
                        name,
                        runs_from_ms: match (push, queue) {
                            (Some(p), Some(q)) => Some(p.max(q)),
                            _ => None,
                        },
                        retention_days,
                        landings: Vec::new(),
                        older: Vec::new(),
                    },
                );
            }
        }
        // The window's values come first, by their numbers.
        let n = values.len();
        let mut all = values.to_vec();
        all.extend([
            rusqlite::types::Value::Text(ids),
            rusqlite::types::Value::Integer(from_ms.min(since_ms)),
        ]);
        let mut stmt = tx
            .prepare(&reach_sql(base, people, n))
            .map_err(|e| Error::cache("prepare reach", e))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(all), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Reached {
                        rowid: r.get(1)?,
                        oid: r.get(2)?,
                        seq: r.get(3)?,
                        pr_state: word(r.get_ref(4)?.as_str()?),
                        pr_number: r.get(5)?,
                        at_ms: r.get(6)?,
                        event_order: r.get(7)?,
                        position: r.get(8)?,
                        rollup_read: r.get(9)?,
                        rollup_state: r.get(10)?,
                        rollup_failed: r.get(11)?,
                        rollup_failed_push: r.get(12)?,
                        fetched_at_ms: r.get(13)?,
                        has_runs: r.get(14)?,
                        in_base: r.get(15)?,
                        shown: r.get(16)?,
                        mapped_seq: r.get(17)?,
                        tip: r.get(18)?,
                        rollup_passed: r.get(19)?,
                        rollup_counted: crate::landed::Counted::from_stored(
                            r.get_ref(20)?.as_str_or_null()?,
                        ),
                    },
                ))
            })
            .map_err(|e| Error::cache("read reach", e))?;
        for row in rows {
            let (repo, landing) = row.map_err(|e| Error::cache("read reach landing", e))?;
            if let Some(r) = out.get_mut(&repo) {
                let list = if landing.at_ms >= from_ms {
                    &mut r.landings
                } else {
                    &mut r.older
                };
                list.push(landing);
            }
        }
        Ok(Self { repos: out })
    }

    /// Each repo's newest `ci::BRANCH_ROWS` landings in `LANDED_ORDER`,
    /// as `branch_rows` reads them, for the repos of `in_sync`, in one
    /// `landed_rows` read.
    fn branch_rows(
        &self,
        tx: &Connection,
        in_sync: &[i64],
        now_ms: i64,
        facts: &mut RowFacts,
    ) -> Result<Vec<Vec<crate::landed::LandedRow>>> {
        let mut by_repo = self.newest_rows(tx, in_sync, crate::ci::BRANCH_ROWS, facts, now_ms)?;
        // As `branch_rows`: none of the newest settles the branch.
        let deep: Vec<i64> = by_repo
            .iter()
            .filter(|(_, rows)| crate::ci::read_deeper(rows, now_ms))
            .map(|(id, _)| to_i64(*id, "repo ID"))
            .collect::<Result<_>>()?;
        if !deep.is_empty() {
            let rows = self.newest_rows(tx, &deep, crate::ci::BRANCH_ROWS_DEEP, facts, now_ms)?;
            by_repo.extend(rows);
        }
        in_sync
            .iter()
            .map(|repo| {
                Ok(by_repo
                    .remove(&positive(*repo, "repo ID")?)
                    .unwrap_or_default())
            })
            .collect()
    }

    /// The newest `n` landings of each of `repos`, by repo.
    fn newest_rows(
        &self,
        tx: &Connection,
        repos: &[i64],
        n: usize,
        facts: &mut RowFacts,
        now_ms: i64,
    ) -> Result<std::collections::HashMap<u64, Vec<crate::landed::LandedRow>>> {
        let mut picked: Vec<i64> = Vec::new();
        for repo in repos {
            let Some(r) = self.repos.get(repo) else {
                continue;
            };
            let mut newest: Vec<&Reached> = r.landings.iter().collect();
            newest.sort_by(|a, b| {
                b.at_ms
                    .cmp(&a.at_ms)
                    .then(b.event_order.cmp(&a.event_order))
                    .then(a.position.cmp(&b.position))
                    .then(a.rowid.cmp(&b.rowid))
            });
            picked.extend(newest.iter().take(n).map(|l| l.rowid));
        }
        let picked = serde_json::to_string(&picked).map_err(|e| Error::Internal(e.to_string()))?;
        let rows = landed_rows(
            tx,
            "WHERE c.rowid IN (SELECT value FROM json_each(?1))",
            "",
            params![picked],
            facts,
            Streaks::Branch { now_ms },
        )?;
        let mut by_repo: std::collections::HashMap<u64, Vec<crate::landed::LandedRow>> =
            Default::default();
        for row in rows {
            by_repo.entry(row.repo_db_id).or_default().push(row);
        }
        Ok(by_repo)
    }
}

/// The commits on the branch that each landed commit reverts, by repo and
/// commit (#831).
type SeveralReverted =
    std::collections::HashMap<(i64, String), Vec<(String, crate::landed::PrLink)>>;

/// The commits on the branch that each landed commit reverts, when its
/// message names several (#831, rule 97), by repo and commit: newest on
/// the chain first, then the ones off it. The table holds only such
/// commits, a few for each repo, so one read takes them all.
fn several_reverted(conn: &Connection) -> Result<SeveralReverted> {
    use crate::landed::PrLink;
    let mut out: std::collections::HashMap<_, Vec<_>> = Default::default();
    type Row = (i64, String, String, Option<String>, Option<i64>);
    let rows: Vec<Row> = conn
        .prepare_cached(
            "SELECT t.repo_db_id, t.oid, t.target_oid, tl.pr_state, tl.pr_number
             FROM landed_revert_targets t
             LEFT JOIN landed_commits tl
               ON tl.repo_db_id = t.repo_db_id AND tl.oid = t.target_oid
             LEFT JOIN main_chain tm ON tm.repo_db_id = t.repo_db_id AND tm.oid = t.target_oid
             WHERE tl.oid IS NOT NULL OR tm.oid IS NOT NULL
             ORDER BY t.repo_db_id, t.oid, tm.seq DESC NULLS LAST, t.target_oid",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read the commits a revert reverts", e))?;
    for (repo, oid, target, state, number) in rows {
        let pr = match (state.as_deref(), number) {
            (Some("pr"), Some(n)) => PrLink::Pr(positive(n, "PR number")?),
            (Some("none"), _) => PrLink::None,
            _ => PrLink::Unknown,
        };
        out.entry((repo, oid)).or_default().push((target, pr));
    }
    Ok(out)
}

/// The statement of `all_reverts`. Newest landing first; then the chain
/// commits no event landed. `CROSS JOIN`: start from the targets. A cache
/// with no squash of reverts has no row there, and SQLite keeps no
/// statistics of an empty table: it then started from every stored event,
/// 58 ms at 108,000 events in each landed read, for nothing (#1017).
pub(super) const ALL_REVERTS_SQL: &str =
    "SELECT r.repo_db_id, r.reverts_oid, r.oid, m.seq, r.pr_state, r.pr_number,
       e.occurred_at_ms AS at
FROM landed_commits r INDEXED BY landed_reverts
CROSS JOIN events e ON e.event_key = r.event_key
LEFT JOIN main_chain m ON m.repo_db_id = r.repo_db_id AND m.oid = r.oid
WHERE r.reverts_oid IS NOT NULL
UNION ALL
SELECT m.repo_db_id, m.reverts_oid, m.oid, m.seq, NULL, NULL, NULL
FROM main_chain m INDEXED BY main_chain_reverts
WHERE m.reverts_oid IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM landed_commits c
                  WHERE c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                    AND c.reverts_oid IS NOT NULL)
-- #831: each commit of a squash of several reverts.
UNION ALL
SELECT r.repo_db_id, t.target_oid, r.oid, m.seq, r.pr_state, r.pr_number,
       e.occurred_at_ms
FROM landed_revert_targets t
CROSS JOIN landed_commits r ON r.repo_db_id = t.repo_db_id AND r.oid = t.oid
CROSS JOIN events e ON e.event_key = r.event_key
LEFT JOIN main_chain m ON m.repo_db_id = r.repo_db_id AND m.oid = r.oid
UNION ALL
SELECT m.repo_db_id, t.target_oid, m.oid, m.seq, NULL, NULL, NULL
FROM chain_revert_targets t
CROSS JOIN main_chain m ON m.repo_db_id = t.repo_db_id AND m.oid = t.oid
WHERE NOT EXISTS (SELECT 1 FROM landed_revert_targets c
                  WHERE c.repo_db_id = t.repo_db_id AND c.oid = t.oid)
ORDER BY at DESC NULLS LAST, 4 DESC, 3";

/// Each repo's reverts (#662): every stored landing and chain commit that
/// reverts a commit, and the chain commits whose message was not read. The
/// one read of both for `RepoReverts::state`. Each part comes from a
/// partial index that holds only those rows (rule 90), or from a table of
/// its own (the commits of a squash of several reverts, rule 97): a few
/// for each repo, so one read takes them all.
pub(super) fn all_reverts(conn: &Connection) -> Result<crate::landed::AllReverts> {
    use crate::landed::{PrLink, Reverts};
    let mut out = crate::landed::AllReverts::default();
    type Row = (
        i64,
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<i64>,
    );
    // Newest landing first; then the chain commits no event landed. A
    // landing on the chain has its chain row's number.
    let rows: Vec<Row> = conn
        .prepare_cached(ALL_REVERTS_SQL)
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read the reverts", e))?;
    let mut by: Vec<(i64, String, String)> = Vec::with_capacity(rows.len());
    for (repo, target, oid, seq, state, number, at) in rows {
        let pr = match (state.as_deref(), number) {
            (Some("pr"), Some(n)) => PrLink::Pr(positive(n, "PR number")?),
            (Some("none"), _) => PrLink::None,
            _ => PrLink::Unknown,
        };
        let of = &mut out.repos.entry(repo).or_default().of;
        let r = of.entry(target.clone()).or_insert_with(|| Reverts {
            undone: false,
            first: None,
            landed_ms: at,
            off: false,
            by: (oid.clone(), pr),
        });
        r.landed_ms = r.landed_ms.zip(at).map(|(a, b)| a.min(b));
        match seq {
            Some(s) => r.first = Some(r.first.map_or(s, |f| f.min(s))),
            None => r.off = true,
        }
        by.push((repo, target, oid));
    }
    for (repo, target, oid) in by {
        if let Some(of) = out.repos.get_mut(&repo).map(|r| &mut r.of)
            && of.contains_key(&oid)
            && let Some(r) = of.get_mut(&target)
        {
            r.undone = true;
        }
    }
    let gaps: Vec<(i64, i64)> = conn
        .prepare_cached(
            "SELECT repo_db_id, seq FROM main_chain INDEXED BY main_chain_unread
             WHERE reverts_known <> 1 ORDER BY repo_db_id, seq",
        )
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| Error::cache("read the chain's unread commits", e))?;
    for (repo, seq) in gaps {
        out.repos.entry(repo).or_default().gaps.push(seq);
    }
    let unread: Vec<(i64, i64)> = conn
        .prepare_cached(REVERTS_UNREAD_SQL)
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| Error::cache("read the unread revert links", e))?;
    for (repo, at) in unread {
        out.repos.entry(repo).or_default().landing_unread_ms = Some(at);
    }
    let on_chain: Vec<(i64, String)> = conn
        .prepare_cached(
            "SELECT t.repo_db_id, t.commit_oid FROM release_tags t
             WHERE EXISTS (SELECT 1 FROM main_chain m
                           WHERE m.repo_db_id = t.repo_db_id AND m.oid = t.commit_oid)",
        )
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| Error::cache("read the releases on the chain", e))?;
    for (repo, oid) in on_chain {
        // Only a repo with a revert asks.
        if let Some(r) = out.repos.get_mut(&repo) {
            r.chain_tags.insert(oid);
        }
    }
    Ok(out)
}

/// A repo's releases, its release state, and its stable releases when
/// the list holds a prerelease (#904).
type RepoTags = (
    Vec<crate::landed::StoredTag>,
    crate::landed::TagState,
    Option<Vec<crate::landed::StoredTag>>,
);

/// What `landed_rows` reads beyond its rows, per repo or per commit,
/// kept for one read transaction (NEX-378). A feed read calls
/// `landed_rows` for the window and again for each branch, and each
/// call read every run of a repo with a red row again. One transaction
/// sees one state, so a fact read once holds for every call in it.
/// Never keep it past the transaction.
#[derive(Default)]
pub(super) struct RowFacts<'a> {
    /// The chain's runs of the repos in scope, when the read took them
    /// once for the red streaks and Health.
    chain: Option<&'a ChainRuns>,
    results: std::collections::HashMap<i64, Results>,
    rollups: std::collections::HashMap<i64, RollupResults>,
    /// Each repo's releases, its release state and its stable releases
    /// when the list holds a prerelease (`landed::stable_tags`, #904).
    releases: std::collections::HashMap<i64, RepoTags>,
    /// What reverts each repo's commits (#662).
    reverts: Option<std::rc::Rc<crate::landed::AllReverts>>,
    /// Each repo's newest rewrite of its default branch (#902).
    rewrites: Option<std::rc::Rc<std::collections::HashMap<i64, i64>>>,
    /// The commits each squash of several reverts reverts (#831).
    several: Option<std::rc::Rc<SeveralReverted>>,
    /// Each commit's red streaks, by repo and commit.
    red: std::collections::HashMap<(i64, String), Vec<crate::landed::RedWorkflow>>,
}

impl<'a> RowFacts<'a> {
    fn new(chain: Option<&'a ChainRuns>) -> Self {
        Self {
            chain,
            ..Default::default()
        }
    }

    /// One repo's workflow results: from the chain's runs when the read
    /// took them, else from the cache.
    fn results(&mut self, conn: &Connection, repo: i64) -> Result<&Results> {
        Ok(match self.results.entry(repo) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let results = match self.chain.and_then(|c| c.of(repo)) {
                    Some(runs) => results_of(runs),
                    None => workflow_results(conn, repo)?,
                };
                e.insert(results)
            }
        })
    }

    /// What reverts each repo's commits (#662).
    fn reverts(&mut self, conn: &Connection) -> Result<std::rc::Rc<crate::landed::AllReverts>> {
        Ok(match &self.reverts {
            Some(r) => r.clone(),
            None => self
                .reverts
                .insert(std::rc::Rc::new(all_reverts(conn)?))
                .clone(),
        })
    }

    /// Each repo's newest rewrite of its default branch (#902).
    fn rewrites(
        &mut self,
        conn: &Connection,
    ) -> Result<std::rc::Rc<std::collections::HashMap<i64, i64>>> {
        Ok(match &self.rewrites {
            Some(r) => r.clone(),
            None => self
                .rewrites
                .insert(std::rc::Rc::new(rewrites(conn)?))
                .clone(),
        })
    }

    /// `several_reverted`, read once for the transaction (#897: a
    /// Following read asks once per merged PR).
    fn several(&mut self, conn: &Connection) -> Result<std::rc::Rc<SeveralReverted>> {
        Ok(match &self.several {
            Some(s) => s.clone(),
            None => self
                .several
                .insert(std::rc::Rc::new(several_reverted(conn)?))
                .clone(),
        })
    }

    /// The branch before the landing of the chain commit `at` (#670).
    fn main_before(&mut self, conn: &Connection, repo: i64, at: i64) -> Result<MainBefore> {
        let e = |e| Error::cache("read main before a landing", e);
        let here: Option<(String, i64)> = conn
            .prepare_cached(
                "SELECT c.event_key, e.occurred_at_ms FROM main_chain m
                 JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                 JOIN events e ON e.event_key = c.event_key
                 WHERE m.repo_db_id = ?1 AND m.seq = ?2",
            )
            .and_then(|mut s| {
                s.query_row(params![repo, at], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
            })
            .map_err(e)?;
        let Some((event, landed_ms)) = here else {
            // Its landing is not stored: what came before it is not known.
            return Ok(MainBefore {
                last: None,
                red: true,
            });
        };
        let last: Option<i64> = conn
            .prepare_cached(
                "SELECT m.seq FROM main_chain m
                 LEFT JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                 WHERE m.repo_db_id = ?1 AND m.seq < ?2 AND c.event_key IS NOT ?3
                 ORDER BY m.seq DESC LIMIT 1",
            )
            .and_then(|mut s| {
                s.query_row(params![repo, at, event], |r| r.get(0))
                    .optional()
            })
            .map_err(e)?;
        let Some(last) = last else {
            return Ok(MainBefore {
                last: None,
                red: false,
            });
        };
        // A workflow whose newest result then was red, also one that this
        // landing did not run. One with no run for a week is stale (#907).
        let since = landed_ms - crate::landed::STALE_AFTER_MS;
        let workflow = (self.results(conn, repo)?.values()).any(|runs| {
            let newest = runs.range(..=last).next_back();
            newest.is_some_and(|(_, r)| !r.green && r.created_at_ms >= since)
        });
        if workflow {
            return Ok(MainBefore {
                last: Some(last),
                red: true,
            });
        }
        // The newest settled rollup then. One that failed counts as red,
        // also when its checks were not read, but for one whose checks
        // were only cancelled (#900), by name or by GitHub's counts (rule
        // 120).
        let rollup: Option<(i64, String, bool)> = conn
            .prepare_cached(
                "SELECT m.seq, c.rollup_state, c.rollup_counted IS 'cancelled'
                 FROM main_chain m
                 JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                 WHERE m.repo_db_id = ?1 AND m.seq <= ?2 AND c.rollup_read_ms IS NOT NULL
                   AND c.rollup_state IN ('SUCCESS', 'FAILURE', 'ERROR')
                 ORDER BY m.seq DESC LIMIT 1",
            )
            .and_then(|mut s| {
                s.query_row(params![repo, last], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()
            })
            .map_err(e)?;
        let red = match rollup {
            Some((seq, state, cancelled)) if state != "SUCCESS" && !cancelled => {
                let known = self.rollups(conn, repo)?.on_chain.get(&seq);
                known
                    .and_then(|s| s.names.as_ref())
                    .is_none_or(|n| !n.failed.is_empty())
            }
            _ => false,
        };
        Ok(MainBefore {
            last: Some(last),
            red,
        })
    }

    /// One repo's settled rollups on its chain.
    fn rollups(&mut self, conn: &Connection, repo: i64) -> Result<&RollupResults> {
        Ok(match self.rollups.entry(repo) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(RollupResults::read(conn, repo)?)
            }
        })
    }
}

/// A run's status, conclusion or workflow name: the host's common words are
/// not stored again for each run.
pub(super) type Word = std::borrow::Cow<'static, str>;

fn word(text: &str) -> Word {
    for known in [
        "completed",
        "success",
        "failure",
        "skipped",
        "cancelled",
        "neutral",
        "in_progress",
        "queued",
        "timed_out",
        "startup_failure",
        "action_required",
        // A landing's PR link.
        "pr",
        "none",
        "unknown",
    ] {
        if text == known {
            return Word::Borrowed(known);
        }
    }
    Word::Owned(text.to_owned())
}

/// One run on a commit (NEX-378), as the red streaks, Health and the
/// window's Actions times read it.
#[derive(Debug, Clone)]
pub(super) struct ChainRun {
    pub(super) seq: i64,
    pub(super) workflow_id: u64,
    pub(super) name: std::rc::Rc<str>,
    pub(super) queue: bool,
    pub(super) status: Word,
    pub(super) conclusion: Option<Word>,
    pub(super) created_at_ms: i64,
    pub(super) updated_at_ms: Option<i64>,
    pub(super) run_id: u64,
    pub(super) attempt: u32,
    /// gic saw an earlier attempt of it fail.
    pub(super) failed_attempt: bool,
}

impl crate::landed::Ran for ChainRun {
    fn workflow_id(&self) -> u64 {
        self.workflow_id
    }
    fn order(&self) -> (i64, u64, u32) {
        (self.created_at_ms, self.run_id, self.attempt)
    }
    fn queue(&self) -> bool {
        self.queue
    }
    fn status(&self) -> &str {
        &self.status
    }
    fn conclusion(&self) -> Option<&str> {
        self.conclusion.as_deref()
    }
    // A window shows no wait.
    fn started_at_ms(&self) -> Option<i64> {
        None
    }
    fn updated_at_ms(&self) -> Option<i64> {
        self.updated_at_ms
    }
}

/// The columns of `workflow_runs w` that `ChainRun` holds, and whether the
/// run was cancelled before a job started (NEX-335): no result, but the
/// Actions time counts it (#663).
const CHAIN_RUN: &str = "w.workflow_id, w.name, w.event = 'merge_group', w.status, w.conclusion,
                        w.created_at_ms, w.updated_at_ms, w.run_id, w.attempt,
                        w.failed_attempt IS NOT NULL,
                        w.conclusion IS 'cancelled' AND w.jobs IS 0";

/// Each workflow's name, held once while its runs agree on it.
#[derive(Default)]
struct Names(std::collections::HashMap<i64, std::rc::Rc<str>>);

impl Names {
    fn of(&mut self, workflow: i64, name: &str) -> std::rc::Rc<str> {
        match self.0.entry(workflow) {
            std::collections::hash_map::Entry::Occupied(e) if **e.get() == *name => e.get().clone(),
            e => {
                let name: std::rc::Rc<str> = name.into();
                e.insert_entry(name.clone());
                name
            }
        }
    }
}

/// A run from `CHAIN_RUN`, whose columns start at `at`.
fn chain_run(
    r: &rusqlite::Row<'_>,
    seq: i64,
    at: usize,
    names: &mut Names,
) -> rusqlite::Result<(ChainRun, bool)> {
    let text = |i: usize| -> rusqlite::Result<&str> { Ok(r.get_ref(at + i)?.as_str()?) };
    let workflow: i64 = r.get(at)?;
    let run = ChainRun {
        seq,
        workflow_id: workflow as u64,
        name: names.of(workflow, text(1)?),
        queue: r.get(at + 2)?,
        status: word(text(3)?),
        conclusion: r.get_ref(at + 4)?.as_str_or_null()?.map(word),
        created_at_ms: r.get(at + 5)?,
        updated_at_ms: r.get(at + 6)?,
        run_id: r.get::<_, i64>(at + 7)? as u64,
        attempt: r.get::<_, i64>(at + 8)? as u32,
        failed_attempt: r.get(at + 9)?,
    };
    Ok((run, r.get(at + 10)?))
}

/// Every run on a stored chain commit of some repos, read once per feed
/// read for the red streaks, Health (NEX-378) and the window's Actions
/// times (#704). The first two read every run of the chain: a streak can
/// start before the window and before `REACH`. Runs on commits off the
/// chain (a merge queue's) are left out.
pub(super) struct ChainRuns {
    /// By repo, in the order of `runs_by_commit`. A run cancelled before
    /// any job is no run (NEX-335).
    pub(super) runs: Runs,
    /// Those.
    pub(super) cut: Runs,
}

pub(super) type Runs = std::collections::HashMap<i64, Vec<ChainRun>>;

impl ChainRuns {
    fn read(tx: &Connection, repos: &[u64]) -> Result<Self> {
        let ids = serde_json::to_string(repos).map_err(|e| Error::Internal(e.to_string()))?;
        let mut runs: Runs = repos
            .iter()
            .map(|id| Ok((to_i64(*id, "repo ID")?, Vec::new())))
            .collect::<Result<_>>()?;
        let mut cut: Runs = Default::default();
        // From the chain, not from every run: a third of the lookups on
        // the busy cache, and none for a merge queue's runs. CROSS JOIN
        // keeps the order of `runs_by_commit` (repo, commit, run): a
        // workflow's newest name is the first of its newest runs
        // (`window_health`).
        let mut stmt = tx
            .prepare_cached(&format!(
                "SELECT w.repo_db_id, m.seq, {CHAIN_RUN}
                 FROM json_each(?1) j
                 CROSS JOIN main_chain m ON m.repo_db_id = j.value
                 CROSS JOIN workflow_runs w ON w.repo_db_id = m.repo_db_id AND w.head_sha = m.oid"
            ))
            .map_err(|e| Error::cache("prepare chain runs", e))?;
        let mut names = Names::default();
        let found = stmt
            .query_map([&ids], |r| {
                Ok((r.get::<_, i64>(0)?, chain_run(r, r.get(1)?, 2, &mut names)?))
            })
            .map_err(|e| Error::cache("read chain runs", e))?;
        for row in found {
            let (repo, (run, is_cut)) = row.map_err(|e| Error::cache("read chain run", e))?;
            positive(run.workflow_id as i64, "workflow ID")?;
            let runs = if is_cut { &mut cut } else { &mut runs };
            runs.entry(repo).or_default().push(run);
        }
        Ok(Self { runs, cut })
    }

    /// The runs of `repo`; `None`: the read did not cover it.
    fn of(&self, repo: i64) -> Option<&[ChainRun]> {
        self.runs.get(&repo).map(Vec::as_slice)
    }

    /// The runs of `repo` by place on its chain, and those cut.
    fn by_seq<'a>(&'a self, repo: i64) -> (BySeq<'a>, BySeq<'a>) {
        let of = |runs: &'a Runs| BySeq::new(runs.get(&repo).map_or(&[], Vec::as_slice));
        (of(&self.runs), of(&self.cut))
    }
}

/// Runs in the order of their places.
struct BySeq<'a>(Vec<&'a ChainRun>);

impl<'a> BySeq<'a> {
    fn new(runs: &'a [ChainRun]) -> Self {
        let mut runs: Vec<&ChainRun> = runs.iter().collect();
        runs.sort_by_key(|r| r.seq);
        Self(runs)
    }

    fn at(&self, seq: i64) -> &[&'a ChainRun] {
        let from = self.0.partition_point(|r| r.seq < seq);
        let to = from + self.0[from..].partition_point(|r| r.seq == seq);
        &self.0[from..to]
    }
}

/// The runs of the feed's landings that are not on the stored chain, by
/// their place in the read.
#[derive(Default)]
pub(super) struct OffChain {
    pub(super) place: std::collections::HashMap<(i64, String), i64>,
    pub(super) runs: Vec<ChainRun>,
    pub(super) cut: Vec<ChainRun>,
}

impl OffChain {
    fn read(tx: &Connection, reach: &Reach) -> Result<Self> {
        // The window's landings off the chain, and the tips of the pushes
        // they came inside: a tip can be outside the window and decide a
        // commit's CI (review of #800).
        let mut commits: Vec<(i64, &str)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (repo, r) in &reach.repos {
            let mut by_row: Option<std::collections::HashMap<i64, &Reached>> = None;
            for l in r.in_base() {
                let tip = l.tip.and_then(|t| {
                    let rows = by_row.get_or_insert_with(|| {
                        (r.landings.iter().chain(&r.older))
                            .map(|l| (l.rowid, l))
                            .collect()
                    });
                    rows.get(&t).copied()
                });
                for l in std::iter::once(l).chain(tip) {
                    if l.seq.is_none() && seen.insert((*repo, &*l.oid)) {
                        commits.push((*repo, &*l.oid));
                    }
                }
            }
        }
        if commits.is_empty() {
            return Ok(Self::default());
        }
        let json = serde_json::to_string(&commits).map_err(|e| Error::Internal(e.to_string()))?;
        let mut stmt = tx
            .prepare_cached(&format!(
                "SELECT j.key, {CHAIN_RUN}
                 FROM json_each(?1) j
                 CROSS JOIN workflow_runs w
                   ON w.repo_db_id = j.value ->> 0 AND w.head_sha = j.value ->> 1"
            ))
            .map_err(|e| Error::cache("prepare runs off the chain", e))?;
        let mut names = Names::default();
        let found = stmt
            .query_map([&json], |r| chain_run(r, r.get(0)?, 1, &mut names))
            .map_err(|e| Error::cache("read runs off the chain", e))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| Error::cache("read run off the chain", e))?;
        let (cut, runs): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, cut)| *cut);
        let of = |runs: Vec<(ChainRun, bool)>| runs.into_iter().map(|(r, _)| r).collect();
        let place = (commits.into_iter().zip(0..))
            .map(|((repo, oid), at)| ((repo, oid.to_owned()), at))
            .collect();
        Ok(Self {
            place,
            runs: of(runs),
            cut: of(cut),
        })
    }
}

/// The runs of one repo's landings, on the chain and off it, and those cut.
struct LandingRunsOf<'a> {
    repo: i64,
    on: (BySeq<'a>, BySeq<'a>),
    off: &'a (BySeq<'a>, BySeq<'a>),
    place: &'a OffChain,
}

impl<'a> LandingRunsOf<'a> {
    fn of(&self, l: &Reached) -> (&[&'a ChainRun], &[&'a ChainRun]) {
        let ((runs, cut), at) = match l.seq {
            Some(seq) => (&self.on, seq),
            None => {
                let key = (self.repo, l.oid.clone());
                (self.off, self.place.place.get(&key).copied().unwrap_or(-1))
            }
        };
        (runs.at(at), cut.at(at))
    }
}

/// What the feed counts of its window.
#[derive(Debug, Default, PartialEq, Eq)]
struct WindowCounts {
    /// By hour: landed commits, and those whose CI failed.
    by_hour: Vec<(i64, i64, i64)>,
    /// Mapped after their repo's mark.
    new: i64,
    /// Those the people hide.
    outside: i64,
}

/// `landed_counts_sql` from what the feed read (#704), with the rows' own
/// rule of a failure (`landed::failed`).
fn window_counts(
    reach: &Reach,
    chain: &ChainRuns,
    off: &OffChain,
    marks: &std::collections::BTreeMap<u64, i64>,
) -> Result<WindowCounts> {
    use crate::landed::{HOUR_MS, Rollup, takes_tip};
    let off_runs = (BySeq::new(&off.runs), BySeq::new(&off.cut));
    let mut out = WindowCounts::default();
    let mut by_hour: std::collections::BTreeMap<i64, (i64, i64)> = Default::default();
    for (repo, r) in &reach.repos {
        let mark = marks.get(&positive(*repo, "repo ID")?);
        let of = LandingRunsOf {
            repo: *repo,
            on: chain.by_seq(*repo),
            off: &off_runs,
            place: off,
        };
        let tips: std::collections::HashMap<i64, &Reached> =
            match r.in_base().any(|l| l.tip.is_some()) {
                true => (r.landings.iter().chain(&r.older))
                    .filter(|l| l.position == 0)
                    .map(|l| (l.rowid, l))
                    .collect(),
                false => Default::default(),
            };
        for l in r.in_base() {
            match l.shown {
                Some(true) => {}
                Some(false) => {
                    out.outside += 1;
                    continue;
                }
                None => continue,
            }
            let rollup = |l: &Reached| Rollup::of(l.rollup_read, l.rollup_state.as_deref());
            // NEX-335: a commit inside a push takes its tip's CI.
            let (own, tip) = (of.of(l).0, l.tip.and_then(|t| tips.get(&t).copied()));
            let on_tip = tip.filter(|t| {
                takes_tip(
                    !own.is_empty(),
                    rollup(l),
                    !of.of(t).0.is_empty(),
                    rollup(t),
                )
            });
            let of_ci = on_tip.unwrap_or(l);
            let failed = crate::landed::failed(of.of(of_ci).0, rollup(of_ci), |runs| {
                Ok(crate::landed::Checks::of(
                    stored_list(of_ci.rollup_failed.as_deref())?.as_deref(),
                    stored_list(of_ci.rollup_failed_push.as_deref())?.as_deref(),
                    runs,
                    of_ci.rollup_counted,
                ))
            })?;
            let hour = by_hour.entry(l.at_ms / HOUR_MS).or_default();
            hour.0 += 1;
            hour.1 += i64::from(failed);
            out.new += i64::from(mark.is_some_and(|m| l.mapped_seq > *m));
        }
    }
    out.by_hour = by_hour.into_iter().map(|(h, (n, f))| (h, n, f)).collect();
    Ok(out)
}

/// `workflow_results` from the chain's runs (NEX-378): the newest
/// finished run of each workflow on each commit, by creation, run and
/// attempt. `red_streaks_from_one_read_equal_the_repo_reads` holds the
/// two equal.
fn results_of(runs: &[ChainRun]) -> Results {
    use crate::landed::Ran;
    let mut newest: Vec<&ChainRun> = runs
        .iter()
        .filter(|r| {
            r.status == "completed"
                && matches!(
                    r.conclusion.as_deref(),
                    Some("success" | "neutral" | "failure" | "timed_out" | "startup_failure")
                )
        })
        .collect();
    // The newest of each workflow and commit first.
    newest.sort_unstable_by(|a, b| {
        (a.workflow_id, a.seq)
            .cmp(&(b.workflow_id, b.seq))
            .then(b.order().cmp(&a.order()))
    });
    newest.dedup_by_key(|r| (r.workflow_id, r.seq));
    newest
        .chunk_by(|a, b| a.workflow_id == b.workflow_id)
        .map(|runs| {
            let of = |r: &&ChainRun| {
                let green = matches!(r.conclusion.as_deref(), Some("success" | "neutral"));
                let finished = crate::landed::Finished {
                    green,
                    // NEX-335: green only after a failed attempt.
                    retried: green && r.failed_attempt,
                    created_at_ms: r.created_at_ms,
                };
                (r.seq, finished)
            };
            (runs[0].workflow_id, runs.iter().map(of).collect())
        })
        .collect()
}

/// Stored failed checks (NEX-333), as a JSON array; `None`: not read.
fn stored_list(json: Option<&str>) -> Result<Option<Vec<crate::landed::RollupCheck>>> {
    json.map(|json| serde_json::from_str(json).map_err(|_| corrupt("failed checks", json)))
        .transpose()
}

/// The checks a rollup passed (#905), from its stored list. `None`: not
/// read.
fn passed_list(json: Option<&str>) -> Result<Option<Vec<crate::landed::PassedCheck>>> {
    json.map(|json| serde_json::from_str(json).map_err(|_| corrupt("passed checks", json)))
        .transpose()
}

/// A failing rollup's checks known to have failed (#900), with what a
/// later rollup must name as passed to clear each (#905), from its
/// stored lists. `None` when a list is stored before #900, as for
/// `failed_names`.
fn failed_groups(
    others: Option<&str>,
    push: Option<&str>,
) -> Result<Option<Vec<crate::landed::FailedGroup>>> {
    let others = stored_list(others)?.unwrap_or_default();
    let push = stored_list(push)?.unwrap_or_default();
    if others.iter().chain(&push).any(|c| !c.known()) {
        return Ok(None);
    }
    Ok(Some(crate::landed::FailedGroup::of(&others, &push)))
}

/// The names of a failing rollup's checks that were only cancelled
/// (#900), from its stored lists. `None` when a list is stored before
/// #900.
fn cancelled_names(others: Option<&str>, push: Option<&str>) -> Result<Option<Vec<String>>> {
    let all: Vec<crate::landed::RollupCheck> = (stored_list(others)?.into_iter().flatten())
        .chain(stored_list(push)?.into_iter().flatten())
        .collect();
    if all.iter().any(|c| !c.known()) {
        return Ok(None);
    }
    Ok(Some(
        all.into_iter()
            .filter(|c| c.failed == 0 && c.cancelled.is_some_and(|n| n > 0))
            .map(|c| c.name)
            .collect(),
    ))
}

/// The names of a failing rollup's checks known to have failed (#900),
/// from its stored lists. `None` when a list is stored before #900: a
/// name in it may only have been cancelled, which is no failure
/// (founder, 2026-11-30 (#900)).
fn failed_names(others: Option<&str>, push: Option<&str>) -> Result<Option<Vec<String>>> {
    let all: Vec<crate::landed::RollupCheck> = (stored_list(others)?.into_iter().flatten())
        .chain(stored_list(push)?.into_iter().flatten())
        .collect();
    if all.iter().any(|c| !c.known()) {
        return Ok(None);
    }
    Ok(Some(
        all.into_iter()
            .filter(|c| c.failed > 0)
            .map(|c| c.name)
            .collect(),
    ))
}

/// One repo's settled rollups on its chain (NEX-356), by chain number:
/// when the commit landed, for a failure the checks that failed and
/// those only cancelled (`None`: a pass), and the checks it passed
/// (#905; `None`: not read).
struct RollupResults {
    on_chain: std::collections::BTreeMap<i64, Settled>,
}

/// One settled rollup on the chain, for `RollupResults`.
struct Settled {
    landed_ms: i64,
    /// `None`: a pass.
    names: Option<FailedNames>,
    /// The checks outside the push runs it passed (#905); `None`: not
    /// read.
    passed: Option<Vec<crate::landed::PassedCheck>>,
}

/// A failed rollup's checks, as stored (#900): those that failed, and
/// those only cancelled, which is no result.
struct FailedNames {
    failed: Vec<crate::landed::FailedGroup>,
    cancelled: Vec<String>,
}

/// What the stored rollups say of one check (NEX-356, #905).
struct CheckResults {
    /// Its results by chain number, as `workflow_results` gives a
    /// workflow's.
    results: std::collections::BTreeMap<i64, crate::landed::Finished>,
    /// The landing of the oldest rollup read: from there on the stored
    /// rollups are known.
    from_ms: Option<i64>,
    /// The landings whose read rollup does not name it, as failed or as
    /// cancelled, after `at`: it passed there or did not run.
    not_named: std::collections::BTreeSet<i64>,
    /// The landings before `at` whose rollup names it as passed, with each
    /// of its checks that failed at `at` (`FailedGroup::passed_in`).
    named: std::collections::BTreeSet<i64>,
}

impl RollupResults {
    /// Each read rollup that passed, and each that failed with its checks
    /// read (#900: in the format with `cancelled`). Any other commit is
    /// no result for a check: not read, running, no checks, or checks not
    /// read.
    fn read(conn: &Connection, repo: i64) -> Result<Self> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT m.seq, e.occurred_at_ms, c.rollup_state, c.rollup_failed,
                        c.rollup_failed_push, c.rollup_passed
                 FROM main_chain m
                 JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                 JOIN events e ON e.event_key = c.event_key
                 WHERE m.repo_db_id = ?1 AND c.rollup_read_ms IS NOT NULL
                   AND (c.rollup_state = 'SUCCESS'
                        OR (c.rollup_state IN ('FAILURE', 'ERROR')
                            AND c.rollup_failed IS NOT NULL))",
            )
            .map_err(|e| Error::cache("prepare rollup results", e))?;
        let rows = stmt
            .query_map([repo], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|e| Error::cache("read rollup results", e))?;
        let mut on_chain = std::collections::BTreeMap::new();
        for row in rows {
            let (seq, at, state, failed, push, passed) =
                row.map_err(|e| Error::cache("read rollup result", e))?;
            let names = if state == "SUCCESS" {
                None
            } else {
                // #900: a list stored before #900 gives no result.
                let (Some(failed), Some(cancelled)) = (
                    failed_groups(failed.as_deref(), push.as_deref())?,
                    cancelled_names(failed.as_deref(), push.as_deref())?,
                ) else {
                    continue;
                };
                Some(FailedNames { failed, cancelled })
            };
            on_chain.insert(
                seq,
                Settled {
                    landed_ms: at,
                    names,
                    passed: passed_list(passed.as_deref())?,
                },
            );
        }
        Ok(Self { on_chain })
    }

    /// The results of the check `name` around its red result at `at`.
    /// A rollup that passed passes every check before `at`, as NEX-356
    /// decided. After `at` it is no pass: the check passed or did not run
    /// there, which is not known (#905, review of the #905/#907 plan),
    /// unless its passed checks were read and clear the red before it
    /// (`FailedGroup::passed_in`): then it ran there and passed (#905).
    /// Before its first red, its group named as passed is a pass. A check
    /// named only as cancelled has no result there (#900).
    fn of(&self, name: &str, at: i64) -> CheckResults {
        let mut results = std::collections::BTreeMap::new();
        let mut not_named = std::collections::BTreeSet::new();
        // The newest red of it so far, oldest first.
        let mut red: Option<&crate::landed::FailedGroup> = None;
        for (
            seq,
            Settled {
                landed_ms,
                names,
                passed,
            },
        ) in &self.on_chain
        {
            let failed = names
                .as_ref()
                .and_then(|n| n.failed.iter().find(|f| f.name == name));
            let clears = |p: &[crate::landed::PassedCheck]| match red {
                Some(r) => r.passed_in(p),
                None => p.iter().any(|p| p.name == name),
            };
            let green = match names {
                None if *seq <= at => true,
                Some(_) if failed.is_some() => {
                    red = failed;
                    false
                }
                Some(n) if n.cancelled.iter().any(|c| c == name) => continue,
                _ if passed.as_deref().is_some_and(clears) => true,
                _ => {
                    if *seq > at {
                        not_named.insert(*seq);
                    }
                    continue;
                }
            };
            results.insert(
                *seq,
                crate::landed::Finished {
                    green,
                    retried: false,
                    created_at_ms: *landed_ms,
                },
            );
        }
        let here = (self.on_chain.get(&at))
            .and_then(|s| s.names.as_ref())
            .and_then(|n| n.failed.iter().find(|f| f.name == name));
        let named = (self.on_chain.range(..at))
            .filter(|(_, s)| {
                (here.zip(s.passed.as_deref())).is_some_and(|(red, p)| red.passed_in(p))
            })
            .map(|(seq, _)| *seq)
            .collect();
        CheckResults {
            results,
            from_ms: self.on_chain.values().map(|s| s.landed_ms).min(),
            not_named,
            named,
        }
    }
}

/// The newest finished result of each workflow on each chain commit.
/// Cancelled, skipped and unfinished runs are no result. `results_of`
/// gives the same from `ChainRuns`.
fn workflow_results(conn: &Connection, repo: i64) -> Result<Results> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT w.workflow_id, m.seq, w.conclusion, w.created_at_ms,
                    w.failed_attempt IS NOT NULL
             FROM workflow_runs w
             JOIN main_chain m ON m.repo_db_id = w.repo_db_id AND m.oid = w.head_sha
             WHERE w.repo_db_id = ?1 AND w.status = 'completed'
               AND w.conclusion IN ('success', 'neutral', 'failure', 'timed_out', 'startup_failure')
             ORDER BY w.created_at_ms, w.run_id, w.attempt",
        )
        .map_err(|e| Error::cache("prepare workflow results", e))?;
    let rows = stmt
        .query_map([repo], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .map_err(|e| Error::cache("read workflow results", e))?;
    let mut out = Results::new();
    for row in rows {
        let (workflow, seq, conclusion, created_at_ms, retried) =
            row.map_err(|e| Error::cache("read workflow result", e))?;
        let green = matches!(conclusion.as_str(), "success" | "neutral");
        // Newest last: a later run of the same commit replaces an earlier one.
        out.entry(workflow as u64).or_default().insert(
            seq,
            crate::landed::Finished {
                green,
                // NEX-335: green only after a failed attempt.
                retried: green && retried,
                created_at_ms,
            },
        );
    }
    Ok(out)
}

/// Where a red result's newer landings come from (#905, #907).
enum After<'a> {
    /// An Actions workflow, by its ID: the runs lists.
    Runs(u64),
    /// Another check: the stored rollups, with the landings whose read
    /// rollup does not name it (`CheckResults::not_named`), and those
    /// before it whose rollup names it as passed (`CheckResults::named`).
    Rollups {
        not_named: &'a std::collections::BTreeSet<i64>,
        named: &'a std::collections::BTreeSet<i64>,
    },
}

/// What the stored facts say of the branch before one landing (#670).
struct MainBefore {
    /// The chain number of the newest commit that is not of this landing:
    /// not of its event, its push or its group of the merge queue. `None`:
    /// none is stored.
    last: Option<i64>,
    /// A workflow or check of the branch was red then, or whether one was
    /// is not known: what is red here did not turn a green main red.
    red: bool,
}

/// A red workflow at chain number `at`: its streak, and the commits
/// between the last green run and the first red one (NEX-68).
#[allow(clippy::too_many_arguments)]
fn red_workflow(
    conn: &Connection,
    repo: i64,
    name: &str,
    runs: &std::collections::BTreeMap<i64, crate::landed::Finished>,
    at: i64,
    complete_ms: Option<i64>,
    after: After<'_>,
    before: &MainBefore,
) -> Result<crate::landed::RedWorkflow> {
    use crate::landed::{CHANGES_SHOWN, Change, PrLink, RedWorkflow, streak};
    // Without complete lists, nothing before this run is known.
    let s = streak(runs, at, complete_ms.unwrap_or(i64::MAX));
    let red_at_newest = s.green_again.is_none() && s.green_on_retry.is_none();
    // Main was green when this landing came (#670): no commit of another
    // landing after the last green one, and for another app's check, that
    // one's rollup names it as passed: a rollup that passed alone does not
    // say that the check ran (#905).
    let green_before = !before.red
        && s.last_green.is_some_and(|green| {
            before.last.is_none_or(|last| green >= last)
                && match after {
                    After::Runs(_) => true,
                    After::Rollups { named, .. } => named.contains(&green),
                }
        });
    // When a chain commit landed; `None`: its landing is not stored.
    let landed_at = |seq: i64| -> Result<Option<i64>> {
        conn.prepare_cached(
            "SELECT e.occurred_at_ms FROM main_chain m
             JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
             JOIN events e ON e.event_key = c.event_key
             WHERE m.repo_db_id = ?1 AND m.seq = ?2",
        )
        .and_then(|mut st| st.query_row(params![repo, seq], |r| r.get(0)).optional())
        .map_err(|e| Error::cache("read chain landing", e))
    };
    // #905, #907 (review of the #905/#907 plan): what newer landings say
    // after its newest result, when that is red.
    let (last_run, no_run_after, not_named_after) = match after {
        _ if !red_at_newest => (s.newest, None, None),
        After::Runs(workflow) => {
            // Its newest run on the chain of any end, also one that runs
            // or was cancelled: it still runs on push. A run cancelled
            // before any job is no run (NEX-335), as in Health.
            let last_run: i64 = conn
                .prepare_cached(
                    "SELECT max(m.seq) FROM workflow_runs w
                     JOIN main_chain m ON m.repo_db_id = w.repo_db_id AND m.oid = w.head_sha
                     WHERE w.repo_db_id = ?1 AND w.workflow_id = ?2 AND m.seq >= ?3
                       AND (w.conclusion IS NOT 'cancelled' OR w.jobs IS NOT 0)",
                )
                .and_then(|mut st| {
                    st.query_row(params![repo, workflow as i64, s.newest], |r| {
                        r.get::<_, Option<i64>>(0)
                    })
                })
                .map_err(|e| Error::cache("read the newest run of a workflow", e))?
                .unwrap_or(s.newest);
            // A newer landing that both runs lists cover has no run of it.
            let next: Option<String> = match complete_ms {
                None => None,
                Some(from) => conn
                    .prepare_cached(
                        "SELECT m.oid FROM main_chain m
                         JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                         JOIN events e ON e.event_key = c.event_key
                         WHERE m.repo_db_id = ?1 AND m.seq > ?2 AND e.occurred_at_ms >= ?3
                         ORDER BY m.seq LIMIT 1",
                    )
                    .and_then(|mut st| {
                        st.query_row(params![repo, last_run, from], |r| r.get(0))
                            .optional()
                    })
                    .map_err(|e| Error::cache("read landing after a red run", e))?,
            };
            (last_run, next, None)
        }
        After::Rollups { not_named, .. } => {
            let next = not_named.range(s.newest + 1..).next().copied();
            (
                s.newest,
                None,
                next.map(oid_at_seq(conn, repo)).transpose()?,
            )
        }
    };
    let last_run_ms = landed_at(last_run)?;
    // Cached statements: a feed read takes the streaks of many rows
    // (NEX-378).
    let oid_at = oid_at_seq(conn, repo);
    let (changes, changes_total) = match s.last_green {
        None => (Vec::new(), 0),
        Some(green) => {
            let total: i64 = conn
                .prepare_cached(
                    "SELECT count(*) FROM main_chain WHERE repo_db_id = ?1 AND seq > ?2 AND seq <= ?3",
                )
                .and_then(|mut st| {
                    st.query_row(params![repo, green, s.first_red], |r| r.get(0))
                })
                .map_err(|e| Error::cache("count red range", e))?;
            let mut stmt = conn
                .prepare_cached(
                    "SELECT m.oid, c.pr_state, c.pr_number FROM main_chain m
                     LEFT JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                     WHERE m.repo_db_id = ?1 AND m.seq > ?2 AND m.seq <= ?3
                     ORDER BY m.seq DESC LIMIT ?4",
                )
                .map_err(|e| Error::cache("prepare red range", e))?;
            let changes = stmt
                .query_map(
                    params![repo, green, s.first_red, CHANGES_SHOWN as i64],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                        ))
                    },
                )
                .map_err(|e| Error::cache("read red range", e))?
                .map(|row| {
                    let (oid, state, number) =
                        row.map_err(|e| Error::cache("read red range", e))?;
                    Ok(Change {
                        oid,
                        pr: match (state.as_deref(), number) {
                            (Some("pr"), Some(n)) => PrLink::Pr(positive(n, "PR number")?),
                            (Some("none"), _) => PrLink::None,
                            _ => PrLink::Unknown,
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            (changes, total.max(0) as u64)
        }
    };
    // When the streak's first red commit landed (NEX-162): known only
    // when a green run before it is stored.
    let first_red_at_ms = match s.last_green {
        None => None,
        Some(_) => landed_at(s.first_red)?,
    };
    Ok(RedWorkflow {
        first_red_at_ms,
        name: name.to_owned(),
        red_since: if s.first_red < at && s.last_green.is_some() {
            Some(oid_at(s.first_red)?)
        } else {
            None
        },
        last_green: s.last_green.map(&oid_at).transpose()?,
        green_before,
        runs_from_ms: complete_ms,
        changes,
        changes_total,
        green_again: s.green_again.map(&oid_at).transpose()?,
        green_on_retry: s.green_on_retry.map(&oid_at).transpose()?,
        // #905: a newer rollup that does not name it ends "still red".
        still_red: s.still_red && not_named_after.is_none(),
        last_run_ms,
        no_run_after,
        not_named_after,
    })
}

/// The commit at a chain number of one repo.
fn oid_at_seq(conn: &Connection, repo: i64) -> impl Fn(i64) -> Result<String> + '_ {
    move |seq| {
        conn.prepare_cached("SELECT oid FROM main_chain WHERE repo_db_id = ?1 AND seq = ?2")
            .and_then(|mut s| s.query_row(params![repo, seq], |r| r.get(0)))
            .map_err(|e| Error::cache("read chain commit", e))
    }
}

/// Where a repo's stored releases stand (NEX-65).
pub(super) fn tag_state(conn: &Connection, repo: i64) -> Result<crate::landed::TagState> {
    type Row = (
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<bool>,
        Option<crate::landed::BareTag>,
    );
    let (source, synced_ms, complete_from_ms, only, bare): Row = conn
        .query_row(
            "SELECT s.tags_source, s.tags_success_ms, s.tags_complete_from_ms,
                    s.tags_only_prereleases, s.bare_tag, s.bare_tag_ms, m.seq
             FROM landed_sync s
             LEFT JOIN main_chain m ON m.repo_db_id = s.repo_db_id AND m.oid = s.bare_tag_oid
             WHERE s.repo_db_id = ?1",
            [repo],
            |r| {
                let bare = match r.get::<_, Option<String>>(4)? {
                    Some(name) => Some(crate::landed::BareTag {
                        name,
                        at_ms: r.get(5)?,
                        seq: r.get(6)?,
                    }),
                    None => None,
                };
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, bare))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read release state", e))?
        .unwrap_or_default();
    let source = source
        .map(|s| crate::landed::TagSource::parse(&s).ok_or_else(|| corrupt("release source", &s)))
        .transpose()?;
    Ok(crate::landed::TagState {
        source,
        synced_ms,
        complete_from_ms,
        // Not read since #904: not known, so no claim.
        only_prereleases: only == Some(true),
        bare,
    })
}

pub(super) type RunLists = (crate::landed::RunList, crate::landed::RunList);

/// A repo's two stored runs lists, the push one first (#663).
fn run_lists(conn: &Connection, repo: i64) -> Result<RunLists> {
    use crate::landed::RunList;
    let list = |r: &rusqlite::Row<'_>, at: usize| -> rusqlite::Result<RunList> {
        Ok(RunList {
            start_ms: r.get(at)?,
            read_ms: r.get(at + 1)?,
        })
    };
    conn.prepare_cached(
        "SELECT coalesce(push_kept_ms, push_since_ms), push_read_ms,
                coalesce(queue_kept_ms, queue_since_ms), queue_read_ms
         FROM landed_sync WHERE repo_db_id = ?1",
    )
    .and_then(|mut s| {
        s.query_row([repo], |r| Ok((list(r, 0)?, list(r, 2)?)))
            .optional()
    })
    .map(Option::unwrap_or_default)
    .map_err(|e| Error::cache("read the runs lists", e))
}

/// A repo's stored releases, earliest first: by its primary key, as the
/// PR view reads it for a merged PR too (#669, `a_repos_releases_are_read_by_its_key`).
pub(super) const RELEASE_TAGS_SQL: &str =
    "SELECT name, commit_oid, at_ms, prerelease, moving, base_seq, latest, branch_point,
            line_known
         FROM release_tags WHERE repo_db_id = ?1 ORDER BY at_ms, name";

/// A repo's stored releases, earliest first (NEX-65).
pub(super) fn release_tags(conn: &Connection, repo: i64) -> Result<Vec<crate::landed::StoredTag>> {
    use crate::landed::{StoredTag, Tag};
    conn.prepare_cached(RELEASE_TAGS_SQL)
        .and_then(|mut s| {
            s.query_map([repo], |r| {
                let mut tag = Tag {
                    name: r.get(0)?,
                    commit_oid: r.get(1)?,
                    at_ms: r.get(2)?,
                    prerelease: r.get(3)?,
                    latest: r.get(6)?,
                };
                // The column is GitHub's flag; a prerelease is also one
                // its name says, unless GitHub marks it Latest (#904).
                tag.prerelease = crate::landed::is_prerelease(&tag);
                let known: Option<bool> = r.get(8)?;
                let branch_point = (r.get::<_, Option<i64>>(7)?)
                    .map(|commits| crate::landed::BranchPoint { commits, known });
                Ok(StoredTag {
                    tag,
                    moving: r.get(4)?,
                    base_seq: r.get(5)?,
                    branch_point,
                })
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read releases", e))
}

/// One landed commit to place among its repo's releases.
pub(super) struct Place<'a> {
    pub repo: i64,
    pub oid: &'a str,
    /// Its number on the stored chain.
    pub seq: Option<i64>,
    pub landed_ms: i64,
    pub fetched_ms: i64,
    /// Its branch was rewritten since: what gic kept of it is of a
    /// commit the branch may have lost.
    pub rewritten: bool,
}

/// A placement, and the time from the landing to its release.
type PlacedAfter = (crate::landed::Placed, Option<i64>);

/// Where a landed commit stands among all releases, and among the stable
/// ones when that can differ.
pub(super) struct Places {
    pub any: PlacedAfter,
    pub stable: Option<PlacedAfter>,
}

impl Place<'_> {
    /// The one read of a commit's place: by the stored chain and list of
    /// releases (`RepoReverts::place`), else, where they do not know it,
    /// by the release kept of it: once it left their reach, or
    /// while an older release has no place.
    pub fn read(
        &self,
        conn: &Connection,
        reverts: &crate::landed::RepoReverts,
        tags: &[crate::landed::StoredTag],
        state: &crate::landed::TagState,
        stable_tags: Option<&[crate::landed::StoredTag]>,
    ) -> Result<Places> {
        use crate::landed::{KeptRelease, Placement, Release, StoredTag, released_after};
        let live = |tags: &[StoredTag]| {
            let p = reverts.place(
                self.oid,
                self.seq,
                self.landed_ms,
                self.fetched_ms,
                tags,
                state,
            );
            // Only a change that is in a release has a time to it.
            let after = match p.placement() {
                Placement::Release(_) => released_after(&p.release, self.landed_ms, tags, state),
                _ => None,
            };
            (p, after)
        };
        let any = live(tags);
        let stable = stable_tags.map(live);
        let known = |p: &PlacedAfter| p.0.release != Release::Unknown;
        if self.rewritten || (known(&any) && stable.as_ref().is_none_or(known)) {
            return Ok(Places { any, stable });
        }
        let Some(kept) = kept_release(conn, self.repo, self.oid)? else {
            return Ok(Places { any, stable });
        };
        let of = |live: PlacedAfter, k: Option<&KeptRelease>| {
            let by_kept = k.and_then(|k| {
                Some((
                    reverts.place_kept(self.oid, self.seq, &live.0, &kept, k)?,
                    k,
                ))
            });
            match by_kept {
                Some((p, k)) => {
                    let after = k.at_ms - self.landed_ms;
                    (p, (k.published && after >= 0).then_some(after))
                }
                None => live,
            }
        };
        let stable = stable.unwrap_or_else(|| any.clone());
        Ok(Places {
            stable: Some(of(stable, kept.first_stable())),
            any: of(any, Some(&kept.first)),
        })
    }
}

type KeptRow = (
    (String, String, i64, bool, bool),
    (Option<String>, Option<String>, Option<i64>),
);

/// The release kept of one landed commit, by its key.
fn kept_release(conn: &Connection, repo: i64, oid: &str) -> Result<Option<crate::landed::Kept>> {
    conn.prepare_cached(
        "SELECT name, commit_oid, at_ms, prerelease, published, stable_name, stable_oid, stable_ms,
                revert_known, reverted_by
         FROM kept_releases WHERE repo_db_id = ?1 AND oid = ?2",
    )
    .and_then(|mut s| {
        s.query_row(params![repo, oid], |r| kept_of(r, 0))
            .optional()
    })
    .map_err(|e| Error::cache("read a kept release", e))
}

/// Every release kept of a repo's landed commits, by commit.
pub(super) fn kept_releases(
    conn: &Connection,
    repo: i64,
) -> Result<std::collections::HashMap<String, crate::landed::Kept>> {
    conn.prepare_cached(
        "SELECT oid, name, commit_oid, at_ms, prerelease, published, stable_name, stable_oid,
                stable_ms, revert_known, reverted_by
         FROM kept_releases WHERE repo_db_id = ?1",
    )
    .and_then(|mut s| {
        s.query_map([repo], |r| Ok((r.get(0)?, kept_of(r, 1)?)))?
            .collect()
    })
    .map_err(|e| Error::cache("read the kept releases", e))
}

fn kept_of(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<crate::landed::Kept> {
    use crate::landed::{Kept, KeptRelease, PrLink, RevertLink};
    let ((name, commit_oid, at_ms, prerelease, published), stable): KeptRow = (
        (
            r.get(at)?,
            r.get(at + 1)?,
            r.get(at + 2)?,
            r.get(at + 3)?,
            r.get(at + 4)?,
        ),
        (r.get(at + 5)?, r.get(at + 6)?, r.get(at + 7)?),
    );
    Ok(Kept {
        first: KeptRelease {
            name,
            commit_oid,
            at_ms,
            prerelease,
            published,
        },
        // The schema stores the three together.
        stable: match stable {
            (Some(name), Some(commit_oid), Some(at_ms)) => Some(KeptRelease {
                name,
                commit_oid,
                at_ms,
                prerelease: false,
                published,
            }),
            _ => None,
        },
        reverted_by: match (r.get(at + 8)?, r.get(at + 9)?) {
            (false, _) => RevertLink::Unknown,
            (true, None) => RevertLink::None,
            (true, Some(oid)) => RevertLink::Commit {
                oid,
                pr: PrLink::Unknown,
            },
        },
    })
}

/// Stored workflows for an exact commit, also when no landing is stored.
fn stored_commit_runs(
    conn: &Connection,
    repo_id: i64,
    oid: &str,
) -> Result<Vec<crate::landed::WorkflowRun>> {
    use crate::landed::WorkflowRun;
    let mut stmt = conn
        .prepare_cached(
            "SELECT run_id, workflow_id, name, event, head_sha, status, conclusion, attempt,
                    created_at_ms, started_at_ms, updated_at_ms
             FROM workflow_runs
             WHERE repo_db_id = ?1 AND head_sha = ?2
               -- NEX-335: no job ran, so GitHub lists no check.
               AND (conclusion IS NOT 'cancelled' OR jobs IS NOT 0)
             ORDER BY run_id",
        )
        .map_err(|e| Error::cache("prepare landing runs", e))?;
    stmt.query_map(params![repo_id, oid], |r| {
        Ok(WorkflowRun {
            run_id: r.get::<_, i64>(0)? as u64,
            workflow_id: r.get::<_, i64>(1)? as u64,
            name: r.get(2)?,
            event: r.get(3)?,
            head_sha: r.get(4)?,
            status: r.get(5)?,
            conclusion: r.get(6)?,
            attempt: r.get::<_, i64>(7)? as u32,
            attempt_given: false,
            created_at_ms: r.get(8)?,
            started_at_ms: r.get(9)?,
            updated_at_ms: r.get(10)?,
        })
    })
    .map_err(|e| Error::cache("read landing runs", e))?
    .collect::<rusqlite::Result<_>>()
    .map_err(|e| Error::cache("read landing run", e))
}

/// The attempt of a run the cache holds, and whether it ended (NEX-304).
pub(super) fn run_attempt(
    conn: &Connection,
    full_name: &str,
    run_id: u64,
) -> Result<Option<(u32, bool)>> {
    conn.query_row(
        "SELECT attempt, status = 'completed' FROM workflow_runs
         WHERE run_id = ?1
           AND repo_db_id = (SELECT repo_db_id FROM repos WHERE full_name = ?2)",
        params![run_id as i64, full_name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(|e| Error::cache("read a run's attempt", e))
}

/// The jobs stored of these runs (NEX-304).
fn stored_run_jobs(
    conn: &Connection,
    runs: &[crate::landed::WorkflowRun],
) -> Result<Vec<crate::landed::RunJobs>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT jobs, failed_jobs FROM workflow_runs
             WHERE run_id = ?1 AND failed_jobs IS NOT NULL",
        )
        .map_err(|e| Error::cache("prepare run jobs", e))?;
    let mut out = Vec::new();
    for r in runs {
        let stored: Option<(i64, String)> = stmt
            .query_row([r.run_id as i64], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(|e| Error::cache("read run jobs", e))?;
        if let Some((total, json)) = stored {
            out.push(crate::landed::RunJobs {
                run_id: r.run_id,
                total: total as u64,
                failed: serde_json::from_str(&json).map_err(|_| corrupt("failed jobs", &json))?,
            });
        }
    }
    Ok(out)
}

/// A commit's stored facts in one transaction. A missing landing keeps
/// CI unknown; a landing uses the feed's completeness and CI rules.
pub(super) fn landing_runs(
    conn: &Connection,
    repo: String,
    oid: String,
) -> Result<crate::landed::LandingRuns> {
    use crate::landed::{Ci, LandingRuns, Rollup, WorkflowRun, ci_of, newest_runs};
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    // Read, state, failed checks, failed push workflows (NEX-356), counts
    // (rule 120).
    type StoredRollup = (
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    type Head = (
        (i64, i64, Option<i64>, Option<i64>),
        Option<bool>,
        String,
        StoredRollup,
        // NEX-356: the tip of the push it came inside, and its rollup.
        (Option<String>, StoredRollup),
    );
    let head: Option<Head> = tx
        .query_row(
            &format!(
                "SELECT c.repo_db_id, e.occurred_at_ms,
                    s.last_success_ms, {CI_KEPT}, s.last_error IS NOT NULL,
                    c.headline,
                    c.rollup_read_ms IS NOT NULL, c.rollup_state, c.rollup_failed,
                    c.rollup_failed_push,
                    t0.oid, t0.rollup_read_ms IS NOT NULL, t0.rollup_state,
                    t0.rollup_failed, t0.rollup_failed_push,
                    c.rollup_counted, t0.rollup_counted
             FROM landed_commits c
             JOIN events e ON e.event_key = c.event_key
             JOIN repos r ON r.repo_db_id = c.repo_db_id
             LEFT JOIN landed_sync s ON s.repo_db_id = c.repo_db_id
             LEFT JOIN landed_commits t0
               ON c.position > 0 AND e.kind IN ('push', 'pr_merge')
                  AND t0.event_key = c.event_key AND t0.position = 0
             WHERE r.full_name = ?1 AND c.oid = ?2"
            ),
            params![repo, oid],
            |r| {
                Ok((
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?),
                    r.get(4)?,
                    r.get(5)?,
                    (r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(15)?),
                    (
                        r.get(10)?,
                        (
                            r.get::<_, Option<bool>>(11)?.unwrap_or(false),
                            r.get(12)?,
                            r.get(13)?,
                            r.get(14)?,
                            r.get(16)?,
                        ),
                    ),
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read the landing", e))?;
    let Some(((repo_id, at, synced_at_ms, days), failed, headline, own_rollup, (tip, tip_rollup))) =
        head
    else {
        // An Activity tip need not be a landing. Keep facts stored for
        // this exact repo and oid; missing history cannot prove no runs.
        let headline = tx
            .query_row(
                "SELECT headline FROM pr_commit_list_commits c
             JOIN pull_requests p ON p.pk = c.pr_pk
             JOIN repos r ON r.repo_db_id = p.repo_db_id
             WHERE c.oid = ?2 AND r.full_name = ?1 LIMIT 1",
                params![repo, oid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| Error::cache("read commit headline", e))?;
        let headline = match headline {
            Some(h) => Some(h),
            None => tx
                .query_row(
                    "SELECT c.message FROM repos r
                 JOIN pull_requests p ON p.repo_db_id = r.repo_db_id
                 JOIN pr_commits c ON c.pr_pk = p.pk AND c.oid = ?2
                 WHERE r.full_name = ?1 LIMIT 1",
                    params![repo, oid],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| Error::cache("read commit message", e))?
                .map(|m| m.lines().next().unwrap_or_default().to_owned()),
        };
        let meta = tx
            .query_row(
                "SELECT r.repo_db_id, s.last_success_ms, s.last_error IS NOT NULL
             FROM repos r LEFT JOIN landed_sync s ON s.repo_db_id = r.repo_db_id
             WHERE r.full_name = ?1",
                [&repo],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| Error::cache("read commit runs age", e))?;
        let stored = match meta {
            Some((repo_id, _, _)) => stored_commit_runs(&tx, repo_id, &oid)?,
            None => Vec::new(),
        };
        let refs: Vec<_> = stored.iter().collect();
        let mut runs: Vec<_> = newest_runs(&refs).into_iter().cloned().collect();
        runs.sort_by_key(WorkflowRun::outcome);
        return Ok(LandingRuns {
            repo,
            oid,
            replaced: stored.len() - runs.len(),
            jobs: stored_run_jobs(&tx, &runs)?,
            runs,
            ci: Ci::Unknown,
            landed_at_ms: None,
            headline,
            retention: crate::ci::Retention::default(),
            synced_at_ms: meta.and_then(|(_, at, _)| at),
            complete: false,
            settled: false,
            sync_failed: meta.is_some_and(|(_, _, failed)| failed),
            failed_checks: Vec::new(),
            ci_on: None,
        });
    };
    let runs_of = |of: &str| stored_commit_runs(&tx, repo_id, of);
    let rollup_of = |(read, state, ..): &StoredRollup| Rollup::of(*read, state.as_deref());
    // NEX-356: a commit inside a push shows its tip's runs, as its row.
    let own = runs_of(&oid)?;
    let mut ci_on = None;
    let (stored, rollup) = match tip {
        Some(t) if own.is_empty() => {
            let tip_runs = runs_of(&t)?;
            if crate::landed::takes_tip(
                false,
                rollup_of(&own_rollup),
                !tip_runs.is_empty(),
                rollup_of(&tip_rollup),
            ) {
                ci_on = Some(t);
                (tip_runs, tip_rollup)
            } else {
                (own, own_rollup)
            }
        }
        _ => (own, own_rollup),
    };
    let refs: Vec<&WorkflowRun> = stored.iter().collect();
    let (push_list, queue_list) = run_lists(&tx, repo_id)?;
    let covered = crate::landed::Covered::at(at, push_list, queue_list);
    // NEX-333: the same rule as its row's.
    let (others, push) = (
        stored_list(rollup.2.as_deref())?,
        stored_list(rollup.3.as_deref())?,
    );
    let checks = crate::landed::Checks::of(
        others.as_deref(),
        push.as_deref(),
        !stored.is_empty(),
        crate::landed::Counted::from_stored(rollup.4.as_deref()),
    );
    let failed_checks = crate::landed::shown_checks(
        others.unwrap_or_default(),
        push.unwrap_or_default(),
        !stored.is_empty(),
    );
    let ci = crate::landed::ci_with(
        ci_of(&refs, covered.whole()),
        newest_runs(&refs)
            .iter()
            .any(|r| r.conclusion.as_deref() == Some("cancelled")),
        rollup_of(&rollup),
        checks,
    );
    let mut runs: Vec<WorkflowRun> = newest_runs(&refs).into_iter().cloned().collect();
    // Stable: runs of one outcome stay in `newest_runs`' order, by name.
    runs.sort_by_key(WorkflowRun::outcome);
    Ok(LandingRuns {
        replaced: stored.len() - runs.len(),
        repo,
        oid,
        jobs: stored_run_jobs(&tx, &runs)?,
        runs,
        ci,
        landed_at_ms: Some(at),
        headline: Some(headline),
        retention: retention(days)?,
        synced_at_ms,
        complete: covered.reached(),
        settled: covered.read_after(),
        sync_failed: failed.unwrap_or(false),
        failed_checks,
        ci_on,
    })
}

/// A landing mapped after its repo's mark: ?4 maps repo IDs to marks, as
/// a JSON object (NEX-380, as activity's `AFTER_MARK`). The test against
/// the lowest mark comes first: it is cheap, and few rows pass it.
const AFTER_LANDED_MARK: &str = "c.mapped_seq > (SELECT min(value) FROM json_each(?4))
    AND c.mapped_seq > json_extract(?4, '$.\"' || c.repo_db_id || '\"')";

/// Whether the scope's people hide a landing mapped after its repo's mark
/// (?4), of the repos in ?1, the one ?2 names if any, whenever it landed
/// (NEX-320, as `feed_held_sql`).
pub(super) fn landed_held_sql(people: &str) -> String {
    format!(
        "SELECT EXISTS (
           SELECT 1 FROM landed_commits c INDEXED BY landed_mapped_seq
           JOIN events e ON e.event_key = c.event_key
           JOIN repos r ON r.repo_db_id = c.repo_db_id
           WHERE {AFTER_LANDED_MARK}
             AND c.repo_db_id IN (SELECT value FROM json_each(?1))
             AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
             AND NOT {people})"
    )
}

/// The landings of a landed read: of the repos in ?1, the one ?2 names
/// if any, from ?3 on; with `after`, only those mapped after it.
pub(super) fn landed_scope(after: Option<i64>) -> String {
    // The cursor is gic's own number, never host text.
    let after = after
        .map(|a| format!(" AND c.mapped_seq > {a}"))
        .unwrap_or_default();
    format!(
        "c.repo_db_id IN (SELECT value FROM json_each(?1))
        AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
        AND e.occurred_at_ms >= ?3{after}"
    )
}

/// The `who_key` of `fields` of each landing a landed read can see
/// (#757): of the repos
/// in ?1, the one ?2 names if any, from ?3 on (`landed_scope`), and
/// mapped after the lowest mark in ?4 (`held`), whenever they landed.
pub(super) fn landed_who_sql(fields: [bool; 3]) -> String {
    let rows = "FROM landed_commits c
         JOIN events e ON e.event_key = c.event_key
         JOIN repos r ON r.repo_db_id = c.repo_db_id";
    let who = format!("SELECT {}", who_key(&LANDED_PEOPLE, fields));
    format!(
        "{who} {rows} WHERE {}
         UNION
         {who} FROM landed_commits c INDEXED BY landed_mapped_seq
         JOIN events e ON e.event_key = c.event_key
         JOIN repos r ON r.repo_db_id = c.repo_db_id
         WHERE {AFTER_LANDED_MARK}
           AND c.repo_db_id IN (SELECT value FROM json_each(?1))
           AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)",
        landed_scope(None)
    )
}

/// From this many login terms on, landed decides its people once per
/// person (`people_in`, #757). 10,000 landings, best of 300 runs, the
/// read of the people and `Reach`: 12 terms 14.3 ms per row against
/// 16.6 ms per person, 16 terms 15.9 against 16.4, 24 terms 20.2
/// against 16.3. The rows, `hid` and `held` gain too.
pub(super) const LANDED_LIST_FROM: usize = 16;

/// The people of the TUI's scope in a landed read (NEX-320): a condition
/// from parameter 5 on, "1" without one, and its values. `values`: ?1 to
/// ?4 of `landed_who_sql`; `list_from`: `LANDED_LIST_FROM`.
pub(super) fn landed_people(
    tx: &Connection,
    scope: Option<&crate::scope::Scope>,
    values: &[rusqlite::types::Value],
    list_from: usize,
) -> Result<(String, Vec<String>)> {
    let people = (crate::scope::People::LANDED, &LANDED_PEOPLE);
    people_in(tx, scope, people, (landed_who_sql, values), (5, list_from))
}

/// Landed commits and the failed ones (`failed_ci`, NEX-266) by hour,
/// in `scope` (`landed_scope`) and by its `people` (`landed_people`), the
/// new ones by the marks in ?4, and those the people hide. For a read
/// without the window's facts; else `window_counts`.
pub(super) fn landed_counts_sql(scope: &str, people: &str) -> String {
    use crate::landed::HOUR_MS;
    let failed_ci = failed_ci();
    let rows = format!(
        "FROM landed_commits c
         JOIN events e ON e.event_key = c.event_key
         JOIN repos r ON r.repo_db_id = c.repo_db_id
         WHERE {scope}"
    );
    if people == "1" {
        return format!(
            "SELECT e.occurred_at_ms / {HOUR_MS}, count(*),
                    count(*) FILTER (WHERE {failed_ci}),
                    count(*) FILTER (WHERE {AFTER_LANDED_MARK}), 0
             {rows}
             GROUP BY 1"
        );
    }
    // Each row asks the people once, as in `feed_counts_sql`.
    format!(
        "SELECT hour, count(*) FILTER (WHERE inside),
                count(*) FILTER (WHERE inside AND failed),
                count(*) FILTER (WHERE inside AND new),
                count(*) FILTER (WHERE NOT inside)
         FROM (SELECT e.occurred_at_ms / {HOUR_MS} AS hour, {people} AS inside,
                      {failed_ci} AS failed, {AFTER_LANDED_MARK} AS new
               {rows} LIMIT -1)
         GROUP BY 1"
    )
}

/// `LANDING_KINDS` as SQL literals, word for word as the partial index
/// `events_landings` holds them (step 84).
fn landing_kinds_sql() -> String {
    crate::landed::LANDING_KINDS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Landing events on known default branches by hour (?4 ms) and state,
/// of the repos in ?1, the one ?2 names if any, from ?3 on. The kinds
/// are literals, as the partial index `events_landings` (step 84,
/// NEX-378) holds them: SQLite uses it only for the same words.
pub(super) fn landing_events_sql() -> String {
    let kinds = landing_kinds_sql();
    format!(
        "SELECT e.occurred_at_ms / ?4,
                count(*) FILTER (WHERE l.state IS NULL),
                count(*) FILTER (WHERE l.state = 'unreached'),
                count(*) FILTER (WHERE l.state = 'gone')
         FROM events e
         JOIN landed_sync s ON s.repo_db_id = e.repo_db_id
         JOIN repos r ON r.repo_db_id = e.repo_db_id
         LEFT JOIN landed_events l ON l.event_key = e.event_key
         WHERE e.repo_db_id IN (SELECT value FROM json_each(?1))
           AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
           AND e.occurred_at_ms >= ?3
           AND e.git_ref = 'refs/heads/' || s.branch
           AND e.kind IN ({kinds})
         GROUP BY 1"
    )
}

/// What landed in my world from `w.since_ms` on (NEX-50); with
/// `w.after`, only the landings mapped after that cursor ("since I last
/// looked", NEX-380). `w.marks`: each repo's mark, whose later landings
/// are new.
pub(super) fn landed_feed(
    conn: &Connection,
    f: &crate::landed::Filter,
    w: &Window,
    world: &[u64],
    limit: usize,
    facts: bool,
) -> Result<crate::landed::Feed> {
    let now_ms = w.now_ms;
    let since_ms = w
        .since_ms
        .unwrap_or_else(|| now_ms - crate::landed::REACH.as_millis() as i64);
    use crate::landed::Feed;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let asked = f;
    let f = &crate::landed::Filter {
        repo: name_now(&tx, f.repo.as_deref())?,
        ..f.clone()
    };
    let world_ids: Vec<i64> = world
        .iter()
        .map(|id| to_i64(*id, "repo ID"))
        .collect::<Result<_>>()?;
    let world_json =
        serde_json::to_string(&world_ids).map_err(|e| Error::Internal(e.to_string()))?;
    let limit_i = i64::try_from(limit).unwrap_or(i64::MAX);
    let base = landed_scope(w.after);
    let marks = (!w.marks.is_empty())
        .then(|| serde_json::to_string(&w.marks))
        .transpose()
        .map_err(|e| Error::Internal(e.to_string()))?;
    let null = rusqlite::types::Value::Null;
    let marks_value = marks.map_or(null.clone(), rusqlite::types::Value::Text);
    let repo = f
        .repo
        .clone()
        .map_or(null.clone(), rusqlite::types::Value::Text);
    // The scope's people (NEX-320) choose the rows and every count of
    // them; a branch, its releases and its checks follow the repos alone.
    let who = |since_ms: i64| {
        use rusqlite::types::Value;
        let since = Value::Integer(since_ms);
        [
            Value::Text(world_json.clone()),
            repo.clone(),
            since,
            marks_value.clone(),
        ]
    };
    let (people, people_args) =
        landed_people(&tx, w.people.as_deref(), &who(since_ms), LANDED_LIST_FROM)?;
    let scope = format!("{base} AND {people}");
    let scope = scope.as_str();
    // The numbers are shared: ?1 to ?3, ?4 as each statement says, then
    // the people's. A statement that names `first` of them and no people
    // takes no more.
    let values = |first: usize, fourth: rusqlite::types::Value| {
        use rusqlite::types::Value;
        let mut out = vec![
            Value::Text(world_json.clone()),
            repo.clone(),
            Value::Integer(since_ms),
            fourth,
        ];
        if people_args.is_empty() {
            out.truncate(first);
        }
        out.extend(people_args.iter().cloned().map(Value::Text));
        out
    };
    // The window's facts read every run of the chains in scope, and the
    // rows' red streaks read them too: read them once (NEX-378).
    let in_scope = facts
        .then(|| scope_repos(&tx, &world_json, f.repo.as_deref()))
        .transpose()?;
    // Every landing in reach too, for the window's counts and times, each
    // branch's newest rows, the releases and Health (NEX-378, #704).
    let read_once = in_scope
        .as_deref()
        .map(|repos| {
            let chain = ChainRuns::read(&tx, repos)?;
            let feed = (&*base, &*people, &*values(3, null.clone()));
            let reach = Reach::read(&tx, repos, feed, (since_ms, now_ms))?;
            let off = OffChain::read(&tx, &reach)?;
            Ok((chain, reach, off))
        })
        .transpose()?;
    let mut row_facts = RowFacts::new(read_once.as_ref().map(|(chain, ..)| chain));
    let mut rows = landed_rows(
        &tx,
        &format!("WHERE {scope}"),
        "LIMIT ?4",
        rusqlite::params_from_iter(values(4, limit_i.into())),
        &mut row_facts,
        Streaks::All,
    )?;
    for r in &mut rows {
        r.new = w
            .marks
            .get(&r.repo_db_id)
            .is_some_and(|m| r.mapped_seq > *m);
    }
    // Landed commits and the failed ones (NEX-266) by hour, in one pass: the
    // totals are their sums, and the view's bar is the hours (NEX-262).
    let counted = || -> Result<WindowCounts> {
        let mut out = WindowCounts::default();
        let mut stmt = tx
            .prepare(&landed_counts_sql(&base, &people))
            .map_err(|e| Error::cache("prepare landed counts", e))?;
        let found = stmt
            .query_map(
                rusqlite::params_from_iter(values(4, marks_value.clone())),
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .map_err(|e| Error::cache("count landed", e))?;
        for row in found {
            let (hour, n, failed, new, outside) =
                row.map_err(|e| Error::cache("count landed", e))?;
            // An hour whose landings the people all hide has none.
            if n > 0 {
                out.by_hour.push((hour, n, failed));
            }
            out.new += new;
            out.outside += outside;
        }
        Ok(out)
    };
    let counts = match &read_once {
        Some((chain, reach, off)) => window_counts(reach, chain, off, &w.marks)?,
        None => counted()?,
    };
    // Every test that reads a feed holds the two equal.
    #[cfg(all(test, debug_assertions))]
    assert_eq!(counts, counted()?, "the counts of the one read");
    let WindowCounts {
        by_hour,
        new: new_count,
        outside: out_of_scope,
    } = counts;
    // Per repo, the first new landing the people hide: leaving the feed
    // must not move the mark past it (NEX-336, NEX-320).
    let hid = if people_args.is_empty() || w.marks.is_empty() {
        std::collections::BTreeMap::new()
    } else {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT c.repo_db_id, min(c.mapped_seq)
                 FROM landed_commits c
                 JOIN events e ON e.event_key = c.event_key
                 JOIN repos r ON r.repo_db_id = c.repo_db_id
                 WHERE {base} AND {AFTER_LANDED_MARK} AND NOT {people}
                 GROUP BY c.repo_db_id"
            ))
            .map_err(|e| Error::cache("prepare hidden landings", e))?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(values(4, marks_value.clone())),
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| Error::cache("read hidden landings", e))?;
        rows.map(|r| {
            let (repo, seq) = r.map_err(|e| Error::cache("read hidden landing", e))?;
            Ok((positive(repo, "repo ID")?, seq))
        })
        .collect::<Result<_>>()?
    };
    // As activity's: whenever it landed, since a saved mark has no window.
    let held: bool = if people_args.is_empty() || w.marks.is_empty() {
        false
    } else {
        tx.query_row(
            &landed_held_sql(&people),
            rusqlite::params_from_iter(values(4, marks_value.clone())),
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read held landed marks", e))?
    };
    let total: i64 = by_hour.iter().map(|(_, n, _)| n).sum();
    let failed: i64 = by_hour.iter().map(|(_, _, n)| n).sum();
    // Landing events on known default branches in the window, by state.
    // By hour: an hour with a landing not mapped yet or too deep is not
    // read whole (NEX-262).
    let mut open_hours = std::collections::HashSet::new();
    let (mut pending, mut unreached, mut gone) = (0i64, 0i64, 0i64);
    {
        let mut stmt = tx
            .prepare_cached(&landing_events_sql())
            .map_err(|e| Error::cache("prepare landed events", e))?;
        let found = stmt
            .query_map(
                params![world_json, f.repo, since_ms, crate::landed::HOUR_MS],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .map_err(|e| Error::cache("count landed events", e))?;
        for row in found {
            let (h, p, u, g) = row.map_err(|e| Error::cache("count landed events", e))?;
            if p + u > 0 {
                open_hours.insert(h);
            }
            pending += p;
            unreached += u;
            gone += g;
        }
    }
    #[allow(clippy::type_complexity)]
    let (
        repos,
        failing,
        unsynced,
        never,
        synced,
        complete_never,
        complete,
        releases_failing,
        events_never,
        both_synced,
    ): (
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
        i64,
        Option<i64>,
        i64,
        i64,
        Option<i64>,
    ) = tx
        .query_row(
            // A new repo whose landings alone are stored (no success, no
            // error) is not synced yet (#1009).
            "SELECT count(coalesce(s.last_success_ms, s.last_error)),
                    count(*) FILTER (WHERE s.last_error IS NOT NULL),
                    count(*) FILTER (WHERE coalesce(s.last_success_ms, s.last_error) IS NULL),
                    count(*) FILTER (WHERE s.last_error IS NOT NULL AND s.last_success_ms IS NULL),
                    min(s.last_success_ms),
                    count(*) FILTER (WHERE es.complete_since_ms IS NULL),
                    max(es.complete_since_ms),
                    count(*) FILTER (WHERE s.tags_error IS NOT NULL),
                    count(*) FILTER (WHERE es.last_success_ms IS NULL),
                    min(min(es.last_success_ms, s.last_success_ms))
             FROM repos r
             LEFT JOIN landed_sync s ON s.repo_db_id = r.repo_db_id
             LEFT JOIN event_sync es ON es.repo_db_id = r.repo_db_id
             WHERE r.repo_db_id IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)",
            params![world_json, f.repo],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .map_err(|e| Error::cache("read landed sync state", e))?;
    // "Since I last looked" is by mapping, not host time: no window start
    // to read history back to (as activity's, NEX-162).
    let history = match w.after {
        None => history(&tx, &world_json, f.repo.as_deref(), since_ms)?,
        Some(_) => crate::events::History::default(),
    };
    let synced_at_ms = if never > 0 || unsynced > 0 {
        None
    } else {
        synced
    };
    let complete_since_ms = if complete_never > 0 { None } else { complete };
    // Health's landings whose CI is not settled, whoever wrote them: the
    // rows above, and the newest the people hide (NEX-320).
    let unsettled = |rows: &[crate::landed::LandedRow]| {
        use crate::landed::Ci;
        rows.iter()
            .filter(|r| {
                let ci = r.ci_at(now_ms);
                ci.not_finished() || matches!(ci, Ci::Unknown | Ci::Cancelled)
            })
            .count() as u64
    };
    let mut not_settled = (unsettled(&rows), (rows.len() as i64) < total);
    if in_scope.is_some() && out_of_scope > 0 {
        let hidden = landed_rows(
            &tx,
            &format!("WHERE {base} AND NOT {people}"),
            "LIMIT ?4",
            rusqlite::params_from_iter(values(4, limit_i.into())),
            &mut row_facts,
            Streaks::Branch { now_ms },
        )?;
        not_settled.0 += unsettled(&hidden);
        not_settled.1 |= (hidden.len() as i64) < out_of_scope;
    }
    let facts = if let (Some(in_scope), Some((chain, reach, off))) = (&in_scope, &read_once) {
        let mut w = window_facts(
            &tx,
            scope,
            &values(3, null.clone()),
            (since_ms, now_ms),
            in_scope,
            (chain, reach, off),
            &mut row_facts,
        )?;
        // An hour is read when both the events and the landings of every
        // repo were read after it (review of #318: the landed sync can
        // end after the event read it maps).
        (w.unsettled, w.unsettled_cut) = not_settled;
        let read_to_ms = both_synced.filter(|_| synced_at_ms.is_some() && events_never == 0);
        w.hours = window_hours(
            &by_hour,
            &open_hours,
            since_ms,
            now_ms,
            read_to_ms,
            complete_since_ms,
        );
        Some(w)
    } else {
        None
    };
    // An empty window says when the last landing was (NEX-340).
    let last_landed_ms: Option<i64> = if total == 0 {
        // Whenever it landed: the people of every landing.
        let (people, args) =
            landed_people(&tx, w.people.as_deref(), &who(i64::MIN), LANDED_LIST_FROM)?;
        let mut values = who(i64::MIN).to_vec();
        if args.is_empty() {
            values.truncate(2);
        }
        values.extend(args.into_iter().map(rusqlite::types::Value::Text));
        tx.query_row(
            &format!(
                "SELECT max(e.occurred_at_ms) FROM landed_commits c
                 JOIN events e ON e.event_key = c.event_key
                 JOIN repos r ON r.repo_db_id = c.repo_db_id
                 WHERE c.repo_db_id IN (SELECT value FROM json_each(?1))
                   AND (?2 IS NULL OR r.full_name = ?2 COLLATE NOCASE)
                   AND {people}"
            ),
            rusqlite::params_from_iter(values),
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the last landing", e))?
    } else {
        None
    };
    // #908: one quiet repo with no landing stored: how old its tip is,
    // by the CI board's rule (a good last sync, a recent read). A tip has
    // no person of the scope's people terms: not with them.
    let shown_from = now_ms - crate::landed::TIP_SHOWN.as_millis() as i64;
    let last_commit_ms: Option<i64> = match &f.repo {
        Some(name) if total == 0 && last_landed_ms.is_none() && people_args.is_empty() => tx
            .query_row(
                "SELECT s.tip_at_ms FROM landed_sync s
                 JOIN repos r ON r.repo_db_id = s.repo_db_id
                 WHERE s.repo_db_id IN (SELECT value FROM json_each(?1))
                   AND r.full_name = ?2 COLLATE NOCASE
                   AND s.last_error IS NULL AND s.tip_read_ms >= ?3",
                params![world_json, name, shown_from],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(|e| Error::cache("read the tip time", e))?
            .flatten(),
        _ => None,
    };
    // The last mapping number given out, and which cache gave it (NEX-380).
    let (cursor, cache_id): (i64, String) = tx
        .query_row(
            "SELECT (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'landed_seq'),
                    (SELECT value FROM meta WHERE key = 'cache_id')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| Error::cache("read landed cursor", e))?;
    let n = |v: i64| v.max(0) as u64;
    Ok(Feed {
        outside: 0,
        commits_outside: n(out_of_scope),
        hid,
        held,
        asked: crate::events::RepoAsked::Read,
        last_landed_ms,
        last_commit_ms,
        last_looked: None,
        looked_at_ms: None,
        new_count: n(new_count),
        cursor,
        cache_id,
        look_lost: false,
        filter: asked.clone(),
        rows,
        total: n(total),
        failed: n(failed),
        facts,
        since_ms,
        repos: n(repos),
        failing: n(failing),
        releases_failing: n(releases_failing),
        unsynced: n(unsynced),
        synced_at_ms,
        complete_since_ms,
        history,
        pending: n(pending),
        unreached: n(unreached),
        gone: n(gone),
        problem: None,
        sync_ended_ms: None,
    })
}

/// The repos in scope of a landed read: of the world, the one `repo`
/// names, if any.
fn scope_repos(tx: &Connection, world_json: &str, repo: Option<&str>) -> Result<Vec<u64>> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT repo_db_id FROM repos
             WHERE repo_db_id IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR full_name = ?2 COLLATE NOCASE)
             ORDER BY repo_db_id",
        )
        .map_err(|e| Error::cache("prepare landed scope", e))?;
    let ids = stmt
        .query_map(params![world_json, repo], |r| r.get::<_, i64>(0))
        .map_err(|e| Error::cache("read landed scope", e))?;
    ids.map(|id| {
        positive(
            id.map_err(|e| Error::cache("read landed scope", e))?,
            "repo ID",
        )
    })
    .collect()
}

/// The window's facts beyond its rows (NEX-262): reverted landings, how
/// long CI took, and each branch in scope now. `in_scope`: the repos in
/// scope; `chain`: their chains' runs; `row_facts`: what the read
/// transaction read for its rows (NEX-378). `values`: of `scope`.
#[allow(clippy::too_many_arguments)]
fn window_facts(
    tx: &Connection,
    scope: &str,
    values: &[rusqlite::types::Value],
    (since_ms, now_ms): (i64, i64),
    in_scope: &[u64],
    (chain, reach, off): (&ChainRuns, &Reach, &OffChain),
    row_facts: &mut RowFacts,
) -> Result<crate::landed::WindowFacts> {
    // Reverted by a stored commit, as a row's tag says (NEX-262). From the
    // few reverts stored, not from each landing of the window.
    let reverted: i64 = tx
        .query_row(
            &format!(
                "WITH v AS MATERIALIZED (
                   SELECT repo_db_id, reverts_oid FROM landed_commits
                   WHERE reverts_oid IS NOT NULL
                   UNION
                   SELECT repo_db_id, reverts_oid FROM main_chain
                   WHERE reverts_oid IS NOT NULL
                   UNION
                   SELECT repo_db_id, target_oid FROM landed_revert_targets
                   UNION
                   SELECT repo_db_id, target_oid FROM chain_revert_targets)
                 SELECT count(*) FROM v
                 CROSS JOIN landed_commits c
                   ON c.repo_db_id = v.repo_db_id AND c.oid = v.reverts_oid
                 JOIN events e ON e.event_key = c.event_key
                 JOIN repos r ON r.repo_db_id = c.repo_db_id
                 WHERE {scope}"
            ),
            rusqlite::params_from_iter(values),
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("count reverted landings", e))?;
    let took = window_took(tx, reach, off, chain, (since_ms, now_ms))?;
    // Each branch in scope now, by the `:ci` board's rule (NEX-262).
    let (_, in_sync) = branch_state(tx, in_scope)?;
    let branch_repos = reach.branch_rows(tx, &in_sync, now_ms, row_facts)?;
    // Every test that reads Landed holds the PR view's own read of a
    // repo's newest landing equal to this one (NEX-407).
    #[cfg(all(test, debug_assertions))]
    for (repo, rows) in in_sync.iter().zip(&branch_repos) {
        // A landing on the name the branch had before is not read there.
        let on_branch = |tip: &crate::landed::LandedRow| {
            tx.query_row(
                "SELECT e.git_ref IS 'refs/heads/' || s.branch
                 FROM landed_commits c JOIN events e ON e.event_key = c.event_key
                 JOIN landed_sync s ON s.repo_db_id = c.repo_db_id
                 WHERE c.repo_db_id = ?1 AND c.oid = ?2",
                params![repo, tip.oid],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        };
        if rows.first().is_none_or(on_branch) {
            assert_eq!(
                newest_landing(tx, *repo, now_ms)?,
                rows.first().map(|r| (r.seq, r.fetched_at_ms)),
                "the newest landing of repo {repo}"
            );
        }
    }
    // Each repo's newest landing in reach (NEX-313): no landing in reach
    // is a quiet branch, whose releases gic no longer reads.
    let mut tips: std::collections::HashMap<String, crate::landed::LandedRow> = branch_repos
        .iter()
        .filter_map(|rows| rows.first().map(|r| (r.repo.clone(), r.clone())))
        .collect();
    let branches = branch_repos.len() as u64;
    let (red, _, unknown) = crate::ci::branches(branch_repos, now_ms);
    let main = crate::landed::MainState {
        red,
        repos: branches,
        unknown: unknown as u64,
    };
    let reverts = row_facts.reverts(tx)?;
    let releases = in_scope
        .iter()
        .map(|id| {
            let repo = to_i64(*id, "repo ID")?;
            repo_releases(tx, repo, reach, &mut tips, since_ms, reverts.of(repo))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let health = std::sync::Arc::new(window_health(reach, chain, since_ms, now_ms)?);
    Ok(crate::landed::WindowFacts {
        reverted: reverted.max(0) as u64,
        took,
        main,
        hours: Default::default(),
        releases,
        health,
        unsettled: 0,
        unsettled_cut: false,
    })
}

/// Each check of the default branches in scope over the window, with
/// its red streaks (NEX-316), from the stored chain, runs and rollups
/// only. The walk reads the whole chain in `REACH`: a streak open at the
/// window's start began before it.
fn window_health(
    reach: &Reach,
    chain_runs: &ChainRuns,
    since_ms: i64,
    now_ms: i64,
) -> Result<crate::landed::health::Health> {
    use crate::landed::Rollup;
    use crate::landed::health::{
        Check, Health, Mark, Now, Point, no_run_mark, rollup_mark, run_mark,
    };
    use std::collections::{BTreeMap, HashMap};
    // One landing on a chain: its place, the point a streak names, its
    // rollup and the failed names of it, and whether both runs lists
    // reach back to it.
    struct Landing {
        point: Point,
        rollup: Rollup,
        failed: Option<Vec<String>>,
        /// The checks its failed rollup names only as cancelled (#900).
        cancelled: Vec<String>,
        /// Its failed checks with what clears each (#905).
        groups: Vec<crate::landed::FailedGroup>,
        /// The checks its rollup passed (#905); `None`: not read.
        passed: Option<Vec<crate::landed::PassedCheck>>,
        complete: bool,
        /// On the stored chain: else stored below it, not placed.
        reached: bool,
    }
    let mut chains: BTreeMap<i64, (String, Vec<(i64, Landing)>)> = BTreeMap::new();
    // Landings in reach stored below the chain's oldest commit (the
    // chain does not reach them yet; live check on oven-sh/bun).
    let mut off_chain: Vec<(i64, &Reached)> = Vec::new();
    for (repo, landings) in &reach.repos {
        for l in &landings.landings {
            let Some(seq) = l.seq else {
                off_chain.push((*repo, l));
                continue;
            };
            let rollup = Rollup::of(l.rollup_read, l.rollup_state.as_deref());
            // Failed names, when read: other checks, then the failed
            // push workflows (NEX-356).
            // #900: only checks known to have failed; a list stored
            // before #900 names none.
            let (failed, cancelled, groups) = match (l.rollup_failed.as_deref(), rollup) {
                (Some(f), Rollup::Failure) => (
                    failed_names(Some(f), l.rollup_failed_push.as_deref())?,
                    cancelled_names(Some(f), l.rollup_failed_push.as_deref())?.unwrap_or_default(),
                    failed_groups(Some(f), l.rollup_failed_push.as_deref())?.unwrap_or_default(),
                ),
                _ => (None, Vec::new(), Vec::new()),
            };
            chains
                .entry(*repo)
                .or_insert_with(|| (landings.name.clone(), Vec::new()))
                .1
                .push((
                    seq,
                    Landing {
                        point: Point {
                            oid: l.oid.clone(),
                            pr: l.pr()?,
                            landed_at_ms: l.at_ms,
                        },
                        rollup,
                        failed,
                        cancelled,
                        groups,
                        passed: passed_list(l.rollup_passed.as_deref())?,
                        // Both runs lists reach back to it.
                        complete: landings.runs_from_ms.is_some_and(|from| l.at_ms >= from),
                        reached: true,
                    },
                ));
        }
    }
    // Oldest first, by place on the chain.
    for (_, chain) in chains.values_mut() {
        chain.sort_unstable_by_key(|(seq, _)| *seq);
    }
    // The walk cannot place a landing below the chain, so a streak there
    // is not seen. The newest of them goes before the chain as a landing not
    // reached: every check's mark there is not known (live check,
    // NEX-316).
    {
        let mut below: HashMap<i64, Point> = HashMap::new();
        for (repo, l) in off_chain {
            let at = l.at_ms;
            let Some((_, chain)) = chains.get(&repo) else {
                continue;
            };
            let oldest = chain.iter().map(|(_, l)| l.point.landed_at_ms).min();
            if oldest.is_none_or(|o| at >= o)
                || below.get(&repo).is_some_and(|p| p.landed_at_ms >= at)
            {
                continue;
            }
            below.insert(
                repo,
                Point {
                    oid: l.oid.clone(),
                    pr: l.pr()?,
                    landed_at_ms: at,
                },
            );
        }
        for (repo, point) in below {
            if let Some((_, chain)) = chains.get_mut(&repo) {
                let first = chain.first().map_or(1, |(seq, _)| *seq);
                chain.insert(
                    0,
                    (
                        first - 1,
                        Landing {
                            point,
                            rollup: Rollup::NotRead,
                            failed: None,
                            cancelled: Vec::new(),
                            groups: Vec::new(),
                            passed: None,
                            complete: false,
                            reached: false,
                        },
                    ),
                );
            }
        }
    }
    // The chain commits in reach (a landing stored below the chain has
    // a place of its own, before the chain: no run is on it).
    let reached: std::collections::HashSet<(i64, i64)> = chains
        .iter()
        .flat_map(|(repo, (_, chain))| {
            chain
                .iter()
                .filter(|(_, l)| l.reached)
                .map(move |(seq, _)| (*repo, *seq))
        })
        .collect();
    // The newest run of each workflow on each chain commit in reach, as
    // `ci_of` counts runs (NEX-335; `ChainRuns` leaves out the runs that
    // are no run).
    let mut runs: HashMap<i64, BTreeMap<(u64, i64), &ChainRun>> = HashMap::new();
    let mut names: HashMap<i64, BTreeMap<u64, (i64, &str)>> = HashMap::new();
    for repo in chains.keys() {
        for run in chain_runs.of(*repo).into_iter().flatten() {
            if !reached.contains(&(*repo, run.seq)) {
                continue;
            }
            let workflow = run.workflow_id;
            // The newest name of each workflow.
            match names.entry(*repo).or_default().entry(workflow) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert((run.created_at_ms, &run.name));
                }
                std::collections::btree_map::Entry::Occupied(mut e)
                    if run.created_at_ms > e.get().0 =>
                {
                    e.insert((run.created_at_ms, &run.name));
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
            }
            let newest = runs.entry(*repo).or_default();
            match newest.get(&(workflow, run.seq)) {
                Some(old)
                    if (old.created_at_ms, old.run_id, old.attempt)
                        >= (run.created_at_ms, run.run_id, run.attempt) => {}
                _ => {
                    newest.insert((workflow, run.seq), run);
                }
            }
        }
    }
    let mut checks = Vec::new();
    for (repo, (name, chain)) in &chains {
        let runs = runs.remove(repo).unwrap_or_default();
        let workflows = names.remove(repo).unwrap_or_default();
        for (workflow, (_, wf_name)) in &workflows {
            let marks: Vec<(&Point, Mark)> = chain
                .iter()
                .map(|(seq, l)| {
                    let mark = match runs.get(&(*workflow, *seq)) {
                        _ if !l.reached => Mark::NotKnown,
                        Some(run) => {
                            run_mark(&run.status, run.conclusion.as_deref(), run.failed_attempt)
                        }
                        None => no_run_mark(l.complete, l.failed.as_deref(), &l.cancelled, wf_name),
                    };
                    (&l.point, mark)
                })
                .collect();
            checks.push((check(name, wf_name, true), marks));
        }
        // Checks outside Actions: the names failed rollups list, less
        // the push workflows the runs name (NEX-356).
        let mut others: std::collections::BTreeSet<&str> = Default::default();
        for (_, l) in chain {
            for n in l.failed.iter().flatten() {
                if !workflows.values().any(|(_, w)| w == n) {
                    others.insert(n);
                }
            }
        }
        for other in others {
            // #905: its newest red so far, oldest first: a later rollup
            // clears that red only where its failed checks passed.
            let mut red: Option<&crate::landed::FailedGroup> = None;
            let marks = chain
                .iter()
                .map(|(_, l)| {
                    let named = l.passed.as_deref().is_some_and(|p| match red {
                        Some(r) => r.passed_in(p),
                        None => p.iter().any(|p| p.name == other),
                    });
                    if let Some(g) = l.groups.iter().find(|g| g.name == other) {
                        red = Some(g);
                    }
                    let mark = if l.reached {
                        rollup_mark(l.rollup, l.failed.as_deref(), &l.cancelled, named, other)
                    } else {
                        Mark::NotKnown
                    };
                    (&l.point, mark)
                })
                .collect();
            checks.push((check(name, other, false), marks));
        }
    }
    fn check(repo: &str, name: &str, actions: bool) -> Check {
        Check {
            repo: repo.to_owned(),
            name: name.to_owned(),
            actions,
            now: Now::NotKnown,
            since: None,
            streaks: Vec::new(),
            retries: None,
            complete: true,
        }
    }
    Ok(Health::of(checks, since_ms, now_ms))
}

/// One repo's releases and what waits for one (NEX-313), from the stored
/// list and chain only. `None`: the repo has no landed sync row.
fn repo_releases(
    tx: &Connection,
    repo: i64,
    reach: &Reach,
    tips: &mut std::collections::HashMap<String, crate::landed::LandedRow>,
    since_ms: i64,
    reverts: &crate::landed::RepoReverts,
) -> Result<Option<crate::landed::RepoReleases>> {
    use crate::landed::RepoReleases;
    let Some((name, read_failed, top)): Option<(String, bool, Option<i64>)> = tx
        .query_row(
            "SELECT r.full_name, s.tags_error IS NOT NULL,
                    (SELECT max(seq) FROM main_chain WHERE repo_db_id = r.repo_db_id)
             FROM repos r JOIN landed_sync s ON s.repo_db_id = r.repo_db_id
             WHERE r.repo_db_id = ?1",
            [repo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read release scope", e))?
    else {
        return Ok(None);
    };
    let tags = release_tags(tx, repo)?;
    let state = tag_state(tx, repo)?;
    // The newest landing in reach, as the feed orders rows. When gic
    // fetched its event is compared with the read of releases on gic's
    // own clock, never GitHub's (review of #472).
    let tip = tips.remove(&name);
    let newest = tip.as_ref().map(|t| (t.seq, t.fetched_at_ms));
    let unreleased = unreleased_above(tx, repo, &tags, &state, top, newest)?;
    let placed: Vec<crate::landed::StoredTag> = tags
        .iter()
        .filter(|t| !t.moving && t.base_seq.is_some_and(|b| b > 0))
        .cloned()
        .collect();
    let fixed = release_fixes(tx, repo, reach, &placed, &tags, &state, since_ms, reverts)?;
    let rhythm = rhythm_of(repo, &tags, &state)?;
    Ok(Some(RepoReleases {
        repo: name,
        source: state.source,
        placed,
        unreleased,
        read_failed,
        tip,
        fixed,
        rhythm,
    }))
}

/// What waits to ship on the default branch of `repo` (NEX-313), from its
/// stored releases and chain: `landed::unreleased`, with when the oldest
/// commit above the newest release landed. `top`: the highest stored chain
/// number; `tip`: the newest landing in reach. Landed and the PR view
/// (NEX-407) both count through this.
fn unreleased_above(
    conn: &Connection,
    repo: i64,
    tags: &[crate::landed::StoredTag],
    state: &crate::landed::TagState,
    top: Option<i64>,
    tip: Option<(Option<i64>, i64)>,
) -> Result<crate::landed::Unreleased> {
    let newest = crate::landed::newest_holding(tags).and_then(|t| t.base_seq);
    let oldest = match newest {
        Some(base) => conn
            .prepare_cached(
                "SELECT e.occurred_at_ms FROM main_chain mc
                 JOIN landed_commits c ON c.repo_db_id = mc.repo_db_id AND c.oid = mc.oid
                 JOIN events e ON e.event_key = c.event_key
                 WHERE mc.repo_db_id = ?1 AND mc.seq = ?2",
            )
            .and_then(|mut s| {
                s.query_row(params![repo, base + 1], |r| r.get(0))
                    .optional()
            })
            .map_err(|e| Error::cache("read the oldest unreleased landing", e))?,
        None => None,
    };
    Ok(crate::landed::unreleased(tags, state, top, tip, oldest))
}

/// What waits to ship beside one PR that waits (NEX-407), as Landed counts
/// it: a few index lookups, never the repo's landings (#932).
fn branch_unreleased(
    conn: &Connection,
    repo: i64,
    tags: &[crate::landed::StoredTag],
    state: &crate::landed::TagState,
    now_ms: i64,
) -> Result<crate::landed::BranchUnreleased> {
    let (read_failed, top) = conn
        .prepare_cached(
            "SELECT s.tags_error IS NOT NULL,
                    (SELECT max(seq) FROM main_chain WHERE repo_db_id = s.repo_db_id)
             FROM landed_sync s WHERE s.repo_db_id = ?1",
        )
        .and_then(|mut s| {
            s.query_row([repo], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read the chain's top", e))?
        .unwrap_or((false, None));
    let tip = newest_landing(conn, repo, now_ms)?;
    Ok(crate::landed::BranchUnreleased {
        unreleased: unreleased_above(conn, repo, tags, state, top, tip)?,
        read_failed,
    })
}

/// `newest_landing`'s read: the default branch's landing events, the
/// newest first, up to the first that landed a commit. The partial index
/// `events_landings` (step 84) holds only such events, by branch: a push
/// to another branch is never visited, however many there are
/// (`the_newest_landing_reads_no_other_branch`). Plan: `SEARCH e USING
/// INDEX events_landings (repo_db_id=? AND git_ref=? AND
/// occurred_at_ms>?)`; only events of one time are sorted. The kinds are
/// literals, as the index holds them.
pub(super) fn newest_landing_sql() -> String {
    let kinds = landing_kinds_sql();
    format!(
        "SELECT m.seq, e.fetched_at_ms
         FROM events e INDEXED BY events_landings
         CROSS JOIN landed_commits c ON c.event_key = e.event_key
         LEFT JOIN main_chain m ON m.repo_db_id = c.repo_db_id AND m.oid = c.oid
         WHERE e.repo_db_id = ?1
           AND e.git_ref = (SELECT 'refs/heads/' || branch FROM landed_sync WHERE repo_db_id = ?1)
           AND e.occurred_at_ms >= ?2
           AND e.kind IN ({kinds})
         ORDER BY {LANDED_ORDER} LIMIT 1"
    )
}

/// The newest landing in `REACH` on a repo's default branch, as Landed
/// picks it (the first of `Reach::newest_rows`): its chain number, and when
/// gic fetched its event. `None`: nothing landed in reach under the
/// branch's name. After a rename, until a commit lands, that is so too: the
/// count is then not known, never a guess.
fn newest_landing(conn: &Connection, repo: i64, now_ms: i64) -> Result<Option<(Option<i64>, i64)>> {
    let from_ms = now_ms.saturating_sub(crate::landed::REACH.as_millis() as i64);
    conn.prepare_cached(&newest_landing_sql())
        .and_then(|mut s| {
            s.query_row([repo, from_ms], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read the newest landing", e))
}

/// The issues each placed release of `repo` fixed (NEX-426): the stored
/// chain with each commit's landing, then the issues the PRs of the
/// releases' own commits close and whether their closing links are
/// stored whole. Only the releases that can head a row of the window
/// (`since_ms`): a base below the window's oldest landing heads none, so
/// its PRs' links are not read (the note above `closes_by_pr`).
#[allow(clippy::too_many_arguments)]
fn release_fixes(
    tx: &Connection,
    repo: i64,
    reach: &Reach,
    placed: &[crate::landed::StoredTag],
    tags: &[crate::landed::StoredTag],
    state: &crate::landed::TagState,
    since_ms: i64,
    reverts: &crate::landed::RepoReverts,
) -> Result<Vec<Option<crate::landed::ReleaseFixes>>> {
    if placed.is_empty() {
        return Ok(Vec::new());
    }
    // The chain's landings, by place.
    let landed: std::collections::HashMap<i64, &Reached> = (reach.repos.get(&repo))
        .into_iter()
        .flat_map(|r| r.landings.iter().chain(&r.older))
        .filter_map(|l| Some((l.seq?, l)))
        .collect();
    // Every test that reads releases holds it equal to the chain's own read.
    #[cfg(all(test, debug_assertions))]
    {
        type Row = (i64, Option<(String, i64, i64)>);
        let of = |l: &&Reached| (l.oid.clone(), l.at_ms, l.fetched_at_ms);
        let chain: Vec<Row> = tx
            .prepare(
                "SELECT mc.seq, c.oid, e.occurred_at_ms, e.fetched_at_ms FROM main_chain mc
                 LEFT JOIN landed_commits c ON c.repo_db_id = mc.repo_db_id AND c.oid = mc.oid
                 LEFT JOIN events e ON e.event_key = c.event_key WHERE mc.repo_db_id = ?1",
            )
            .and_then(|mut s| {
                s.query_map([repo], |r| {
                    let oid: Option<String> = r.get(1)?;
                    let times: (Option<i64>, Option<i64>) = (r.get(2)?, r.get(3)?);
                    let landing = oid.zip(times.0).zip(times.1);
                    Ok((r.get(0)?, landing.map(|((oid, at), read)| (oid, at, read))))
                })?
                .collect()
            })
            .unwrap();
        for (seq, landing) in chain {
            assert_eq!(landed.get(&seq).map(of), landing, "chain row {seq}");
        }
    }
    // The oldest chain commit that landed in the window.
    let window_from = landed
        .iter()
        .filter(|(_, l)| l.at_ms >= since_ms)
        .map(|(seq, _)| *seq)
        .min();
    let shows = |t: &crate::landed::StoredTag| matches!((t.base_seq, window_from), (Some(b), Some(from)) if b >= from);
    let wanted: Vec<crate::landed::StoredTag> =
        placed.iter().filter(|t| shows(t)).cloned().collect();
    if wanted.is_empty() {
        return Ok(vec![None; placed.len()]);
    }
    let seqs: Vec<i64> = tx
        .prepare_cached("SELECT seq FROM main_chain WHERE repo_db_id = ?1 ORDER BY seq DESC")
        .and_then(|mut s| s.query_map([repo], |r| r.get(0))?.collect())
        .map_err(|e| Error::cache("read the chain", e))?;
    let chain = seqs
        .into_iter()
        .map(|seq| {
            let (oid, landing) = match landed.get(&seq) {
                Some(l) => (&*l.oid, Some((l.pr()?, l.at_ms, l.fetched_at_ms))),
                None => ("", None),
            };
            Ok(crate::landed::ChainCommit::new(
                oid, seq, landing, tags, state, reverts,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let repo_id = u64::try_from(repo).map_err(|_| corrupt("repo ID", &repo.to_string()))?;
    let prs: Vec<(u64, u64)> = crate::landed::release_prs(&wanted, &chain)
        .into_iter()
        .map(|n| (repo_id, n))
        .collect();
    let closes: std::collections::HashMap<u64, Vec<(String, u64)>> =
        super::issues::closes_by_pr(tx, &prs)?
            .into_iter()
            .map(|((_, n), list)| (n, list))
            .collect();
    let read: std::collections::HashSet<u64> = super::issues::links_read(tx, &prs)?
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    let mut fixed = crate::landed::release_fixes(&wanted, tags, &chain, &closes, &read).into_iter();
    Ok(placed
        .iter()
        .map(|t| if shows(t) { fixed.next() } else { None })
        .collect())
}

/// A landed commit `c` (of event `e`) whose CI failed, by the rows' rule
/// (NEX-266, `landed::ci_with`): a workflow's newest run (by creation,
/// run, attempt) failed, timed out or did not start; or GitHub's rollup
/// failed (NEX-333) and its stored lists, read since #900, name a check
/// that failed. A cancelled check is no failure (founder, 2026-11-30
/// (#900)), and a list stored before #900 does not tell (not known, so
/// not failed). With no list, GitHub's counts tell it (rule 120). The push list counts only when no run is stored.
/// Only failed and cancelled runs are looked at: ranking every run
/// doubled the 30-day read. A run cancelled before any job ran is no run;
/// a commit inside a push with no run and no check of its own has its
/// tip's CI (NEX-335). The failed conclusions are word for word the
/// condition of the partial index `runs_failed` (step 84, NEX-378).
fn failed_ci() -> String {
    // The commit whose runs and rollup count.
    const ON: &str = "CASE
        WHEN c.position > 0 AND e.kind IN ('push', 'pr_merge')
             AND c.rollup_state IS NULL
             AND NOT EXISTS (
               SELECT 1 FROM workflow_runs o
               WHERE o.repo_db_id = c.repo_db_id AND o.head_sha = c.oid
                 AND (o.conclusion IS NOT 'cancelled' OR o.jobs IS NOT 0))
        THEN (SELECT t0.oid FROM landed_commits t0
              WHERE t0.event_key = c.event_key AND t0.position = 0)
        ELSE c.oid END";
    // A newest run of a workflow on it that ended so.
    let newest = |ended: &str| {
        format!(
            "EXISTS (
    SELECT 1 FROM workflow_runs w
    WHERE w.repo_db_id = c.repo_db_id AND w.head_sha = {ON}
      AND {ended}
      AND NOT EXISTS (
        SELECT 1 FROM workflow_runs v
        WHERE v.repo_db_id = w.repo_db_id AND v.head_sha = w.head_sha
          AND v.workflow_id = w.workflow_id
          AND (v.conclusion IS NOT 'cancelled' OR v.jobs IS NOT 0)
          AND (v.created_at_ms, v.run_id, v.attempt)
            > (w.created_at_ms, w.run_id, w.attempt)))"
        )
    };
    let failed = newest("w.conclusion IN ('failure', 'timed_out', 'startup_failure')");
    // A failure in a stored list, read since #900 (`RollupCheck::known`).
    let named = |list: &str| {
        format!(
            "EXISTS (
        SELECT 1 FROM json_each(u.{list}) j
        WHERE json_extract(j.value, '$.failed') > 0
          AND json_type(j.value, '$.cancelled') = 'integer')"
        )
    };
    let (others, push) = (named("rollup_failed"), named("rollup_failed_push"));
    // Rule 120: not named, and GitHub counts failed checks only. Not while
    // a run goes on: it can be the re-run of the one that failed.
    let open = newest("w.status <> 'completed'");
    format!(
        "({failed} OR EXISTS (
    SELECT 1 FROM landed_commits u
    WHERE u.repo_db_id = c.repo_db_id AND u.oid = {ON}
      AND u.rollup_state IN ('FAILURE', 'ERROR')
      AND ({others}
           OR (u.rollup_counted = 'failed' AND NOT {open})
           OR ({push} AND NOT EXISTS (
             SELECT 1 FROM workflow_runs o
             WHERE o.repo_db_id = u.repo_db_id AND o.head_sha = u.oid
               AND (o.conclusion IS NOT 'cancelled' OR o.jobs IS NOT 0))))))"
    )
}

/// The window by hour (NEX-262), from the feed's counts by hour:
/// landed commits and whether one failed CI. An hour is read only when
/// the whole of it is: every repo's events and landings were read after
/// its end (`read_to_ms`; the
/// newest hour: after its start), the event history is complete from its
/// start, and none of its landing events waits to be mapped or lies too
/// deep (`open`). Else it has no count.
fn window_hours(
    by_hour: &[(i64, i64, i64)],
    open: &std::collections::HashSet<i64>,
    since_ms: i64,
    now_ms: i64,
    read_to_ms: Option<i64>,
    complete_since_ms: Option<i64>,
) -> crate::landed::Hours {
    use crate::landed::{HOUR_MS, Hour, Hours};
    let first = since_ms.div_euclid(HOUR_MS);
    // A landing the host dates after this clock's hour still counts: the
    // bars add up to the total (review of #318).
    let last = by_hour
        .iter()
        .map(|(h, ..)| *h)
        .fold(now_ms.div_euclid(HOUR_MS), i64::max)
        .max(first);
    let mut hours = vec![Hour::default(); usize::try_from(last - first + 1).unwrap_or(0)];
    for (h, landed, red) in by_hour {
        if let Some(hour) = usize::try_from(h - first)
            .ok()
            .and_then(|i| hours.get_mut(i))
        {
            hour.landed = u32::try_from(*landed).unwrap_or(u32::MAX);
            hour.red = *red > 0;
        }
    }
    for (i, hour) in hours.iter_mut().enumerate() {
        let h = first + i as i64;
        let start = (h * HOUR_MS).max(since_ms);
        let end = (h + 1) * HOUR_MS;
        let synced = read_to_ms.is_some_and(|s| end <= s || (h == last && start <= s));
        hour.read = synced && complete_since_ms.is_some_and(|c| c <= start) && !open.contains(&h);
        if !hour.read {
            // No count for an hour not read: unknown, not 0.
            *hour = Hour::default();
        }
    }
    Hours {
        first_ms: first * HOUR_MS,
        hours,
    }
}

/// How long Actions took on the window's landings, by repo name (NEX-262,
/// #663): `CiTiming` per commit, so the rule is the row's own, from the
/// landings and the runs that the streaks and Health read (#704). A commit
/// whose runs were not read, or that the host can have deleted, counts with
/// its reason; one inside a push without runs has none.
fn window_took(
    tx: &Connection,
    reach: &Reach,
    off: &OffChain,
    chain: &ChainRuns,
    window: (i64, i64),
) -> Result<std::collections::BTreeMap<String, crate::landed::Took>> {
    window_tooks(reach, chain, off, |repo| run_lists(tx, repo), window)
}

/// `window_took` from what was read, in any order: SQLite promises none
/// without `ORDER BY`.
pub(super) fn window_tooks(
    reach: &Reach,
    chain: &ChainRuns,
    off: &OffChain,
    lists: impl Fn(i64) -> Result<RunLists>,
    window: (i64, i64),
) -> Result<std::collections::BTreeMap<String, crate::landed::Took>> {
    let off_runs = (BySeq::new(&off.runs), BySeq::new(&off.cut));
    let mut out = std::collections::BTreeMap::new();
    for (repo, r) in &reach.repos {
        let mut landings = r.in_window().peekable();
        if landings.peek().is_none() {
            continue;
        }
        let mut took = RepoTook::new(*repo, lists(*repo)?, r.retention_days, window)?;
        let of = LandingRunsOf {
            repo: *repo,
            on: chain.by_seq(*repo),
            off: &off_runs,
            place: off,
        };
        for l in landings {
            let (runs, cut) = of.of(l);
            took.add(l, runs, cut);
        }
        out.insert(r.name.clone(), took.took()?);
    }
    Ok(out)
}

/// One repo's landings of a window, for `window_took`.
struct RepoTook {
    repo_db_id: i64,
    lists: RunLists,
    retention: crate::ci::Retention,
    now_ms: i64,
    /// Where the times start: the window, the push list, and what the host
    /// keeps of its CI when that is known.
    from_ms: Option<i64>,
    timings: Vec<crate::landed::CiTiming>,
    /// The oldest landing with stored runs, and the oldest without any whose
    /// runs the host can have deleted: with a retention that is not known,
    /// the times start no earlier than the former when the latter is older.
    oldest_run: Option<i64>,
    oldest_gone: Option<i64>,
}

impl RepoTook {
    fn new(
        repo_db_id: i64,
        lists: RunLists,
        days: Option<i64>,
        (since_ms, now_ms): (i64, i64),
    ) -> Result<Self> {
        let retention = retention(days)?;
        let kept = (retention.days).map(|d| now_ms - i64::from(d) * 86_400_000);
        let start = lists.0.start_ms;
        Ok(Self {
            repo_db_id,
            lists,
            retention,
            now_ms,
            from_ms: start.map(|s| s.max(since_ms).max(kept.unwrap_or(since_ms))),
            timings: Vec::new(),
            oldest_run: None,
            oldest_gone: None,
        })
    }

    fn add(&mut self, of: &Reached, runs: &[&ChainRun], cut: &[&ChainRun]) {
        use crate::landed::{Actions, CiTiming, Covered};
        let none = runs.is_empty() && cut.is_empty();
        if none && !of.has_runs {
            return;
        }
        let landed_ms = of.at_ms;
        let covered = Covered::at(landed_ms, self.lists.0, self.lists.1);
        let timing = CiTiming::of(runs, cut, landed_ms, covered).kept(
            landed_ms,
            self.retention,
            self.now_ms,
        );
        let oldest = |o: Option<i64>| Some(o.map_or(landed_ms, |o| o.min(landed_ms)));
        // Only what an unread retention can have deleted moves the start: a
        // known one is in `from_ms` already.
        if timing.actions == Actions::Expired && self.retention.days.is_none() {
            self.oldest_gone = oldest(self.oldest_gone);
        } else if !none && covered.push {
            self.oldest_run = oldest(self.oldest_run);
        }
        self.timings.push(timing);
    }

    fn took(self) -> Result<crate::landed::Took> {
        let from = match (self.oldest_gone, self.oldest_run) {
            (Some(gone), Some(run)) if gone < run => self.from_ms.map(|f| f.max(run)),
            _ => self.from_ms,
        };
        let repo = u64::try_from(self.repo_db_id)
            .map_err(|_| corrupt("repo ID", &self.repo_db_id.to_string()))?;
        Ok(crate::landed::Took {
            from_ms: from,
            ..crate::landed::Took::of(repo, &self.timings)
        })
    }
}

/// Repos of `ids` whose CI retention was not read since `checked_before_ms`
/// (NEX-75), longest unread first, at most `limit`.
pub(super) fn retention_due(
    conn: &Connection,
    ids: &[u64],
    checked_before_ms: i64,
    limit: usize,
) -> Result<Vec<(u64, String)>> {
    let ids = serde_json::to_string(ids).expect("numbers serialize");
    let mut stmt = conn
        .prepare_cached(
            "SELECT repo_db_id, full_name FROM repos
             WHERE repo_db_id IN (SELECT value FROM json_each(?1))
               AND coalesce(ci_retention_checked_ms, 0) < ?2
             ORDER BY coalesce(ci_retention_checked_ms, 0), repo_db_id
             LIMIT ?3",
        )
        .map_err(|e| Error::cache("prepare retention due", e))?;
    let rows = stmt
        .query_map(params![ids, checked_before_ms, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| Error::cache("read retention due", e))?;
    rows.map(|r| {
        let (id, name) = r.map_err(|e| Error::cache("read retention due", e))?;
        Ok((positive(id, "repo ID")?, name))
    })
    .collect()
}

/// A PR's stored commit list and the files read for its commits (NEX-33),
/// in one read transaction. A PR that is not stored has neither.
pub(super) fn xray(conn: &Connection, host: &Host, id: &PrId) -> Result<crate::xray::Stored> {
    use crate::xray::{Commit, CommitFile, CommitFiles, CommitList, LineCounts, Stored};
    if &id.host != host {
        return Ok(Stored::default());
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let count = |v: i64, what: &str| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
    let list = tx
        .query_row(
            "SELECT l.pr_pk, l.head_oid, l.total, l.fetched_at_ms
             FROM pr_commit_lists l JOIN pull_requests p ON p.pk = l.pr_pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read a commit list", e))?;
    let Some((pk, head_oid, total, fetched_at_ms)) = list else {
        tx.commit().map_err(|e| Error::cache("end read", e))?;
        return Ok(Stored::default());
    };
    let mut stmt = tx
        .prepare_cached(
            "SELECT oid, headline, author_name, author_login, authored_at_ms, committed_at_ms,
                    additions, deletions, changed_files, facts_known, ci_state, parent_count,
                    first_parent
             FROM pr_commit_list_commits WHERE pr_pk = ?1 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare a commit list", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((
                (
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                ),
                (
                    r.get::<_, bool>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ),
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read a commit list", e))?;
    let mut commits = Vec::with_capacity(rows.len());
    for ((oid, headline, name, login, authored, committed, adds, dels, files), facts) in rows {
        let (known, ci, parents, first_parent) = facts;
        let facts = match (known, parents) {
            (true, Some(n)) => Some(crate::xray::CommitFacts {
                ci: ci.as_deref().map(ci_state).transpose()?,
                parent_count: count(n, "parent count")?,
                first_parent,
            }),
            _ => None,
        };
        commits.push(Commit {
            oid,
            headline,
            author_name: name,
            author_login: login,
            authored_at_ms: authored,
            committed_at_ms: committed,
            additions: count(adds, "additions")?,
            deletions: count(dels, "deletions")?,
            changed_files: files.map(|n| count(n, "changed files")).transpose()?,
            facts,
        });
    }
    drop(stmt);
    // The files of the listed commits, read so far.
    let mut files: std::collections::BTreeMap<String, CommitFiles> = Default::default();
    let mut lists = tx
        .prepare_cached(
            "SELECT f.oid, f.complete, f.fetched_at_ms, f.patches FROM commit_file_lists f
             JOIN pr_commit_list_commits c ON c.oid = f.oid AND c.pr_pk = ?1
             WHERE f.repo_db_id = ?2",
        )
        .map_err(|e| Error::cache("prepare commit files", e))?;
    let read = lists
        .query_map(params![pk, to_i64(id.repo_db_id, "repo ID")?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read commit files", e))?;
    drop(lists);
    let mut stmt = tx
        .prepare_cached(
            "SELECT path, previous_path, status, additions, deletions FROM commit_files
             WHERE repo_db_id = ?1 AND oid = ?2 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare commit files", e))?;
    // Without the patches' text: the tree shows counts only (NEX-258).
    for (oid, complete, fetched_at_ms, _patches) in read {
        let rows = stmt
            .query_map(params![to_i64(id.repo_db_id, "repo ID")?, oid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(|e| Error::cache("read commit files", e))?;
        let mut list = Vec::with_capacity(rows.len());
        for (path, previous_path, status, adds, dels) in rows {
            // The schema keeps both counts or neither (NULL: none given).
            let lines = match (adds, dels) {
                (Some(a), Some(d)) => Some(LineCounts {
                    additions: count(a, "additions")?,
                    deletions: count(d, "deletions")?,
                }),
                _ => None,
            };
            list.push(CommitFile {
                path,
                previous_path,
                status: crate::diff::FileStatus::parse(&status),
                lines,
                patch: None,
            });
        }
        files.insert(
            oid,
            CommitFiles {
                files: list,
                complete,
                fetched_at_ms,
                // This read leaves the patches' text out: `commit_patches`.
                patches: false,
            },
        );
    }
    drop(stmt);
    let facts = version_facts(&tx, pk)?;
    let list = CommitList {
        head_oid,
        commits,
        total: count(total, "commit total")?,
        fetched_at_ms,
        versions: facts,
    };
    let versions = match &list.versions {
        Some(facts) => {
            let branch = branch_pushes(&tx, pk)?;
            let mine = my_review(&tx, pk)?;
            Some(crate::xray::Versions::derive(
                &list,
                facts,
                branch.as_ref(),
                &mine,
            ))
        }
        None => None,
    };
    let left = base_change_left(&tx, pk)?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    // Each version's step from the one before it (NEX-346): stored
    // compares only. A compare of two commits never changes, so each is
    // read whole in its own transaction.
    let mut steps = std::collections::BTreeMap::new();
    if let Some(vs) = &versions {
        for v in 0..vs.versions.len() {
            let Some(p) = vs.previous(v) else { continue };
            let (Some(a), Some(b)) = (&vs.versions[p].head, &vs.versions[v].head) else {
                continue;
            };
            if let Some(c) = version_compare(conn, host, id, a, b)? {
                steps.insert((a.clone(), b.clone()), crate::xray::compare::Step::of(&c));
            }
        }
    }
    Ok(Stored {
        commits: Some(list),
        files,
        versions,
        steps,
        left,
    })
}

/// The commits that left the PR at each base change gic saw (NEX-427),
/// by GitHub's event ID, in the order of the list before. A base change
/// not here: not known.
fn base_change_left(
    conn: &Connection,
    pk: i64,
) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT r.event_id, l.oid FROM pr_base_change_reads r
             LEFT JOIN pr_base_change_left l ON l.pr_pk = r.pr_pk AND l.event_id = r.event_id
             WHERE r.pr_pk = ?1 ORDER BY r.event_id, l.position",
        )
        .map_err(|e| Error::cache("prepare commits that left", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read commits that left", e))?;
    let mut left = std::collections::BTreeMap::<String, Vec<String>>::new();
    for (event, oid) in rows {
        let oids = left.entry(event).or_default();
        oids.extend(oid);
    }
    Ok(left)
}

fn ci_state(s: &str) -> Result<crate::xray::versions::CiState> {
    crate::xray::versions::CiState::parse(s).ok_or_else(|| corrupt("CI state", s))
}

/// The versions part of a stored commit list read (NEX-233); `None`: the
/// list was stored before gic read versions.
fn version_facts(conn: &Connection, pk: i64) -> Result<Option<crate::xray::versions::Facts>> {
    use crate::xray::versions::{EventKind, Facts, Review, ReviewState, TimelineEvent};
    let count = |v: i64, what: &str| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
    let read = conn
        .query_row(
            "SELECT base_oid, opened_at_ms, events_listed, events_total, reviews_listed,
                    reviews_total, base_ref
             FROM pr_version_reads WHERE pr_pk = ?1",
            [pk],
            |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, Option<String>>(6)?),
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read a version read", e))?;
    let Some(((base_oid, base_ref), opened_at_ms, el, et, rl, rt)) = read else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT event_id, kind, occurred_at_ms, actor_login, before_oid, before_headline,
                    before_ci, after_oid, after_ci, from_ref, to_ref, automatic
             FROM pr_timeline_events WHERE pr_pk = ?1 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare timeline events", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                (
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, bool>(11)?,
                ),
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read timeline events", e))?;
    let mut events = Vec::with_capacity(rows.len());
    for (id, kind, at_ms, actor, before, before_headline, before_ci, after, after_ci, refs) in rows
    {
        let (from_ref, to_ref, automatic) = refs;
        events.push(TimelineEvent {
            kind: EventKind::parse(&kind).ok_or_else(|| corrupt("timeline event kind", &kind))?,
            id,
            at_ms,
            actor,
            before,
            before_headline,
            before_ci: before_ci.as_deref().map(ci_state).transpose()?,
            after,
            after_ci: after_ci.as_deref().map(ci_state).transpose()?,
            from_ref,
            to_ref,
            automatic,
        });
    }
    let mut stmt = conn
        .prepare_cached(
            "SELECT review_id, author_login, state, submitted_at_ms, commit_oid
             FROM pr_version_reviews WHERE pr_pk = ?1 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare reviews", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read reviews", e))?;
    let mut reviews = Vec::with_capacity(rows.len());
    for (id, author, state, submitted_at_ms, commit) in rows {
        reviews.push(Review {
            state: ReviewState::parse(&state).ok_or_else(|| corrupt("review state", &state))?,
            id,
            author,
            submitted_at_ms,
            commit,
        });
    }
    Ok(Some(Facts {
        base_oid,
        base_ref,
        opened_at_ms,
        events,
        events_listed: count(el, "events listed")?,
        events_total: count(et, "events total")?,
        reviews,
        reviews_listed: count(rl, "reviews listed")?,
        reviews_total: count(rt, "reviews total")?,
    }))
}

/// The stored pushes of a PR's branch (NEX-233), when the branch is in
/// the PR's repo (`head_ref` is stored only then) and the event store
/// says from when it holds the repo's events whole: from
/// `complete_since_ms` to the last good sync. Only events from then on.
/// `None`: no such history.
fn branch_pushes(
    conn: &Connection,
    pk: i64,
) -> Result<Option<crate::xray::versions::BranchEvents>> {
    use crate::xray::versions::{BranchEvents, BranchPush, PushKind};
    let from = conn
        .query_row(
            "SELECT p.repo_db_id, 'refs/heads/' || p.head_ref, s.complete_since_ms,
                    s.last_success_ms
             FROM pull_requests p JOIN event_sync s ON s.repo_db_id = p.repo_db_id
             WHERE p.pk = ?1 AND p.head_ref IS NOT NULL AND s.complete_since_ms IS NOT NULL
               AND s.last_success_ms IS NOT NULL",
            [pk],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read a branch's event history", e))?;
    let Some((repo, git_ref, covered_from_ms, covered_to_ms)) = from else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT kind, before_oid, after_oid, actor_login, occurred_at_ms FROM events
             WHERE repo_db_id = ?1 AND occurred_at_ms >= ?2 AND git_ref = ?3
               AND kind IN ('push', 'force_push', 'branch_creation') AND after_oid IS NOT NULL
             ORDER BY occurred_at_ms, seq",
        )
        .map_err(|e| Error::cache("prepare branch pushes", e))?;
    let pushes = stmt
        .query_map(params![repo, covered_from_ms, git_ref], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read branch pushes", e))?
        .into_iter()
        .map(|(kind, before, after, actor, at_ms)| BranchPush {
            at_ms,
            kind: match kind.as_str() {
                "push" => PushKind::Push,
                "force_push" => PushKind::ForcePush,
                _ => PushKind::Created,
            },
            before,
            after: after.to_ascii_lowercase(),
            actor,
        })
        .collect();
    Ok(Some(BranchEvents {
        covered_from_ms,
        covered_to_ms,
        pushes,
    }))
}

/// My latest review of a PR, as its detail stored it (NEX-38).
fn my_review(conn: &Connection, pk: i64) -> Result<crate::xray::versions::MyReview> {
    use crate::xray::versions::MyReview;
    let row = conn
        .query_row(
            "SELECT my_review_known, my_review_oid, my_review_at_ms FROM pull_requests
             WHERE pk = ?1",
            [pk],
            |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read your review", e))?;
    Ok(match row {
        Some((true, Some(oid), Some(at_ms))) => MyReview::At {
            oid: oid.to_ascii_lowercase(),
            at_ms,
        },
        Some((true, None, _)) => MyReview::NoReview,
        _ => MyReview::NotKnown,
    })
}

/// Open PRs of a section whose file list is due (NEX-173): none stored
/// for the head and base the row holds. Node IDs, newest update first.
pub(super) fn files_due(conn: &Connection, section_key: &str, limit: usize) -> Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT p.node_id FROM section_members m
         JOIN pull_requests p ON p.pk = m.pr_pk
         LEFT JOIN pr_file_lists l ON l.pr_pk = p.pk
         WHERE m.section_key = ?1 AND p.state = 'open'
           AND p.head_sha IS NOT NULL AND p.base_ref IS NOT NULL
           AND (l.pr_pk IS NULL OR l.head_oid IS NOT p.head_sha OR l.base_ref IS NOT p.base_ref)
         ORDER BY p.updated_at_ms DESC, p.pk
         LIMIT ?2",
    )
    .and_then(|mut s| {
        s.query_map(
            params![section_key, i64::try_from(limit).unwrap_or(i64::MAX)],
            |r| r.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<String>>>()
    })
    .map_err(|e| Error::cache("read PRs whose files are due", e))
}

/// How many files the stored list of PR `pk` holds, and how many GitHub
/// counts, when `file_list` finds a list: one statement, without the
/// files (#932).
fn file_count(conn: &Connection, pk: i64) -> Result<Option<(u64, u64)>> {
    let row = conn
        .prepare_cached(
            "SELECT (SELECT count(*) FROM pr_file_list_files f WHERE f.pr_pk = l.pr_pk), l.total
             FROM pr_file_lists l JOIN pull_requests p ON p.pk = l.pr_pk
             WHERE l.pr_pk = ?1 AND l.head_oid = p.head_sha AND l.base_ref = p.base_ref",
        )
        .and_then(|mut s| {
            s.query_row([pk], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read a file list", e))?;
    let count = |v: i64, what: &str| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
    match row {
        None => Ok(None),
        Some((listed, total)) => Ok(Some((
            count(listed, "file count")?,
            count(total, "file total")?,
        ))),
    }
}

/// A PR's stored file list, only for the head and base its row holds
/// now (NEX-173); paths sorted.
fn file_list(conn: &Connection, pk: i64) -> Result<Option<crate::files::FileList>> {
    use crate::files::{ChangeType, ChangedFile, FileList};
    let head = conn
        .prepare_cached(
            "SELECT l.head_oid, l.base_ref, l.total, l.fetched_at_ms
             FROM pr_file_lists l JOIN pull_requests p ON p.pk = l.pr_pk
             WHERE l.pr_pk = ?1 AND l.head_oid = p.head_sha AND l.base_ref = p.base_ref",
        )
        .and_then(|mut s| {
            s.query_row([pk], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read a file list", e))?;
    let Some((head_oid, base_ref, total, fetched_at_ms)) = head else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT path, additions, deletions, change_type FROM pr_file_list_files
             WHERE pr_pk = ?1 ORDER BY path",
        )
        .map_err(|e| Error::cache("prepare a file list", e))?;
    let rows = stmt
        .query_map([pk], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| Error::cache("read a file list", e))?;
    let count = |v: i64, what: &str| u64::try_from(v).map_err(|_| corrupt(what, &v.to_string()));
    let mut files = Vec::new();
    for row in rows {
        let (path, additions, deletions, change) =
            row.map_err(|e| Error::cache("read a changed file", e))?;
        let change = change
            .map(|c| ChangeType::from_stored(&c).ok_or_else(|| corrupt("change type", &c)))
            .transpose()?;
        files.push(ChangedFile {
            path,
            additions: count(additions, "additions")?,
            deletions: count(deletions, "deletions")?,
            change,
        });
    }
    Ok(Some(FileList {
        head_oid,
        base_ref,
        files,
        total: count(total, "file total")?,
        fetched_at_ms,
    }))
}

/// "Open PRs in my world" (NEX-173): open PRs in a section. `o` is the
/// PR.
const IN_WORLD: &str = "o.state = 'open'
    AND EXISTS (SELECT 1 FROM section_members m WHERE m.pr_pk = o.pk)";
/// The stored file list `l` of the PR `o` holds for its head and base,
/// and is whole.
const LIST_HOLDS: &str = "l.head_oid = o.head_sha AND l.base_ref = o.base_ref
    AND l.listed = l.total";

/// One open PR's overlap with the other open PRs in my world on its repo
/// and base (NEX-173), from its own list `own`.
fn pr_overlap(
    conn: &Connection,
    host: &Host,
    pk: i64,
    pr: &PrSummary,
    own: &crate::files::FileList,
) -> Result<crate::overlap::ForPr> {
    let repo = to_i64(pr.id.repo_db_id, "repo ID")?;
    let base = own.base_ref.as_str();
    let (others, known): (i64, i64) = conn
        .prepare_cached(&format!(
            "SELECT count(*), coalesce(sum(l.pr_pk IS NOT NULL AND {LIST_HOLDS}), 0)
             FROM pull_requests o LEFT JOIN pr_file_lists l ON l.pr_pk = o.pk
             WHERE o.repo_db_id = ?1 AND o.base_ref = ?2 AND o.pk <> ?3 AND {IN_WORLD}"
        ))
        .and_then(|mut s| s.query_row(params![repo, base, pk], |r| Ok((r.get(0)?, r.get(1)?))))
        .map_err(|e| Error::cache("count the open PRs on a base", e))?;
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT o.pk, f2.path FROM pr_file_list_files f1
             JOIN pr_file_list_files f2 ON f2.path = f1.path AND f2.pr_pk <> f1.pr_pk
             JOIN pr_file_lists l ON l.pr_pk = f2.pr_pk
             JOIN pull_requests o ON o.pk = f2.pr_pk
             WHERE f1.pr_pk = ?1 AND o.repo_db_id = ?2 AND o.base_ref = ?3
               AND {LIST_HOLDS} AND {IN_WORLD}
             ORDER BY o.pk, f2.path"
        ))
        .map_err(|e| Error::cache("prepare shared files", e))?;
    let rows = stmt
        .query_map(params![pk, repo, base], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| Error::cache("read shared files", e))?;
    let mut shared: Vec<(i64, Vec<String>)> = Vec::new();
    for row in rows {
        let (other, path) = row.map_err(|e| Error::cache("read a shared file", e))?;
        match shared.last_mut() {
            Some((o, paths)) if *o == other => paths.push(path),
            _ => shared.push((other, vec![path])),
        }
    }
    drop(stmt);
    let sql = format!(
        "SELECT {LIST_COLUMNS} FROM pull_requests p
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         WHERE p.pk = ?1"
    );
    let mut with = Vec::with_capacity(shared.len());
    for (other, paths) in shared {
        let raw = conn
            .prepare_cached(&sql)
            .and_then(|mut s| s.query_row([other], |row| Ok(raw(row))))
            .map_err(|e| Error::cache("read an overlapping PR", e))?;
        with.push((raw?.into_summary(host)?, paths));
    }
    with.sort_by(|a, b| {
        b.1.len()
            .cmp(&a.1.len())
            .then(b.0.updated_at_ms.cmp(&a.0.updated_at_ms))
            .then(a.0.id.number.cmp(&b.0.id.number))
    });
    let others = usize::try_from(others).unwrap_or(0);
    let known = usize::try_from(known).unwrap_or(0);
    Ok(crate::overlap::ForPr {
        base: base.to_owned(),
        with,
        compared: known,
        not_known: others.saturating_sub(known),
        complete: own.complete(),
    })
}

/// The overlap map (NEX-173): open PRs in my world, of one repo or all,
/// grouped by the files they share. One read transaction.
pub(super) fn overlap_map(
    conn: &Connection,
    host: &Host,
    repo: Option<u64>,
    scope: Option<&crate::scope::Scope>,
    now_ms: i64,
) -> Result<crate::overlap::Map> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let (mut inputs, problems) = open_inputs(&tx, host, repo)?;
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    let all = inputs.len();
    if let Some(scope) = scope {
        inputs.retain(|i| scope.holds(&i.pr.pr_ref.full_name));
    }
    let outside = all - inputs.len();
    Ok(crate::overlap::Map {
        outside,
        ..crate::overlap::map(inputs, now_ms, problems)
    })
}

/// The open PRs in my world, of every repo or one, each with its files
/// for its head and base or why they are not known (NEX-173), and why
/// the last file-list read of a section failed.
fn open_inputs(
    tx: &Connection,
    host: &Host,
    repo: Option<u64>,
) -> Result<(Vec<crate::overlap::Input>, Vec<String>)> {
    use crate::overlap::{Files, Input, Why};
    let repo = repo.map(|r| to_i64(r, "repo ID")).transpose()?;
    let sql = format!(
        "SELECT {LIST_COLUMNS}, o.pk,
                l.pr_pk IS NOT NULL AND l.head_oid = o.head_sha AND l.base_ref = o.base_ref,
                l.listed, l.total, l.fetched_at_ms
         FROM pull_requests o
         JOIN pull_requests p ON p.pk = o.pk
         JOIN repos r ON r.repo_db_id = p.repo_db_id
         LEFT JOIN pr_file_lists l ON l.pr_pk = o.pk
         WHERE {IN_WORLD} AND (?1 IS NULL OR o.repo_db_id = ?1)
         ORDER BY o.updated_at_ms DESC, o.pk DESC"
    );
    let mut stmt = tx
        .prepare_cached(&sql)
        .map_err(|e| Error::cache("prepare the overlap map", e))?;
    let rows = stmt
        .query_map(params![repo], |row| {
            let c = COLUMN_COUNT;
            Ok((
                raw(row),
                row.get::<_, i64>(c)?,
                row.get::<_, Option<bool>>(c + 1)?,
                row.get::<_, Option<i64>>(c + 2)?,
                row.get::<_, Option<i64>>(c + 3)?,
                row.get::<_, Option<i64>>(c + 4)?,
            ))
        })
        .map_err(|e| Error::cache("read the overlap map", e))?;
    let mut read = Vec::new();
    for row in rows {
        read.push(row.map_err(|e| Error::cache("read an open PR", e))?);
    }
    drop(stmt);
    let mut paths = tx
        .prepare_cached("SELECT path FROM pr_file_list_files WHERE pr_pk = ?1 ORDER BY path")
        .map_err(|e| Error::cache("prepare changed files", e))?;
    let mut inputs = Vec::with_capacity(read.len());
    for (raw, pk, holds, listed, total, fetched) in read {
        let pr = raw?.into_summary(host)?;
        let base = pr.details.as_ref().and_then(|d| d.base_ref.clone());
        let head = pr.details.as_ref().and_then(|d| d.head_sha.as_ref());
        let files = match (holds, listed, total, fetched) {
            _ if base.is_none() || head.is_none() => Err(Why::NoBase),
            (Some(true), Some(listed), Some(total), Some(fetched_at_ms)) => {
                if listed < total {
                    Err(Why::Cut {
                        listed: u64::try_from(listed).unwrap_or(0),
                        total: u64::try_from(total).unwrap_or(0),
                    })
                } else {
                    let list = paths
                        .query_map([pk], |r| r.get::<_, String>(0))
                        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<String>>>())
                        .map_err(|e| Error::cache("read changed files", e))?;
                    Ok(Files {
                        paths: list,
                        fetched_at_ms,
                    })
                }
            }
            _ => Err(Why::NotRead),
        };
        inputs.push(Input { pr, base, files });
    }
    drop(paths);
    let problems = tx
        .prepare_cached(
            "SELECT DISTINCT files_error FROM sync_state
             WHERE files_error IS NOT NULL AND scope LIKE 'section:%' ORDER BY 1",
        )
        .and_then(|mut s| {
            s.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .map_err(|e| Error::cache("read file-list errors", e))?;
    Ok((inputs, problems))
}

/// A stored compare of two versions of PR `id` (NEX-233), by their
/// heads; `None`: not compared yet.
pub(super) fn version_compare(
    conn: &Connection,
    host: &Host,
    id: &PrId,
    a: &str,
    b: &str,
) -> Result<Option<crate::xray::compare::Compare>> {
    use crate::xray::compare::{Compare, CompareFile, How, Lines};
    if &id.host != host {
        return Ok(None);
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let head = tx
        .query_row(
            "SELECT c.pr_pk, c.base_oid, c.a_base, c.b_base, c.how, c.complete, c.fetched_at_ms,
                    c.own_complete
             FROM version_compares c JOIN pull_requests p ON p.pk = c.pr_pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2 AND c.a_oid = ?3 AND c.b_oid = ?4",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?,
                a,
                b
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<bool>>(7)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read a compare", e))?;
    let Some((pk, base_oid, a_base, b_base, how, complete, fetched_at_ms, own_complete)) = head
    else {
        tx.commit().map_err(|e| Error::cache("end read", e))?;
        return Ok(None);
    };
    let how = How::parse(&how).ok_or_else(|| corrupt("compare kind", &how))?;
    let count = |v: Option<i64>| {
        v.map(|v| u64::try_from(v).map_err(|_| corrupt("line count", &v.to_string())))
            .transpose()
    };
    let mut stmt = tx
        .prepare_cached(
            "SELECT path, previous_path, status, is_dir, a_blob, b_blob, additions, deletions,
                    no_count, from_base, own_additions, own_deletions, was_additions,
                    was_deletions
             FROM version_compare_files
             WHERE pr_pk = ?1 AND a_oid = ?2 AND b_oid = ?3 ORDER BY position",
        )
        .map_err(|e| Error::cache("prepare a compare's files", e))?;
    let rows = stmt
        .query_map(params![pk, a, b], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<bool>>(9)?,
                [
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<i64>>(12)?,
                    r.get::<_, Option<i64>>(13)?,
                ],
            ))
        })
        .map_err(|e| Error::cache("read a compare's files", e))?;
    let mut files = Vec::new();
    for row in rows {
        let (
            path,
            previous_path,
            status,
            dir,
            a_blob,
            b_blob,
            adds,
            dels,
            no_count,
            from_base,
            own,
        ) = row.map_err(|e| Error::cache("read a compared file", e))?;
        // After a new base: the PR's own change at each version (NEX-247).
        let own = match own.map(count) {
            [
                Ok(Some(add)),
                Ok(Some(del)),
                Ok(Some(was_add)),
                Ok(Some(was_del)),
            ] => Some(crate::xray::compare::Own {
                now: crate::xray::compare::Size {
                    additions: add,
                    deletions: del,
                },
                was: crate::xray::compare::Size {
                    additions: was_add,
                    deletions: was_del,
                },
            }),
            [Ok(None), Ok(None), Ok(None), Ok(None)] => None,
            _ => return Err(corrupt("own change counts", &format!("{own:?}"))),
        };
        let lines = Lines::from_columns(count(adds)?, count(dels)?, no_count.as_deref(), own)
            .ok_or_else(|| corrupt("line counts", no_count.as_deref().unwrap_or("")))?;
        files.push(CompareFile {
            path,
            previous_path,
            status: crate::diff::FileStatus::parse(&status),
            dir,
            a_blob,
            b_blob,
            lines,
            from_base,
        });
    }
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Some(Compare {
        a: a.to_owned(),
        b: b.to_owned(),
        base_oid,
        a_base,
        b_base,
        how,
        files,
        complete,
        fetched_at_ms,
        own_complete,
    }))
}

/// What the cache holds for `:xray path` (NEX-234): the repo's facts and
/// the path's kind, the merged window, the open PRs of my sections with
/// their files, the merged PRs from `from_ms` on that touched the path
/// (or may have: cut lists), and the landed rows of their merges.
pub(super) fn path_stored(
    conn: &Connection,
    host: &Host,
    full_name: &str,
    path: &str,
    from_ms: i64,
) -> Result<crate::xray::path::Stored> {
    use crate::xray::path::{OwnersFile, PathKind, Stored, StoredFacts, Window};
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let Some(repo_id) = repo_id(&tx, full_name)? else {
        return Ok(Stored::default());
    };
    let repo = to_i64(repo_id, "repo ID")?;
    #[allow(clippy::type_complexity)]
    let facts: Option<(
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    )> = tx
        .query_row(
            "SELECT branch, owners, owners_place, owners_text, owner_errors, fetched_at_ms
             FROM path_facts WHERE repo_db_id = ?1",
            [repo],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read path facts", e))?;
    let kind: Option<(String, i64)> = tx
        .query_row(
            "SELECT kind, fetched_at_ms FROM path_kinds WHERE repo_db_id = ?1 AND path = ?2",
            params![repo, path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read a path's kind", e))?;
    let bad = |what: &str| Error::Internal(format!("stored path facts hold a bad {what}"));
    let facts = match facts {
        None => None,
        Some((branch, owners, place, text, errors, fetched_at_ms)) => {
            let owners = match (owners.as_str(), place, text) {
                ("none", _, _) => OwnersFile::None,
                ("text", Some(place), Some(text)) => OwnersFile::Text { place, text },
                ("too_large", Some(place), _) => OwnersFile::Unreadable {
                    place,
                    why: "too_large",
                },
                ("binary", Some(place), _) => OwnersFile::Unreadable {
                    place,
                    why: "binary",
                },
                _ => return Err(bad("CODEOWNERS state")),
            };
            let owner_errors = errors
                .map(|e| serde_json::from_str::<Vec<u32>>(&e).map_err(|_| bad("error list")))
                .transpose()?;
            Some(StoredFacts {
                branch,
                kind: kind
                    .as_ref()
                    .map(|(k, at)| {
                        PathKind::parse(k)
                            .map(|k| (k, *at))
                            .ok_or_else(|| bad("path kind"))
                    })
                    .transpose()?,
                owners,
                owner_errors,
                fetched_at_ms,
            })
        }
    };
    let branch = facts.as_ref().and_then(|f| f.branch.clone());
    let window = match &branch {
        None => None,
        Some(b) => tx
            .query_row(
                "SELECT from_ms, to_ms, fetched_at_ms FROM merged_windows
                 WHERE repo_db_id = ?1 AND branch = ?2",
                params![repo, b],
                |r| {
                    Ok(Window {
                        from_ms: r.get(0)?,
                        to_ms: r.get(1)?,
                        fetched_at_ms: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::cache("read the merged window", e))?,
    };
    let (open, open_problems) = open_inputs(&tx, host, Some(repo_id))?;
    let (merged, merged_cut) = match &branch {
        None => (Vec::new(), Vec::new()),
        Some(b) => merged_on_path(&tx, repo, b, path, from_ms)?,
    };
    let oids: Vec<&str> = merged
        .iter()
        .filter_map(|p| p.merge_oid.as_deref())
        .collect();
    let landed = if oids.is_empty() {
        Vec::new()
    } else {
        let json = serde_json::to_string(&oids).map_err(|e| Error::Internal(e.to_string()))?;
        landed_rows(
            &tx,
            "WHERE c.repo_db_id = ?1 AND c.oid IN (SELECT value FROM json_each(?2))",
            "",
            params![repo, json],
            &mut RowFacts::default(),
            Streaks::All,
        )?
    };
    // Open PRs whose cut list names the path touch it (rule 37: a cut
    // list counts only for the PR's head and base).
    let mut open_cut_touching = std::collections::HashMap::new();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT f.path, l.fetched_at_ms FROM pr_file_list_files f
                 JOIN pr_file_lists l ON l.pr_pk = f.pr_pk
                 JOIN pull_requests p ON p.pk = f.pr_pk
                 WHERE p.repo_db_id = ?1 AND p.number = ?2
                   AND (f.path = ?3 OR (f.path >= ?3 || '/' AND f.path < ?3 || '0'))
                 ORDER BY f.path",
            )
            .map_err(|e| Error::cache("prepare cut file lists", e))?;
        for i in &open {
            if !matches!(i.files, Err(crate::overlap::Why::Cut { .. })) {
                continue;
            }
            let number = to_i64(i.pr.id.number, "PR number")?;
            let rows: Vec<(String, i64)> = stmt
                .query_map(params![repo, number, path], |r| Ok((r.get(0)?, r.get(1)?)))
                .and_then(|rows| rows.collect::<rusqlite::Result<_>>())
                .map_err(|e| Error::cache("read a cut file list", e))?;
            if let Some(at) = rows.first().map(|r| r.1) {
                let paths = rows.into_iter().map(|r| r.0).collect();
                open_cut_touching.insert((i.pr.id.repo_db_id, i.pr.id.number), (paths, at));
            }
        }
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Stored {
        open_cut_touching,
        repo_id: Some(repo_id),
        facts,
        window,
        open,
        open_problems,
        merged,
        merged_cut,
        landed: landed.into_iter().map(|r| (r.oid.clone(), r)).collect(),
    })
}

/// The merged PRs into `branch` from `from_ms` on that touched `path`,
/// newest merge first, with all their files; and those whose cut list
/// does not name it.
fn merged_on_path(
    tx: &Connection,
    repo: i64,
    branch: &str,
    path: &str,
    from_ms: i64,
) -> Result<(
    Vec<crate::xray::path::MergedPr>,
    Vec<crate::xray::path::MergedPr>,
)> {
    use crate::xray::path::{MergedPr, Review};
    // A file is the path, or under it: `path/` up to `path0` ('0' comes
    // after '/'), so the index on (repo, path) serves both.
    let touching = "EXISTS (SELECT 1 FROM merged_pr_files f
        WHERE f.repo_db_id = m.repo_db_id AND f.number = m.number
          AND (f.path = ?3 OR (f.path >= ?3 || '/' AND f.path < ?3 || '0')))";
    let sql = format!(
        "SELECT m.number, m.title, m.author_login, m.merged_at_ms, m.merge_oid, m.total,
                m.reviews_json, m.reviews_total, {touching}, m.author_kind
         FROM merged_prs m
         WHERE m.repo_db_id = ?1 AND m.branch = ?2 AND m.merged_at_ms >= ?4
           AND ({touching} OR m.listed < m.total)
         ORDER BY m.merged_at_ms DESC, m.number DESC"
    );
    let mut stmt = tx
        .prepare_cached(&sql)
        .map_err(|e| Error::cache("prepare merged PRs on a path", e))?;
    let rows = stmt
        .query_map(params![repo, branch, path, from_ms], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, bool>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })
        .map_err(|e| Error::cache("read merged PRs on a path", e))?;
    let mut read = Vec::new();
    for row in rows {
        read.push(row.map_err(|e| Error::cache("read a merged PR", e))?);
    }
    drop(stmt);
    let mut files = tx
        .prepare_cached(
            "SELECT path FROM merged_pr_files WHERE repo_db_id = ?1 AND number = ?2 ORDER BY path",
        )
        .map_err(|e| Error::cache("prepare merged PR files", e))?;
    let (mut on, mut cut) = (Vec::new(), Vec::new());
    for (
        number,
        title,
        author,
        merged_at_ms,
        merge_oid,
        total,
        reviews,
        reviews_total,
        touches,
        kind,
    ) in read
    {
        let list: Vec<String> = files
            .query_map(params![repo, number], |r| r.get(0))
            .and_then(|rows| rows.collect::<rusqlite::Result<_>>())
            .map_err(|e| Error::cache("read merged PR files", e))?;
        let reviews: Vec<serde_json::Value> = serde_json::from_str(&reviews)
            .map_err(|_| Error::Internal("stored reviews are not a list".into()))?;
        let pr = MergedPr {
            number: positive(number, "PR number")?,
            title,
            author,
            author_kind: stored_kind(kind.as_deref())?,
            merged_at_ms,
            merge_oid,
            files: list,
            files_total: u64::try_from(total).unwrap_or(0),
            reviews: reviews
                .iter()
                .map(|v| Review {
                    login: v["login"].as_str().map(str::to_owned),
                    kind: json_kind(&v["kind"]).unwrap_or(gic_proto::AuthorKind::Unknown),
                    state: v["state"].as_str().unwrap_or_default().to_owned(),
                    at_ms: v["at_ms"].as_i64(),
                })
                .collect(),
            reviews_total: u64::try_from(reviews_total).unwrap_or(0),
        };
        if touches {
            on.push(pr);
        } else {
            cut.push(pr);
        }
    }
    Ok((on, cut))
}

/// Who reviewed merged PRs that touched the PR's files (#676), from the
/// stored path x-ray history, in one read. The files are the PR's first
/// `PATH_FILES`, from its diff or its file list, only as stored for its
/// head. A file matches by its exact path. A merged PR whose list is cut
/// counts only for the files it lists: what it leaves out is not known.
/// People only: a bot's review and a review by the merged PR's author do
/// not count.
pub(super) fn path_history(
    conn: &Connection,
    host: &Host,
    id: &PrId,
) -> Result<crate::review::PathHistory> {
    use crate::review::{PATH_FILES, PathHistory, PathReviewer, path_order};
    if &id.host != host {
        return Ok(PathHistory::NoFiles);
    }
    let repo = to_i64(id.repo_db_id, "repo ID")?;
    let number = to_i64(id.number, "PR number")?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let window = tx
        .query_row(
            "SELECT branch, from_ms FROM merged_windows WHERE repo_db_id = ?1",
            [repo],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read the merged window", e))?;
    let Some((branch, from_ms)) = window else {
        return Ok(PathHistory::NoHistory);
    };
    let pr = tx
        .query_row(
            "SELECT p.pk, p.author_login,
               (SELECT d.files_total FROM pr_diffs d
                WHERE d.pr_pk = p.pk AND d.head_oid = p.head_sha),
               (SELECT l.total FROM pr_file_lists l
                WHERE l.pr_pk = p.pk AND l.head_oid = p.head_sha AND l.base_ref = p.base_ref)
             FROM pull_requests p WHERE p.repo_db_id = ?1 AND p.number = ?2",
            params![repo, number],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read the PR", e))?;
    let Some((pk, author, diff_total, list_total)) = pr else {
        return Ok(PathHistory::NoFiles);
    };
    let limit = i64::try_from(PATH_FILES).unwrap_or(i64::MAX);
    let (sql, total) = match (diff_total, list_total) {
        (Some(t), _) => (
            "SELECT path FROM pr_diff_files WHERE pr_pk = ?1 ORDER BY position LIMIT ?2",
            t,
        ),
        (None, Some(t)) => (
            "SELECT path FROM pr_file_list_files WHERE pr_pk = ?1 ORDER BY path LIMIT ?2",
            t,
        ),
        (None, None) => return Ok(PathHistory::NoFiles),
    };
    let paths: Vec<String> = tx
        .prepare_cached(sql)
        .and_then(|mut s| {
            s.query_map(params![pk, limit], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|e| Error::cache("read the PR's files", e))?;
    let json = serde_json::to_string(&paths).map_err(|e| Error::Internal(e.to_string()))?;
    let mut stmt = tx
        .prepare_cached(PATH_REVIEWERS_SQL)
        .map_err(|e| Error::cache("prepare path reviewers", e))?;
    let mut people: Vec<PathReviewer> = stmt
        .query_map(params![repo, branch, json, from_ms, number], |r| {
            Ok(PathReviewer {
                login: r.get(0)?,
                files: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                last_at_ms: r.get(2)?,
            })
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<_>>())
        .map_err(|e| Error::cache("read path reviewers", e))?;
    drop(stmt);
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    path_order(&mut people);
    Ok(PathHistory::Read {
        from_ms,
        files: paths.len() as u64,
        files_total: u64::try_from(total).unwrap_or(0),
        author,
        people,
    })
}

/// Each person who reviewed a merged PR that lists one of the files in
/// `?3` (a JSON list): the files, the latest review. `?1` repo, `?2` the
/// window's branch, `?4` its start, `?5` the PR itself. The index on
/// (repo, path) finds the merged PRs of each file. `CROSS JOIN` keeps
/// that order: else SQLite can walk every merged PR of the window first.
pub(super) const PATH_REVIEWERS_SQL: &str = "
WITH asked(path) AS (SELECT DISTINCT value FROM json_each(?3)),
rev(path, login, at_ms) AS (
  SELECT f.path, json_extract(j.value, '$.login'), json_extract(j.value, '$.at_ms')
  FROM asked a
  CROSS JOIN merged_pr_files f ON f.repo_db_id = ?1 AND f.path = a.path
  CROSS JOIN merged_prs m ON m.repo_db_id = f.repo_db_id AND m.number = f.number
  CROSS JOIN json_each(m.reviews_json) j
  WHERE m.branch = ?2 AND m.merged_at_ms >= ?4 AND m.number <> ?5
    AND json_extract(j.value, '$.kind') = 'user'
    AND json_extract(j.value, '$.login') IS NOT NULL
    AND (m.author_login IS NULL
         OR lower(m.author_login) <> lower(json_extract(j.value, '$.login'))))
SELECT min(login), count(DISTINCT path), max(at_ms)
FROM rev GROUP BY lower(login)";

/// A PR's stored base drift row for its head and base (`base_drift`),
/// before the chain and the PRs are read: the open PR's drift read
/// decides on it alone (#932).
enum DriftRow {
    /// No facts for this head and base, and a failed read of them.
    NotRead(Option<crate::drift::Failure>),
    /// The facts, a failed read of this head and base, and a failed
    /// read of the PRs.
    Read {
        facts: Box<crate::drift::Facts>,
        failure: Option<crate::drift::Failure>,
        prs_failure: Option<crate::drift::Failure>,
    },
}

/// The drift row of PR `pk` for `target`, in one statement. A failure
/// is for the head and base it asked about (NEX-410).
fn drift_row(conn: &Connection, pk: i64, target: &crate::drift::Target) -> Result<DriftRow> {
    use crate::drift::{Facts, Failure, MergeBase};
    type Row = (
        (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
        (
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
        (Option<String>, Option<i64>, Option<String>, Option<String>),
        (Option<String>, Option<i64>),
    );
    let row: Option<Row> = conn
        .prepare_cached(
            "SELECT head_oid, base_ref, default_branch, tip_oid, tip_at_ms, merge_base_oid,
                    merge_base_at_ms, host_commits, fetched_at_ms, error, error_at_ms,
                    error_head_oid, error_base_ref, prs_error, prs_error_at_ms
             FROM pr_base_drift WHERE pr_pk = ?1",
        )
        .and_then(|mut s| {
            s.query_row([pk], |r| {
                Ok((
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?),
                    (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?),
                    (r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?),
                    (r.get(13)?, r.get(14)?),
                ))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read base drift", e))?;
    let Some((
        (head, base, default, tip),
        (tip_at, mb, mb_at, commits, fetched),
        (error, error_at, error_head, error_base),
        (prs_error, prs_error_at),
    )) = row
    else {
        return Ok(DriftRow::NotRead(None));
    };
    // A failure is for the head and base it asked about (NEX-410): one
    // for an older head is not this head's, nor is one stored before
    // gic kept the head.
    let failure = error
        .zip(error_at)
        .filter(|_| {
            error_head.as_deref() == Some(target.head_oid.as_str())
                && error_base.as_deref() == Some(target.base_ref.as_str())
        })
        .map(|(code, at_ms)| Failure { code, at_ms });
    let prs_failure = prs_error
        .zip(prs_error_at)
        .map(|(code, at_ms)| Failure { code, at_ms });
    let facts = match (head, base, default, tip, mb, commits, fetched) {
        (
            Some(head_oid),
            Some(base_ref),
            Some(default_branch),
            Some(tip_oid),
            Some(mb),
            Some(n),
            Some(at),
        ) if head_oid == target.head_oid && base_ref == target.base_ref => Facts {
            head_oid,
            base_ref,
            read: MergeBase {
                default_branch,
                tip_oid,
                tip_at_ms: tip_at,
                merge_base_oid: mb,
                merge_base_at_ms: mb_at,
                host_commits: u64::try_from(n)
                    .map_err(|_| corrupt("commit count", &n.to_string()))?,
            },
            fetched_at_ms: at,
        },
        _ => return Ok(DriftRow::NotRead(failure)),
    };
    Ok(DriftRow::Read {
        facts: Box::new(facts),
        failure,
        prs_failure,
    })
}

/// A PR's base drift as stored (NEX-387), for an open PR with a head and
/// base: `None` for any other PR. Facts read for another head or base
/// are not shown: the merge base may have moved with them.
fn base_drift(
    conn: &Connection,
    pk: i64,
    summary: &PrSummary,
    own: Option<&crate::files::FileList>,
) -> Result<Option<crate::drift::Drift>> {
    use crate::drift::{Drift, Own};
    let Some(target) = crate::drift::Target::of(summary) else {
        return Ok(None);
    };
    let (facts, failure, prs_failure) = match drift_row(conn, pk, &target)? {
        DriftRow::NotRead(failed) => return Ok(Some(Drift::NotRead { failed })),
        DriftRow::Read {
            facts,
            failure,
            prs_failure,
        } => (*facts, failure, prs_failure),
    };
    let failed = failure.filter(|f| f.at_ms >= facts.fetched_at_ms);
    let repo = to_i64(target.id.repo_db_id, "repo ID")?;
    let chain = drift_chain(conn, repo, &facts)?;
    let window: Option<(i64, i64)> = conn
        .query_row(
            "SELECT from_ms, to_ms FROM merged_windows WHERE repo_db_id = ?1 AND branch = ?2",
            params![repo, facts.read.default_branch],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read the merged window", e))?;
    let stored = if crate::drift::not_known(&facts).is_some() {
        Vec::new()
    } else {
        drift_prs(conn, repo, &facts, chain.as_ref(), own)?
    };
    let own = Own {
        known: own.is_some(),
        complete: own.is_some_and(crate::files::FileList::complete),
    };
    let mut moved = crate::drift::moved(&facts, chain, window, stored, own, failed);
    moved.prs_failed = prs_failure.filter(|f| f.at_ms >= facts.fetched_at_ms);
    Ok(Some(Drift::Read(Box::new(moved))))
}

/// The stored first-parent chain from the merge base to the tip, when
/// the base is the branch the landed sync walks and the chain holds both
/// (NEX-387).
fn drift_chain(
    conn: &Connection,
    repo: i64,
    facts: &crate::drift::Facts,
) -> Result<Option<crate::drift::ChainRange>> {
    let walked: Option<Option<String>> = conn
        .query_row(
            "SELECT branch FROM landed_sync WHERE repo_db_id = ?1",
            [repo],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read landed sync", e))?;
    if walked.flatten().as_deref() != Some(facts.base_ref.as_str()) {
        return Ok(None);
    }
    let seq = |oid: &str| -> Result<Option<i64>> {
        conn.query_row(
            "SELECT seq FROM main_chain WHERE repo_db_id = ?1 AND oid = ?2",
            params![repo, oid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read chain commit", e))
    };
    let (Some(from), Some(to)) = (seq(&facts.read.merge_base_oid)?, seq(&facts.read.tip_oid)?)
    else {
        return Ok(None);
    };
    if to < from {
        return Ok(None);
    }
    let mut stmt = conn
        .prepare_cached(
            "SELECT c.pr_state, c.pr_number FROM main_chain m
             LEFT JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
             WHERE m.repo_db_id = ?1 AND m.seq > ?2 AND m.seq <= ?3",
        )
        .map_err(|e| Error::cache("prepare the drift range", e))?;
    let rows = stmt
        .query_map(params![repo, from, to], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?))
        })
        .map_err(|e| Error::cache("read the drift range", e))?;
    let (mut commits, mut without, mut prs, mut known) = (0_u64, 0_u64, Vec::new(), true);
    for row in rows {
        commits += 1;
        match row.map_err(|e| Error::cache("read the drift range", e))? {
            (Some(s), Some(n)) if s == "pr" => {
                let n = positive(n, "PR number")?;
                if !prs.contains(&n) {
                    prs.push(n);
                }
            }
            (Some(s), _) if s == "none" => without += 1,
            _ => known = false,
        }
    }
    Ok(Some(crate::drift::ChainRange {
        commits,
        prs: known.then_some(prs),
        without_pr: known.then_some(without),
    }))
}

/// The stored merged PRs of the drift's range, by merge time from the
/// merge base on, or by the chain's PR numbers, each with its listed
/// files that the PR changes too (NEX-387).
fn drift_prs(
    conn: &Connection,
    repo: i64,
    facts: &crate::drift::Facts,
    chain: Option<&crate::drift::ChainRange>,
    own: Option<&crate::files::FileList>,
) -> Result<Vec<crate::drift::StoredPr>> {
    let numbers = serde_json::to_string(&chain.and_then(|c| c.prs.clone()).unwrap_or_default())
        .map_err(|e| Error::Internal(e.to_string()))?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT number, title, author_login, author_kind, merged_at_ms, merge_oid,
                    listed < total
             FROM merged_prs
             WHERE repo_db_id = ?1 AND branch = ?2
               AND (merged_at_ms >= ?3 OR merge_oid IN (?4, ?6)
                    OR number IN (SELECT value FROM json_each(?5)))",
        )
        .map_err(|e| Error::cache("prepare drift PRs", e))?;
    let rows = stmt
        .query_map(
            params![
                repo,
                facts.read.default_branch,
                facts.read.merge_base_at_ms.unwrap_or(i64::MAX),
                facts.read.tip_oid,
                numbers,
                facts.read.merge_base_oid
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            },
        )
        .map_err(|e| Error::cache("read drift PRs", e))?;
    let mut out = Vec::new();
    for row in rows {
        let (number, title, author, kind, merged_at_ms, merge_oid, cut) =
            row.map_err(|e| Error::cache("read a drift PR", e))?;
        out.push(crate::drift::StoredPr {
            number: positive(number, "PR number")?,
            title,
            author,
            author_kind: stored_kind(kind.as_deref())?,
            merged_at_ms,
            merge_oid,
            cut,
            shared: Vec::new(),
        });
    }
    drop(stmt);
    let Some(own) = own else {
        return Ok(out);
    };
    let paths: Vec<&str> = own.files.iter().map(|f| f.path.as_str()).collect();
    let paths = serde_json::to_string(&paths).map_err(|e| Error::Internal(e.to_string()))?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT f.number, f.path FROM json_each(?2) j
             CROSS JOIN merged_pr_files f ON f.repo_db_id = ?1 AND f.path = j.value
             ORDER BY f.path",
        )
        .map_err(|e| Error::cache("prepare drift files", e))?;
    let rows = stmt
        .query_map(params![repo, paths], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| Error::cache("read drift files", e))?;
    let mut shared: std::collections::HashMap<u64, Vec<String>> = std::collections::HashMap::new();
    for row in rows {
        let (number, path) = row.map_err(|e| Error::cache("read a drift file", e))?;
        shared
            .entry(positive(number, "PR number")?)
            .or_default()
            .push(path);
    }
    for pr in &mut out {
        if let Some(paths) = shared.remove(&pr.number) {
            pr.shared = paths;
        }
    }
    Ok(out)
}
