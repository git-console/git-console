//! The session controller against a fake provider (NEX-11, NEX-15).
//!
//! Most tests run on tokio's paused clock: sleeps finish at once, in order.
//! The session's clock follows it (`clock`). The stall watchdog uses real
//! time, so paused time cannot trip it.

use std::cell::Cell;
use std::collections::VecDeque;
use std::future::Ready;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ngt_proto::{AccountId, CiState, Host, PrId, PrState};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::*;
use crate::cache::{Owner, PrDetailRecord, PrDetails, PrRecord, RepoRecord};
use crate::provider::{SearchResult, Viewer};

const SEC: Duration = Duration::from_secs(1);
const MIN: Duration = Duration::from_secs(60);

thread_local! {
    static WARM: Cell<bool> = const { Cell::new(false) };
    static START: Cell<Option<(Instant, i64)>> = const { Cell::new(None) };
}

/// Wall-clock milliseconds that follow tokio's clock, paused or not.
fn clock() -> i64 {
    START.with(|s| {
        let (at, base) = s.get().expect("fresh_clock() first");
        base + at.elapsed().as_millis() as i64
    })
}

fn fresh_clock() {
    WARM.with(|w| w.set(false));
    START.with(|s| s.set(Some((Instant::now(), crate::time::now_ms()))));
    // Each test starts with one section; `two_sections` changes that.
    SECTIONS.with(|s| *s.borrow_mut() = vec![Section::review_queue()]);
    STATE_DIR.with(|s| *s.borrow_mut() = None);
    DOCTOR.with(|d| *d.borrow_mut() = None);
}

fn ms_of(d: Duration) -> i64 {
    d.as_millis() as i64
}

/// One `repo_activity` call: repo, cursor, ETag.
type ActivityCall = (u64, Option<String>, Option<String>);

#[derive(Default)]
struct State {
    answers: Mutex<VecDeque<Result<SearchResult>>>,
    /// `job_log` answers (NEX-31).
    job_logs: Mutex<VecDeque<Result<crate::ci::JobLog>>>,
    /// `run_of_job` and `run_info` answers, in order.
    run_infos: Mutex<VecDeque<Result<crate::rerun::RunInfo>>>,
    failed_jobs: Mutex<VecDeque<Result<Vec<String>>>>,
    /// `run_jobs` answers (NEX-290).
    run_jobs: Mutex<VecDeque<Result<Vec<crate::rerun::JobInfo>>>>,
    /// `runs_for_head` answers.
    head_runs: Mutex<VecDeque<Result<Vec<crate::rerun::RunInfo>>>>,
    /// `run_attempt` answers (NEX-335), and the (run, attempt) asked.
    run_attempts: Mutex<VecDeque<Result<crate::landed::RunAttempt>>>,
    attempts_asked: Mutex<Vec<(u64, u32)>>,
    /// `attempt_jobs` answers (NEX-335), and the (run, attempt) asked.
    attempt_jobs: Mutex<VecDeque<Result<u64>>>,
    jobs_asked: Mutex<Vec<(u64, u32)>>,
    /// `commit_rollups` answers (NEX-333), and the commits each asked
    /// for; with none queued, no commit has a check.
    landed_rollups: Mutex<VecDeque<Result<Vec<crate::landed::RollupRead>>>>,
    rollups_asked: Mutex<Vec<Vec<String>>>,
    /// `rollup_contexts` answers (NEX-333), and the commits each asked
    /// for; with none queued, no context.
    rollup_contexts: Mutex<VecDeque<Result<crate::landed::CommitContexts>>>,
    contexts_asked: Mutex<Vec<Vec<String>>>,
    /// `branch_tip` answers (NEX-386), and the branches asked.
    branch_tips: Mutex<VecDeque<Result<Option<crate::origin::BranchTip>>>>,
    tips_asked: Mutex<Vec<String>>,
    /// `branch_merge_base` answers (NEX-387), and the branches and heads
    /// asked.
    drift_bases: Mutex<VecDeque<Result<Option<crate::drift::MergeBase>>>>,
    drift_asked: Mutex<Vec<(String, String)>>,
    /// Runs `rerun_failed` was sent for, and its answers.
    reruns: Mutex<Vec<u64>>,
    /// The Viewed marks of each `set_viewed`, and its answers (NEX-297);
    /// with none queued, every mark is taken.
    marked: Mutex<Vec<Vec<crate::viewed::Mark>>>,
    marked_answers: Mutex<VecDeque<Result<crate::viewed::Answer>>>,
    rerun_answers: Mutex<VecDeque<Result<()>>>,
    /// Answered when the queue is empty.
    fallback: Mutex<Option<Vec<PrRecord>>>,
    /// `clock()` at every search call.
    calls: Mutex<Vec<i64>>,
    /// Holds the next search call until the sender fires.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Answers for `pr_detail`, and when each call came.
    details: Mutex<VecDeque<Result<PrDetailRecord>>>,
    /// With no answer queued: answer `PR_<n>` with `detail_of(n)` (NEX-94).
    auto_details: std::sync::atomic::AtomicBool,
    /// The node each `pr_detail` call asked for.
    detail_nodes: Mutex<Vec<String>>,
    /// Holds the next `pr_detail` call until the sender fires or drops.
    detail_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The GraphQL budget the host names (#459).
    budget: Mutex<Option<crate::provider::Budget>>,
    /// Holds the next `pr_diff` call, after it counts, the same way.
    diff_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Answers for `pr_by_number`, and what each call asked for.
    by_number: Mutex<VecDeque<Result<PrDetailRecord>>>,
    by_number_calls: Mutex<Vec<(String, u64)>>,
    /// Holds the next `pr_by_number` call, after it counts, until the
    /// sender fires or drops.
    by_number_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Answers for `repo_activity`, and what each call asked for.
    activity: Mutex<VecDeque<Result<crate::events::ActivityPage>>>,
    activity_calls: Mutex<Vec<ActivityCall>>,
    /// Answers for one repo's `repo_activity` (NEX-337), taken before
    /// `activity`: the world sync reads the repos' pages interleaved.
    activity_of:
        Mutex<std::collections::HashMap<u64, VecDeque<Result<crate::events::ActivityPage>>>>,
    /// The world sync's reads in order (NEX-337): `events <repo>` with
    /// the cursor after it, `landed <repo node>`.
    world_log: Mutex<Vec<String>>,
    /// Answers for `pr_diff`, and how many calls came.
    diffs: Mutex<VecDeque<Result<crate::diff::PrDiff>>>,
    diff_calls: AtomicU32,
    /// Answers for `viewed_files` (NEX-156), and how many calls came.
    viewed: Mutex<VecDeque<Result<crate::diff::ViewedFiles>>>,
    viewed_calls: AtomicU32,
    /// The file list each `viewed_files` answer brings (NEX-173); with
    /// none queued, none.
    viewed_lists: Mutex<VecDeque<Option<crate::files::FileList>>>,
    /// Answers for `pr_files` (NEX-173), and the PRs each asked for;
    /// with none queued, the host returns no PR.
    files: Mutex<VecDeque<Result<FileLists>>>,
    file_calls: Mutex<Vec<Vec<String>>>,
    /// Answers for `pr_commits` and `commit_files` (NEX-33), and what
    /// each call asked for.
    commit_lists: Mutex<VecDeque<Result<crate::xray::CommitList>>>,
    commit_list_calls: Mutex<Vec<String>>,
    commit_files: Mutex<VecDeque<Result<crate::xray::CommitFiles>>>,
    commit_file_calls: Mutex<Vec<(String, String)>>,
    /// Hold the next `pr_commits` or `commit_files` call until the sender
    /// fires or drops.
    commit_list_gate: Mutex<Option<oneshot::Receiver<()>>>,
    commit_files_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Sends when the fake provider has started the next `pr_commits` call.
    commit_list_started: Mutex<Option<oneshot::Sender<()>>>,
    /// Answers for `compare_versions` (NEX-233), what each call asked
    /// for, and a gate that holds the next call.
    compares: Mutex<VecDeque<Result<crate::xray::compare::Compare>>>,
    compare_calls: Mutex<Vec<crate::xray::compare::Ask>>,
    compare_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Answers for `blobs` (NEX-72), and the oids each call asked for.
    blobs: Mutex<VecDeque<Result<BlobAnswer>>>,
    blob_calls: Mutex<Vec<Vec<String>>>,
    /// Hold the next `blobs` or `blobs_at` call until the sender fires or
    /// drops.
    blobs_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// `blobs_at` answers and calls (NEX-233).
    blobs_at: Mutex<VecDeque<Result<Vec<crate::xray::version_diff::Fetched>>>>,
    blobs_at_calls: Mutex<Vec<Vec<crate::xray::version_diff::BlobAt>>>,
    /// `own_change` answers (NEX-247), and each call's base and head.
    owns: Mutex<VecDeque<Result<crate::xray::compare::OwnChange>>>,
    own_calls: Mutex<Vec<(String, String)>>,
    /// Answers for `ci_retention` (NEX-75), and the repos it was asked for.
    retention: Mutex<VecDeque<Result<Option<u32>>>>,
    retention_calls: Mutex<Vec<String>>,
    /// Answers for `since_review`.
    since: Mutex<VecDeque<Result<crate::review::SinceReview>>>,
    /// Runs inside the next `since_review` call, after the detail job's
    /// own read of the PR (NEX-212).
    since_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Answers for `write_context`.
    contexts: Mutex<VecDeque<Result<crate::review::WriteContext>>>,
    /// Every write sent, and the answers for them.
    writes: Mutex<Vec<crate::review::WriteKind>>,
    write_results: Mutex<VecDeque<Result<()>>>,
    detail_calls: Mutex<Vec<i64>>,
    detail_batches: Mutex<Vec<Vec<String>>>,
    /// The query of every search call.
    queries: Mutex<Vec<String>>,
    /// Answers for the landed calls (NEX-50), and what each asked for.
    history: Mutex<VecDeque<Result<crate::landed::MainHistory>>>,
    history_calls: Mutex<Vec<Option<String>>>,
    /// Each `main_history` call takes this long: a slow landed step
    /// (NEX-169).
    history_delay: Mutex<Duration>,
    /// Each `repo_activity` call takes this long (NEX-169).
    activity_delay: Mutex<Duration>,
    merged: Mutex<VecDeque<Result<crate::landed::MergedPrs>>>,
    merged_calls: Mutex<Vec<i64>>,
    /// Answers for `history_from` and `merged_prs_between` (NEX-175),
    /// and what each asked for: the commit and cursor, the window.
    below: Mutex<VecDeque<Result<Option<crate::landed::HistoryPage>>>>,
    below_calls: Mutex<Vec<(String, Option<String>)>>,
    between: Mutex<VecDeque<Result<crate::landed::MergedPrs>>>,
    between_calls: Mutex<Vec<(String, String, i64, i64)>>,
    commit_prs: Mutex<VecDeque<Result<CommitLinks>>>,
    commit_pr_calls: Mutex<Vec<Vec<String>>>,
    /// Answers for `merged_pr_sizes`, and the PRs each asked
    /// for; with none queued, the host gives no size.
    sizes: Mutex<VecDeque<Result<Vec<crate::landed::PrSize>>>>,
    size_calls: Mutex<Vec<Vec<u64>>>,
    /// Answers for `merged_pr_closes` (#613), and the PRs each asked
    /// for; with none queued, no merged PR is read.
    closes: Mutex<VecDeque<Result<crate::landed::ClosesRead>>>,
    closes_calls: Mutex<Vec<Vec<u64>>>,
    /// Answers for `push_prs`, and the events each asked for; with none
    /// queued, the host gives no PR.
    push_prs: Mutex<VecDeque<Result<Vec<crate::events::PushPr>>>>,
    push_pr_calls: Mutex<Vec<Vec<String>>>,
    push_prs_gate: Mutex<Option<oneshot::Receiver<()>>>,
    runs: Mutex<VecDeque<Result<crate::landed::RunsPage>>>,
    runs_calls: Mutex<Vec<RunsCall>>,
    /// Answers for `tags` (NEX-65); with none queued, a repo with no
    /// release and no tag. And for `merge_base`, with what each asked.
    tags: Mutex<VecDeque<Result<crate::landed::TagList>>>,
    tags_calls: Mutex<Vec<i64>>,
    bases: Mutex<VecDeque<Result<String>>>,
    base_calls: Mutex<Vec<(String, String)>>,
    /// Answers for `ancestors`, and the commit each asked for; with none
    /// queued, an error.
    ancestors: Mutex<VecDeque<Result<Option<Vec<String>>>>>,
    ancestor_calls: Mutex<Vec<String>>,
    /// Answers for `waiting_workflows` (NEX-89), and the PRs each asked
    /// for; with none queued, the host returns no PR.
    waiting: Mutex<VecDeque<Result<Vec<crate::provider::Waiting>>>>,
    waiting_calls: Mutex<Vec<Vec<String>>>,
    /// With none queued and this set: each head asked is answered, with
    /// this many workflows that wait, or none (NEX-310).
    waiting_of: Mutex<Option<std::collections::HashMap<String, u64>>>,
    /// The PRs `waiting_workflows` never answers for (#658).
    waiting_uncounted: Mutex<Vec<String>>,
    /// The PRs left out of each answer, and each answer's timeouts (#658).
    waiting_left_out: Mutex<Vec<String>>,
    waiting_timeouts: Mutex<VecDeque<Vec<Error>>>,
    /// How long each `waiting_workflows` call takes.
    waiting_delay: Mutex<Duration>,
    /// Whether each `waiting_workflows` call went before other requests.
    waiting_walks: Mutex<Vec<bool>>,
    /// Answers for `review_asks` (NEX-261), and the PRs each asked for;
    /// with none queued, the host returns no PR.
    asks: Mutex<VecDeque<Result<Vec<crate::provider::ReviewAsks>>>>,
    since_my: Mutex<VecDeque<Result<Vec<crate::provider::SinceMyReview>>>>,
    since_my_calls: Mutex<Vec<Vec<String>>>,
    /// `issue_links` and `pr_rollups` answers and calls (NEX-261).
    links: Mutex<VecDeque<Result<Vec<crate::provider::IssueLinks>>>>,
    links_calls: Mutex<Vec<Vec<String>>>,
    rollups: Mutex<VecDeque<Result<crate::provider::Rollups>>>,
    rollups_calls: Mutex<Vec<Vec<String>>>,
    asks_calls: Mutex<Vec<Vec<String>>>,
    /// Answers for `my_teams` (NEX-273), and the logins each asked for;
    /// with none queued, the teams are not known.
    teams: Mutex<VecDeque<Result<Option<Vec<String>>>>>,
    teams_calls: Mutex<Vec<String>>,
    /// Answers for `prs_by_id` (NEX-92), and the PRs each asked for.
    by_id: Mutex<VecDeque<Result<Vec<PrRecord>>>>,
    by_id_calls: Mutex<Vec<Vec<String>>>,
    /// Answers for `pr_states` (NEX-100), and the PRs each asked for;
    /// with none queued, the host returns no PR.
    states: Mutex<VecDeque<Result<States>>>,
    state_calls: Mutex<Vec<Vec<String>>>,
    /// The lane of each call, by method (NEX-154).
    lanes: Mutex<Vec<(&'static str, crate::provider::Lane)>>,
    /// The turn of each call, by method (NEX-169).
    turns: Mutex<Vec<(&'static str, u64)>>,
    /// The client's lanes (NEX-154, NEX-169): each request takes this
    /// long, one at a time per lane, so a user request never waits for a
    /// background one; a search is `walk_pages` requests.
    serial: Mutex<Option<Duration>>,
    /// `search_issues` answers (NEX-422) and the queries asked; with none
    /// queued, a whole search that found nothing.
    issue_answers: Mutex<VecDeque<Result<crate::issues::IssueSearch>>>,
    issue_queries: Mutex<Vec<String>>,
    /// Each issue search's first page size, and whether it was a walk
    /// that went first (NEX-422); the pages a failing issue search sends
    /// before it fails. Pages come `page_gap` apart.
    issue_first_pages: Mutex<Vec<Option<u64>>>,
    issue_walks: Mutex<Vec<bool>>,
    issue_pages_before_error: Mutex<Vec<crate::issues::IssueRecord>>,
    /// `issue_detail` and `issue_related` answers (NEX-423); with none
    /// queued, `NotFound`.
    issue_details: Mutex<VecDeque<Result<crate::issues::IssueDetailRecord>>>,
    issue_related: Mutex<VecDeque<Result<crate::issues::IssueRelated>>>,
    walk_pages: AtomicU32,
    /// Pages of a paged search come this far apart (NEX-169); each search
    /// records the first page size it was asked for.
    page_gap: Mutex<Duration>,
    first_pages: Mutex<Vec<Option<u64>>>,
    /// The PRs a failing paged search sends as pages before it fails, one
    /// gap before the failure (NEX-220).
    pages_before_error: Mutex<Vec<PrRecord>>,
    /// Whether each search ran as the walk on screen (NEX-220).
    walks: Mutex<Vec<bool>>,
    /// Whether the walk still went first after each page it told.
    page_walks: Mutex<Vec<bool>>,
    user_line: tokio::sync::Mutex<()>,
    background_line: tokio::sync::Mutex<()>,
    /// Holds the next `waiting_workflows` call until the sender fires.
    waiting_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Told when a `waiting_workflows` call starts (NEX-187): reads no
    /// longer queue behind writes, so a test waits for the session there.
    waiting_started: Mutex<Option<oneshot::Sender<()>>>,
}

impl State {
    /// One request to the fake host: note its lane; with `serial` set,
    /// wait for its lane and take that long.
    async fn request(&self, method: &'static str) {
        use crate::provider::{Lane, lane};
        let lane = lane();
        self.lanes.lock().unwrap().push((method, lane));
        self.turns
            .lock()
            .unwrap()
            .push((method, crate::provider::turn()));
        let Some(cost) = *self.serial.lock().unwrap() else {
            return;
        };
        let line = match lane {
            Lane::User => &self.user_line,
            Lane::Background => &self.background_line,
        };
        let turn = line.lock().await;
        tokio::time::sleep(cost).await;
        drop(turn);
    }

    fn lanes_of(&self, method: &str) -> Vec<crate::provider::Lane> {
        let lanes = self.lanes.lock().unwrap();
        lanes
            .iter()
            .filter(|(m, _)| *m == method)
            .map(|(_, l)| *l)
            .collect()
    }
}

/// A `pr_files` answer (NEX-173).
type FileLists = Vec<(String, crate::files::FileList)>;

/// A `pr_states` answer.
type States = Vec<(String, Option<PrState>)>;

/// A `commit_prs` answer.
type CommitLinks = Vec<(String, crate::landed::PrLink)>;

/// One `workflow_runs` call: event, branch, day, page, ETag.
type RunsCall = (String, String, String, u32, Option<String>);

thread_local! {
    /// The sections the next `Run` starts with; one by default.
    static SECTIONS: std::cell::RefCell<Vec<Section>> =
        std::cell::RefCell::new(vec![Section::review_queue()]);
    /// The state directory the next `Run` gets; none by default.
    static STATE_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// What alerts in the next `Run`; nothing by default (NEX-132).
    static ALERTS: std::cell::RefCell<Vec<crate::alert::Kind>> = const { std::cell::RefCell::new(Vec::new()) };
    /// `[changes] repos` of the next `Run`; none by default (NEX-337).
    static REPOS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Runs `:doctor` in the next `Run`; none by default (NEX-153).
    static DOCTOR: std::cell::RefCell<Option<crate::doctor::Runner>> = const { std::cell::RefCell::new(None) };
}

fn sections() -> Vec<Section> {
    SECTIONS.with(|s| s.borrow().clone())
}

fn two_sections() -> (Section, Section) {
    let mine = Section::new("My PRs", "is:open author:@me").unwrap();
    SECTIONS.with(|s| *s.borrow_mut() = vec![Section::review_queue(), mine.clone()]);
    (Section::review_queue(), mine)
}

/// Store a fetch of `section` that started `ago` before now.
async fn seed_in(cache: &Cache, section: &Section, prs: Vec<PrRecord>, ago: Duration) {
    cache
        .record_section_fetch(SectionFetch {
            section_key: section.key.clone(),
            started_ms: clock() - ms_of(ago),
            finished_ms: clock() - ms_of(ago),
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        })
        .await
        .unwrap();
}

/// One `blobs` answer: each oid and its blob, if the host has it.
type BlobAnswer = Vec<(String, Option<crate::diff::Blob>)>;

struct Fake(Arc<State>);

impl Provider for Fake {
    fn graphql_budget(&self) -> Option<crate::provider::Budget> {
        *self.0.budget.lock().unwrap()
    }

    async fn viewer(&self) -> Result<Viewer> {
        Err(Error::Internal("not used".into()))
    }

    async fn pr_detail(&self, node_id: &str) -> Result<PrDetailRecord> {
        self.0.request("pr_detail").await;
        self.0.detail_calls.lock().unwrap().push(clock());
        self.0.detail_nodes.lock().unwrap().push(node_id.to_owned());
        let gate = self.0.detail_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.details.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            let number = node_id.strip_prefix("PR_").and_then(|n| n.parse().ok());
            match number {
                Some(n) if self.0.auto_details.load(Ordering::SeqCst) => {
                    Ok(detail_of(n, "SUCCESS"))
                }
                _ => Err(Error::Internal("no detail answer".into())),
            }
        })
    }

    async fn pr_details(&self, ids: &[String]) -> Result<Vec<Result<PrDetailRecord>>> {
        self.0.detail_batches.lock().unwrap().push(ids.to_vec());
        let mut rows = Vec::new();
        for id in ids {
            let row = self.pr_detail(id).await;
            // As every provider (`provider::stops_batch`).
            if row.as_ref().is_err_and(crate::provider::stops_batch) {
                return Err(row.err().unwrap());
            }
            rows.push(row);
        }
        Ok(rows)
    }

    async fn repo_activity(
        &self,
        repo_db_id: u64,
        after: Option<String>,
        etag: Option<String>,
    ) -> Result<crate::events::ActivityPage> {
        self.0.world_log.lock().unwrap().push(match &after {
            Some(a) => format!("events {repo_db_id} {a}"),
            None => format!("events {repo_db_id}"),
        });
        self.0
            .activity_calls
            .lock()
            .unwrap()
            .push((repo_db_id, after, etag));
        let delay = *self.0.activity_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let own = self
            .0
            .activity_of
            .lock()
            .unwrap()
            .get_mut(&repo_db_id)
            .and_then(VecDeque::pop_front);
        let next = own.or_else(|| self.0.activity.lock().unwrap().pop_front());
        next.unwrap_or_else(|| Err(Error::Internal("no activity answer".into())))
    }

    async fn repo(&self, full_name: &str) -> Result<crate::cache::RepoRecord> {
        // `found/<id>` is a repo GitHub knows (NEX-337).
        if let Some(id) = full_name
            .strip_prefix("found/")
            .and_then(|id| id.parse::<u64>().ok())
        {
            return Ok(RepoRecord {
                db_id: id,
                node_id: format!("R_{id}"),
                full_name: full_name.into(),
                is_private: false,
            });
        }
        // A repo under `down/` cannot be looked up: the network failed.
        if full_name.starts_with("down/") {
            return Err(Error::Network {
                host: "github.com".into(),
                message: "connection reset".into(),
            });
        }
        Err(Error::NotFound {
            what: full_name.into(),
        })
    }

    async fn pr_diff(
        &self,
        _full_name: &str,
        _number: u64,
        _started_ms: i64,
    ) -> Result<crate::diff::PrDiff> {
        self.0.request("pr_diff").await;
        self.0.diff_calls.fetch_add(1, Ordering::SeqCst);
        let gate = self.0.diff_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.diffs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no diff answer".into())))
    }

    async fn viewed_files(
        &self,
        _full_name: &str,
        _number: u64,
        _started_ms: i64,
    ) -> Result<(crate::diff::ViewedFiles, Option<crate::files::FileList>)> {
        self.0.request("viewed_files").await;
        self.0.viewed_calls.fetch_add(1, Ordering::SeqCst);
        let next = self.0.viewed.lock().unwrap().pop_front();
        let list = self.0.viewed_lists.lock().unwrap().pop_front().flatten();
        next.unwrap_or_else(|| Err(Error::Internal("no viewed answer".into())))
            .map(|v| (v, list))
    }

    async fn pr_files(
        &self,
        node_ids: &[String],
        _started_ms: i64,
    ) -> Result<Vec<(String, crate::files::FileList)>> {
        self.0.request("pr_files").await;
        self.0.file_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.files.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Ok(Vec::new()))
    }

    async fn pr_commits(&self, node_id: &str, _started_ms: i64) -> Result<crate::xray::CommitList> {
        self.0.request("pr_commits").await;
        self.0
            .commit_list_calls
            .lock()
            .unwrap()
            .push(node_id.to_owned());
        if let Some(started) = self.0.commit_list_started.lock().unwrap().take() {
            let _ = started.send(());
        }
        let gate = self.0.commit_list_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.commit_lists.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no commit list answer".into())))
    }

    async fn compare_versions(
        &self,
        ask: &crate::xray::compare::Ask,
        _started_ms: i64,
    ) -> Result<crate::xray::compare::Compare> {
        self.0.request("compare_versions").await;
        self.0.compare_calls.lock().unwrap().push(ask.clone());
        let gate = self.0.compare_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.compares.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no compare answer".into())))
    }

    async fn commit_files(
        &self,
        full_name: &str,
        oid: &str,
        _started_ms: i64,
    ) -> Result<crate::xray::CommitFiles> {
        self.0.request("commit_files").await;
        self.0
            .commit_file_calls
            .lock()
            .unwrap()
            .push((full_name.to_owned(), oid.to_owned()));
        let gate = self.0.commit_files_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.commit_files.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no commit files answer".into())))
    }

    async fn blobs(
        &self,
        _full_name: &str,
        oids: &[String],
    ) -> Result<Vec<(String, Option<crate::diff::Blob>)>> {
        self.0.request("blobs").await;
        self.0.blob_calls.lock().unwrap().push(oids.to_vec());
        let gate = self.0.blobs_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.blobs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no blobs answer".into())))
    }

    async fn blobs_at(
        &self,
        _full_name: &str,
        at: &[crate::xray::version_diff::BlobAt],
    ) -> Result<Vec<crate::xray::version_diff::Fetched>> {
        self.0.request("blobs_at").await;
        self.0.blobs_at_calls.lock().unwrap().push(at.to_vec());
        let gate = self.0.blobs_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.blobs_at.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no blobs_at answer".into())))
    }

    async fn own_change(
        &self,
        _repo_db_id: u64,
        base: &str,
        head: &str,
    ) -> Result<std::sync::Arc<crate::xray::compare::OwnChange>> {
        self.0.request("own_change").await;
        self.0
            .own_calls
            .lock()
            .unwrap()
            .push((base.to_owned(), head.to_owned()));
        let next = self.0.owns.lock().unwrap().pop_front();
        next.map(|r| r.map(std::sync::Arc::new))
            .unwrap_or_else(|| Err(Error::Internal("no own_change answer".into())))
    }

    async fn run_of_job(&self, _full_name: &str, _job_id: u64) -> Result<crate::rerun::RunInfo> {
        let next = self.0.run_infos.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no run answer".into())))
    }

    async fn run_info(&self, _full_name: &str, _run_id: u64) -> Result<crate::rerun::RunInfo> {
        let next = self.0.run_infos.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no run answer".into())))
    }

    async fn failed_jobs(&self, _full_name: &str, _run_id: u64) -> Result<Vec<String>> {
        let next = self.0.failed_jobs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no failed-jobs answer".into())))
    }

    async fn run_jobs(&self, _full_name: &str, _run_id: u64) -> Result<Vec<crate::rerun::JobInfo>> {
        self.0.request("run_jobs").await;
        let next = self.0.run_jobs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no jobs answer".into())))
    }

    async fn run_attempt(
        &self,
        _repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> Result<crate::landed::RunAttempt> {
        self.0
            .attempts_asked
            .lock()
            .unwrap()
            .push((run_id, attempt));
        let next = self.0.run_attempts.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no attempt answer".into())))
    }

    async fn attempt_jobs(&self, _repo_db_id: u64, run_id: u64, attempt: u32) -> Result<u64> {
        self.0.jobs_asked.lock().unwrap().push((run_id, attempt));
        let next = self.0.attempt_jobs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no jobs count answer".into())))
    }

    async fn commit_rollups(
        &self,
        _repo_node_id: &str,
        oids: &[String],
    ) -> Result<Vec<crate::landed::RollupRead>> {
        self.0.rollups_asked.lock().unwrap().push(oids.to_vec());
        let next = self.0.landed_rollups.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Ok(oids
                .iter()
                .map(|oid| crate::landed::RollupRead {
                    oid: oid.clone(),
                    state: None,
                    found: true,
                })
                .collect())
        })
    }

    async fn rollup_contexts(
        &self,
        _repo_node_id: &str,
        oids: &[String],
    ) -> Result<crate::landed::CommitContexts> {
        self.0.contexts_asked.lock().unwrap().push(oids.to_vec());
        let next = self.0.rollup_contexts.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Ok(oids.iter().map(|o| (o.clone(), Vec::new())).collect()))
    }

    async fn branch_tip(
        &self,
        _repo_node_id: &str,
        branch: &str,
    ) -> Result<Option<crate::origin::BranchTip>> {
        self.0.tips_asked.lock().unwrap().push(branch.to_owned());
        let next = self.0.branch_tips.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no branch tip answer".into())))
    }

    async fn branch_merge_base(
        &self,
        _repo_db_id: u64,
        branch: &str,
        head: &str,
    ) -> Result<Option<crate::drift::MergeBase>> {
        self.0
            .drift_asked
            .lock()
            .unwrap()
            .push((branch.to_owned(), head.to_owned()));
        let next = self.0.drift_bases.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no merge base answer".into())))
    }

    async fn runs_for_head(
        &self,
        _full_name: &str,
        _head_sha: &str,
    ) -> Result<Vec<crate::rerun::RunInfo>> {
        let next = self.0.head_runs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no runs-for-head answer".into())))
    }

    async fn set_viewed(
        &self,
        _node_id: &str,
        marks: &[crate::viewed::Mark],
    ) -> Result<crate::viewed::Answer> {
        self.0.request("set_viewed").await;
        self.0.marked.lock().unwrap().push(marks.to_vec());
        let next = self.0.marked_answers.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Ok(crate::viewed::Answer {
                files: marks.iter().map(|_| Ok(())).collect(),
                head_oid: None,
            })
        })
    }

    async fn rerun_failed(&self, _full_name: &str, run_id: u64) -> Result<()> {
        self.0.reruns.lock().unwrap().push(run_id);
        let next = self.0.rerun_answers.lock().unwrap().pop_front();
        next.unwrap_or(Ok(()))
    }

    async fn check_annotations(
        &self,
        _full_name: &str,
        _check_run_id: u64,
    ) -> Result<Vec<crate::failures::Annotation>> {
        Err(Error::Internal("no annotations answer".into()))
    }

    async fn job_log(&self, _full_name: &str, _job_id: u64) -> Result<crate::ci::JobLog> {
        self.0.request("job_log").await;
        let next = self.0.job_logs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no job log answer".into())))
    }

    async fn ci_retention(&self, full_name: &str) -> Result<Option<u32>> {
        self.0
            .retention_calls
            .lock()
            .unwrap()
            .push(full_name.into());
        let next = self.0.retention.lock().unwrap().pop_front();
        next.unwrap_or(Ok(None))
    }

    async fn since_review(
        &self,
        _node_id: &str,
        _reviewed: &crate::review::ReviewedAt,
    ) -> Result<crate::review::SinceReview> {
        if let Some(hook) = self.0.since_hook.lock().unwrap().take() {
            hook();
        }
        let next = self.0.since.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no since-review answer".into())))
    }

    async fn write_context(
        &self,
        _node_id: &str,
        _login: Option<&str>,
    ) -> Result<crate::review::WriteContext> {
        self.0.request("write_context").await;
        let next = self.0.contexts.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no context answer".into())))
    }

    async fn write(&self, w: &crate::review::Write) -> Result<()> {
        self.0.request("write").await;
        self.0.writes.lock().unwrap().push(w.kind);
        let next = self.0.write_results.lock().unwrap().pop_front();
        next.unwrap_or(Ok(()))
    }

    async fn pr_by_number(&self, full_name: &str, number: u64) -> Result<PrDetailRecord> {
        self.0.request("pr_by_number").await;
        self.0
            .by_number_calls
            .lock()
            .unwrap()
            .push((full_name.to_owned(), number));
        let gate = self.0.by_number_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.by_number.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no by-number answer".into())))
    }

    async fn main_history(
        &self,
        repo_node_id: &str,
        after: Option<String>,
    ) -> Result<crate::landed::MainHistory> {
        self.0
            .world_log
            .lock()
            .unwrap()
            .push(format!("landed {repo_node_id}"));
        self.0.history_calls.lock().unwrap().push(after);
        let delay = *self.0.history_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let next = self.0.history.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no history answer".into())))
    }

    async fn history_from(
        &self,
        _repo_node_id: &str,
        oid: &str,
        after: Option<String>,
    ) -> Result<Option<crate::landed::HistoryPage>> {
        self.0
            .below_calls
            .lock()
            .unwrap()
            .push((oid.to_owned(), after));
        let next = self.0.below.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no history below answer".into())))
    }

    async fn ancestors(&self, _repo_node_id: &str, oid: &str) -> Result<Option<Vec<String>>> {
        self.0.ancestor_calls.lock().unwrap().push(oid.to_owned());
        let next = self.0.ancestors.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no ancestors answer".into())))
    }

    async fn merged_prs_between(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<crate::landed::MergedPrs> {
        self.0.between_calls.lock().unwrap().push((
            full_name.to_owned(),
            branch.to_owned(),
            from_ms,
            to_ms,
        ));
        let next = self.0.between.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no merged search answer".into())))
    }

    async fn merged_prs(
        &self,
        _repo_node_id: &str,
        _branch: &str,
        since_ms: i64,
    ) -> Result<crate::landed::MergedPrs> {
        self.0.merged_calls.lock().unwrap().push(since_ms);
        let next = self.0.merged.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no merged answer".into())))
    }

    async fn commit_prs(
        &self,
        _repo_node_id: &str,
        _branch: &str,
        oids: &[String],
    ) -> Result<Vec<crate::landed::CommitPr>> {
        self.0.commit_pr_calls.lock().unwrap().push(oids.to_vec());
        let next = self.0.commit_prs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no commit PR answer".into())))
            .map(|links| {
                links
                    .into_iter()
                    .map(|(oid, link)| crate::landed::CommitPr {
                        facts: match link {
                            crate::landed::PrLink::Pr(n) => Some(crate::landed::PrFacts {
                                title: format!("PR {n}"),
                                author_login: Some("author".into()),
                                author_kind: ngt_proto::AuthorKind::User,
                            }),
                            _ => None,
                        },
                        oid,
                        link,
                    })
                    .collect()
            })
    }

    async fn merged_pr_sizes(
        &self,
        _repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<Vec<crate::landed::PrSize>> {
        self.0.size_calls.lock().unwrap().push(numbers.to_vec());
        let next = self.0.sizes.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Ok(numbers
                .iter()
                .map(|&number| crate::landed::PrSize { number, size: None })
                .collect())
        })
    }

    async fn merged_pr_closes(
        &self,
        _repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<crate::landed::ClosesRead> {
        self.0.closes_calls.lock().unwrap().push(numbers.to_vec());
        let next = self.0.closes.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Default::default()))
    }

    async fn push_prs(
        &self,
        _repo_node_id: &str,
        pushes: &[crate::events::PushToRead],
        _budget: std::time::Duration,
    ) -> Result<crate::events::PushPrs> {
        self.0
            .push_pr_calls
            .lock()
            .unwrap()
            .push(pushes.iter().map(|p| p.event_key.clone()).collect());
        let gate = self.0.push_prs_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.push_prs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Ok(pushes
                .iter()
                .map(|p| crate::events::PushPr {
                    event_key: p.event_key.clone(),
                    pr: None,
                })
                .collect())
        })
        .map(|reads| crate::events::PushPrs {
            reads,
            ..Default::default()
        })
    }

    async fn workflow_runs(
        &self,
        _repo_db_id: u64,
        event: &str,
        branch: &str,
        from_day: &str,
        page: u32,
        etag: Option<String>,
    ) -> Result<crate::landed::RunsPage> {
        self.0.runs_calls.lock().unwrap().push((
            event.into(),
            branch.into(),
            from_day.into(),
            page,
            etag,
        ));
        let next = self.0.runs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no runs answer".into())))
    }

    async fn tags(&self, _repo_node_id: &str, from_ms: i64) -> Result<crate::landed::TagList> {
        self.0.tags_calls.lock().unwrap().push(from_ms);
        let next = self.0.tags.lock().unwrap().pop_front();
        next.unwrap_or(Ok(crate::landed::TagList {
            source: crate::landed::TagSource::None,
            tags: Vec::new(),
            complete_from_ms: from_ms,
        }))
    }

    async fn merge_base(&self, _repo_db_id: u64, a: &str, b: &str) -> Result<String> {
        self.0
            .base_calls
            .lock()
            .unwrap()
            .push((a.to_owned(), b.to_owned()));
        let next = self.0.bases.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(Error::Internal("no merge base answer".into())))
    }

    async fn waiting_workflows(
        &self,
        node_ids: &[String],
    ) -> Result<crate::provider::WaitingReads> {
        self.0.request("waiting_workflows").await;
        self.0.waiting_calls.lock().unwrap().push(node_ids.to_vec());
        self.0
            .waiting_walks
            .lock()
            .unwrap()
            .push(crate::provider::walking());
        if let Some(started) = self.0.waiting_started.lock().unwrap().take() {
            let _ = started.send(());
        }
        let gate = self.0.waiting_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let delay = *self.0.waiting_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let next = self.0.waiting.lock().unwrap().pop_front();
        let uncounted = self.0.waiting_uncounted.lock().unwrap().clone();
        let left_out = self.0.waiting_left_out.lock().unwrap().clone();
        let answers = self.0.waiting_of.lock().unwrap();
        let reads = next.unwrap_or_else(|| {
            Ok(answers.as_ref().map_or_else(Vec::new, |of| {
                let answer = |n: &String| crate::provider::Waiting {
                    node_id: n.clone(),
                    head_sha: "a".repeat(40),
                    ci_state: Some(CiState::Success),
                    ci_known: true,
                    waiting: Some(of.get(n).copied().unwrap_or(0)),
                };
                node_ids
                    .iter()
                    .filter(|n| !uncounted.contains(n) && !left_out.contains(n))
                    .map(answer)
                    .collect()
            }))
        });
        reads.map(|reads| crate::provider::WaitingReads {
            reads,
            uncounted: uncounted
                .into_iter()
                .filter(|n| node_ids.contains(n))
                .collect(),
            timeouts: self
                .0
                .waiting_timeouts
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default(),
        })
    }

    async fn review_asks(&self, node_ids: &[String]) -> Result<Vec<crate::provider::ReviewAsks>> {
        self.0.request("review_asks").await;
        self.0.asks_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.asks.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn since_my_reviews(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<crate::provider::SinceMyReview>> {
        self.0.request("since_my_reviews").await;
        self.0
            .since_my_calls
            .lock()
            .unwrap()
            .push(node_ids.to_vec());
        let next = self.0.since_my.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn issue_links(&self, node_ids: &[String]) -> Result<Vec<crate::provider::IssueLinks>> {
        self.0.request("issue_links").await;
        self.0.links_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.links.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn pr_rollups(&self, node_ids: &[String]) -> Result<crate::provider::Rollups> {
        self.0.request("pr_rollups").await;
        self.0.rollups_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.rollups.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn my_teams(&self, login: &str) -> Result<Option<Vec<String>>> {
        self.0.request("my_teams").await;
        self.0.teams_calls.lock().unwrap().push(login.to_owned());
        let next = self.0.teams.lock().unwrap().pop_front();
        next.unwrap_or(Ok(None))
    }

    async fn prs_by_id(&self, node_ids: &[String]) -> Result<Vec<PrRecord>> {
        self.0.by_id_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.by_id.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn pr_states(&self, node_ids: &[String]) -> Result<Vec<(String, Option<PrState>)>> {
        self.0.state_calls.lock().unwrap().push(node_ids.to_vec());
        let next = self.0.states.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Vec::new()))
    }

    async fn issue_detail(&self, _node_id: &str) -> Result<crate::issues::IssueDetailRecord> {
        self.0.request("issue_detail").await;
        let next = self.0.issue_details.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Err(Error::NotFound {
                what: "issue".into(),
            })
        })
    }

    async fn issue_write_context(
        &self,
        _ask: &crate::issue_writes::Ask,
    ) -> Result<crate::issue_writes::Context> {
        self.0.request("issue_write_context").await;
        Err(Error::NotImplemented("issue writes"))
    }

    async fn issue_by_number(
        &self,
        _full_name: &str,
        _number: u64,
    ) -> Result<crate::issues::IssueDetailRecord> {
        self.0.request("issue_by_number").await;
        let next = self.0.issue_details.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Err(Error::NotFound {
                what: "issue".into(),
            })
        })
    }

    async fn issue_related(&self, _node_id: &str) -> Result<crate::issues::IssueRelated> {
        self.0.request("issue_related").await;
        let next = self.0.issue_related.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Err(Error::NotFound {
                what: "issue".into(),
            })
        })
    }

    async fn search_issues_paged(
        &self,
        query: &str,
        paging: crate::provider::Paging<'_, crate::issues::IssueRecord>,
    ) -> Result<crate::issues::IssueSearch> {
        self.0.request("search_issues").await;
        self.0.issue_queries.lock().unwrap().push(query.to_owned());
        self.0.issue_first_pages.lock().unwrap().push(paging.first);
        self.0
            .issue_walks
            .lock()
            .unwrap()
            .push(crate::provider::walking());
        let next = self.0.issue_answers.lock().unwrap().pop_front();
        let result = next.unwrap_or_else(|| Ok(issues_found(Vec::new())));
        // Pages as the host sends them: `first`, then 25 each; a failing
        // search sends its pages before the failure, a gap later.
        let paged = match &result {
            Ok(r) => r.issues.clone(),
            Err(_) => std::mem::take(&mut *self.0.issue_pages_before_error.lock().unwrap()),
        };
        if let Some(each) = paging.each {
            let gap = *self.0.page_gap.lock().unwrap();
            let mut rest: &[crate::issues::IssueRecord] = &paged;
            let mut size = paging.first.unwrap_or(25) as usize;
            while !rest.is_empty() {
                let (page, more) = rest.split_at(size.min(rest.len()));
                each(page);
                (rest, size) = (more, 25);
                if (!rest.is_empty() || result.is_err()) && !gap.is_zero() {
                    tokio::time::sleep(gap).await;
                }
            }
        }
        result
    }

    async fn search_prs_paged(
        &self,
        query: &str,
        paging: crate::provider::Paging<'_>,
    ) -> Result<SearchResult> {
        self.0.first_pages.lock().unwrap().push(paging.first);
        self.0
            .walks
            .lock()
            .unwrap()
            .push(crate::provider::walking());
        for _ in 0..self.0.walk_pages.load(Ordering::SeqCst).max(1) {
            self.0.request("search_prs").await;
        }
        self.0.calls.lock().unwrap().push(clock());
        self.0.queries.lock().unwrap().push(query.to_owned());
        let gate = self.0.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.await;
        }
        let next = self.0.answers.lock().unwrap().pop_front();
        let mut result = next.unwrap_or_else(|| match self.0.fallback.lock().unwrap().clone() {
            Some(prs) => found(prs),
            None => Err(Error::Internal("no more answers".into())),
        });
        if paging.pages == Some(1)
            && let Ok(found) = &mut result
        {
            let cap = paging.first.unwrap_or(25) as usize;
            if found.prs.len() > cap {
                found.prs.truncate(cap);
                found.complete = false;
                found.read_all = false;
            }
        }
        // Pages as the host sends them: `first`, then 25 each. A failing
        // search sends its pages before the failure, which comes a gap
        // later.
        let paged = match &result {
            Ok(r) => r.prs.clone(),
            Err(_) => std::mem::take(&mut *self.0.pages_before_error.lock().unwrap()),
        };
        if let Some(each) = paging.each
            && !paged.is_empty()
        {
            let gap = *self.0.page_gap.lock().unwrap();
            let mut rest: &[PrRecord] = &paged;
            let mut size = paging.first.unwrap_or(25) as usize;
            while !rest.is_empty() {
                let (page, more) = rest.split_at(size.min(rest.len()));
                each(page);
                self.0
                    .page_walks
                    .lock()
                    .unwrap()
                    .push(crate::provider::walking());
                (rest, size) = (more, 25);
                if (!rest.is_empty() || result.is_err()) && !gap.is_zero() {
                    tokio::time::sleep(gap).await;
                }
            }
        }
        result
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ngt-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn owner_of(user: u64, login: &str) -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: user,
        },
        login: login.into(),
        scopes: "repo".into(),
    }
}

fn owner() -> Owner {
    owner_of(1, "me")
}

fn pr(number: u64) -> PrRecord {
    PrRecord {
        repo: RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "org/app".into(),
            is_private: false,
        },
        number,
        node_id: format!("PR_{number}"),
        title: format!("PR {number}"),
        body: format!("body {number}"),
        author_login: Some("a".into()),
        author_kind: ngt_proto::AuthorKind::User,
        state: PrState::Open,
        is_draft: false,
        labels: vec![],
        comments_count: 0,
        created_at_ms: 1,
        updated_at_ms: number as i64,
        host_updated_at: "2026-09-24T10:00:00Z".into(),
        details: None,
    }
}

/// A PR with known green CI on a head: its waiting workflows are due.
fn waiting_pr(number: u64) -> PrRecord {
    let mut p = pr(number);
    p.details = Some(PrDetails {
        stack: None,
        read_by_viewer: None,
        base_ref: None,
        head_ref: None,
        my_review: None,
        review_decision: None,
        ci_state: Some(CiState::Success),
        head_sha: Some("a".repeat(40)),
        ci_known: true,
        head_at_ms: None,
        review_known: true,
        opinions: None,
        size: None,
        mergeable: None,
    });
    p
}

fn pr_id(number: u64) -> PrId {
    PrId {
        host: Host::github_com(),
        repo_db_id: 7,
        number,
    }
}

fn found(prs: Vec<PrRecord>) -> Result<SearchResult> {
    Ok(SearchResult {
        total: prs.len() as u64,
        complete: true,
        prs,
        hidden: None,
        read_all: true,
    })
}

fn rate_limited(secs: u64) -> Result<SearchResult> {
    Err(Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: secs,
    })
}

fn numbers(view: &SectionView) -> Vec<u64> {
    view.prs.iter().map(|p| p.id.number).collect()
}

/// Store a successful fetch that started `ago` before now.
async fn seed(cache: &Cache, prs: Vec<PrRecord>, ago: Duration) {
    cache
        .record_section_fetch(SectionFetch {
            section_key: Section::review_queue().key,
            started_ms: clock() - ms_of(ago),
            finished_ms: clock() - ms_of(ago),
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        })
        .await
        .unwrap();
}

type Make = Box<dyn FnOnce() -> Result<Connected<Fake>> + Send>;
type Connect = Box<dyn FnMut() -> Ready<Result<Connected<Fake>>> + Send>;

/// A connect factory: each call takes the next result. Also counts calls.
fn connects(results: Vec<Make>) -> (Connect, Arc<AtomicU32>) {
    let count = Arc::new(AtomicU32::new(0));
    let mut queue: VecDeque<Make> = results.into();
    let seen = count.clone();
    let f = move || {
        seen.fetch_add(1, Ordering::SeqCst);
        std::future::ready(match queue.pop_front() {
            Some(make) => make(),
            None => Err(Error::Internal("connected too often".into())),
        })
    };
    (Box::new(f), count)
}

fn ok(state: &Arc<State>, cache: &Cache, label: &str) -> Make {
    let (state, cache, label) = (state.clone(), cache.clone(), label.to_owned());
    Box::new(move || {
        Ok(Connected {
            provider: Fake(state),
            cache,
            label,
        })
    })
}

fn err(e: Error) -> Make {
    Box::new(move || Err(e))
}

/// The log lines a session writes on the test's thread (NEX-212): each
/// event's message and fields as text. Set with `Logs::install`; the
/// session task runs on the same thread in a `#[tokio::test]`.
#[derive(Clone)]
struct Logs {
    lines: Arc<Mutex<Vec<String>>>,
    count: watch::Sender<usize>,
}

impl Logs {
    fn new() -> Self {
        Self {
            lines: Arc::default(),
            count: watch::channel(0).0,
        }
    }

    /// Captures this thread's log lines until the guard drops.
    ///
    /// tracing keeps one interest per log line for all threads. While
    /// only one subscriber is registered, it asks only the default of
    /// the thread that meets a line first: on another test's thread that
    /// is no subscriber, and the line stays off for this capture too
    /// (NEX-364). A second subscriber that lives for the whole run makes
    /// tracing ask every live subscriber, this capture too.
    fn install(&self) -> tracing::subscriber::DefaultGuard {
        static QUIET: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        QUIET.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
        tracing::subscriber::set_default(self.clone())
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Waits until a line holds `needle`; the run's watchdog ends a hang.
    async fn until(&self, run: &mut Run, needle: &str) -> String {
        let mut count = self.count.subscribe();
        let found = |lines: &Mutex<Vec<String>>| {
            lines
                .lock()
                .unwrap()
                .iter()
                .find(|l| l.contains(needle))
                .cloned()
        };
        loop {
            if let Some(line) = found(&self.lines) {
                return line;
            }
            tokio::select! {
                _ = count.changed() => {}
                _ = run.dog.wait_for(|stalled| *stalled) => {
                    panic!("no log line with {needle:?}; lines: {:#?}", self.lines());
                }
            }
        }
    }
}

/// NEX-364: tracing keeps one interest per log line for all threads.
/// Another test's thread can meet a line first, with no capture there;
/// the capture must still get the line on its own thread.
#[test]
fn logs_get_a_line_another_thread_met_first() {
    fn warn() {
        tracing::warn!("a line two threads write");
    }
    let logs = Logs::new();
    let _logging = logs.install();
    std::thread::spawn(warn).join().unwrap();
    warn();
    assert_eq!(logs.lines(), ["a line two threads write "]);
}

struct LineText(String);

impl tracing::field::Visit for LineText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0.push_str(&format!("{value:?} "));
        } else {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }
}

impl tracing::Subscriber for Logs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = LineText(String::new());
        event.record(&mut text);
        self.lines.lock().unwrap().push(text.0);
        self.count.send_modify(|n| *n += 1);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A running session and what it sent.
struct Run {
    updates: mpsc::Receiver<Update>,
    commands: mpsc::Sender<Command>,
    seen: Vec<Update>,
    dog: watch::Receiver<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Run {
    fn start(preload: Option<(Cache, String)>, connect: Connect) -> Self {
        Self::start_with(preload, connect)
    }

    /// Any connect factory, for example one that waits for a gate.
    fn start_with<C, F>(preload: Option<(Cache, String)>, connect: C) -> Self
    where
        C: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected<Fake>>> + Send + 'static,
    {
        let mut connect = connect;
        Self::start_rebuild(preload, move |_| connect())
    }

    /// A connect factory that sees how the session wants the cache
    /// opened (NEX-129).
    fn start_rebuild<C, F>(preload: Option<(Cache, String)>, connect: C) -> Self
    where
        C: FnMut(crate::cache::Rebuild) -> F + Send + 'static,
        F: Future<Output = Result<Connected<Fake>>> + Send + 'static,
    {
        let (tx, updates) = mpsc::channel(4096);
        let (commands, cmd_rx) = mpsc::channel(64);
        let state_dir = STATE_DIR.with(|s| s.borrow().clone());
        // `:theme` writes next to the history, when a test keeps one.
        let config_file = state_dir.as_ref().map(|d| d.join("config.toml"));
        let setup = Setup {
            sections: sections(),
            state_dir,
            repos: REPOS.with(|r| r.borrow().clone()),
            alerts: ALERTS.with(|a| a.borrow().clone()),
            doctor: DOCTOR.with(|d| d.borrow().clone()),
            config_file,
            scopes: Vec::new(),
            warm_sections: WARM.with(Cell::get),
            issue_tabs: crate::issues::Tab::defaults(),
            triage: crate::triage::TriageConfig::default(),
        };
        let task = tokio::spawn(run(preload, setup, connect, cmd_rx, tx, clock));
        // Real time, so paused tokio time cannot fire it.
        let (bark, dog) = watch::channel(false);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            let _ = bark.send(true);
        });
        Self {
            updates,
            commands,
            seen: Vec::new(),
            dog,
            task,
        }
    }

    /// Quit as the TUI does: close the commands, and wait for the session
    /// to end.
    async fn quit(self) {
        drop(self.commands);
        self.task.await.unwrap();
    }

    async fn send(&self, c: Command) {
        self.commands.send(c).await.unwrap();
    }

    /// Wait for a fake provider call without relying on the paused clock.
    /// The real-time watchdog still fails a test whose worker never starts.
    async fn provider_started(&mut self, started: oneshot::Receiver<()>) {
        tokio::select! {
            result = started => {
                result.expect("the provider start signal was dropped");
            }
            _ = self.dog.wait_for(|stalled| *stalled) => {
                panic!("session stalled or ended; seen: {:#?}", self.seen);
            }
        }
    }

    /// Updates until one matches; returns it.
    async fn until(&mut self, want: impl Fn(&Update) -> bool) -> Update {
        loop {
            let got = tokio::select! {
                u = self.updates.recv() => u,
                _ = self.dog.wait_for(|stalled| *stalled) => None,
            };
            let Some(u) = got else {
                panic!("session stalled or ended; seen: {:#?}", self.seen);
            };
            self.seen.push(u.clone());
            if want(&u) {
                return u;
            }
        }
    }

    async fn sync_done(&mut self) -> Update {
        self.until(|u| matches!(u, Update::Syncing(false))).await
    }

    /// A world sync started and ended. One run can tell the feeds more
    /// than once (NEX-169), so `EventsChanged` is no sign of its end.
    async fn world_synced(&mut self) {
        self.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        self.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
    }

    /// Everything sent so far, without waiting.
    fn drain(&mut self) {
        while let Ok(u) = self.updates.try_recv() {
            self.seen.push(u);
        }
    }
}

fn last_section(seen: &[Update]) -> &SectionView {
    seen.iter()
        .rev()
        .find_map(|u| match u {
            Update::Section(v) => Some(v),
            _ => None,
        })
        .expect("no section update")
}

fn kinds(seen: &[Update]) -> Vec<String> {
    seen.iter()
        .map(|u| match u {
            Update::Account { label, previous } => format!("account {label} was {previous:?}"),
            Update::Section(v) => format!("section {:?}", numbers(v)),
            // NEX-405: each section's rows, sent after each section.
            Update::SectionSizes(s) => {
                format!("sizes {:?}", s.iter().map(|z| z.rows()).collect::<Vec<_>>())
            }
            Update::Syncing(on) => format!("syncing {on}"),
            Update::Values(_) => "values".into(),
            // NEX-182: the connect, as the list says it.
            Update::Reading(r) if r.pr.is_none() && !r.feeds => {
                format!("connecting {}", r.connecting)
            }
            other => format!("{other:?}"),
        })
        .collect()
}

async fn local<F: Future>(f: F) -> F::Output {
    f.await
}

#[tokio::test(start_paused = true)]
async fn paints_from_cache_then_syncs() {
    local(async {
        fresh_clock();
        let dir = Dir::new("paint");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .push_back(found(vec![pr(1), pr(2)]));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        // Cached list before any network; one Account only (same account).
        assert_eq!(
            kinds(&run.seen),
            [
                "account me@github.com was None",
                "section [1]",
                "sizes [1]",
                "values",
                // NEX-182: the list says it connects until it is done.
                "connecting true",
                "connecting false",
                "syncing true",
                // NEX-220: the search page as it comes, then the sync.
                "section [2, 1]",
                "section [2, 1]",
                "sizes [2]",
                "syncing false"
            ]
        );
    })
    .await;
}

/// ADR 0015: a quick restart (or another process's recent sync) does not
/// sync again at start; the schedule continues from the last attempt.
#[tokio::test(start_paused = true)]
async fn fresh_data_waits_for_the_schedule() {
    local(async {
        fresh_clock();
        let dir = Dir::new("fresh");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 20 * SEC).await;
        let seeded_at = clock() - ms_of(20 * SEC);
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        tokio::time::sleep(5 * SEC).await;
        assert!(
            state.calls.lock().unwrap().is_empty(),
            "synced fresh data again"
        );
        run.sync_done().await;
        let gap = state.calls.lock().unwrap()[0] - seeded_at;
        assert!(
            (27_000..=30_000).contains(&gap),
            "first sync {gap} ms after the last"
        );
    })
    .await;
}

/// A failed sync keeps the data, records the error and the host's wait, and
/// the next try honours that wait instead of the 60 s interval.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_keeps_the_list_and_delays_the_next_try() {
    local(async {
        fresh_clock();
        let dir = Dir::new("ratelimit");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .extend([rate_limited(120), found(vec![pr(1), pr(3)])]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);

        run.sync_done().await;
        let failed = last_section(&run.seen).clone();
        assert_eq!(numbers(&failed), vec![1], "old data stays");
        let sync = failed.sync.unwrap();
        assert_eq!(sync.last_error.unwrap().code, "rate_limited");
        assert!(sync.last_synced_at_ms.is_some(), "its age stays visible");
        let first = state.calls.lock().unwrap()[0];
        let allowed = sync.next_allowed_at_ms.expect("the wait is stored");
        assert!((first + 119_000..=first + 121_000).contains(&allowed));

        run.sync_done().await;
        let gap = state.calls.lock().unwrap()[1] - first;
        assert!(
            gap >= 120_000,
            "retried after {gap} ms, before the host allowed"
        );
        let done = last_section(&run.seen).sync.clone().unwrap();
        assert_eq!((done.last_error, done.next_allowed_at_ms), (None, None));
    })
    .await;
}

/// The stored wait also binds the next start (or another process).
#[tokio::test(start_paused = true)]
async fn a_restart_honours_a_stored_wait() {
    local(async {
        fresh_clock();
        let dir = Dir::new("restart");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let first = Arc::new(State::default());
        first.answers.lock().unwrap().push_back(rate_limited(300));
        let (connect, _) = connects(vec![ok(&first, &cache, "me@github.com")]);
        let mut a = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        a.sync_done().await;
        let failed_at = first.calls.lock().unwrap()[0];
        drop(a); // the first session ends

        let second = Arc::new(State::default());
        *second.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&second, &cache, "me@github.com")]);
        let mut b = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        b.sync_done().await;
        let gap = second.calls.lock().unwrap()[0] - failed_at;
        assert!(
            gap >= 300_000,
            "the restart synced {gap} ms after a 300 s rate limit"
        );
    })
    .await;
}

/// Store `number` as a PR that is in no section, last fetched `ago`.
async fn orphan(cache: &Cache, number: u64, ago: Duration) {
    let key = format!("gone-{number}");
    for prs in [vec![pr(number)], vec![]] {
        cache
            .record_section_fetch(SectionFetch {
                section_key: key.clone(),
                started_ms: clock() - ms_of(ago),
                finished_ms: clock() - ms_of(ago),
                complete: true,
                total: prs.len() as u64,
                prs,
                hidden: None,
                read_all: true,
            })
            .await
            .unwrap();
    }
}

/// NEX-140: a walk that read every page, where an organization hid PRs
/// from the token (SAML SSO), missed only those. Every unseen member the
/// host answers for left the search, open or not, in any section; the one
/// it gives no state for (hidden) stays. The section stays incomplete.
/// A walk that did not read every page still drops only closed PRs.
#[tokio::test(start_paused = true)]
async fn a_walk_that_read_every_page_drops_every_unseen_pr_the_token_can_read() {
    fresh_clock();
    let dir = Dir::new("read-all-hidden");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let hidden = |prs: Vec<PrRecord>, read_all: bool| {
        Ok(SearchResult {
            total: 5,
            complete: false,
            prs,
            hidden: Some(crate::provider::Hidden {
                count: 1,
                why: "an organization on github.com requires SAML single sign-on".into(),
                hint: "Authorize the token.".into(),
            }),
            read_all,
        })
    };
    let members = |cache: Cache, key: String| async move {
        let mut n: Vec<u64> = cache
            .section(key, 100)
            .await
            .unwrap()
            .prs
            .iter()
            .map(|p| p.id.number)
            .collect();
        n.sort_unstable();
        n
    };
    // A section that may hold closed PRs: the read-all rule needs none.
    let asked = Section::new("Asked", "is:pr review-requested:@me").unwrap();
    assert!(!asked.open_only());
    let keys = vec![asked.key.clone()];
    seed_in(&cache, &asked, (1..=5).map(pr).collect(), MIN).await;
    let state = Arc::new(State::default());
    let fake = Fake(state.clone());
    state
        .answers
        .lock()
        .unwrap()
        .push_back(hidden(vec![pr(1)], true));
    // #2 is open but asks no more, #3 merged, #4 gone; #5 is hidden.
    state.states.lock().unwrap().push_back(Ok(vec![
        ("PR_2".into(), Some(PrState::Open)),
        ("PR_3".into(), Some(PrState::Merged)),
        ("PR_4".into(), None),
    ]));
    sync_section(&fake, &cache, &asked, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(members(cache.clone(), asked.key.clone()).await, [1, 5]);
    let sync = cache
        .section(asked.key.clone(), 1)
        .await
        .unwrap()
        .sync
        .unwrap();
    assert_eq!((sync.complete, sync.read_all), (Some(false), Some(true)));
    assert!(sync.complete_for_token());

    // Not every page read: in a section of open PRs only closed ones go.
    tokio::time::advance(2 * MIN).await;
    let queue = Section::review_queue();
    seed(&cache, (6..=8).map(pr).collect(), MIN).await;
    state
        .answers
        .lock()
        .unwrap()
        .push_back(hidden(vec![pr(6)], false));
    state.states.lock().unwrap().push_back(Ok(vec![
        ("PR_7".into(), Some(PrState::Open)),
        ("PR_8".into(), Some(PrState::Closed)),
    ]));
    sync_section(
        &fake,
        &cache,
        &queue,
        std::slice::from_ref(&queue.key),
        clock,
        0,
    )
    .await
    .unwrap();
    assert_eq!(members(cache.clone(), queue.key.clone()).await, [6, 7]);
    let sync = cache.section(queue.key, 1).await.unwrap().sync.unwrap();
    assert_eq!(sync.read_all, Some(false));
    assert!(!sync.complete_for_token());
}

/// NEX-100: after an incomplete walk of a section of open PRs, the members
/// it did not see are read one by one. A closed, merged or gone PR leaves;
/// one still open stays. A complete walk, or a section that may hold
/// closed PRs, reads nothing more. A failed read keeps every member, and a
/// rate limit holds the next sync.
#[tokio::test(start_paused = true)]
async fn an_incomplete_walk_drops_the_unseen_prs_that_closed() {
    fresh_clock();
    let dir = Dir::new("unseen-closed");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let queue = Section::review_queue();
    assert!(queue.open_only());
    let keys = vec![queue.key.clone()];
    let members = |cache: Cache, key: String| async move {
        let mut n: Vec<u64> = cache
            .section(key, 100)
            .await
            .unwrap()
            .prs
            .iter()
            .map(|p| p.id.number)
            .collect();
        n.sort_unstable();
        n
    };
    let incomplete = |prs: Vec<PrRecord>| {
        Ok(SearchResult {
            total: 5,
            complete: false,
            prs,
            hidden: None,
            read_all: false,
        })
    };
    seed(&cache, (1..=5).map(pr).collect(), MIN).await;
    let state = Arc::new(State::default());
    let fake = Fake(state.clone());
    state
        .answers
        .lock()
        .unwrap()
        .push_back(incomplete(vec![pr(1)]));
    state.states.lock().unwrap().push_back(Ok(vec![
        ("PR_2".into(), Some(PrState::Closed)),
        ("PR_3".into(), Some(PrState::Merged)),
        ("PR_4".into(), None),
        ("PR_5".into(), Some(PrState::Open)),
    ]));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(members(cache.clone(), queue.key.clone()).await, [1, 5]);

    // Their states are stored (#661), with what the host said.
    let stored = |n: u64| {
        let cache = cache.clone();
        async move {
            let pr = cache.get_pr_summary(pr_id(n)).await.unwrap().unwrap();
            (pr.state, pr.fetched_at_ms)
        }
    };
    let at = stored(5).await.1;
    for (n, want) in [
        (2, PrState::Closed),
        (3, PrState::Merged),
        (4, PrState::Open),
        (5, PrState::Open),
    ] {
        assert_eq!(stored(n).await, (want, at), "PR {n}");
    }
    // #4 is open as far as ngt knows, and no section holds it: the read of
    // the PRs outside every section does not ask for it again at once.
    let mut calls = std::mem::take(&mut *state.state_calls.lock().unwrap());
    calls[0].sort();
    assert_eq!(calls, [["PR_2", "PR_3", "PR_4", "PR_5"]], "asked once");

    // A complete walk prunes by itself and reads no state of a member.
    // #5 left; it was asked for less than 15 minutes ago.
    state.answers.lock().unwrap().push_back(found(vec![pr(1)]));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    assert!(state.state_calls.lock().unwrap().is_empty());
    assert_eq!(members(cache.clone(), queue.key.clone()).await, [1]);

    // A section that may hold closed PRs reads no state.
    let any = Section::new("Mine", "is:pr author:@me").unwrap();
    assert!(!any.open_only());
    seed_in(&cache, &any, vec![pr(6), pr(7)], MIN).await;
    state
        .answers
        .lock()
        .unwrap()
        .push_back(incomplete(vec![pr(6)]));
    sync_section(
        &fake,
        &cache,
        &any,
        std::slice::from_ref(&any.key),
        clock,
        0,
    )
    .await
    .unwrap();
    assert!(state.state_calls.lock().unwrap().is_empty());
    assert_eq!(members(cache.clone(), any.key.clone()).await, [6, 7]);

    // A failed read keeps the members; a rate limit holds the sections.
    // (The seed must start after the last sync, or rule 6 ignores it.)
    tokio::time::advance(2 * MIN).await;
    seed(&cache, vec![pr(1), pr(8)], MIN).await;
    state
        .answers
        .lock()
        .unwrap()
        .push_back(incomplete(vec![pr(1)]));
    state
        .states
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 300,
        }));
    let failure = sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap_err();
    assert!(matches!(failure.error, Error::RateLimited { .. }));
    assert_eq!(members(cache.clone(), queue.key.clone()).await, [1, 8]);
    let held = cache
        .section(queue.key.clone(), 1)
        .await
        .unwrap()
        .sync
        .unwrap();
    assert!(
        held.next_allowed_at_ms
            .is_some_and(|t| t >= clock() + 299_000),
        "{held:?}"
    );
}

/// #661: PRs that left every section.
mod left_states {
    use super::*;

    struct Setup {
        _dir: Dir,
        cache: Cache,
        state: Arc<State>,
        fake: Fake,
        queue: Section,
    }

    /// PRs 1 and 2 are members; the next syncs list PR 1 only.
    async fn setup(name: &str) -> Setup {
        fresh_clock();
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1), pr(2)], MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        Setup {
            _dir: dir,
            cache,
            fake: Fake(state.clone()),
            state,
            queue: Section::review_queue(),
        }
    }

    impl Setup {
        fn answer(&self, a: Result<States>) {
            self.state.states.lock().unwrap().push_back(a);
        }

        async fn sync(&self) -> std::result::Result<(), Failure> {
            let keys = [self.queue.key.clone()];
            sync_section(&self.fake, &self.cache, &self.queue, &keys, clock, 0).await
        }

        fn calls(&self) -> Vec<Vec<String>> {
            std::mem::take(&mut *self.state.state_calls.lock().unwrap())
        }

        async fn two(&self) -> crate::cache::PrView {
            self.cache.get_pr(pr_id(2)).await.unwrap().unwrap()
        }

        async fn state(&self) -> PrState {
            self.two().await.summary.state
        }
    }

    fn merged() -> Result<States> {
        Ok(vec![("PR_2".into(), Some(PrState::Merged))])
    }

    /// The whole path: the PR merges and leaves its section; the row, the
    /// search, the preview and `pr status` say merged, with no detail
    /// read. The other facts keep their age, and nothing is asked again.
    #[tokio::test(start_paused = true)]
    async fn a_pr_that_merges_and_leaves_reads_merged() {
        let s = setup("left-merges").await;
        let fetched = s.two().await.summary.fetched_at_ms;
        s.answer(merged());
        s.sync().await.unwrap();
        assert_eq!(s.calls(), [["PR_2"]]);
        let view = s.two().await;
        assert_eq!(view.summary.state, PrState::Merged);
        assert_eq!(view.summary.fetched_at_ms, fetched);
        assert!(view.landing.is_some(), "a merged PR has its landing read");
        let members = s.cache.section(s.queue.key.clone(), 9).await.unwrap();
        assert_eq!(numbers(&members), [1]);
        let hits = s.cache.search("is:merged PR".into(), 9).await.unwrap();
        assert_eq!(hits.hits[0].pr.id, pr_id(2));
        let preview = s.cache.get_pr_preview(pr_id(2)).await.unwrap().unwrap();
        assert_eq!(preview.summary.state, PrState::Merged);
        let status =
            crate::agent::pr_status_row(&view, clock(), &crate::records::Visibility::default());
        assert_eq!((status.state, status.verdict), ("merged", "merged"));
        for _ in 0..3 {
            tokio::time::advance(20 * MIN).await;
            s.sync().await.unwrap();
        }
        assert!(s.calls().is_empty(), "merged is final");
    }

    /// A PR still open is asked again after 15 minutes, not before. One
    /// an organization hides gets no answer: it changes nothing and waits
    /// the same time. One the host no longer returns waits a day.
    #[tokio::test(start_paused = true)]
    async fn an_open_a_hidden_and_a_gone_pr_wait() {
        let s = setup("left-waits").await;
        let before = s.two().await;
        for answer in [vec![("PR_2".into(), Some(PrState::Open))], vec![]] {
            s.answer(Ok(answer));
            s.sync().await.unwrap();
            assert_eq!(s.calls(), [["PR_2"]]);
            tokio::time::advance(14 * MIN).await;
            s.sync().await.unwrap();
            assert!(s.calls().is_empty(), "before its time");
            tokio::time::advance(MIN).await;
            assert_eq!(s.two().await.summary, before.summary);
        }
        s.answer(Ok(vec![("PR_2".into(), None)]));
        s.sync().await.unwrap();
        assert_eq!(s.calls(), [["PR_2"]]);
        tokio::time::advance(23 * 60 * MIN).await;
        s.sync().await.unwrap();
        assert!(s.calls().is_empty(), "gone: a day");
        tokio::time::advance(60 * MIN).await;
        s.answer(merged());
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Merged);
    }

    /// A failed read changes nothing and does not fail the sync; it is
    /// not repeated with each sync. A rate limit holds the account: the
    /// next pass sends nothing. A refused token stops the sync.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_changes_nothing() {
        let s = setup("left-fails").await;
        let before = s.two().await;
        s.answer(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        s.sync().await.unwrap();
        s.sync().await.unwrap();
        assert_eq!(s.calls().len(), 1, "the claim holds after a failure");
        // The batch waits longer than the claim: it does not keep the
        // rest from being asked.
        tokio::time::advance(MIN).await;
        seed_in(&s.cache, &s.queue, vec![pr(1), pr(3)], Duration::ZERO).await;
        s.sync().await.unwrap();
        assert_eq!(s.calls(), [["PR_3"]]);
        tokio::time::advance(4 * MIN).await;
        s.answer(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
        let failure = s.sync().await.unwrap_err();
        assert!(failure.listed, "the list itself is stored");
        assert!(matches!(failure.error, Error::RateLimited { .. }));
        assert_eq!(s.calls().len(), 1);
        tokio::time::advance(5 * MIN).await;
        assert_eq!(read_left_states(&s.fake, &s.cache, clock).await.unwrap(), 0);
        assert!(s.calls().is_empty(), "the hold");
        tokio::time::advance(6 * MIN).await;
        s.answer(Err(Error::Auth {
            message: "bad credentials".into(),
            remediation: "log in".into(),
        }));
        let failure = s.sync().await.unwrap_err();
        assert!(failure.listed && matches!(failure.error, Error::Auth { .. }));
        let after = s.two().await;
        assert_eq!(after.summary, before.summary);
        tokio::time::advance(MIN).await;
        s.answer(merged());
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Merged);
    }

    /// Two processes share one read: the second finds the claim, then the
    /// rows read.
    #[tokio::test(start_paused = true)]
    async fn two_processes_share_one_read() {
        let s = setup("left-two").await;
        let until = clock() + ms_of(MIN);
        let claim = || s.cache.claim_scope("states".into(), clock(), until, false);
        assert!(claim().await.unwrap());
        s.sync().await.unwrap();
        assert!(s.calls().is_empty(), "another process reads them");
        s.cache.release_scope("states".into(), until).await.unwrap();
        s.answer(merged());
        s.sync().await.unwrap();
        assert_eq!(s.calls().len(), 1);
        assert!(claim().await.unwrap(), "given back after the read");
    }

    /// At most 100 PRs per read, and one read per claim while more wait.
    #[tokio::test(start_paused = true)]
    async fn a_read_is_one_batch() {
        let s = setup("left-batch").await;
        tokio::time::advance(MIN).await;
        let mut all: Vec<_> = (1..=151).map(pr).collect();
        seed(&s.cache, all.clone(), Duration::ZERO).await;
        all.truncate(1);
        tokio::time::advance(MIN).await;
        s.sync().await.unwrap();
        s.sync().await.unwrap();
        let first = s.calls();
        assert_eq!(first.iter().map(Vec::len).collect::<Vec<_>>(), [100]);
        tokio::time::advance(MIN).await;
        s.sync().await.unwrap();
        s.sync().await.unwrap();
        let second = s.calls();
        assert_eq!(second.iter().map(Vec::len).collect::<Vec<_>>(), [50]);
        assert!(!second[0].iter().any(|id| first[0].contains(id)));
    }

    /// M1: the PR closes and opens again while no section holds it, with a
    /// read in between. The row does not stay closed.
    #[tokio::test(start_paused = true)]
    async fn a_pr_reopened_outside_every_section_reads_open() {
        let s = setup("left-closed-open").await;
        s.answer(Ok(vec![("PR_2".into(), Some(PrState::Closed))]));
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Closed);
        assert_eq!(s.calls().len(), 1);
        tokio::time::advance(23 * 60 * MIN).await;
        s.sync().await.unwrap();
        assert!(s.calls().is_empty(), "a day");
        tokio::time::advance(60 * MIN).await;
        s.answer(Ok(vec![("PR_2".into(), Some(PrState::Open))]));
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Open);
        // Open again: asked for as any open PR.
        tokio::time::advance(15 * MIN).await;
        s.calls();
        s.sync().await.unwrap();
        assert_eq!(s.calls(), [["PR_2"]]);
    }

    /// The PR is reopened: a section lists it again, and the row is open.
    #[tokio::test(start_paused = true)]
    async fn a_reopened_pr_comes_back_open() {
        let s = setup("left-reopens").await;
        s.answer(Ok(vec![("PR_2".into(), Some(PrState::Closed))]));
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Closed);
        tokio::time::advance(MIN).await;
        let mut back = pr(2);
        back.updated_at_ms = 50;
        let answers = &s.state.answers;
        answers.lock().unwrap().push_back(found(vec![pr(1), back]));
        s.sync().await.unwrap();
        assert_eq!(s.state().await, PrState::Open);
    }
}

/// NEX-92: `doctor --verify` reports a planted drift: the host has another
/// title for a PR it says did not change. The same sample with no plant
/// reports none.
#[tokio::test(start_paused = true)]
async fn verify_reports_a_planted_drift() {
    fresh_clock();
    let dir = Dir::new("verify-drift");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1), pr(2)], MIN).await;
    let queue = Section::review_queue();
    let sample =
        crate::cache::inspect::sample(cache.path(), &Host::github_com(), &queue.key).unwrap();
    assert_eq!(sample.prs.len(), 2);
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);

    state
        .by_id
        .lock()
        .unwrap()
        .push_back(Ok(vec![pr(1), pr(2)]));
    let clean = crate::verify::check(&Fake(state.clone()), &sample, &queue)
        .await
        .unwrap();
    assert_eq!(clean.drift(), 0, "{clean:?}");

    let mut planted = pr(1);
    planted.title = "another title on the host".into();
    state
        .by_id
        .lock()
        .unwrap()
        .push_back(Ok(vec![planted, pr(2)]));
    let r = crate::verify::check(&Fake(state.clone()), &sample, &queue)
        .await
        .unwrap();
    assert_eq!(r.prs.checked, 2);
    assert_eq!(r.prs.drifted, 1);
    assert_eq!(r.prs.fields, [("title".to_owned(), 1)].into());
    let section = r.section.clone().unwrap();
    assert!(
        section.compared && section.missing == 0 && section.extra == 0,
        "{section:?}"
    );
    assert_eq!(r.drift(), 1);
}

/// NEX-368 (GitHub #519): the squash merge commit of #506 in this repo
/// is its `mergeCommit`, and the sync stored it with PR 506 from the
/// merged PR list. GitHub's `associatedPullRequests` for the commit was
/// empty hours after the merge. `verify` links it by the sync's rule, so
/// the right link is no drift; a wrong stored link still is.
#[tokio::test(start_paused = true)]
async fn verify_links_a_landing_as_the_sync_does() {
    use crate::landed::{MergedPr, MergedPrs, PrFacts, PrLink};
    use crate::verify::{LandedSample, Sample};
    // Cut from the real case: the commit and the PR number only.
    const SQUASH: &str = "1d2ca145643a49271d2675fc79b1576870c0023e";
    const LANDED_AT: i64 = 1_762_900_000_000;
    let sample = |link| Sample {
        prs: Vec::new(),
        section: None,
        landed: vec![LandedSample {
            repo_node_id: "R_7".into(),
            branch: "main".into(),
            oid: SQUASH.into(),
            link,
            landed_at_ms: LANDED_AT,
        }],
    };
    let merged = || MergedPrs {
        prs: vec![MergedPr {
            number: 506,
            merge_oid: SQUASH.into(),
            facts: PrFacts {
                title: "PR 506".into(),
                author_login: None,
                author_kind: ngt_proto::AuthorKind::User,
            },
        }],
        complete: true,
    };
    let state = Arc::new(State::default());
    let queue = Section::review_queue();
    for (stored, drifted) in [
        (PrLink::Pr(506), 0),
        (PrLink::Pr(505), 1),
        (PrLink::None, 1),
    ] {
        state.merged.lock().unwrap().push_back(Ok(merged()));
        // What GitHub's association said: no PR, a direct push.
        state.commit_prs.lock().unwrap().clear();
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(SQUASH.into(), PrLink::None)]));
        let r = crate::verify::check(&Fake(state.clone()), &sample(stored), &queue)
            .await
            .unwrap();
        assert_eq!(
            (r.landed.checked, r.landed.drifted),
            (1, drifted),
            "{stored:?}"
        );
    }
    // Read back to the oldest landing, as the sync reads.
    let since = LANDED_AT - crate::events::OVERLAP.as_millis() as i64;
    assert_eq!(*state.merged_calls.lock().unwrap(), [since; 3]);
}

/// NEX-53: retention runs once a day, after a good sync: a PR in no
/// section, not fetched or opened for 30 days, goes. A second sync that
/// day does not prune again. NEX-36: a section no longer configured loses
/// its members first.
#[tokio::test(start_paused = true)]
async fn retention_runs_once_a_day_after_a_good_sync() {
    local(async {
        fresh_clock();
        let dir = Dir::new("prune-daily");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        orphan(&cache, 90, Duration::from_secs(40 * 24 * 3600)).await;
        let removed = Section::new("Removed", "is:pr author:someone").unwrap();
        seed_in(&cache, &removed, vec![pr(92)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        assert!(cache.get_pr(pr_id(90)).await.unwrap().is_none(), "pruned");
        assert!(
            cache.get_pr(pr_id(1)).await.unwrap().is_some(),
            "in a section"
        );
        let gone = cache.section(removed.key.clone(), 10).await.unwrap();
        assert!(gone.prs.is_empty(), "a removed section leaves: {gone:?}");
        assert!(
            cache.get_pr(pr_id(92)).await.unwrap().is_some(),
            "its PR ages out later"
        );

        orphan(&cache, 91, Duration::from_secs(40 * 24 * 3600)).await;
        run.send(Command::Refresh).await;
        run.sync_done().await;
        assert!(
            cache.get_pr(pr_id(91)).await.unwrap().is_some(),
            "not again the same day"
        );
    })
    .await;
}

/// NEX-52: a rate limit on a PR detail fetch binds the account. It is
/// stored, so the next process waits too.
#[tokio::test(start_paused = true)]
async fn a_detail_rate_limit_holds_the_next_process() {
    local(async {
        fresh_clock();
        let dir = Dir::new("detail-limit");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let first = Arc::new(State::default());
        *first.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first
            .details
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 300,
            }));
        let (connect, _) = connects(vec![ok(&first, &cache, "me@github.com")]);
        let mut a = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        a.sync_done().await;
        a.send(Command::Open(pr_id(1))).await;
        a.until(|u| matches!(u, Update::DetailFailed { .. })).await;
        let limited_at = first.detail_calls.lock().unwrap()[0];
        drop(a);

        let second = Arc::new(State::default());
        *second.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&second, &cache, "me@github.com")]);
        let mut b = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        b.sync_done().await;
        let gap = second.calls.lock().unwrap()[0] - limited_at;
        assert!(
            gap >= 300_000,
            "the next process synced {gap} ms after a 300 s rate limit"
        );
    })
    .await;
}

/// NEX-182: the session says it connects while the token is read, and
/// stops saying so when the connect fails: the list shows "connecting",
/// then why it failed.
#[tokio::test(start_paused = true)]
async fn a_failed_connect_ends_connecting() {
    local(async {
        fresh_clock();
        let dir = Dir::new("connecting");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let (connect, _) = connects(vec![err(Error::Auth {
            message: "gh did not give a token for github.com in time".into(),
            remediation: "Run `gh auth status` in a terminal.".into(),
        })]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Reading(r) if !r.connecting))
            .await;
        let seen = kinds(&run.seen);
        let at = |k: &str| seen.iter().position(|s| s.starts_with(k));
        let (on, blocked, off) = (
            at("connecting true").expect("connecting"),
            at("Blocked").expect("blocked"),
            at("connecting false").expect("connected or not"),
        );
        assert!(on < blocked && blocked < off, "{seen:?}");
    })
    .await;
}

/// No token: cached data stays and opens; nothing retries on its own; `r`
/// connects again (for example after `gh auth login`).
#[tokio::test(start_paused = true)]
async fn no_token_blocks_until_r() {
    local(async {
        fresh_clock();
        let dir = Dir::new("blocked");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
        let (connect, count) = connects(vec![
            err(Error::Auth {
                message: "gh is not logged in to github.com".into(),
                remediation: "Run `gh auth login`, or set GH_TOKEN.".into(),
            }),
            ok(&state, &cache, "me@github.com"),
        ]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Blocked { code: "auth", .. }))
            .await;

        run.send(Command::Open(pr_id(1))).await;
        let Update::Pr(p) = run.until(|u| matches!(u, Update::Pr(_))).await else {
            unreachable!()
        };
        assert_eq!(p.body, "body 1");

        tokio::time::sleep(30 * MIN).await;
        assert_eq!(
            count.load(Ordering::SeqCst),
            1,
            "retried a missing token on its own"
        );

        run.send(Command::Refresh).await;
        run.sync_done().await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(numbers(last_section(&run.seen)), vec![2, 1]);
    })
    .await;
}

/// NEX-59: the token is refused mid-session (revoked). ngt reads the
/// token again once (NEX-76); refused again, the sync blocks; cached data
/// stays; the section, detail and event timers all stop, so nothing
/// hammers the host with a dead token; `r` connects again and syncs.
#[tokio::test(start_paused = true)]
async fn a_token_refused_mid_session_stops_every_timer_until_r() {
    local(async {
        fresh_clock();
        let dir = Dir::new("revoked");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        let revoked = || {
            Err(Error::Auth {
                message: "the token was revoked".into(),
                remediation: "Run `gh auth login` again.".into(),
            })
        };
        state.answers.lock().unwrap().extend([
            found(vec![pr(1)]),
            revoked(),
            revoked(),
            found(vec![pr(1), pr(2)]),
        ]);
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        let (connect, count) = connects(vec![
            ok(&state, &cache, "me@github.com"),
            ok(&state, &cache, "me@github.com"),
            ok(&state, &cache, "me@github.com"),
        ]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| matches!(u, Update::Pr(p) if p.detail.is_some()))
            .await;

        run.until(|u| matches!(u, Update::Blocked { code: "auth", .. }))
            .await;
        assert_eq!(numbers(last_section(&run.seen)), vec![1], "the data stays");
        let (searches, details, activity) = (
            state.calls.lock().unwrap().len(),
            state.detail_calls.lock().unwrap().len(),
            state.activity_calls.lock().unwrap().len(),
        );
        tokio::time::sleep(30 * MIN).await;
        run.drain();
        assert_eq!(state.calls.lock().unwrap().len(), searches, "section timer");
        assert_eq!(
            state.detail_calls.lock().unwrap().len(),
            details,
            "detail timer"
        );
        assert_eq!(
            state.activity_calls.lock().unwrap().len(),
            activity,
            "event timer"
        );
        assert_eq!(
            count.load(Ordering::SeqCst),
            2,
            "the token was read again once, then no more"
        );

        // NEX-182: the reconnect says so, though the provider is still
        // set after a refused token.
        let before = run.seen.len();
        run.send(Command::Refresh).await;
        run.sync_done().await;
        assert_eq!(count.load(Ordering::SeqCst), 3);
        let said = run.seen[before..]
            .iter()
            .any(|u| matches!(u, Update::Reading(r) if r.connecting));
        assert!(said, "{:?}", kinds(&run.seen[before..]));
        assert_eq!(numbers(last_section(&run.seen)), vec![2, 1]);
    })
    .await;
}

/// NEX-76: a refused token that gh has renewed since connect (`gh auth
/// refresh`, a short-lived token): ngt reads it again and the sync goes
/// on, with no block and no `r`.
#[tokio::test(start_paused = true)]
async fn a_renewed_token_is_read_again_and_the_sync_goes_on() {
    local(async {
        fresh_clock();
        let dir = Dir::new("renewed");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        state.answers.lock().unwrap().extend([
            Err(Error::Auth {
                message: "github.com rejected the token".into(),
                remediation: "Run `gh auth refresh`.".into(),
            }),
            found(vec![pr(1), pr(2)]),
        ]);
        let (connect, count) = connects(vec![
            ok(&state, &cache, "me@github.com"),
            ok(&state, &cache, "me@github.com"),
        ]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Section(v) if numbers(v) == vec![2, 1]))
            .await;
        assert_eq!(count.load(Ordering::SeqCst), 2, "the token was read again");
        assert!(
            !run.seen.iter().any(|u| matches!(u, Update::Blocked { .. })),
            "no block for a token that works again"
        );
    })
    .await;
}

/// #665: gh can use tokens that expire after 8 hours, and it renews
/// them. A detail read, a write, a log read or a prefetch that meets the
/// refused token asks for the reconnect the sync asks for (NEX-76), which
/// reads the token again. Each `State` here is one token: the first is
/// refused after the first sync, the next connect gives the next one.
mod expiring_token {
    use super::writes::{context, target, write};
    use super::*;
    use crate::review::WriteKind;

    /// GitHub's answer to a token it does not take (HTTP 401), as the
    /// client gives it.
    fn refused<T>() -> Result<T> {
        Err(Error::Auth {
            message: "github.com rejected the token".into(),
            remediation: "Run `gh auth refresh`, or `gh auth login` again.".into(),
        })
    }

    /// A token of `cache`'s account: its section sync works.
    fn token(cache: &Cache, label: &str) -> (Arc<State>, Make) {
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        (state.clone(), ok(&state, cache, label))
    }

    /// A session of `me` that synced with the first token. Each later
    /// connect takes the next of `later`.
    async fn synced(
        dir: &Dir,
        later: impl FnOnce(&Cache) -> Vec<Make>,
    ) -> (Run, Arc<State>, Arc<AtomicU32>) {
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let (old, first) = token(&cache, "me@github.com");
        let mut makes = vec![first];
        makes.extend(later(&cache));
        let (connect, count) = connects(makes);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.sync_done().await;
        (run, old, count)
    }

    fn detail_failed(u: &Update) -> bool {
        matches!(u, Update::DetailFailed { .. })
    }

    /// 401, then 200 with the new token: the read runs again after the
    /// reconnect, in the user lane, and the view never says it failed.
    #[tokio::test(start_paused = true)]
    async fn a_refused_detail_read_runs_again_with_the_new_token() {
        fresh_clock();
        let dir = Dir::new("expired-detail");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make]
        })
        .await;
        let new = renewed.unwrap();
        old.details.lock().unwrap().push_back(refused());
        new.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), Ok(detail_of(1, "SUCCESS"))]);

        run.send(Command::Open(pr_id(1))).await;
        let shown = run
            .until(|u| detail_failed(u) || matches!(u, Update::Pr(p) if p.detail.is_some()))
            .await;
        assert_eq!(conclusion(&shown).as_deref(), Some("SUCCESS"), "{shown:?}");
        assert_eq!(connects.load(Ordering::SeqCst), 2, "one reconnect");
        assert_eq!(old.detail_calls.lock().unwrap().len(), 1);
        assert_eq!(
            new.lanes_of("pr_detail"),
            [crate::provider::Lane::User],
            "the sync after the connect must not hold the read"
        );
        // The refresh 15 s later reads with the new token, and nothing
        // connects again.
        detail_calls_reach(&new, 2, Duration::from_secs(20)).await;
        run.drain();
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        assert!(
            !run.seen
                .iter()
                .any(|u| detail_failed(u) || matches!(u, Update::Blocked { .. })),
            "{:?}",
            kinds(&run.seen)
        );
    }

    /// `r` on an open PR after the token expired: the detail read and
    /// the section sync both meet the old token. They ask for one
    /// reconnect together; the second refusal is the old token's, so it
    /// blocks nothing.
    #[tokio::test(start_paused = true)]
    async fn two_refusals_of_the_old_token_are_one_reconnect() {
        fresh_clock();
        let dir = Dir::new("expired-both");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make]
        })
        .await;
        let new = renewed.unwrap();
        old.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), refused()]);
        new.details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "FAILURE")));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| conclusion(u).as_deref() == Some("SUCCESS"))
            .await;

        // The sync is held until the detail read was refused.
        let (release, held) = oneshot::channel();
        *old.gate.lock().unwrap() = Some(held);
        old.answers.lock().unwrap().push_back(refused());
        run.send(Command::Refresh).await;
        detail_calls_reach(&old, 2, Duration::from_secs(10)).await;
        while old.calls.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        release.send(()).unwrap();
        run.until(|u| conclusion(u).as_deref() == Some("FAILURE"))
            .await;
        run.sync_done().await;
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        assert!(
            !run.seen
                .iter()
                .any(|u| detail_failed(u) || matches!(u, Update::Blocked { .. })),
            "{:?}",
            kinds(&run.seen)
        );
    }

    /// 401 twice: the new token is refused too. The view says so, and
    /// the read asks for no more reconnects, also when the section sync
    /// works with that token. Its own good read allows the next ask.
    #[tokio::test(start_paused = true)]
    async fn a_detail_read_refused_twice_says_so_and_connects_no_more() {
        fresh_clock();
        let dir = Dir::new("expired-detail-twice");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            let (third, last) = token(cache, "me@github.com");
            renewed = Some((new, third));
            vec![make, last]
        })
        .await;
        let (new, third) = renewed.unwrap();
        old.details.lock().unwrap().push_back(refused());
        new.details
            .lock()
            .unwrap()
            .extend([refused(), refused(), refused()]);

        run.send(Command::Open(pr_id(1))).await;
        let u = run.until(detail_failed).await;
        assert!(
            matches!(&u, Update::DetailFailed { code: "auth", .. }),
            "{u:?}"
        );
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        // Two more refreshes are refused: no reconnect for them.
        detail_calls_reach(&new, 3, Duration::from_secs(40)).await;
        tokio::time::sleep(SEC).await;
        assert_eq!(connects.load(Ordering::SeqCst), 2, "never a loop");

        // The token works again, then expires: one more reconnect.
        new.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), refused()]);
        third
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "FAILURE")));
        let shown = run
            .until(|u| conclusion(u).as_deref() == Some("FAILURE"))
            .await;
        assert!(matches!(shown, Update::Pr(_)), "{shown:?}");
        assert_eq!(connects.load(Ordering::SeqCst), 3);
    }

    /// Another account's token (`gh auth switch`): the old account's PR
    /// is never read with it, and its view closes with the account.
    #[tokio::test(start_paused = true)]
    async fn a_detail_read_does_not_run_again_for_another_account() {
        fresh_clock();
        let dir = Dir::new("expired-detail-other");
        let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        let (theirs, make) = token(&bob, "bob@github.com");
        let (mut run, old, connects) = synced(&dir, |_| vec![make]).await;
        old.details.lock().unwrap().push_back(refused());
        theirs.auto_details.store(true, Ordering::SeqCst);

        run.send(Command::Open(pr_id(1))).await;
        let u = run
            .until(|u| detail_failed(u) || matches!(u, Update::Account { .. }))
            .await;
        assert!(
            matches!(&u, Update::Account { label, .. } if label == "bob@github.com"),
            "{u:?}"
        );
        run.sync_done().await;
        tokio::time::sleep(MIN).await;
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        assert!(
            theirs.detail_calls.lock().unwrap().is_empty(),
            "alice's PR was read with bob's token"
        );
    }

    /// A refused write says that nothing was sent, and asks for the
    /// reconnect. It is never sent again by itself: the user prepares
    /// and sends it again, with the new token.
    #[tokio::test(start_paused = true)]
    async fn a_refused_write_is_not_sent_again_by_itself() {
        fresh_clock();
        let dir = Dir::new("expired-write");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make]
        })
        .await;
        let new = renewed.unwrap();
        let is_answer = |u: &Update| {
            matches!(
                u,
                Update::Prepared { .. } | Update::Written { .. } | Update::WriteFailed { .. }
            )
        };
        let prepare = Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        };
        old.contexts.lock().unwrap().push_back(Ok(context(false)));
        old.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), refused()]);
        old.write_results.lock().unwrap().push_back(refused());
        run.send(prepare.clone()).await;
        let u = run.until(is_answer).await;
        assert!(matches!(u, Update::Prepared { .. }), "{u:?}");
        let from = run.seen.len();
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_answer).await;
        let Update::WriteFailed {
            message, unknown, ..
        } = &u
        else {
            panic!("{u:?}");
        };
        assert_eq!(
            message,
            "github.com rejected the token; nothing was sent (ngt reads the token again: \
             send it again)"
        );
        assert!(!unknown, "GitHub refuses it before it runs");
        // The reconnect and its sync; no write goes out with the new
        // token.
        run.sync_done().await;
        tokio::time::sleep(MIN).await;
        run.drain();
        assert_eq!(connects.load(Ordering::SeqCst), 2, "one reconnect");
        assert!(
            run.seen[from..]
                .iter()
                .any(|u| matches!(u, Update::Reading(r) if r.connecting)),
            "{:?}",
            kinds(&run.seen[from..])
        );
        assert_eq!(*old.writes.lock().unwrap(), [WriteKind::Comment]);
        assert!(new.writes.lock().unwrap().is_empty(), "sent by itself");

        // The user sends it again.
        new.contexts.lock().unwrap().push_back(Ok(context(false)));
        new.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), Ok(detail_of(1, "SUCCESS"))]);
        run.send(prepare).await;
        let u = run.until(is_answer).await;
        assert!(matches!(u, Update::Prepared { .. }), "{u:?}");
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_answer).await;
        assert!(matches!(u, Update::Written { .. }), "{u:?}");
        assert_eq!(*new.writes.lock().unwrap(), [WriteKind::Comment]);
        assert_eq!(connects.load(Ordering::SeqCst), 2);
    }

    /// 401 twice: the token read again is refused too (the sync blocks).
    /// A write then says that nothing was sent, and nothing connects.
    /// Another account's token: the write prepared for the old account
    /// is not sent with it.
    #[tokio::test(start_paused = true)]
    async fn a_write_refused_twice_or_for_another_account_sends_nothing() {
        fresh_clock();
        let prepare = Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        };
        let failed = |u: &Update| match u {
            Update::WriteFailed { message, .. } => Some(message.clone()),
            _ => None,
        };
        let is_answer =
            |u: &Update| matches!(u, Update::Prepared { .. } | Update::WriteFailed { .. });

        let dir = Dir::new("expired-write-twice");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make]
        })
        .await;
        let new = renewed.unwrap();
        for state in [&old, &new] {
            state.contexts.lock().unwrap().push_back(Ok(context(false)));
            state
                .details
                .lock()
                .unwrap()
                .extend([Ok(detail_of(1, "SUCCESS")), refused()]);
            state.write_results.lock().unwrap().push_back(refused());
        }
        new.answers.lock().unwrap().push_back(refused());
        run.send(prepare.clone()).await;
        run.until(is_answer).await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        run.until(|u| failed(u).is_some()).await;
        run.until(|u| matches!(u, Update::Blocked { code: "auth", .. }))
            .await;
        run.send(prepare.clone()).await;
        let u = run.until(is_answer).await;
        assert!(matches!(u, Update::Prepared { .. }), "{u:?}");
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(|u| failed(u).is_some()).await;
        assert_eq!(
            failed(&u).unwrap(),
            "github.com rejected the token; nothing was sent"
        );
        tokio::time::sleep(MIN).await;
        assert_eq!(connects.load(Ordering::SeqCst), 2, "never a loop");

        let dir = Dir::new("expired-write-other");
        let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        let (theirs, make) = token(&bob, "bob@github.com");
        let (mut run, old, _) = synced(&dir, |_| vec![make]).await;
        old.contexts.lock().unwrap().push_back(Ok(context(false)));
        old.details
            .lock()
            .unwrap()
            .extend([Ok(detail_of(1, "SUCCESS")), refused()]);
        old.write_results.lock().unwrap().push_back(refused());
        run.send(prepare).await;
        run.until(is_answer).await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        run.until(|u| failed(u).is_some()).await;
        run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
            .await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(|u| failed(u).is_some()).await;
        assert_eq!(
            failed(&u).unwrap(),
            "the write was not prepared for this account; nothing was sent"
        );
        assert!(theirs.writes.lock().unwrap().is_empty());
    }

    /// A refused prepare (the read before a write) asks for the
    /// reconnect too, and says to try again.
    #[tokio::test(start_paused = true)]
    async fn a_refused_prepare_asks_for_the_reconnect() {
        fresh_clock();
        let dir = Dir::new("expired-prepare");
        let (mut run, old, connects) =
            synced(&dir, |cache| vec![token(cache, "me@github.com").1]).await;
        old.contexts.lock().unwrap().push_back(refused());
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        })
        .await;
        let u = run.until(|u| matches!(u, Update::WriteFailed { .. })).await;
        assert!(
            matches!(&u, Update::WriteFailed { message, .. } if message
                == "github.com rejected the token (ngt reads the token again: try again)"),
            "{u:?}"
        );
        run.sync_done().await;
        assert_eq!(connects.load(Ordering::SeqCst), 2);
    }

    /// A refused log read runs again with the new token, once: refused
    /// again, the view says so.
    #[tokio::test(start_paused = true)]
    async fn a_refused_log_read_runs_again_once() {
        fresh_clock();
        let dir = Dir::new("expired-log");
        let mut renewed = None;
        let (mut run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            let (third, last) = token(cache, "me@github.com");
            renewed = Some((new, third));
            vec![make, last]
        })
        .await;
        let (new, third) = renewed.unwrap();
        let text = "##[error]Process completed with exit code 1.\n";
        old.job_logs.lock().unwrap().push_back(refused());
        new.job_logs
            .lock()
            .unwrap()
            .push_back(Ok(crate::ci::JobLog {
                bytes: text.as_bytes().to_vec(),
                total: text.len() as u64,
                start: 0,
            }));
        let read = Command::JobLog {
            repo: "org/app".into(),
            job_id: 7,
        };
        let is_answer =
            |u: &Update| matches!(u, Update::JobLog { .. } | Update::JobLogFailed { .. });
        run.send(read.clone()).await;
        let u = run.until(is_answer).await;
        assert!(matches!(&u, Update::JobLog { job_id: 7, .. }), "{u:?}");
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        run.sync_done().await;

        // Refused with this token and with the next one.
        new.job_logs.lock().unwrap().push_back(refused());
        third.job_logs.lock().unwrap().push_back(refused());
        run.send(read).await;
        let u = run.until(is_answer).await;
        assert!(
            matches!(&u, Update::JobLogFailed { job_id: 7, message, .. }
                if message == "github.com rejected the token"),
            "{u:?}"
        );
        tokio::time::sleep(MIN).await;
        assert_eq!(connects.load(Ordering::SeqCst), 3, "one reconnect each");
        assert!(third.job_logs.lock().unwrap().is_empty());
    }

    /// Another account's token: the old account's log is not read with
    /// it, and the view hears why.
    #[tokio::test(start_paused = true)]
    async fn a_log_is_not_read_again_for_another_account() {
        fresh_clock();
        let dir = Dir::new("expired-log-other");
        let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        let (theirs, make) = token(&bob, "bob@github.com");
        let (mut run, old, _) = synced(&dir, |_| vec![make]).await;
        old.job_logs.lock().unwrap().push_back(refused());
        run.send(Command::JobLog {
            repo: "org/app".into(),
            job_id: 7,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::JobLog { .. } | Update::JobLogFailed { .. }))
            .await;
        assert!(
            matches!(&u, Update::JobLogFailed { job_id: 7, message, .. }
                if message == "the account changed; the log was not read"),
            "{u:?}"
        );
        assert!(theirs.lanes_of("job_log").is_empty());
    }

    /// gh has no token any more: the reconnect fails, and the log's view
    /// hears why, next to the status line.
    #[tokio::test(start_paused = true)]
    async fn a_log_says_why_when_the_reconnect_fails() {
        fresh_clock();
        let dir = Dir::new("expired-log-logged-out");
        let logged_out = err(Error::Auth {
            message: "gh is not logged in to github.com".into(),
            remediation: "Run `gh auth login`.".into(),
        });
        let (mut run, old, _) = synced(&dir, |_| vec![logged_out]).await;
        old.job_logs.lock().unwrap().push_back(refused());
        run.send(Command::JobLog {
            repo: "org/app".into(),
            job_id: 7,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::JobLog { .. } | Update::JobLogFailed { .. }))
            .await;
        assert!(
            matches!(&u, Update::JobLogFailed { job_id: 7, message, .. }
                if message == "gh is not logged in to github.com"),
            "{u:?}"
        );
        assert!(
            run.seen
                .iter()
                .any(|u| matches!(u, Update::Blocked { code: "auth", .. })),
            "{:?}",
            kinds(&run.seen)
        );
    }

    /// A refused prefetch asks for the reconnect, and the queue reads
    /// with the new token at once.
    #[tokio::test(start_paused = true)]
    async fn a_refused_prefetch_reads_again_with_the_new_token() {
        fresh_clock();
        let dir = Dir::new("expired-prefetch");
        let mut renewed = None;
        let (run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make]
        })
        .await;
        let new = renewed.unwrap();
        old.details.lock().unwrap().push_back(refused());
        new.auto_details.store(true, Ordering::SeqCst);
        run.send(Command::Prefetch(by_id([pr_id(1)]))).await;
        detail_calls_reach(&new, 1, Duration::from_secs(10)).await;
        assert_eq!(old.detail_calls.lock().unwrap().len(), 1);
        assert_eq!(connects.load(Ordering::SeqCst), 2);
    }

    /// 401 twice: a prefetch whose new token is refused too waits its
    /// usual minute and asks for no more reconnects, also when the
    /// section sync works.
    #[tokio::test(start_paused = true)]
    async fn a_prefetch_refused_twice_connects_no_more() {
        fresh_clock();
        let dir = Dir::new("expired-prefetch-twice");
        let mut renewed = None;
        let (run, old, connects) = synced(&dir, |cache| {
            let (new, make) = token(cache, "me@github.com");
            renewed = Some(new);
            vec![make, token(cache, "me@github.com").1]
        })
        .await;
        let new = renewed.unwrap();
        old.details.lock().unwrap().push_back(refused());
        new.details.lock().unwrap().extend([refused(), refused()]);
        run.send(Command::Prefetch(by_id([pr_id(1)]))).await;
        detail_calls_reach(&new, 2, 3 * MIN).await;
        tokio::time::sleep(SEC).await;
        assert_eq!(connects.load(Ordering::SeqCst), 2, "never a loop");
    }

    fn watch_plan() -> crate::watch::Plan {
        crate::watch::Plan {
            until: crate::watch::Until::Checks,
            interval_ms: 30_000,
            timeout_ms: 1_500_000,
        }
    }

    /// `watch pr`: 401, then 200 with the new token. The watch connects
    /// again and goes on, with no wait and no line about it.
    #[tokio::test(start_paused = true)]
    async fn a_watch_reads_a_refused_token_again_and_goes_on() {
        fresh_clock();
        let dir = Dir::new("expired-watch");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let (old, first) = token(&cache, "me@github.com");
        let (new, renewed) = token(&cache, "me@github.com");
        let mut running = watched(detail_of(1, "SUCCESS"));
        running.checks[0].status = Some("IN_PROGRESS".into());
        running.checks[0].conclusion = None;
        old.by_number
            .lock()
            .unwrap()
            .extend([Ok(running.clone()), refused()]);
        // The new token works, then expires too: a good read allows the
        // next reconnect.
        new.by_number
            .lock()
            .unwrap()
            .extend([Ok(running), refused()]);
        let (third, last) = token(&cache, "me@github.com");
        third
            .by_number
            .lock()
            .unwrap()
            .push_back(Ok(watched(detail_of(1, "SUCCESS"))));
        let (mut connect, connects) = connects(vec![renewed, last]);
        let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
        let started = clock();
        let mut lines = Vec::new();
        let outcome = crate::watch::run(
            first().unwrap(),
            &mut connect,
            &target,
            watch_plan(),
            clock,
            |v| lines.push(v),
        )
        .await;
        assert_eq!(outcome.unwrap(), crate::watch::Outcome::Reached);
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        let types: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["meta", "state", "state", "end"]);
        assert_eq!(lines[3]["polls"], 3, "a refused read is no poll");
        assert_eq!(clock() - started, 60_000, "read again at once");
    }

    /// `watch pr`: 401 twice ends with the auth error, as before, and so
    /// does a token of another account or a connect that fails. One
    /// reconnect each, and no `end` line: the stream was cut.
    #[tokio::test(start_paused = true)]
    async fn a_watch_ends_when_the_token_read_again_does_not_work() {
        fresh_clock();
        let dir = Dir::new("expired-watch-ends");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
        let logged_out = || {
            err(Error::Auth {
                message: "gh is not logged in to github.com".into(),
                remediation: "Run `gh auth login`.".into(),
            })
        };
        for (case, calls) in [("twice", 1), ("another account", 0), ("no token", 0)] {
            let (old, first) = token(&cache, "me@github.com");
            old.by_number.lock().unwrap().push_back(refused());
            let (new, again) = match case {
                "twice" => token(&cache, "me@github.com"),
                "another account" => token(&bob, "bob@github.com"),
                _ => (Arc::new(State::default()), logged_out()),
            };
            new.by_number.lock().unwrap().push_back(refused());
            let (mut connect, connects) = connects(vec![again]);
            let mut lines = Vec::new();
            let outcome = crate::watch::run(
                first().unwrap(),
                &mut connect,
                &target,
                watch_plan(),
                clock,
                |v| lines.push(v),
            )
            .await;
            let e = outcome.unwrap_err();
            assert_eq!(e.to_string(), "github.com rejected the token", "{case}");
            assert_eq!(e.code().exit_status(), 3, "{case}");
            assert_eq!(connects.load(Ordering::SeqCst), 1, "{case}");
            assert_eq!(new.by_number_calls.lock().unwrap().len(), calls, "{case}");
            assert!(lines.is_empty(), "{case}: {lines:?}");
        }

        // A connect that does not answer (gh waits for a locked keyring):
        // the watch's timeout covers it, as it covers the first connect.
        let (old, first) = token(&cache, "me@github.com");
        old.by_number.lock().unwrap().push_back(refused());
        let mut lines = Vec::new();
        let outcome = crate::watch::run(
            first().unwrap(),
            std::future::pending::<Result<Connected<Fake>>>,
            &target,
            watch_plan(),
            clock,
            |v| lines.push(v),
        )
        .await;
        assert_eq!(outcome.unwrap(), crate::watch::Outcome::Timeout);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["outcome"], "timeout");
        assert_eq!(lines[0]["elapsed_ms"], 1_500_000);
    }
}

/// A network failure while connecting is retried on backoff, without `r`.
#[tokio::test(start_paused = true)]
async fn a_network_failure_at_connect_retries_by_itself() {
    local(async {
        fresh_clock();
        let dir = Dir::new("netconnect");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(5)]);
        let (connect, count) = connects(vec![
            err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }),
            ok(&state, &cache, "me@github.com"),
        ]);
        let mut run = Run::start(None, connect);
        run.until(|u| {
            matches!(
                u,
                Update::Blocked {
                    code: "network",
                    ..
                }
            )
        })
        .await;
        run.sync_done().await;
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(numbers(last_section(&run.seen)), vec![5]);
    })
    .await;
}

/// NEX-149: a section sync that runs longer than its claim (54 to 60 s)
/// renews it, so a second ngt on the same cache does not start the same
/// walk (a 705-PR section took 134 s, and its cost doubled). When the
/// walk ends, the claim goes back to its first end.
#[tokio::test(start_paused = true)]
async fn a_long_sync_keeps_its_claim() {
    local(async {
        fresh_clock();
        let dir = Dir::new("long-sync-claim");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let a_state = Arc::new(State::default());
        *a_state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (gate, held) = oneshot::channel();
        *a_state.gate.lock().unwrap() = Some(held);
        let (connect, _) = connects(vec![ok(&a_state, &cache, "me@github.com")]);
        let mut a = Run::start(None, connect);
        a.until(|u| matches!(u, Update::Syncing(true))).await;
        // B starts while A's search is held, for three minutes.
        let b_state = Arc::new(State::default());
        *b_state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&b_state, &cache, "me@github.com")]);
        let b = Run::start(None, connect);
        for _ in 0..18 {
            b.send(Command::Active).await;
            a.send(Command::Active).await;
            tokio::time::sleep(10 * SEC).await;
        }
        assert_eq!(
            b_state.calls.lock().unwrap().len(),
            0,
            "B waited for A's walk"
        );
        gate.send(()).unwrap();
        a.sync_done().await;
        // The walk ended: the claim is back at its first end, so the next
        // sync is due as before, not 60 s after the last renewal.
        let started = a_state.calls.lock().unwrap()[0];
        let due = cache
            .schedule_state(Section::review_queue().key)
            .await
            .unwrap()
            .next_due_at_ms
            .unwrap();
        assert!(
            due <= started + ms_of(crate::session::schedule::FOCUSED),
            "due {} s after the start",
            (due - started) / 1000
        );
    })
    .await;
}

/// Presses of `r` during a sync add one sync, not one each; `r` runs at
/// most once per 5 s.
#[tokio::test(start_paused = true)]
async fn refreshes_collapse_and_are_rate_limited() {
    local(async {
        fresh_clock();
        let dir = Dir::new("collapse");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (gate, held) = oneshot::channel();
        *state.gate.lock().unwrap() = Some(held);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);

        run.until(|u| matches!(u, Update::Syncing(true))).await;
        for _ in 0..3 {
            run.send(Command::Refresh).await;
        }
        gate.send(()).unwrap();
        run.sync_done().await;
        run.sync_done().await; // the one queued refresh
        tokio::time::sleep(10 * SEC).await;
        run.drain();
        assert_eq!(
            state.calls.lock().unwrap().len(),
            2,
            "three presses, one extra sync"
        );

        // Two presses in a row: the second waits for the 5 s gap.
        run.send(Command::Refresh).await;
        run.sync_done().await;
        run.send(Command::Refresh).await;
        run.sync_done().await;
        let calls = state.calls.lock().unwrap();
        let gap = calls[3] - calls[2];
        assert!(gap >= 5_000, "manual syncs {gap} ms apart");
    })
    .await;
}

/// Opening a PR never waits for a running sync.
#[tokio::test(start_paused = true)]
async fn open_is_served_while_a_sync_runs() {
    local(async {
        fresh_clock();
        let dir = Dir::new("open-during");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (gate, held) = oneshot::channel();
        *state.gate.lock().unwrap() = Some(held);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);

        run.until(|u| matches!(u, Update::Syncing(true))).await;
        run.send(Command::Open(pr_id(1))).await;
        let u = run
            .until(|u| matches!(u, Update::Pr(_) | Update::Syncing(false)))
            .await;
        assert!(matches!(u, Update::Pr(_)), "the open waited for the sync");
        gate.send(()).unwrap();
        run.sync_done().await;
    })
    .await;
}

/// Review finding 1 (PR #9): a switch to another account shows that
/// account's own cache before any sync.
#[tokio::test(start_paused = true)]
async fn a_new_account_shows_its_own_cache_before_syncing() {
    local(async {
        fresh_clock();
        let dir = Dir::new("switch");
        let a = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
        seed(&a, vec![pr(1)], 10 * MIN).await;
        let b = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        seed(&b, vec![pr(2)], 10 * MIN).await;
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .push_back(found(vec![pr(2), pr(3)]));
        let (connect, _) = connects(vec![ok(&state, &b, "bob@github.com")]);
        let mut run = Run::start(Some((a, "alice@github.com".into())), connect);
        run.sync_done().await;
        assert_eq!(
            kinds(&run.seen),
            [
                "account alice@github.com was None",
                "section [1]",
                "sizes [1]",
                "values",
                // Two accounts of the host (NEX-441).
                "AccountsOnHost(2)",
                "connecting true",
                "account bob@github.com was Some(\"alice@github.com\")",
                "section [2]",
                "sizes [1]",
                "values",
                // Two accounts of the host (NEX-441).
                "AccountsOnHost(2)",
                "connecting false",
                "syncing true",
                // NEX-220: the search page as it comes, then the sync.
                "section [3, 2]",
                "section [3, 2]",
                "sizes [2]",
                "syncing false",
            ]
        );
    })
    .await;
}

/// ADR 0015 intervals, with no key pressed after the start: 27 to 30 s
/// while focused without keys, then 10 min while unfocused, none after
/// 30 min away, and at once when focus returns.
///
/// The test waits on the session's own updates, not on its own timers:
/// paused time jumps to the next timer whenever the runtime is idle, also
/// while the session waits for the cache thread.
#[tokio::test(start_paused = true)]
async fn the_interval_follows_presence() {
    fresh_clock();
    let dir = Dir::new("presence");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let started = clock();
    let mut run = Run::start(None, connect);
    // Focused without keys for 12 minutes: watching is use too.
    while clock() - started < ms_of(12 * MIN) {
        run.sync_done().await;
    }
    let calls: Vec<i64> = state.calls.lock().unwrap().clone();
    let at = |c: i64| c - started;
    for w in calls.windows(2) {
        let gap = w[1] - w[0];
        assert!((27_000..=30_000).contains(&gap), "here: gap {gap} ms");
    }
    assert!(calls.iter().filter(|c| at(**c) <= ms_of(5 * MIN)).count() >= 10);

    let away_at = clock();
    run.send(Command::Focus(false)).await;
    run.sync_done().await;
    let away_gap = state.calls.lock().unwrap().last().copied().unwrap() - away_at;
    assert!(
        (540_000..=600_000).contains(&away_gap),
        "away: gap {away_gap} ms"
    );

    // Gone: nothing after 30 minutes idle.
    tokio::time::sleep(2 * 60 * MIN).await;
    run.drain();
    let last = *state.calls.lock().unwrap().last().unwrap();
    assert!(
        last - away_at < ms_of(31 * MIN),
        "polled while gone, at {} ms",
        at(last)
    );

    // Back: focus returns and the old data syncs at once.
    let back_at = clock();
    run.send(Command::Focus(true)).await;
    run.sync_done().await;
    let synced = *state.calls.lock().unwrap().last().unwrap();
    assert!(
        synced - back_at < 1_000,
        "synced {} ms after coming back",
        synced - back_at
    );
}

/// Focus lost: 10 minutes between syncs even while keys were pressed
/// recently.
#[tokio::test(start_paused = true)]
async fn losing_focus_slows_polling() {
    fresh_clock();
    let dir = Dir::new("unfocused");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    run.send(Command::Focus(false)).await;
    run.sync_done().await;
    let calls = state.calls.lock().unwrap().clone();
    let gap = calls[1] - calls[0];
    assert!((540_000..=660_000).contains(&gap), "gap {gap} ms");
}

/// ADR 0015: two processes on one account share the schedule through the
/// cache: one sync per interval between them, not one each.
#[tokio::test(start_paused = true)]
async fn two_sessions_share_one_schedule() {
    fresh_clock();
    let dir = Dir::new("two");
    // Two handles are two connections, as two processes would have.
    let cache_a = Cache::open(&dir.0, &owner()).unwrap();
    let cache_b = Cache::open(&dir.0, &owner()).unwrap();
    let (a, b) = (Arc::new(State::default()), Arc::new(State::default()));
    *a.fallback.lock().unwrap() = Some(vec![pr(1)]);
    *b.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect_a, _) = connects(vec![ok(&a, &cache_a, "me@github.com")]);
    let (connect_b, _) = connects(vec![ok(&b, &cache_b, "me@github.com")]);
    let started = clock();
    let mut run_a = Run::start(None, connect_a);
    let mut run_b = Run::start(None, connect_b);
    // Four and a half minutes, while both users count as here. Read both
    // sessions' updates: only their own timers move the paused clock.
    while clock() - started < 270_000 {
        let u = tokio::select! {
            u = run_a.updates.recv() => u.map(|u| run_a.seen.push(u)),
            u = run_b.updates.recv() => u.map(|u| run_b.seen.push(u)),
        };
        assert!(u.is_some(), "a session ended");
    }
    let calls = |s: &Arc<State>| s.calls.lock().unwrap().clone();
    let all: Vec<i64> = [calls(&a), calls(&b)]
        .concat()
        .into_iter()
        .filter(|c| c - started <= 270_000)
        .collect();
    // Shared: at most one per 27 s, so 11. Each on its own: 18 or more.
    assert!((9..=11).contains(&all.len()), "{} syncs", all.len());
    assert!(!calls(&a).is_empty() || !calls(&b).is_empty());
    // Both show the data, whoever fetched it.
    for run in [&run_a, &run_b] {
        assert!(
            run.seen
                .iter()
                .any(|u| matches!(u, Update::Section(v) if numbers(v) == vec![1])),
            "{:?} / a calls {:?} b calls {:?}",
            kinds(&run.seen),
            calls(&a),
            calls(&b)
        );
    }
}

/// NEX-125: another ngt rebuilds the cache for other token scopes while
/// this session shows it. The session's old handle refuses every job; the
/// session connects again and shows the new cache, never the old rows, and
/// shows no error for it.
#[tokio::test(start_paused = true)]
async fn a_cache_rebuilt_by_another_ngt_is_opened_again() {
    fresh_clock();
    let dir = Dir::new("rebuilt-elsewhere");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (before, after) = (Arc::new(State::default()), Arc::new(State::default()));
    *before.fallback.lock().unwrap() = Some(vec![pr(1)]);
    *after.fallback.lock().unwrap() = Some(vec![pr(2)]);
    before.auto_details.store(true, Ordering::SeqCst);
    after.auto_details.store(true, Ordering::SeqCst);
    let narrower = Owner {
        scopes: "public_repo".into(),
        ..owner()
    };
    let rebuilt = {
        let (dir, narrower) = (dir.0.clone(), narrower.clone());
        move || Cache::open(&dir, &narrower).unwrap()
    };
    let (connect, count) = connects(vec![
        ok(&before, &cache, "me@github.com"),
        Box::new({
            let after = after.clone();
            move || {
                Ok(Connected {
                    provider: Fake(after),
                    cache: rebuilt(),
                    label: "me@github.com".into(),
                })
            }
        }),
    ]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    assert!(
        run.seen
            .iter()
            .any(|u| matches!(u, Update::Section(v) if numbers(v) == vec![1]))
    );
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;

    // The other ngt: its token has narrower scopes, so it rebuilds.
    let other = Cache::open(&dir.0, &narrower).unwrap();
    assert!(
        numbers(
            &other
                .section(Section::review_queue().key, 10)
                .await
                .unwrap()
        )
        .is_empty()
    );
    let seen_before = run.seen.len();
    run.until(|u| matches!(u, Update::Section(v) if numbers(v) == vec![2]))
        .await;
    assert_eq!(count.load(Ordering::SeqCst), 2, "connected again");
    assert!(cache.replaced(), "the old handle stopped");
    // The open PR is fetched again with the new connection, into the new
    // cache, and shown from there.
    let Update::Pr(p) = run.until(|u| matches!(u, Update::Pr(_))).await else {
        unreachable!()
    };
    assert_eq!(p.summary.id, pr_id(1));
    // At once, not at the next scheduled refresh.
    let searched = after.calls.lock().unwrap()[0];
    let fetched = after.detail_calls.lock().unwrap()[0];
    assert!(fetched - searched <= 1_000, "{fetched} vs {searched}");
    assert!(other.get_pr(pr_id(1)).await.unwrap().is_some());
    let later = &run.seen[seen_before..];
    assert!(
        !later
            .iter()
            .any(|u| matches!(u, Update::Section(v) if numbers(v).contains(&1))),
        "an old row came back: {:?}",
        kinds(later)
    );
    assert!(
        !later.iter().any(|u| matches!(u, Update::Blocked { .. })),
        "{:?}",
        kinds(later)
    );
    // The new owner's cache holds only what its own token read.
    let rows = numbers(
        &other
            .section(Section::review_queue().key, 10)
            .await
            .unwrap(),
    );
    assert_eq!(rows, vec![2]);
}

/// NEX-431: the preload rebuilt the last session's cache, so the lists
/// are empty until the first sync. The session says so once, after the
/// account; the connect that opens the rebuilt file says nothing more.
#[tokio::test(start_paused = true)]
async fn a_rebuilt_preload_is_said_once() {
    fresh_clock();
    let dir = Dir::new("rebuilt-preload");
    let other = Owner {
        scopes: "public_repo".into(),
        ..owner()
    };
    let before = Cache::open(&dir.0, &other).unwrap();
    seed(&before, vec![pr(7)], Duration::ZERO).await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let connect = {
        let (dir, state) = (dir.0.clone(), state.clone());
        move |rebuild| {
            std::future::ready(
                Cache::open_with(&dir, &owner(), rebuild).map(|cache| Connected {
                    provider: Fake(state.clone()),
                    cache,
                    label: "me@github.com".into(),
                }),
            )
        }
    };
    let mut run = Run::start_rebuild(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    let said: Vec<_> = run
        .seen
        .iter()
        .enumerate()
        .filter(|(_, u)| matches!(u, Update::CacheRebuilt(_)))
        .collect();
    assert!(
        matches!(
            said[..],
            [(1, Update::CacheRebuilt(crate::cache::Rebuilt::Owner))]
        ),
        "{:#?}",
        run.seen
    );
    assert!(matches!(run.seen[0], Update::Account { .. }));
    run.quit().await;
}

/// NEX-129: another ngt rebuilt the cache, and it does not fit this one
/// (other token scopes here; another version acts the same). The session
/// must not rebuild it back, which would delete the other ngt's rows, and
/// the two would delete each other's in turn. It stops and says why; `r`
/// rebuilds the cache for this ngt.
#[tokio::test(start_paused = true)]
async fn a_cache_that_no_longer_fits_is_not_rebuilt_back() {
    fresh_clock();
    let dir = Dir::new("rebuilt-misfit");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let connect = {
        let (dir, state, asked) = (dir.0.clone(), state.clone(), asked.clone());
        move |rebuild| {
            asked.lock().unwrap().push(rebuild);
            std::future::ready(
                Cache::open_with(&dir, &owner(), rebuild).map(|cache| Connected {
                    provider: Fake(state.clone()),
                    cache,
                    label: "me@github.com".into(),
                }),
            )
        }
    };
    let mut run = Run::start_rebuild(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;

    let narrower = Owner {
        scopes: "public_repo".into(),
        ..owner()
    };
    let other = Cache::open(&dir.0, &narrower).unwrap();
    seed(&other, vec![pr(7)], Duration::ZERO).await;
    let Update::Blocked { code, message, .. } =
        run.until(|u| matches!(u, Update::Blocked { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(code, "cache");
    assert!(message.contains("another ngt uses this cache"), "{message}");
    use crate::cache::Rebuild;
    assert_eq!(*asked.lock().unwrap().last().unwrap(), Rebuild::Refused);
    assert!(!other.replaced(), "the other ngt's cache was not rebuilt");
    assert_eq!(
        numbers(
            &other
                .section(Section::review_queue().key, 10)
                .await
                .unwrap()
        ),
        vec![7]
    );

    assert!(
        !run.seen
            .iter()
            .any(|u| matches!(u, Update::CacheRebuilt(_))),
        "nothing was rebuilt yet"
    );

    // `r`: the user chose this ngt; now it may rebuild.
    run.send(Command::Refresh).await;
    run.sync_done().await;
    assert_eq!(*asked.lock().unwrap().last().unwrap(), Rebuild::Allowed);
    // The lists are empty until the sync: the header says why (NEX-431).
    assert!(
        run.seen
            .iter()
            .any(|u| matches!(u, Update::CacheRebuilt(crate::cache::Rebuilt::Owner))),
        "{:#?}",
        run.seen
    );
    assert!(
        other
            .section(Section::review_queue().key, 10)
            .await
            .is_err()
    );
    assert!(other.replaced());
}

/// NEX-129: when the first job after another ngt's rebuild is opening a
/// PR, the PR view still gets an answer after the session connects again.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_on_a_replaced_cache_answers_after_the_connect() {
    fresh_clock();
    let dir = Dir::new("rebuilt-open");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let narrower = Owner {
        scopes: "public_repo".into(),
        ..owner()
    };
    let rebuilt = {
        let (dir, narrower) = (dir.0.clone(), narrower.clone());
        move || Cache::open(&dir, &narrower).unwrap()
    };
    let (connect, _) = connects(vec![
        ok(&state, &cache, "me@github.com"),
        Box::new({
            let state = state.clone();
            move || {
                Ok(Connected {
                    provider: Fake(state),
                    cache: rebuilt(),
                    label: "me@github.com".into(),
                })
            }
        }),
    ]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    let _other = Cache::open(&dir.0, &narrower).unwrap();
    run.send(Command::Open(pr_id(1))).await;
    let u = run
        .until(|u| matches!(u, Update::Pr(_) | Update::PrMissing(_)))
        .await;
    assert!(
        matches!(&u, Update::PrMissing(id) if *id == pr_id(1)),
        "the new cache does not hold PR 1 yet: {u:?}"
    );
}

/// ADR 0015: when another process synced while this one waited, this one
/// shows that data and does not fetch again.
#[tokio::test(start_paused = true)]
async fn a_follower_shows_another_processs_sync() {
    fresh_clock();
    let dir = Dir::new("follower");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;

    // Before the next poll, another process presses `r` and finds PR 7.
    tokio::time::sleep(10 * SEC).await;
    let other = Cache::open(&dir.0, &owner()).unwrap();
    let now = clock();
    assert!(
        other
            .claim_sync(Section::review_queue().key, now, now + 27_000, true)
            .await
            .unwrap()
    );
    seed(&other, vec![pr(7), pr(1)], Duration::ZERO).await;

    let u = run
        .until(|u| {
            matches!(u, Update::Syncing(true))
                || matches!(u, Update::Section(v) if numbers(v) == vec![7, 1])
        })
        .await;
    assert!(
        matches!(u, Update::Section(_)),
        "fetched again instead of showing the other process's data; calls {:?}, other at {now}, now {}",
        state.calls.lock().unwrap(),
        clock(),
    );
    assert_eq!(state.calls.lock().unwrap().len(), 1);
}

/// A finished CI run does not change a PR's `updated_at`. The next sync
/// must still show the new CI state.
#[tokio::test(start_paused = true)]
async fn ci_state_refreshes_when_updated_at_does_not_change() {
    local(async {
        fresh_clock();
        let dir = Dir::new("ci");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let with_ci = |ci| {
            let mut p = pr(1);
            p.details = Some(PrDetails {
                stack: None,
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: Some(ci),
                head_sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                ci_known: true,
                head_at_ms: None,
                review_known: true,
                opinions: None,
                size: None,
                mergeable: None,
            });
            p
        };
        let state = Arc::new(State::default());
        state.answers.lock().unwrap().extend([
            found(vec![with_ci(CiState::Pending)]),
            found(vec![with_ci(CiState::Success)]),
        ]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;
        let ci = |v: &SectionView| v.prs[0].details.as_ref().unwrap().ci_state;
        assert_eq!(ci(last_section(&run.seen)), Some(CiState::Pending));
        run.sync_done().await; // the next scheduled sync
        assert_eq!(ci(last_section(&run.seen)), Some(CiState::Success));
    })
    .await;
}

/// Opening a PR that is not in this account's cache says so.
#[tokio::test(start_paused = true)]
async fn opening_an_unknown_pr_says_it_is_missing() {
    local(async {
        fresh_clock();
        let dir = Dir::new("missing");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.send(Command::Open(pr_id(9))).await;
        let u = run.until(|u| matches!(u, Update::PrMissing(_))).await;
        assert!(matches!(u, Update::PrMissing(id) if id.number == 9));
    })
    .await;
}

fn detail_of(number: u64, conclusion: &str) -> PrDetailRecord {
    PrDetailRecord {
        base_oid: None,
        stack_layers: None,
        merge: None,
        pr: pr(number),
        merge_oid: None,
        checks: vec![crate::cache::CheckRecord {
            app_id: None,
            is_required: None,
            key: "run:1".into(),
            kind: crate::cache::CheckKind::Run,
            name: "test".into(),
            workflow: None,
            event: None,
            status: Some("COMPLETED".into()),
            conclusion: Some(conclusion.into()),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        }],
        checks_total: 1,
        waiting: Some(Some(0)),
        reviews: vec![],
        requested_reviewers: vec![],
        requested_total: 0,
        threads: vec![],
        threads_total: 0,
        thread_commits: Default::default(),
        commits: None,
        opinions: None,
        conversation: None,
        life: None,
    }
}

/// PR 1's state in a section update.
fn row_state(u: &Update) -> Option<PrState> {
    match u {
        Update::Section(v) => v.prs.iter().find(|p| p.id == pr_id(1)).map(|p| p.state),
        _ => None,
    }
}

/// PR 1's detail as the host reads it after someone closed it.
fn closed_detail() -> PrDetailRecord {
    let mut d = detail_of(1, "SUCCESS");
    d.pr.state = PrState::Closed;
    d.pr.updated_at_ms = 100;
    d
}

fn conclusion(u: &Update) -> Option<String> {
    match u {
        Update::Pr(p) => p.detail.as_ref()?.checks[0].conclusion.clone(),
        _ => None,
    }
}

/// A connected session with PR 1 cached (synced long ago), and the fake.
/// NEX-187: opening a PR never waits for the cache's writer. A long write
/// (the daily prune) holds it; the PR shows from the reader at once, and
/// "opened" is stored when the write ends.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_never_waits_for_a_long_write() {
    fresh_clock();
    let dir = Dir::new("open-beside-write");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    // The steps after the sync (its claim, my world's follow-up) are done:
    // the paused clock moves only when the session is idle.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let mut slow = Box::pin(cache.call(move |_| {
        let _ = wait.recv();
        Ok(())
    }));
    let _ = tokio::time::timeout(Duration::ZERO, &mut slow).await;
    run.send(Command::Open(pr_id(1))).await;
    let Update::Pr(p) = run.until(|u| matches!(u, Update::Pr(_))).await else {
        unreachable!()
    };
    assert_eq!(p.summary.id, pr_id(1));
    go.send(()).unwrap();
    slow.await.unwrap();
    run.quit().await;
}

async fn open_session(name: &str) -> (Run, Arc<State>, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    (run, state, dir)
}

/// NEX-315: opening a PR sends the user's last visit after the stored
/// PR, which must not wait for the seen file (review of #468); leaving
/// keeps the visit in the account's seen file, beside the diff's marks of
/// a file written before.
#[tokio::test(start_paused = true)]
async fn a_pr_visit_is_kept_and_follows_the_pr() {
    fresh_clock();
    let state_dir = Dir::new("visit-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let file = crate::seen::file(&state_dir.0, &owner().account);
    let key = pr_id(1).to_string();
    // A file from before NEX-315: the diff's marks, no visit.
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!(r#"{{"{key}":{{"at_ms":1,"hunks":[5]}}}}"#)).unwrap();
    let (mut run, _state, _dir) = open_session("visit").await;
    let opened = async |run: &mut Run| {
        let first = run
            .until(|u| matches!(u, Update::PrOpened { .. } | Update::Pr(_)))
            .await;
        assert!(matches!(first, Update::Pr(_)), "the PR waits: {first:?}");
        let Update::PrOpened { id, opened, left } =
            run.until(|u| matches!(u, Update::PrOpened { .. })).await
        else {
            unreachable!()
        };
        assert_eq!(id, pr_id(1));
        (opened, left)
    };
    run.send(Command::Open(pr_id(1))).await;
    assert_eq!(opened(&mut run).await, (None, 0), "a first visit");
    run.send(Command::LeftPr {
        id: pr_id(1),
        data_ms: 123,
        head: Some("abc".into()),
    })
    .await;
    let left_at = clock();
    run.send(Command::Open(pr_id(1))).await;
    assert_eq!(
        opened(&mut run).await,
        (
            Some(crate::seen::Opened {
                at_ms: left_at,
                data_ms: 123,
                head: Some("abc".into()),
            }),
            1
        ),
        "the visit, after one LeftPr"
    );
    let seen = crate::seen::load(&file);
    assert_eq!(seen[&key].hunks, [5].into(), "the diff's marks stay");
    // One file, the account's own (and its lock).
    let files: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_none_or(|x| x != "lock"))
        .collect();
    assert_eq!(files, vec![file.clone()]);
    STATE_DIR.with(|s| *s.borrow_mut() = None);
}

/// NEX-169: a section's first sync shows each search page as it comes,
/// the first one small, with CI "not checked" until the waiting workflows are
/// read. The section counts as synced only once the walk is stored. A
/// later sync reads a small first page too (NEX-220).
#[tokio::test(start_paused = true)]
async fn a_first_sync_shows_each_page_as_it_comes() {
    fresh_clock();
    let dir = Dir::new("first-pages");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=40).map(waiting_pr).collect());
    *state.page_gap.lock().unwrap() = Duration::from_secs(2);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    let page = |n: usize| move |u: &Update| matches!(u, Update::Section(v) if v.prs.len() == n);
    let Update::Section(first) = run.until(page(10)).await else {
        unreachable!()
    };
    let at_first = clock();
    assert!(
        first.sync.is_none_or(|s| s.last_synced_at_ms.is_none()),
        "a page does not sync the section"
    );
    assert!(
        first
            .prs
            .iter()
            .all(|p| p.details.as_ref().unwrap().waiting_not_known
                == Some(crate::ci::Why::NotChecked)),
        "CI of a page is not checked, never passing"
    );
    run.until(page(35)).await;
    assert!(clock() - at_first >= 2_000, "the next page came later");
    let Update::Section(done) = run.until(|u| {
        matches!(u, Update::Section(v) if v.sync.as_ref().is_some_and(|s| s.last_synced_at_ms.is_some()))
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(done.prs.len(), 40);
    run.sync_done().await;
    run.send(Command::Refresh).await;
    run.sync_done().await;
    assert_eq!(*state.first_pages.lock().unwrap(), [Some(10), Some(10)]);
}

/// The rows of a section whose CI is not known now, and those it shows
/// as passing.
fn unknown_and_passing(v: &SectionView) -> (usize, usize) {
    let ci = |p: &PrSummary| p.details.as_ref().unwrap().ci(clock());
    let count = |want: fn(&crate::ci::CiNow) -> bool| v.prs.iter().filter(|p| want(&ci(p))).count();
    (
        count(|c| matches!(c, crate::ci::CiNow::Unknown(_))),
        count(|c| *c == crate::ci::CiNow::Known(Some(CiState::Success))),
    )
}

/// NEX-310: the heads of a walk's pages are read while the walk runs, a
/// whole query at a time, and each answer shows at once: the rows do not
/// wait for the last page or for the reads after it. No head is asked
/// twice in a sync, also one that still waits, so it sends no query more
/// than heads need; the first queries go before other requests.
#[tokio::test(start_paused = true)]
async fn a_walk_reads_the_approval_checks_of_its_pages_as_they_come() {
    fresh_clock();
    let dir = Dir::new("walk-approvals");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=40).map(waiting_pr).collect());
    *state.page_gap.lock().unwrap() = Duration::from_secs(10);
    *state.waiting_of.lock().unwrap() = Some([("PR_3".to_owned(), 1)].into());
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    let shows = |rows: usize, unknown: usize| {
        move |u: &Update| {
            matches!(u, Update::Section(v) if v.prs.len() == rows
                && unknown_and_passing(v).0 == unknown)
        }
    };
    run.until(shows(10, 10)).await;
    let Update::Section(first) = run.until(shows(10, 0)).await else {
        unreachable!()
    };
    // PR 3 waits for an approval: it reads "expected", never passing.
    assert_eq!(unknown_and_passing(&first), (0, 9));
    assert!(
        first.sync.is_none_or(|s| s.last_synced_at_ms.is_none()),
        "the walk still runs"
    );
    run.until(shows(35, 25)).await;
    run.until(shows(35, 15)).await;
    run.until(shows(35, 5)).await;
    run.sync_done().await;
    let calls = state.waiting_calls.lock().unwrap().clone();
    let sizes: Vec<usize> = calls.iter().map(Vec::len).collect();
    assert_eq!(sizes, [10, 10, 10, 10]);
    let mut asked: Vec<String> = calls.concat();
    asked.sort();
    asked.dedup();
    assert_eq!(asked.len(), 40, "no head is asked twice");
    assert_eq!(
        *state.waiting_walks.lock().unwrap(),
        [true, true, true, false]
    );
}

/// NEX-310: while an approval check is not answered, its head says
/// "not checked" whatever sends the section, also after the search is
/// stored: here the open PR's detail read ends. Before, such an update
/// showed every head as passing until the check ended. `:next` says the
/// same.
#[tokio::test(start_paused = true)]
async fn an_unanswered_approval_check_says_checking_in_every_update() {
    fresh_clock();
    let dir = Dir::new("unchecked-everywhere");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=3).map(waiting_pr).collect());
    *state.waiting_of.lock().unwrap() = Some(std::collections::HashMap::new());
    let (release, held) = oneshot::channel();
    *state.waiting_gate.lock().unwrap() = Some(held);
    let (started, at_waiting) = oneshot::channel();
    *state.waiting_started.lock().unwrap() = Some(started);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    at_waiting.await.unwrap();
    // The detail read ends and sends the list again.
    let mut d = detail_of(3, "SUCCESS");
    d.pr = waiting_pr(3);
    state.details.lock().unwrap().push_back(Ok(d));
    run.drain();
    let from = run.seen.len();
    run.send(Command::Open(pr_id(3))).await;
    run.until(|u| matches!(u, Update::Pr(p) if p.detail.is_some()))
        .await;
    run.until(|u| matches!(u, Update::Section(_))).await;
    let Update::Section(v) = run.seen.last().unwrap().clone() else {
        unreachable!()
    };
    assert!(run.seen.len() > from);
    let synced = v.sync.as_ref().and_then(|s| s.last_synced_at_ms);
    assert!(synced.is_some(), "the search is stored");
    // The detail read answered for its own head.
    assert_eq!(unknown_and_passing(&v), (2, 1));
    run.send(Command::Next { sync: false }).await;
    let Update::Next { shown, .. } = run.until(|u| matches!(u, Update::Next { .. })).await else {
        unreachable!()
    };
    let rows = &shown.queue.rows;
    let unchecked = |r: &&crate::next::NextRow| {
        r.pr.details.as_ref().unwrap().ci(clock())
            == crate::ci::CiNow::Unknown(crate::ci::Why::NotChecked)
    };
    let numbers: Vec<u64> = rows
        .iter()
        .filter(unchecked)
        .map(|r| r.pr.id.number)
        .collect();
    assert_eq!((rows.len(), numbers.len()), (3, 2), "{numbers:?}");
    release.send(()).unwrap();
    run.sync_done().await;
    assert_eq!(unknown_and_passing(last_section(&run.seen)), (0, 3));
}

/// NEX-310: a check that fails while the walk runs stops the checks of
/// this sync, as one after it does: the list is stored, and the section
/// says why its rows may be wrong.
#[tokio::test(start_paused = true)]
async fn a_failed_approval_check_of_a_walk_stops_the_rest_and_says_why() {
    fresh_clock();
    let dir = Dir::new("walk-approval-fails");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=40).map(waiting_pr).collect());
    *state.page_gap.lock().unwrap() = Duration::from_secs(10);
    state.waiting.lock().unwrap().push_back(Err(Error::Network {
        host: "github.com".into(),
        message: "the read failed".into(),
    }));
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    assert_eq!(state.waiting_calls.lock().unwrap().len(), 1);
    let last = last_section(&run.seen);
    assert_eq!(last.prs.len(), 40);
    let sync = last.sync.as_ref().unwrap();
    assert!(sync.last_synced_at_ms.is_some() && sync.last_error.is_none());
    assert!(sync.waiting_error.is_some());
}

/// A connected session whose section holds PRs 1 to 3 from a complete
/// sync; and the cache.
async fn synced_session(name: &str) -> (Run, Arc<State>, Cache, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, (1..=3).map(pr).collect(), 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=3).map(pr).collect());
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    (run, state, cache, dir)
}

/// The sync facts of a section view that a failed walk must keep.
fn sync_facts(view: &SectionView) -> (Option<i64>, Option<i64>, Option<bool>, Option<u64>) {
    let s = view.sync.as_ref().expect("synced before");
    (
        s.last_synced_at_ms,
        s.last_synced_end_ms,
        s.complete,
        s.total,
    )
}

/// NEX-220: every sync shows each search page as it comes, not only the
/// first: after `r`, the first page's rows show while the walk still
/// reads, next to the stored rows, and the section is not synced again
/// until the walk is stored.
#[tokio::test(start_paused = true)]
async fn a_later_sync_shows_each_page_as_it_comes() {
    fresh_clock();
    let (mut run, state, cache, _dir) = synced_session("later-pages").await;
    // A later start than the stored sync's: the session is idle until its
    // next sync is due.
    tokio::time::sleep(SEC).await;
    let before = cache
        .section(Section::review_queue().key, LIST_LIMIT)
        .await
        .unwrap();
    // PRs 4 to 40, newest first: the first page holds 40 to 31.
    let fresh: Vec<PrRecord> = (4..=40).rev().map(pr).collect();
    state.answers.lock().unwrap().push_back(found(fresh));
    *state.page_gap.lock().unwrap() = Duration::from_secs(2);
    run.send(Command::Refresh).await;
    let asked = clock();
    let Update::Section(first) = run
        .until(|u| matches!(u, Update::Section(v) if v.prs.iter().any(|p| p.id.number == 40)))
        .await
    else {
        unreachable!()
    };
    assert!(
        clock() - asked < 2_000,
        "the first page came before the next"
    );
    assert_eq!(
        numbers(&first),
        [40, 39, 38, 37, 36, 35, 34, 33, 32, 31, 3, 2, 1]
    );
    assert_eq!(
        sync_facts(&first),
        sync_facts(&before),
        "a page does not sync"
    );
    run.sync_done().await;
    assert!(clock() - asked >= 4_000, "the walk ended after its pages");
    let done = last_section(&run.seen);
    assert_ne!(sync_facts(done).0, sync_facts(&before).0, "synced");
    // The complete walk pruned PRs 1 to 3.
    assert_eq!(numbers(done), (4..=40).rev().collect::<Vec<u64>>());
    assert_eq!(*state.walks.lock().unwrap(), [true, true]);
    run.quit().await;
}

/// NEX-220 review: a walk goes first only for the pages that fill a
/// screen; after them its pages take turns with other background
/// requests, or a 28-page walk holds prefetch, the world sync and
/// `:next` back for minutes.
#[tokio::test(start_paused = true)]
async fn a_long_walk_goes_first_only_for_its_first_pages() {
    fresh_clock();
    let (mut run, state, _cache, _dir) = synced_session("long-walk").await;
    tokio::time::sleep(SEC).await;
    // 100 PRs: pages of 10, 25, 25, 25 and 15.
    state
        .answers
        .lock()
        .unwrap()
        .push_back(found((1..=100).rev().map(pr).collect()));
    state.page_walks.lock().unwrap().clear();
    run.send(Command::Refresh).await;
    run.sync_done().await;
    assert_eq!(
        *state.page_walks.lock().unwrap(),
        [true, true, false, false, false]
    );
    run.quit().await;
}

/// NEX-220: a walk that fails after its first page keeps that page's rows
/// (true host rows, each with its read time), prunes nothing, and leaves
/// the section's sync facts as they were: no false "synced".
#[tokio::test(start_paused = true)]
async fn a_failed_page_keeps_the_rows_and_the_sync_state() {
    fresh_clock();
    let (mut run, state, cache, _dir) = synced_session("later-pages-fail").await;
    tokio::time::sleep(SEC).await;
    let key = Section::review_queue().key;
    let before = cache.section(key.clone(), LIST_LIMIT).await.unwrap();
    *state.pages_before_error.lock().unwrap() = (4..=13).rev().map(pr).collect();
    state
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Error::Internal("page 2 failed".into())));
    *state.page_gap.lock().unwrap() = Duration::from_secs(2);
    run.send(Command::Refresh).await;
    let Update::Section(page) = run
        .until(|u| matches!(u, Update::Section(v) if v.prs.len() == 13))
        .await
    else {
        unreachable!()
    };
    assert_eq!(sync_facts(&page), sync_facts(&before));
    run.sync_done().await;
    let after = cache.section(key, LIST_LIMIT).await.unwrap();
    assert_eq!(sync_facts(&after), sync_facts(&before), "no false sync");
    assert!(
        after.sync.as_ref().unwrap().last_error.is_some(),
        "the failure shows"
    );
    assert_eq!(
        numbers(&after),
        [13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1],
        "the page stays and nothing is pruned"
    );
    // The stored rows are as they were; the page's rows carry its read.
    for old in &before.prs {
        let now = after.prs.iter().find(|p| p.id == old.id).unwrap();
        assert_eq!(now.fetched_at_ms, old.fetched_at_ms);
        assert_eq!(now.seen_ms, old.seen_ms);
    }
    run.quit().await;
}

/// A connected session whose section holds PRs 1 to `n`, none with a
/// detail yet, and a fake that answers every detail (NEX-94).
async fn prefetch_session(name: &str, n: u64) -> (Run, Arc<State>, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let prs: Vec<PrRecord> = (1..=n).map(pr).collect();
    seed(&cache, prs.clone(), 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(prs);
    state.auto_details.store(true, Ordering::SeqCst);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    (run, state, dir)
}

/// A prefetch wish of list rows, by stable ID.
fn by_id<const N: usize>(ids: [PrId; N]) -> Vec<PrefetchWant> {
    ids.into_iter().map(PrefetchWant::Id).collect()
}

/// Let the session work until `pr_detail` was called `n` times, at most
/// `within` of paused time. Prefetch sends no update to wait on.
async fn detail_calls_reach(state: &State, n: usize, within: Duration) {
    let end = tokio::time::Instant::now() + within;
    while state.detail_calls.lock().unwrap().len() < n {
        assert!(
            tokio::time::Instant::now() < end,
            "fewer than {n} detail calls"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// NEX-94: the session prefetches the wanted PRs whose detail is missing
/// or older than their list row. Opening one then shows that detail at
/// once and fetches nothing: it is younger than the 15 s open rule.
#[tokio::test(start_paused = true)]
async fn a_prefetched_pr_opens_without_a_fetch() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-open", 3).await;
    run.send(Command::Prefetch(by_id([pr_id(2), pr_id(3)])))
        .await;
    detail_calls_reach(&state, 2, Duration::from_secs(5)).await;
    let mut asked = state.detail_nodes.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, ["PR_2", "PR_3"]);

    run.send(Command::Open(pr_id(2))).await;
    let shown = run.until(|u| matches!(u, Update::Pr(_))).await;
    assert_eq!(
        conclusion(&shown).as_deref(),
        Some("SUCCESS"),
        "the prefetched detail"
    );
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        2,
        "no fetch at open"
    );
    // Closed (an open PR refreshes every 15 s), the same wish again, and
    // a sync: nothing changed, so nothing is read.
    run.send(Command::Close).await;
    run.send(Command::Prefetch(by_id([pr_id(3), pr_id(2)])))
        .await;
    run.sync_done().await;
    assert_eq!(state.detail_calls.lock().unwrap().len(), 2);
}

/// NEX-254: the list's preview reads the cache only. A PR not cached
/// answers `None`; a prefetch of the previewed PR that ends sends it
/// again, with the fresh detail.
#[tokio::test(start_paused = true)]
async fn the_preview_reads_the_cache_and_follows_its_prefetch() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("preview-cache", 3).await;
    let preview = |u: &Update| match u {
        Update::Preview { id, pr } => Some((id.clone(), pr.clone())),
        _ => None,
    };
    run.send(Command::Preview(pr_id(2))).await;
    let u = run.until(|u| matches!(u, Update::Preview { .. })).await;
    let (id, pr) = preview(&u).unwrap();
    assert_eq!(id, pr_id(2));
    let pr = pr.expect("cached");
    assert_eq!(pr.summary.id, pr_id(2));
    assert!(pr.detail.is_none(), "no detail stored yet");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "a preview reads nothing from the host"
    );

    run.send(Command::Preview(pr_id(9))).await;
    let u = run.until(|u| matches!(u, Update::Preview { .. })).await;
    assert_eq!(preview(&u), Some((pr_id(9), None)), "not cached");

    run.send(Command::Preview(pr_id(3))).await;
    run.until(|u| matches!(u, Update::Preview { .. })).await;
    let before = run.seen.len();
    run.send(Command::Prefetch(by_id([pr_id(3)]))).await;
    let u = run
        .until(|u| matches!(u, Update::Preview { pr: Some(p), .. } if p.detail.is_some()))
        .await;
    assert_eq!(preview(&u).unwrap().0, pr_id(3));
    // The list's row comes first, so the list and the pane agree on the
    // head (review of #314).
    let last = run.seen.len() - 1;
    assert!(
        run.seen[before..last]
            .iter()
            .any(|u| matches!(u, Update::Section(_))),
        "{:?}",
        kinds(&run.seen[before..])
    );
}

/// Report 52: a prefetch starts once the wanted rows held still for
/// `PREFETCH_DWELL`. A cursor that moves on every 50 ms, as a held key
/// does, reads nothing; the row it stops on reads.
#[tokio::test(start_paused = true)]
async fn a_prefetch_waits_until_the_cursor_rests() {
    fresh_clock();
    let (run, state, _dir) = prefetch_session("prefetch-dwell", 6).await;
    for n in 1..=5 {
        run.send(Command::Prefetch(by_id([pr_id(n)]))).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "nothing while it moves"
    );
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_5"],
        "only where it stopped"
    );
}

/// #459: under a tenth of the token's GraphQL budget, prefetch waits for
/// the window's end; opening a PR still reads it at once. After the end,
/// prefetch goes on.
#[tokio::test(start_paused = true)]
async fn prefetch_waits_for_the_budget_but_the_user_does_not() {
    fresh_clock();
    let (run, state, _dir) = prefetch_session("prefetch-budget-low", 2).await;
    let reset_ms = clock() + 120_000;
    *state.budget.lock().unwrap() = Some(crate::provider::Budget {
        remaining: 499,
        limit: 5_000,
        reset_ms,
    });
    run.send(Command::Prefetch(by_id([pr_id(1)]))).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "prefetch waits"
    );
    run.send(Command::Open(pr_id(2))).await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_2"],
        "the open reads"
    );
    run.send(Command::Close).await;
    detail_calls_reach(&state, 2, Duration::from_secs(150)).await;
    assert!(
        state.detail_calls.lock().unwrap()[1] >= reset_ms,
        "not before the window's end"
    );
    assert_eq!(state.detail_nodes.lock().unwrap()[1], "PR_1");
}

/// Report 52: a prefetch the cursor left is dropped, so the rows it
/// moved to read next; one it still wants keeps running.
#[tokio::test(start_paused = true)]
async fn a_prefetch_the_cursor_left_is_dropped() {
    fresh_clock();
    let (run, state, _dir) = prefetch_session("prefetch-left", 3).await;
    let (_hold, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(by_id([pr_id(1), pr_id(2)])))
        .await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Prefetch(by_id([pr_id(2), pr_id(1)])))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        1,
        "still wanted: runs on"
    );
    run.send(Command::Prefetch(by_id([pr_id(3)]))).await;
    detail_calls_reach(&state, 2, Duration::from_secs(5)).await;
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1", "PR_3"]);
}

/// Report 52: opening a PR drops its own prefetch; the open's fetch
/// reads it, and the next prefetch need not wait for the dropped one.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_drops_its_own_prefetch() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-open-own", 2).await;
    let (_hold, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(by_id([pr_id(1), pr_id(2)])))
        .await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(p) if p.detail.is_some()))
        .await;
    detail_calls_reach(&state, 3, Duration::from_secs(5)).await;
    // The open's read and the next prefetch run side by side: either
    // may start first. PR_2 read while the held PR_1 read never ends
    // proves the prefetch did not wait for it.
    let mut nodes = state.detail_nodes.lock().unwrap().clone();
    nodes[1..].sort();
    assert_eq!(
        nodes,
        ["PR_1", "PR_1", "PR_2"],
        "the held prefetch, then the open's read and the next prefetch"
    );
}

/// A landed or activity row's PR in a prefetch wish (NEX-381).
fn by_number(repo: &str, number: u64) -> PrefetchWant {
    PrefetchWant::Number {
        repo: repo.into(),
        number,
    }
}

/// Let the session work until `pr_by_number` was called `n` times, at
/// most `within` of paused time.
async fn by_number_calls_reach(state: &State, n: usize, within: Duration) {
    let end = tokio::time::Instant::now() + within;
    while state.by_number_calls.lock().unwrap().len() < n {
        assert!(
            tokio::time::Instant::now() < end,
            "fewer than {n} by-number calls"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// NEX-381: landed and activity want PRs by repo and number. One the
/// cache does not hold is read by number in the background lane and
/// stored; one it holds, in any case of its repo's name, has its detail
/// read as the list's does. The pane that shows it reads it again, and
/// Enter then finds it in the cache.
#[tokio::test(start_paused = true)]
async fn a_pr_wanted_by_number_is_prefetched_and_found_in_the_cache() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-number", 2).await;
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(5, "SUCCESS")));
    run.send(Command::PreviewNumber(numbered(5))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, None)), "not cached yet");
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("ORG/app", 1),
    ]))
    .await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(
        previewed_number(&u),
        Some((5, Some(5))),
        "the pane reads it"
    );
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    assert_eq!(
        *state.by_number_calls.lock().unwrap(),
        [("org/app".to_owned(), 5)]
    );
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [crate::provider::Lane::Background]
    );
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_1"],
        "stored, no detail"
    );

    run.send(Command::Find(target("org/app", 5))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(5), "{u:?}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "from the cache"
    );
    assert_eq!(state.detail_calls.lock().unwrap().len(), 1);
}

/// Review of #550: a wish by number names the open PR, whose detail the
/// open reads now. The prefetch passes it over and reads the next row at
/// once, as for a wish by ID; it does not wait a minute.
#[tokio::test(start_paused = true)]
async fn a_prefetch_by_number_passes_over_the_open_pr() {
    fresh_clock();
    let (run, state, _dir) = prefetch_session("prefetch-number-open", 2).await;
    let (_hold, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.send(Command::Open(pr_id(1))).await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Prefetch(vec![
        by_number("org/app", 1),
        by_number("org/app", 2),
    ]))
    .await;
    detail_calls_reach(&state, 2, Duration::from_secs(5)).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_1", "PR_2"],
        "the held open, then the next row"
    );
}

/// Review of #550: the cursor moves onto the row its prefetch reads, with
/// the pane on. The pane names that PR, so the wish leaves it out, and
/// the pane asks for it from the host. The running read is kept and
/// answers the pane: the PR is read once, and the next row after it.
#[tokio::test(start_paused = true)]
async fn the_pane_takes_the_prefetch_of_its_pr() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("prefetch-number-pane").await;
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(detail_of(5, "SUCCESS")), Ok(detail_of(6, "SUCCESS"))]);
    let (hold, gate) = oneshot::channel();
    *state.by_number_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("org/app", 6),
    ]))
    .await;
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    // The cursor on #5: the pane's read first, then the wish without it,
    // then the pane's host read after its dwell.
    run.send(Command::PreviewNumber(numbered(5))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, None)), "not stored yet");
    run.send(Command::Prefetch(vec![by_number("org/app", 6)]))
        .await;
    run.send(Command::FetchPreview(numbered(5))).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "#5 is read once, and #6 waits for it"
    );
    hold.send(()).unwrap();
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, Some(5))), "the pane has it");
    by_number_calls_reach(&state, 2, Duration::from_secs(5)).await;
    let calls: Vec<u64> = state
        .by_number_calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, n)| *n)
        .collect();
    assert_eq!(calls, [5, 6]);
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [
            crate::provider::Lane::Background,
            crate::provider::Lane::Background
        ]
    );
}

/// Review of #550: when the prefetch the pane waits for fails, the pane
/// reads its PR itself, in the user lane.
#[tokio::test(start_paused = true)]
async fn the_pane_reads_its_pr_when_the_prefetch_it_waits_for_fails() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("prefetch-number-pane-fails").await;
    state.by_number.lock().unwrap().extend([
        Err(Error::Internal("the host failed".into())),
        Ok(detail_of(5, "SUCCESS")),
    ]);
    // The pane shows #5 first: nothing waits while the read is held, or
    // the paused clock runs to the read's timeout.
    run.send(Command::PreviewNumber(numbered(5))).await;
    run.until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    let (hold, gate) = oneshot::channel();
    *state.by_number_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Prefetch(vec![])).await;
    run.send(Command::FetchPreview(numbered(5))).await;
    // The session takes both commands before the read ends.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [crate::provider::Lane::Background],
        "the pane waits for the prefetch"
    );
    hold.send(()).unwrap();
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, Some(5))), "{u:?}");
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [
            crate::provider::Lane::Background,
            crate::provider::Lane::User
        ]
    );
}

/// Re-review of #550: Landed's batch reads PR 2 by number. The list comes
/// back on top and wishes the same PR by its ID: the read goes on, so the
/// PR is read and counted once, and the next row after it.
#[tokio::test(start_paused = true)]
async fn a_read_by_number_goes_on_when_a_wish_names_it_by_id() {
    fresh_clock();
    let (run, state, _dir) = prefetch_session("prefetch-number-then-id", 3).await;
    let (hold, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 2),
        by_number("org/app", 3),
    ]))
    .await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Prefetch(by_id([pr_id(2), pr_id(3)])))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_2"],
        "PR 2 is read once"
    );
    hold.send(()).unwrap();
    detail_calls_reach(&state, 2, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_2", "PR_3"]);
}

/// Re-review of #550: the account changes while the old account's
/// prefetch reads a PR by number. The new account's pane wants the same
/// repo and number: it reads it itself, never waits for the old read.
#[tokio::test(start_paused = true)]
async fn a_pane_never_waits_for_the_old_accounts_prefetch() {
    fresh_clock();
    let dir = Dir::new("prefetch-switch");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    seed(&alice, vec![pr(1)], 10 * MIN).await;
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    seed(&bob, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    let revoked = || {
        Err(Error::Auth {
            message: "the token was revoked".into(),
            remediation: "Run `gh auth login` again.".into(),
        })
    };
    // Alice's sync, then a refused token: the session reads the token
    // again (NEX-76) and gets bob's.
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(vec![pr(1)]), revoked(), found(vec![pr(1)])]);
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(detail_of(5, "SUCCESS")), Ok(detail_of(5, "SUCCESS"))]);
    let (connect, _) = connects(vec![
        ok(&state, &alice, "alice@github.com"),
        ok(&state, &bob, "bob@github.com"),
    ]);
    let mut run = Run::start(Some((alice.clone(), "alice@github.com".into())), connect);
    run.sync_done().await;
    let (hold, gate) = oneshot::channel();
    *state.by_number_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
        .await;
    run.send(Command::PreviewNumber(numbered(5))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, None)), "not in bob's cache");
    // Bob's view leaves the pane's PR out of its wish, as Landed does.
    run.send(Command::Prefetch(vec![])).await;
    run.send(Command::FetchPreview(numbered(5))).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Alice's read ends, for her cache.
    hold.send(()).unwrap();
    let u = tokio::time::timeout(
        Duration::from_secs(30),
        run.until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. })),
    )
    .await
    .expect("the pane waited for the old account's read");
    assert_eq!(previewed_number(&u), Some((5, Some(5))));
    assert!(
        bob.get_pr(pr_id(5)).await.unwrap().is_some(),
        "in bob's cache"
    );
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [
            crate::provider::Lane::Background,
            crate::provider::Lane::User
        ]
    );
}

/// NEX-381: a wish by number waits until the cursor rests, as one by ID
/// does: a held key reads nothing; the row it stops on reads.
#[tokio::test(start_paused = true)]
async fn a_prefetch_by_number_waits_until_the_cursor_rests() {
    fresh_clock();
    let (run, state, _dir) = open_session("prefetch-number-dwell").await;
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(9, "SUCCESS")));
    for n in 5..=9 {
        run.send(Command::Prefetch(vec![by_number("org/app", n)]))
            .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        state.by_number_calls.lock().unwrap().is_empty(),
        "nothing while it moves"
    );
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        *state.by_number_calls.lock().unwrap(),
        [("org/app".to_owned(), 9)],
        "only where it stopped"
    );
}

/// NEX-381: Enter finds the PR its prefetch reads by number in the user
/// lane, and drops that prefetch, as an open drops its own; the next
/// prefetch need not wait for the dropped one.
#[tokio::test(start_paused = true)]
async fn finding_a_pr_drops_its_own_prefetch_by_number() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("prefetch-number-find").await;
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(detail_of(5, "SUCCESS")), Ok(detail_of(6, "SUCCESS"))]);
    let (_hold, gate) = oneshot::channel();
    *state.by_number_gate.lock().unwrap() = Some(gate);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("org/app", 6),
    ]))
    .await;
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Find(target("org/app", 5))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(5), "{u:?}");
    by_number_calls_reach(&state, 3, Duration::from_secs(5)).await;
    let calls: Vec<u64> = state
        .by_number_calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, n)| *n)
        .collect();
    assert_eq!(
        calls,
        [5, 5, 6],
        "the held prefetch, the find's read, then the next prefetch"
    );
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [
            crate::provider::Lane::Background,
            crate::provider::Lane::User,
            crate::provider::Lane::Background
        ]
    );
}

/// A held cache reader must not prevent the session from replacing a
/// preview or handling a command which needs no cache data.
#[tokio::test]
async fn preview_navigation_does_not_wait_for_the_cache_reader() {
    fresh_clock();
    let dir = Dir::new("preview-held-reader");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let prs = vec![pr(1), pr(2), pr(3)];
    seed(&cache, prs.clone(), 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(prs);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    run.send(Command::Preview(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Preview { .. })).await;
    let (release, gate) = std::sync::mpsc::channel();
    let (started, ready) = oneshot::channel();
    let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
    ready.await.unwrap();
    let before = run.seen.len();
    run.send(Command::Active).await;
    run.send(Command::Preview(pr_id(2))).await;
    run.send(Command::Preview(pr_id(3))).await;
    run.send(Command::Doctor(crate::grammar::DoctorArgs {
        online: false,
        full: false,
        verify: false,
    }))
    .await;
    // This is a liveness bound, not a 16 ms performance measurement.
    let handled =
        tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
    release.send(()).unwrap();
    reader.await.unwrap().unwrap();
    assert!(
        handled.is_ok(),
        "preview or schedule read held the dispatcher"
    );
    let shown = run.until(|u| matches!(u, Update::Preview { .. })).await;
    assert!(
        matches!(shown, Update::Preview { id, pr: Some(pr) } if id == pr_id(3) && pr.summary.id == id)
    );
    assert!(
        !run.seen[before..]
            .iter()
            .any(|u| matches!(u, Update::Preview { id, .. } if *id == pr_id(2))),
        "obsolete preview reached the UI"
    );
    run.quit().await;
}

/// NEX-94: opening PR B while A's detail fetch hangs starts B's fetch at
/// once; A's is dropped.
#[tokio::test(start_paused = true)]
async fn opening_b_during_a_fetch_starts_b_at_once() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-open-b", 2).await;
    let (_hold_a, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.send(Command::Open(pr_id(1))).await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.send(Command::Open(pr_id(2))).await;
    let b = run
        .until(|u| {
            matches!(u, Update::Pr(p) if p.summary.id == pr_id(2)) && conclusion(u).is_some()
        })
        .await;
    assert_eq!(conclusion(&b).as_deref(), Some("SUCCESS"));
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1", "PR_2"]);
}

/// NEX-157: an open whose detail is old says "updating" before the
/// stored PR shows, so the view never calls it stale while the fetch
/// starts. It says so while the fetch runs, and stops after it.
#[tokio::test(start_paused = true)]
async fn an_open_says_its_fetch_runs_before_the_stored_pr() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("reading-open", 1).await;
    // The first world sync starts once the section brings its repo
    // (NEX-162); its own "reading" comes and goes before the open.
    run.until(|u| matches!(u, Update::EventsChanged)).await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
        .await;
    let (release, gate) = oneshot::channel();
    *state.detail_gate.lock().unwrap() = Some(gate);
    run.drain();
    let before = run.seen.len();
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    let reading = |u: &Update| match u {
        Update::Reading(r) => Some(r.pr.clone()),
        _ => None,
    };
    let said: Vec<_> = run.seen[before..].iter().filter_map(reading).collect();
    assert_eq!(said, [Some(pr_id(1))], "{:?}", kinds(&run.seen[before..]));
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    run.drain();
    assert!(
        !run.seen[before..]
            .iter()
            .any(|u| matches!(u, Update::Reading(r) if r.pr.is_none())),
        "still running"
    );
    release.send(()).unwrap();
    run.until(|u| matches!(u, Update::Pr(p) if p.detail.is_some()))
        .await;
    run.until(|u| matches!(u, Update::Reading(r) if r.pr.is_none()))
        .await;
}

/// NEX-94: prefetch starts at most `PREFETCH_PER_HOUR` fetches in any hour,
/// and goes on when the hour has passed.
#[tokio::test(start_paused = true)]
async fn prefetch_keeps_to_its_hourly_budget() {
    fresh_clock();
    let n = PREFETCH_PER_HOUR as u64 + 10;
    let (mut run, state, _dir) = prefetch_session("prefetch-budget", n).await;
    run.send(Command::Prefetch(
        (1..=n).map(|n| PrefetchWant::Id(pr_id(n))).collect(),
    ))
    .await;
    detail_calls_reach(&state, PREFETCH_PER_HOUR, Duration::from_secs(60)).await;
    // The hour passes with the user here (active every 4 minutes).
    for _ in 0..16 {
        // Drain worker updates as the TUI does, also at the faster poll
        // rate: a full channel would stop the worker and its prefetches.
        let end = Instant::now() + 4 * MIN;
        while tokio::time::timeout_at(end, run.updates.recv())
            .await
            .is_ok()
        {}
        run.send(Command::Active).await;
    }
    detail_calls_reach(&state, n as usize, Duration::from_secs(120)).await;
    let calls = state.detail_calls.lock().unwrap().clone();
    let hour = 3_600_000;
    for (i, start) in calls.iter().enumerate() {
        let within = calls[i..].iter().take_while(|t| **t < start + hour).count();
        assert!(
            within <= PREFETCH_PER_HOUR,
            "{within} fetches in the hour from call {i}"
        );
    }
    assert!(
        calls[PREFETCH_PER_HOUR] >= calls[0] + hour,
        "the cap waited for the hour"
    );
}

/// NEX-26: opening a PR shows the cache at once, then fetches the detail;
/// while it stays open and the user is here, it refreshes every 15 s; after
/// Close it stops.
#[tokio::test(start_paused = true)]
async fn an_open_pr_fetches_and_refreshes_its_detail() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("detail-open").await;
    state
        .details
        .lock()
        .unwrap()
        .extend([Ok(detail_of(1, "FAILURE")), Ok(detail_of(1, "SUCCESS"))]);
    run.send(Command::Open(pr_id(1))).await;
    let first = run.until(|u| matches!(u, Update::Pr(_))).await;
    assert_eq!(
        conclusion(&first),
        None,
        "the cached view comes first: never fetched"
    );
    let fetched = run.until(|u| conclusion(u).is_some()).await;
    assert_eq!(conclusion(&fetched).as_deref(), Some("FAILURE"));

    // Keep the user here while the view stays open.
    run.send(Command::Active).await;
    let refreshed = run
        .until(|u| conclusion(u).as_deref() == Some("SUCCESS"))
        .await;
    assert!(matches!(refreshed, Update::Pr(_)));
    let calls = state.detail_calls.lock().unwrap().clone();
    let gap = calls[1] - calls[0];
    assert!((14_000..=16_000).contains(&gap), "refresh after {gap} ms");

    run.send(Command::Close).await;
    run.send(Command::Active).await;
    // Two scheduled section syncs: more than a minute passes.
    run.sync_done().await;
    run.sync_done().await;
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        2,
        "refreshed after Close"
    );
}

/// A detail fetched less than 15 s ago is not fetched again at open.
#[tokio::test(start_paused = true)]
async fn a_fresh_detail_is_not_fetched_again_at_open() {
    fresh_clock();
    let (mut run, state, dir) = open_session("detail-fresh").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache
        .record_pr_detail(clock() - 10_000, detail_of(1, "SUCCESS"))
        .await
        .unwrap();
    state
        .details
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(1, "FAILURE")));
    let opened_at = clock();
    run.send(Command::Open(pr_id(1))).await;
    let first = run.until(|u| matches!(u, Update::Pr(_))).await;
    assert_eq!(conclusion(&first).as_deref(), Some("SUCCESS"));
    run.until(|u| conclusion(u).as_deref() == Some("FAILURE"))
        .await;
    // Stored 10 s before the open: the next fetch is due 15 s after the
    // store, 5 s after the open. Not at once.
    let wait = state.detail_calls.lock().unwrap()[0] - opened_at;
    assert!(
        (4_000..=6_000).contains(&wait),
        "fetched {wait} ms after the open"
    );
}

/// A failed detail fetch says so; the cached PR stays; a PR that is gone
/// on the host is not asked for again.
#[tokio::test(start_paused = true)]
async fn a_failed_detail_fetch_is_reported_and_a_gone_pr_is_not_retried() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("detail-fail").await;
    state.details.lock().unwrap().extend([Err(Error::NotFound {
        what: "the pull request".into(),
    })]);
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    let failed = run
        .until(|u| matches!(u, Update::DetailFailed { .. }))
        .await;
    assert!(matches!(
        failed,
        Update::DetailFailed {
            code: "not_found",
            ..
        }
    ));
    for _ in 0..3 {
        run.send(Command::Active).await;
        run.sync_done().await; // time passes: section syncs go on
    }
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        1,
        "asked again for a gone PR"
    );
}

/// Detail refresh pauses while the user is away.
#[tokio::test(start_paused = true)]
async fn detail_refresh_pauses_while_away() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("detail-away").await;
    state
        .details
        .lock()
        .unwrap()
        .extend([Ok(detail_of(1, "SUCCESS")), Ok(detail_of(1, "SUCCESS"))]);
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| conclusion(u).is_some()).await;
    run.send(Command::Focus(false)).await;
    // Away: two section syncs, ten minutes apart; no detail fetch.
    run.sync_done().await;
    run.sync_done().await;
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        1,
        "refreshed while away"
    );
}

/// NEX-35 finding 1: one `r` while gh has no login is one connect try, not
/// a loop without delay.
#[tokio::test(start_paused = true)]
async fn r_without_a_token_tries_once() {
    fresh_clock();
    let dir = Dir::new("r-no-token");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let auth = || {
        err(Error::Auth {
            message: "gh is not logged in to github.com".into(),
            remediation: "Run `gh auth login`.".into(),
        })
    };
    let (connect, count) = connects((0..100).map(|_| auth()).collect());
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    run.send(Command::Refresh).await;
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    // Ten minutes pass (the watchdog is real time; paused time is free).
    run.send(Command::Focus(false)).await;
    tokio::time::sleep(10 * MIN).await;
    run.drain();
    assert_eq!(count.load(Ordering::SeqCst), 2, "one start, one `r`");
}

/// NEX-35 finding 1: offline, retries follow the backoff, also after `r`.
#[tokio::test(start_paused = true)]
async fn r_while_offline_follows_the_backoff() {
    fresh_clock();
    let dir = Dir::new("r-offline");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let net = || {
        err(Error::Network {
            host: "github.com".into(),
            message: "offline".into(),
        })
    };
    let (connect, count) = connects((0..1000).map(|_| net()).collect());
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    run.send(Command::Refresh).await;
    tokio::time::sleep(10 * MIN).await;
    run.drain();
    // Backoff from 60 s, doubling to 15 min: a handful in ten minutes.
    let n = count.load(Ordering::SeqCst);
    assert!((2..=12).contains(&n), "{n} connects in ten minutes");
}

/// NEX-35 finding 2: a PR opened from the last account's cache is never
/// fetched with the new account's token, nor written into its cache.
#[tokio::test(start_paused = true)]
async fn a_pr_of_the_old_account_is_not_fetched_after_a_switch() {
    fresh_clock();
    let dir = Dir::new("switch-open");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    seed(&alice, vec![pr(1)], 10 * MIN).await;
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    seed(&bob, vec![pr(2)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(2)]);
    state
        .details
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(1, "SUCCESS")));
    // Connecting waits until the test has opened alice's PR.
    let (go, gate) = oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let make = ok(&state, &bob, "bob@github.com");
    let make = Arc::new(Mutex::new(Some(make)));
    let connect = move || {
        let (gate, make) = (gate.clone(), make.clone());
        async move {
            let wait = gate.lock().unwrap().take();
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            let make = make.lock().unwrap().take();
            match make {
                Some(make) => make(),
                None => Err(Error::Internal("connected twice".into())),
            }
        }
    };
    let mut run = Run::start_with(Some((alice, "alice@github.com".into())), connect);
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Pr(_))).await;
    go.send(()).unwrap();
    run.sync_done().await;
    run.sync_done().await; // a minute later
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "alice's PR was fetched with bob's token"
    );
    assert!(
        bob.get_pr(pr_id(1)).await.unwrap().is_none(),
        "alice's PR is in bob's cache"
    );
}

/// Review of #431: the old account's preview read that ends after a
/// switch never reaches the UI. Once the new account's list asks for
/// the same PR, the UI cannot tell the two answers apart: the session
/// drops the old cache's answer.
#[tokio::test]
async fn the_old_accounts_preview_is_dropped_after_a_switch() {
    fresh_clock();
    let dir = Dir::new("switch-preview");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    let mut hers = pr(1);
    hers.title = "alice's PR".into();
    seed(&alice, vec![hers], 10 * MIN).await;
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    seed(&bob, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    // Connecting to bob waits until alice's preview read waits.
    let (go, gate) = oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let make = ok(&state, &bob, "bob@github.com");
    let make = Arc::new(Mutex::new(Some(make)));
    let connect = move || {
        let (gate, make) = (gate.clone(), make.clone());
        async move {
            let wait = gate.lock().unwrap().take();
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            let make = make.lock().unwrap().take();
            match make {
                Some(make) => make(),
                None => Err(Error::Internal("connected twice".into())),
            }
        }
    };
    let mut run = Run::start_with(Some((alice.clone(), "alice@github.com".into())), connect);
    let (release, held) = std::sync::mpsc::channel();
    let (started, ready) = oneshot::channel();
    let holder = alice.clone();
    let reader = tokio::spawn(async move { holder.hold_reader(started, held).await });
    ready.await.unwrap();
    run.send(Command::Preview(pr_id(1))).await;
    go.send(()).unwrap();
    run.until(|u| matches!(u, Update::Account { .. })).await;
    // Alice's read ends after the switch.
    release.send(()).unwrap();
    reader.await.unwrap().unwrap();
    // Never alice's answer. On a busy machine the session can take the
    // preview only after the switch: then it reads bob's cache, and bob's
    // answer is right (the clock is paused, but it also moves while the
    // session waits on a blocking task, so no wait orders the two).
    let late = tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::Preview { .. }))).await;
    if let Ok(Update::Preview { pr: Some(p), .. }) = &late {
        assert_eq!(p.summary.title, "PR 1", "the old account's answer");
    }
    // Bob's list asks for the same PR: bob's answer.
    run.send(Command::Preview(pr_id(1))).await;
    let u = run.until(|u| matches!(u, Update::Preview { .. })).await;
    assert!(
        matches!(&u, Update::Preview { id, pr: Some(p) } if *id == pr_id(1) && p.summary.title == "PR 1"),
        "{u:?}"
    );
    run.quit().await;
}

/// NEX-35 (review 2, finding 3): `r` in an open PR fetches its detail now,
/// so a failed fetch can be retried at once.
#[tokio::test(start_paused = true)]
async fn r_fetches_the_open_prs_detail_now() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("r-detail").await;
    state.details.lock().unwrap().extend([
        Err(Error::Network {
            host: "github.com".into(),
            message: "blip".into(),
        }),
        Ok(detail_of(1, "SUCCESS")),
    ]);
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| matches!(u, Update::DetailFailed { .. }))
        .await;
    let pressed = clock();
    run.send(Command::Refresh).await;
    run.until(|u| conclusion(u).as_deref() == Some("SUCCESS"))
        .await;
    let calls = state.detail_calls.lock().unwrap().clone();
    assert!(
        calls[1] - pressed < 1_000,
        "retried {} ms after `r`",
        calls[1] - pressed
    );
}

/// NEX-27: a section's key is its normalized query; `is:pr` is added when
/// missing, so the host's total never counts issues.
#[test]
fn section_queries_are_normalized() {
    let s = Section::new(" Mine ", "  is:open   author:@me ").unwrap();
    assert_eq!(
        (s.title.as_str(), s.key.as_str()),
        ("Mine", "is:pr is:open author:@me")
    );
    assert_eq!(
        Section::new("x", "type:pr is:open").unwrap().key,
        "type:pr is:open"
    );
    assert_eq!(
        Section::new("x", "IS:PR is:open").unwrap().key,
        "IS:PR is:open"
    );
    assert!(Section::new("", "is:open").is_err());
    assert!(Section::new("x", "   ").is_err());
    // The review queue keeps the key its cache rows already use.
    assert_eq!(
        Section::review_queue().key,
        "is:pr is:open review-requested:@me archived:false"
    );
    let titles: Vec<String> = Section::defaults().into_iter().map(|s| s.title).collect();
    assert_eq!(
        titles,
        ["Needs my review", "My PRs", "Failing checks", "Involved"]
    );
}

/// NEX-27: switching shows the section's cached rows at once, then syncs it
/// with its own query because its data is old.
#[tokio::test(start_paused = true)]
async fn showing_a_section_paints_its_cache_then_syncs_it() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("show");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(7), pr(8)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await; // the review queue, just now
    let shown_at = clock();
    run.send(Command::Show(1)).await;
    let first = run
        .until(|u| matches!(u, Update::Section(v) if v.key == mine.key))
        .await;
    let Update::Section(v) = first else {
        unreachable!()
    };
    assert_eq!(numbers(&v), vec![7], "the cache first");
    run.sync_done().await;
    assert_eq!(numbers(last_section(&run.seen)), vec![8, 7]);
    assert_eq!(
        state.queries.lock().unwrap().as_slice(),
        [review.search_query(), mine.search_query()]
    );
    // Its own schedule: the review queue's sync just now does not delay it.
    let synced = *state.calls.lock().unwrap().last().unwrap();
    assert!(
        synced - shown_at < 1_000,
        "synced {} ms after the switch",
        synced - shown_at
    );
}

/// NEX-278 (founder, 2026-11-02): `r` in the overlap map syncs every
/// section, the one on screen first, each once. A failed sync ends the
/// round: the status says why.
#[tokio::test(start_paused = true)]
async fn r_in_the_overlap_syncs_every_section() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("sync-sections");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    let queries = |state: &State| state.queries.lock().unwrap().clone();
    let before = queries(&state).len();
    tokio::time::sleep(10 * SEC).await;
    run.drain();

    run.send(Command::SyncSections).await;
    run.sync_done().await;
    run.sync_done().await;
    assert_eq!(
        queries(&state)[before..],
        [review.search_query(), mine.search_query()]
    );
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert_eq!(queries(&state).len(), before + 2, "each section once");

    state
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Error::Internal("gone".into())));
    run.send(Command::SyncSections).await;
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert_eq!(queries(&state).len(), before + 3, "the failure ends it");
}

/// NEX-405: a sync of a section that is not on screen sends every
/// section's size again, so its tab shows the new count; the list on
/// screen keeps its own rows.
#[tokio::test(start_paused = true)]
async fn a_sync_off_screen_sends_the_new_sizes() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("sizes-off-screen");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    let sizes = |seen: &[Update]| {
        seen.iter()
            .rev()
            .find_map(|u| match u {
                Update::SectionSizes(s) => Some(
                    s.iter()
                        .map(|z| (z.key.clone(), z.rows()))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .expect("no sizes")
    };
    assert_eq!(
        sizes(&run.seen),
        [(review.key.clone(), 1), (mine.key.clone(), 1)]
    );

    {
        let mut answers = state.answers.lock().unwrap();
        answers.push_back(found(vec![pr(1)]));
        answers.push_back(found(vec![pr(7), pr(8), pr(9)]));
    }
    run.send(Command::SyncSections).await;
    run.sync_done().await;
    run.sync_done().await;
    assert_eq!(
        sizes(&run.seen),
        [(review.key.clone(), 1), (mine.key.clone(), 3)]
    );
    let shown = last_section(&run.seen);
    assert_eq!(
        (shown.key.as_str(), numbers(shown)),
        (review.key.as_str(), vec![1])
    );
}

/// Review of #377: a section in the round keeps its own stored backoff
/// (another ngt's failed sync of it), not the one of the section on
/// screen. The round stops there.
#[tokio::test(start_paused = true)]
async fn a_round_keeps_each_sections_backoff() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("sync-sections-backoff");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    cache
        .record_section_failure(
            mine.key.clone(),
            clock(),
            &Error::Internal("502".into()),
            Some(clock() + 10 * 60_000),
        )
        .await
        .unwrap();

    run.send(Command::SyncSections).await;
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    let queries = state.queries.lock().unwrap().clone();
    assert!(
        !queries.contains(&mine.search_query()),
        "its backoff holds: {queries:?}"
    );
}

/// Review of #377: an `r` in the overlap map that a backoff refuses
/// drops its round. The next sync of the section on screen, when the
/// backoff ends, syncs no other section unasked.
#[tokio::test(start_paused = true)]
async fn a_refused_sync_drops_its_round() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("sync-sections-held");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    state
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Error::Internal("gone".into())));
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await; // failed: a backoff of a minute or more
    tokio::time::sleep(10 * SEC).await;
    run.drain();

    run.send(Command::SyncSections).await;
    // The backoff ends; the section on screen syncs on its own turn.
    run.sync_done().await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    let queries = state.queries.lock().unwrap().clone();
    assert!(
        !queries.contains(&mine.search_query()),
        "no round after a refused r: {queries:?}"
    );
}

/// NEX-27: a sync of the section the user left, finishing after the switch,
/// never paints over the section now on screen.
#[tokio::test(start_paused = true)]
async fn a_late_sync_never_paints_over_another_section() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("late");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * MIN).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * SEC).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
    let (gate, held) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(held);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Syncing(true))).await; // the review queue
    run.send(Command::Show(1)).await;
    run.until(|u| matches!(u, Update::Section(v) if v.key == mine.key))
        .await;
    let switched = run.seen.len();
    gate.send(()).unwrap();
    run.sync_done().await;
    for u in &run.seen[switched..] {
        if let Update::Section(v) = u {
            assert_eq!(
                v.key, mine.key,
                "a view of the left section after the switch"
            );
        }
    }
}

/// NEX-27: a section synced moments ago (by anyone) is shown, not synced.
#[tokio::test(start_paused = true)]
async fn a_fresh_section_is_not_synced_on_show() {
    fresh_clock();
    let (review, mine) = two_sections();
    let dir = Dir::new("fresh-show");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &review, vec![pr(1)], 10 * SEC).await;
    seed_in(&cache, &mine, vec![pr(7)], 10 * SEC).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(7)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.send(Command::Show(1)).await;
    run.until(|u| matches!(u, Update::Section(v) if v.key == mine.key))
        .await;
    tokio::time::sleep(10 * SEC).await;
    run.drain();
    assert!(
        state.calls.lock().unwrap().is_empty(),
        "synced fresh data on show"
    );
}

/// NEX-40: a section of issues would look like an empty PR section: an
/// error instead of a plausible wrong answer.
#[test]
fn an_issue_query_is_refused() {
    for q in ["is:issue is:open", "type:issue author:@me", "IS:ISSUE"] {
        assert!(Section::new("x", q).is_err(), "{q}");
    }
}

/// NEX-40: the host gets a stable order (best match can shift between
/// pages); a sort the user gave is kept; the cache key never changes.
#[test]
fn the_search_query_has_a_stable_sort() {
    let s = Section::new("x", "is:open author:@me").unwrap();
    assert_eq!(
        s.search_query(),
        "is:pr is:open author:@me sort:updated-desc"
    );
    assert_eq!(s.key, "is:pr is:open author:@me");
    let own = Section::new("x", "is:open sort:created-asc").unwrap();
    assert_eq!(own.search_query(), own.key);
    // NEX-52: a word with multi-byte characters does not panic.
    let words = Section::new("x", "is:open größe label:ärger").unwrap();
    assert!(words.search_query().ends_with(" sort:updated-desc"));
}

fn target(name: &str, number: u64) -> PrTarget {
    PrTarget::Ref {
        host: None,
        full_name: name.into(),
        number,
    }
}

fn found_number(u: &Update) -> Option<u64> {
    match u {
        Update::Found { pr, .. } => Some(pr.id.number),
        _ => None,
    }
}

/// NEX-42: `:pr show owner/repo#n` finds a cached PR without the host; the
/// repo name matches in any case.
#[tokio::test(start_paused = true)]
async fn find_uses_the_cache_first() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("find-cached").await;
    run.send(Command::Find(target("ORG/app", 1))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(1), "{u:?}");
    assert!(state.by_number_calls.lock().unwrap().is_empty());
}

/// A PR that is not cached is fetched by name and number, stored, and
/// found; a PR the host does not know is reported and nothing is stored.
#[tokio::test(start_paused = true)]
async fn find_fetches_an_uncached_pr_and_reports_one_that_is_gone() {
    fresh_clock();
    let (mut run, state, dir) = open_session("find-fetch").await;
    state.by_number.lock().unwrap().extend([
        Ok(detail_of(5, "SUCCESS")),
        Err(Error::NotFound {
            what: "Could not resolve to a PullRequest with the number of 6.".into(),
        }),
    ]);
    run.send(Command::Find(target("org/app", 5))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(5), "{u:?}");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let stored = cache.get_pr(pr_id(5)).await.unwrap().expect("stored");
    assert_eq!(
        stored.detail.unwrap().checks[0].conclusion.as_deref(),
        Some("SUCCESS")
    );

    run.send(Command::Find(target("org/app", 6))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert!(
        matches!(
            &u,
            Update::FindFailed {
                code: "not_found",
                ..
            }
        ),
        "{u:?}"
    );
    assert!(cache.get_pr(pr_id(6)).await.unwrap().is_none());
    assert_eq!(
        *state.by_number_calls.lock().unwrap(),
        [("org/app".to_owned(), 5), ("org/app".to_owned(), 6)]
    );
}

/// A URL of another host is refused before any lookup: the token of this
/// account must never be sent for it.
#[tokio::test(start_paused = true)]
async fn find_refuses_another_hosts_pr() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("find-host").await;
    run.send(Command::Find(PrTarget::Ref {
        host: Some(Host::parse("ghe.corp").unwrap()),
        full_name: "org/app".into(),
        number: 1,
    }))
    .await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert!(
        matches!(&u, Update::FindFailed { code: "usage", .. }),
        "{u:?}"
    );
    assert!(state.by_number_calls.lock().unwrap().is_empty());
}

/// A landed or activity row's PR, by repo and number (founder,
/// 2026-11-05).
fn numbered(number: u64) -> PrNumber {
    PrNumber {
        repo: "org/app".into(),
        number,
    }
}

/// What a preview by number got: the PR's number, or `None` for a PR
/// the cache does not hold.
fn previewed_number(u: &Update) -> Option<(u64, Option<u64>)> {
    match u {
        Update::PreviewNumber { pr, view } => {
            Some((pr.number, view.as_ref().map(|v| v.summary.id.number)))
        }
        _ => None,
    }
}

/// A row's preview by repo and number reads the cache only: a cached
/// PR, in any case of its repo's name, and `None` for one it does not
/// hold. Nothing goes to the host.
#[tokio::test(start_paused = true)]
async fn a_preview_by_number_reads_the_cache_only() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("preview-number").await;
    run.send(Command::PreviewNumber(PrNumber {
        repo: "ORG/app".into(),
        number: 1,
    }))
    .await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((1, Some(1))), "{u:?}");
    run.send(Command::PreviewNumber(numbered(9))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((9, None)), "{u:?}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(state.by_number_calls.lock().unwrap().is_empty());
}

/// The preview's host read goes in the user's lane, stores the PR, and
/// sends it as stored; a failed read says why, from the host, and stores
/// nothing.
#[tokio::test(start_paused = true)]
async fn a_previews_host_read_stores_the_pr_or_says_why() {
    fresh_clock();
    let (mut run, state, dir) = open_session("preview-fetch").await;
    state.by_number.lock().unwrap().extend([
        Ok(detail_of(5, "SUCCESS")),
        Err(Error::NotFound {
            what: "Could not resolve to a PullRequest with the number of 6.".into(),
        }),
    ]);
    run.send(Command::FetchPreview(numbered(5))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, Some(5))), "{u:?}");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    assert!(cache.get_pr(pr_id(5)).await.unwrap().is_some(), "stored");
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [crate::provider::Lane::User]
    );

    run.send(Command::FetchPreview(numbered(6))).await;
    let u = run
        .until(|u| matches!(u, Update::PreviewNumberFailed { .. }))
        .await;
    assert!(
        matches!(
            &u,
            Update::PreviewNumberFailed { pr, message, from_host: true }
                if pr.number == 6 && message.contains("Could not resolve")
        ),
        "{u:?}"
    );
    assert!(cache.get_pr(pr_id(6)).await.unwrap().is_none());
}

/// Find and a fetched preview do not depend on unused full-view tables.
#[tokio::test(start_paused = true)]
async fn find_and_fetched_previews_skip_full_view_reads() {
    fresh_clock();
    let (mut run, state, dir) = open_session("fetch-narrow-reads").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let reviewed = |number, conclusion| {
        let mut d = detail_of(number, conclusion);
        d.pr = waiting_pr(number);
        d.pr.details.as_mut().unwrap().my_review = Some(Some(crate::review::ReviewedAt {
            commit_oid: "b".repeat(40),
            submitted_at_ms: 1,
        }));
        d
    };
    let initial = reviewed(1, "SUCCESS");
    *state.fallback.lock().unwrap() = Some(vec![initial.pr.clone()]);
    cache.record_pr_detail(clock(), initial).await.unwrap();
    let conn = rusqlite::Connection::open(cache.path()).unwrap();
    conn.execute_batch("ALTER TABLE review_changes RENAME TO review_changes_unused")
        .unwrap();
    assert!(cache.get_pr(pr_id(1)).await.is_err());

    run.send(Command::Find(target("org/app", 1))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(1), "{u:?}");
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(reviewed(5, "SUCCESS")), Ok(reviewed(6, "FAILURE"))]);
    run.send(Command::Find(target("org/app", 5))).await;
    let u = run
        .until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
        .await;
    assert_eq!(found_number(&u), Some(5), "{u:?}");
    assert_eq!(
        cache.get_pr_summary(pr_id(5)).await.unwrap().unwrap().id,
        pr_id(5)
    );
    run.send(Command::FetchPreview(numbered(6))).await;
    let u = run
        .until(|u| {
            matches!(
                u,
                Update::PreviewNumber { .. } | Update::PreviewNumberFailed { .. }
            )
        })
        .await;
    assert_eq!(previewed_number(&u), Some((6, Some(6))), "{u:?}");
    let Update::PreviewNumber {
        view: Some(view), ..
    } = u
    else {
        unreachable!()
    };
    assert_eq!(
        view.detail.as_ref().unwrap().checks[0]
            .conclusion
            .as_deref(),
        Some("FAILURE")
    );
    assert_eq!(
        cache.get_pr_preview(pr_id(6)).await.unwrap().as_ref(),
        Some(view.as_ref())
    );
    conn.execute_batch("ALTER TABLE review_changes_unused RENAME TO review_changes")
        .unwrap();
    run.quit().await;
}

/// One host read runs at a time. A newer one waits, and replaces one
/// that waits; a new selection drops a waiting read of another PR.
#[tokio::test(start_paused = true)]
async fn one_preview_host_read_runs_and_the_newest_waits() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("preview-fetch-slot").await;
    *state.serial.lock().unwrap() = Some(Duration::from_secs(10));
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(detail_of(5, "SUCCESS")), Ok(detail_of(7, "SUCCESS"))]);
    run.send(Command::FetchPreview(numbered(5))).await;
    run.send(Command::FetchPreview(numbered(6))).await;
    run.send(Command::FetchPreview(numbered(7))).await;
    for want in [5, 7] {
        let u = run
            .until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
            .await;
        assert_eq!(previewed_number(&u), Some((want, Some(want))), "{u:?}");
    }
    assert_eq!(
        *state.by_number_calls.lock().unwrap(),
        [("org/app".to_owned(), 5), ("org/app".to_owned(), 7)]
    );

    // The user moved on to a cached PR: the waiting read is dropped.
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(8, "SUCCESS")));
    run.send(Command::FetchPreview(numbered(8))).await;
    run.send(Command::FetchPreview(numbered(9))).await;
    run.send(Command::PreviewNumber(numbered(1))).await;
    run.until(|u| matches!(u, Update::PreviewNumber { pr, view: Some(_) } if pr.number == 8))
        .await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 3, "9 dropped");
}

/// NEX-256: `:theme` writes `[ui] theme` to the config file and says
/// where; a run without a config file says why nothing was written.
/// NEX-256: `:theme` writes the `[ui]` keys it names to the config file
/// in one write and says where; a run without a config file says why
/// nothing was written.
#[tokio::test(start_paused = true)]
async fn save_theme_writes_the_config() {
    use crate::config::{Background, ThemeName, ThemeSettings};
    fresh_clock();
    let state_dir = Dir::new("theme-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, _dir) = open_session("theme").await;
    let saved = ThemeSettings {
        theme: Some(ThemeName::Kanagawa),
        background: Some(Background::Light),
        transparent: None,
    };
    run.send(Command::SaveTheme(saved)).await;
    let u = run
        .until(|u| matches!(u, Update::ThemeSaved { .. } | Update::ThemeNotSaved { .. }))
        .await;
    assert!(
        matches!(
            &u,
            Update::ThemeSaved { saved: s, .. } if *s == saved
        ),
        "{u:?}"
    );
    let path = state_dir.0.join("config.toml");
    let loaded = crate::config::load(&path).unwrap();
    let ui = loaded.config.ui;
    assert_eq!(
        (ui.theme, ui.background),
        (ThemeName::Kanagawa, Background::Light)
    );
    drop(run);

    STATE_DIR.with(|s| *s.borrow_mut() = None);
    let (mut run, _state, _dir) = open_session("theme-none").await;
    run.send(Command::SaveTheme(ThemeSettings {
        theme: Some(ThemeName::Primer),
        ..ThemeSettings::default()
    }))
    .await;
    let u = run
        .until(|u| matches!(u, Update::ThemeSaved { .. } | Update::ThemeNotSaved { .. }))
        .await;
    assert!(matches!(&u, Update::ThemeNotSaved { .. }), "{u:?}");
}

/// Saves sent back to back each keep their key: the writes run one at a
/// time, in order, and each reads what the one before wrote (review of
/// #422). The last word on a key wins.
#[tokio::test(start_paused = true)]
async fn theme_saves_back_to_back_keep_every_key() {
    use crate::config::{Background, ThemeName, ThemeSettings};
    fresh_clock();
    let state_dir = Dir::new("theme-order-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, _dir) = open_session("theme-order").await;
    let saves = [
        ThemeSettings {
            background: Some(Background::Dark),
            ..ThemeSettings::default()
        },
        ThemeSettings {
            theme: Some(ThemeName::CendreSoft),
            ..ThemeSettings::default()
        },
        ThemeSettings {
            transparent: Some(true),
            ..ThemeSettings::default()
        },
        ThemeSettings {
            background: Some(Background::Light),
            ..ThemeSettings::default()
        },
    ];
    for saved in saves {
        run.send(Command::SaveTheme(saved)).await;
    }
    let mut answered = Vec::new();
    while answered.len() < saves.len() {
        let u = run
            .until(|u| matches!(u, Update::ThemeSaved { .. } | Update::ThemeNotSaved { .. }))
            .await;
        let Update::ThemeSaved { saved, .. } = u else {
            panic!("{u:?}");
        };
        answered.push(saved);
    }
    assert_eq!(answered, saves);
    let ui = crate::config::load(&state_dir.0.join("config.toml"))
        .unwrap()
        .config
        .ui;
    assert_eq!(
        (ui.theme, ui.background, ui.transparent),
        (ThemeName::CendreSoft, Background::Light, true)
    );
    STATE_DIR.with(|s| *s.borrow_mut() = None);
}

/// The history is per account and survives a restart.
#[tokio::test(start_paused = true)]
async fn history_survives_a_restart() {
    fresh_clock();
    let state_dir = Dir::new("history-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, dir) = open_session("history").await;
    assert!(
        run.seen
            .iter()
            .any(|u| matches!(u, Update::History(h) if h.is_empty())),
        "{:?}",
        kinds(&run.seen)
    );
    run.send(Command::Remember("pr show org/app#1".into()))
        .await;
    run.send(Command::Remember("sync".into())).await;
    // Commands run in order: once this answers, both lines are saved.
    run.send(Command::Find(target("org/app", 1))).await;
    run.until(|u| matches!(u, Update::Found { .. })).await;
    drop(run);

    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (connect, _) = connects(vec![]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    let u = run.until(|u| matches!(u, Update::History(_))).await;
    assert!(
        matches!(&u, Update::History(h) if h == &["sync", "pr show org/app#1"]),
        "{u:?}"
    );
}

/// NEX-159: the draft switch is saved per account and comes back after a
/// restart, before the first section, so drafts never flash on screen.
#[tokio::test(start_paused = true)]
async fn the_draft_switch_survives_a_restart() {
    use crate::prefs::Prefs;
    fresh_clock();
    let state_dir = Dir::new("prefs-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, dir) = open_session("prefs").await;
    assert!(
        run.seen
            .iter()
            .any(|u| matches!(u, Update::Prefs(p) if *p == Prefs::default())),
        "{:?}",
        kinds(&run.seen)
    );
    run.send(Command::HideDrafts(true)).await;
    // NEX-253: the header's size is saved too.
    run.send(Command::SmallHeader(true)).await;
    // NEX-254: and whether the list hides its preview.
    run.send(Command::HidePreview(true)).await;
    // NEX-258: and whether the diff hides its files pane.
    run.send(Command::HideDiffFiles(true)).await;
    run.send(Command::DiffHideSpace(true)).await;
    // NEX-159: each section's order is saved too.
    let size = crate::sort::Order {
        by: crate::sort::By::Size,
        reverse: false,
    };
    run.send(Command::Sort {
        section: "is:pr is:open".into(),
        order: size,
    })
    .await;
    // Commands run in order: once this answers, the choice is saved.
    run.send(Command::Find(target("org/app", 1))).await;
    run.until(|u| matches!(u, Update::Found { .. })).await;
    drop(run);

    let mut want = Prefs {
        hide_drafts: true,
        small_header: true,
        hide_preview: true,
        hide_diff_files: true,
        diff_hide_space: true,
        ..Prefs::default()
    };
    want.set_sort("is:pr is:open", size);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (connect, _) = connects(vec![]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Section(_))).await;
    let prefs = run
        .seen
        .iter()
        .position(|u| matches!(u, Update::Prefs(p) if *p == want));
    let section = run
        .seen
        .iter()
        .position(|u| matches!(u, Update::Section(_)));
    assert!(prefs.is_some() && prefs < section, "{:?}", kinds(&run.seen));
    let file = crate::prefs::file(&state_dir.0, &owner().account);
    assert_eq!(crate::prefs::load(&file), want);
}

/// NEX-321: the scope is saved per account and comes back after a
/// restart, before the first section, so rows outside it never flash.
#[tokio::test(start_paused = true)]
async fn the_scope_survives_a_restart() {
    use crate::scope::{Active, Saved};
    fresh_clock();
    let state_dir = Dir::new("scope-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, dir) = open_session("scope").await;
    assert!(
        run.seen
            .iter()
            .any(|u| matches!(u, Update::Scope(Active::Off))),
        "{:?}",
        kinds(&run.seen)
    );
    let typed = Saved::Typed("org:org -repo:org/app".into());
    run.send(Command::Scope(Some(typed.clone()))).await;
    // Commands run in order: once this answers, the choice is saved.
    run.send(Command::Find(target("org/app", 1))).await;
    run.until(|u| matches!(u, Update::Found { .. })).await;
    drop(run);

    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (connect, _) = connects(vec![]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Section(_))).await;
    let at = |want: fn(&Update) -> bool| run.seen.iter().position(want);
    let scope = at(|u| {
        matches!(u, Update::Scope(Active::On(s))
            if s.saved() == Saved::Typed("org:org -repo:org/app".into())
                && s.holds("org/web") && !s.holds("org/app"))
    });
    let section = at(|u| matches!(u, Update::Section(_)));
    assert!(scope.is_some() && scope < section, "{:?}", kinds(&run.seen));
    let file = crate::prefs::file(&state_dir.0, &owner().account);
    let prefs = crate::prefs::load(&file);
    assert_eq!(prefs.scope, Some(typed));
    // A typed scope is also kept among the recent ones, for `S`.
    assert_eq!(prefs.recent_scopes, ["org:org -repo:org/app"]);
}

mod writes {
    use super::*;
    use crate::review::{Write, WriteContext, WriteKind, WriteTarget};
    use ngt_proto::PrRef;

    pub(super) fn target() -> WriteTarget {
        WriteTarget {
            pr: pr_id(1),
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "org/app".into(),
                number: 1,
            },
            node_id: "PR_1".into(),
            thread: None,
            seen_head: None,
        }
    }

    pub(super) fn context(own: bool) -> WriteContext {
        WriteContext {
            head_oid: "abc".into(),
            viewer_is_author: own,
            is_draft: false,
            pending: None,
            reviewers: vec![],
            ..WriteContext::default()
        }
    }

    pub(super) fn write(kind: WriteKind) -> Box<Write> {
        Box::new(Write {
            target: target(),
            kind,
            context: context(false),
            body: Some("ok".into()),
            spaces_replaced: 0,
            reviewer: None,
        })
    }

    fn is_write_answer(u: &Update) -> bool {
        matches!(
            u,
            Update::Prepared { .. } | Update::Written { .. } | Update::WriteFailed { .. }
        )
    }

    /// Nothing is sent without a prepare; a prepared write is sent once,
    /// the PR is fetched again, and a second press sends nothing.
    #[tokio::test(start_paused = true)]
    async fn a_write_is_sent_once_and_only_after_prepare() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-once").await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::WriteFailed { .. }), "{u:?}");
        assert!(state.writes.lock().unwrap().is_empty(), "sent unprepared");

        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        })
        .await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::Prepared { .. }), "{u:?}");
        // Prepared a comment; an approval is not what the user confirmed.
        run.send(Command::Write(write(WriteKind::Approve))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::WriteFailed { .. }), "{u:?}");
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        })
        .await;
        run.until(is_write_answer).await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::Written { .. }), "{u:?}");
        assert!(
            run.seen
                .iter()
                .any(|u| conclusion(u).as_deref() == Some("SUCCESS")),
            "the PR is fetched again and shown"
        );

        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::WriteFailed { .. }), "{u:?}");
        assert_eq!(*state.writes.lock().unwrap(), [WriteKind::Comment]);
    }

    /// NEX-200: the PR read after a write changes its row in the store,
    /// and the section on screen shows that row before the write is
    /// reported, not only after the next sync.
    #[tokio::test(start_paused = true)]
    async fn the_section_shows_the_row_read_after_a_write() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-section").await;
        assert_eq!(
            run.seen.iter().rev().find_map(row_state),
            Some(PrState::Open)
        );
        state.contexts.lock().unwrap().push_back(Ok(WriteContext {
            state: Some(PrState::Open),
            ..context(false)
        }));
        state.details.lock().unwrap().push_back(Ok(closed_detail()));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Close,
        })
        .await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::Prepared { .. }), "{u:?}");
        let from = run.seen.len();
        run.send(Command::Write(write(WriteKind::Close))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::Written { .. }), "{u:?}");
        let after = &run.seen[from..];
        assert_eq!(
            after.iter().find_map(row_state),
            Some(PrState::Closed),
            "{:?}",
            kinds(after)
        );
    }

    /// NEX-200 review: the open PR's detail read changes its row too
    /// (another reviewer closed it): the section follows it at once.
    #[tokio::test(start_paused = true)]
    async fn the_section_shows_the_row_the_detail_read_stored() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("detail-section").await;
        state.details.lock().unwrap().push_back(Ok(closed_detail()));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| conclusion(u).is_some()).await;
        let from = run.seen.len();
        // The read ends: "updating" goes off.
        run.until(|u| matches!(u, Update::Reading(r) if r.pr.is_none()))
            .await;
        let after = &run.seen[from..];
        assert_eq!(
            after.iter().find_map(row_state),
            Some(PrState::Closed),
            "{:?}",
            kinds(after)
        );
    }

    /// NEX-167: preparing a merge reads the PR again first and shows it,
    /// so the dialog acts on the merge line the view shows. A blocked PR
    /// is refused with the line's words; a ready one is prepared with it.
    #[tokio::test(start_paused = true)]
    async fn a_merge_prepare_reads_the_pr_and_refuses_unless_ready() {
        use crate::merge::MergeFacts;
        use crate::review::{MergeContext, MergeMethod};
        fresh_clock();
        let (mut run, state, _dir) = open_session("merge-prepare").await;
        let answer = |merge_state: &str| {
            let mut d = detail_of(1, "SUCCESS");
            d.pr = waiting_pr(1);
            // A detail read always reads the stack: here, none (NEX-192).
            d.pr.details.as_mut().unwrap().stack = Some(None);
            d.merge = Some(MergeFacts {
                state: Some(merge_state.into()),
                mergeable: Some("MERGEABLE".into()),
                ..MergeFacts::default()
            });
            state.details.lock().unwrap().push_back(Ok(d));
            state.contexts.lock().unwrap().push_back(Ok(WriteContext {
                head_oid: "a".repeat(40),
                state: Some(PrState::Open),
                merge: Some(MergeContext {
                    default_method: Some(MergeMethod::Merge),
                    allowed: vec![MergeMethod::Merge],
                    ..MergeContext::default()
                }),
                ..WriteContext::default()
            }));
        };
        let prepare = Command::Prepare {
            target: target(),
            kind: WriteKind::Merge,
        };
        answer("BEHIND");
        run.send(prepare.clone()).await;
        let u = run.until(is_write_answer).await;
        match &u {
            Update::WriteFailed { message, .. } => {
                assert!(message.contains("behind the base branch"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        let pr = run
            .seen
            .iter()
            .position(|u| matches!(u, Update::Pr(_)))
            .expect("the PR read for the merge is shown");
        // NEX-200: and the section with its row as read.
        assert!(
            run.seen[pr..]
                .iter()
                .any(|u| matches!(u, Update::Section(_))),
            "{:?}",
            kinds(&run.seen[pr..])
        );
        answer("CLEAN");
        run.send(prepare).await;
        let u = run.until(is_write_answer).await;
        match &u {
            Update::Prepared { context, .. } => {
                assert_eq!(
                    crate::review::merge_how(context),
                    Ok(crate::review::MergeHow::Now(MergeMethod::Merge))
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(state.writes.lock().unwrap().is_empty());
    }

    /// NEX-154: every write step is a request the user waits for: the
    /// prepare read, the write, and the read of the PR after it.
    #[tokio::test(start_paused = true)]
    async fn write_steps_go_in_the_user_lane() {
        use crate::provider::Lane::User;
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-lanes").await;
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        })
        .await;
        run.until(is_write_answer).await;
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_write_answer).await;
        assert!(matches!(u, Update::Written { .. }), "{u:?}");
        assert_eq!(state.lanes_of("write_context"), [User]);
        assert_eq!(state.lanes_of("write"), [User]);
        assert_eq!(state.lanes_of("pr_detail"), [User]);
    }

    /// NEX-199: the `s` key keeps the rule of `pr resolve`, on the
    /// stored thread. A resolved thread is prepared for an unresolve and an
    /// open one for a resolve; where GitHub says no, the prepare is refused
    /// before the host is asked.
    #[tokio::test(start_paused = true)]
    async fn a_thread_write_from_the_view_checks_the_permission_of_its_direction() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-unresolve").await;
        let mut detail = detail_of(1, "SUCCESS");
        detail.threads = threads_both_ways();
        detail.threads_total = 4;
        state.details.lock().unwrap().push_back(Ok(detail));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| {
            matches!(u, Update::Pr(p) if p.detail.as_ref().is_some_and(|d| d.threads.len() == 4))
        })
        .await;
        let on = |thread: &str| WriteTarget {
            thread: Some(thread.into()),
            ..target()
        };
        for (kind, thread) in [
            (WriteKind::Unresolve, "PRRT_done"),
            (WriteKind::Resolve, "PRRT_open"),
        ] {
            state.contexts.lock().unwrap().push_back(Ok(context(false)));
            run.send(Command::Prepare {
                target: on(thread),
                kind,
            })
            .await;
            let u = run.until(is_write_answer).await;
            assert!(matches!(u, Update::Prepared { .. }), "{kind:?}: {u:?}");
        }
        let asked = state.lanes_of("write_context").len();
        for (kind, thread, why) in [
            (
                WriteKind::Unresolve,
                "PRRT_locked",
                "GitHub does not let you unresolve this thread",
            ),
            (
                WriteKind::Resolve,
                "PRRT_shut",
                "GitHub does not let you resolve this thread",
            ),
            (
                WriteKind::Resolve,
                "PRRT_done",
                "the thread is already resolved",
            ),
        ] {
            run.send(Command::Prepare {
                target: on(thread),
                kind,
            })
            .await;
            let u = run.until(is_write_answer).await;
            assert!(
                matches!(&u, Update::WriteFailed { message, .. } if message == why),
                "{thread}: {u:?}"
            );
        }
        assert_eq!(
            state.lanes_of("write_context").len(),
            asked,
            "the host was asked"
        );
        assert!(state.writes.lock().unwrap().is_empty());
    }

    /// Approving your own PR is refused before any question.
    #[tokio::test(start_paused = true)]
    async fn a_refusal_comes_at_prepare() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-refuse").await;
        state.contexts.lock().unwrap().push_back(Ok(context(true)));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Approve,
        })
        .await;
        let u = run.until(is_write_answer).await;
        assert!(
            matches!(&u, Update::WriteFailed { message, .. } if message.contains("your own")),
            "{u:?}"
        );
        run.send(Command::Write(write(WriteKind::Approve))).await;
        run.until(is_write_answer).await;
        assert!(state.writes.lock().unwrap().is_empty());
    }

    /// A write whose answer never came may have been applied: it says so,
    /// and the PR is fetched again so the view shows what GitHub has.
    #[tokio::test(start_paused = true)]
    async fn a_lost_answer_is_unknown_and_the_pr_is_fetched_again() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-lost").await;
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .write_results
            .lock()
            .unwrap()
            .push_back(Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }));
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Resolve,
        })
        .await;
        run.until(is_write_answer).await;
        run.send(Command::Write(write(WriteKind::Resolve))).await;
        let u = run.until(is_write_answer).await;
        assert!(
            matches!(u, Update::WriteFailed { unknown: true, .. }),
            "{u:?}"
        );
        assert_eq!(state.detail_calls.lock().unwrap().len(), 1);

        // NEX-52: a 502 from GitHub's edge may also have been applied.
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .write_results
            .lock()
            .unwrap()
            .push_back(Err(Error::Host {
                host: "github.com".into(),
                message: "HTTP 502: bad gateway".into(),
            }));
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Resolve,
        })
        .await;
        run.until(is_write_answer).await;
        run.send(Command::Write(write(WriteKind::Resolve))).await;
        let u = run.until(is_write_answer).await;
        assert!(
            matches!(u, Update::WriteFailed { unknown: true, .. }),
            "{u:?}"
        );
    }

    /// NEX-105: a write that went through, then a failed fetch of the PR
    /// (timeout, 403, a malformed answer): the outcome says so, nothing
    /// shows the old PR as fresh, and the write is sent once.
    #[tokio::test(start_paused = true)]
    async fn a_failed_refresh_after_a_write_is_said() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("write-refresh-fails").await;
        let failures = [
            Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            },
            Error::Auth {
                message: "github.com refused the token (HTTP 403)".into(),
                remediation: "Run `gh auth login`.".into(),
            },
            Error::Host {
                host: "github.com".into(),
                message: "unexpected answer: missing field `pullRequest`".into(),
            },
        ];
        for (n, failure) in failures.into_iter().enumerate() {
            state.contexts.lock().unwrap().push_back(Ok(context(false)));
            state.details.lock().unwrap().push_back(Err(failure));
            run.send(Command::Prepare {
                target: target(),
                kind: WriteKind::Comment,
            })
            .await;
            run.until(is_write_answer).await;
            let before = run.seen.len();
            run.send(Command::Write(write(WriteKind::Comment))).await;
            let u = run.until(is_write_answer).await;
            assert!(
                matches!(
                    &u,
                    Update::Written {
                        refresh_failed: Some(_),
                        ..
                    }
                ),
                "{u:?}"
            );
            assert!(
                !run.seen[before..]
                    .iter()
                    .any(|u| matches!(u, Update::Pr(_))),
                "no PR is shown as fetched again"
            );
            assert_eq!(state.writes.lock().unwrap().len(), n + 1, "sent once");
        }

        // A lost answer, and the fetch fails too.
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .write_results
            .lock()
            .unwrap()
            .push_back(Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }));
        state.details.lock().unwrap().push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Resolve,
        })
        .await;
        run.until(is_write_answer).await;
        run.send(Command::Write(write(WriteKind::Resolve))).await;
        let u = run.until(is_write_answer).await;
        assert!(
            matches!(
                &u,
                Update::WriteFailed {
                    unknown: true,
                    refresh_failed: Some(_),
                    ..
                }
            ),
            "{u:?}"
        );

        // A good fetch: the PR comes first, then the outcome says fresh.
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_of(1, "SUCCESS")));
        run.send(Command::Prepare {
            target: target(),
            kind: WriteKind::Comment,
        })
        .await;
        run.until(is_write_answer).await;
        let before = run.seen.len();
        run.send(Command::Write(write(WriteKind::Comment))).await;
        let u = run.until(is_write_answer).await;
        assert!(
            matches!(
                &u,
                Update::Written {
                    refresh_failed: None,
                    ..
                }
            ),
            "{u:?}"
        );
        assert!(
            run.seen[before..]
                .iter()
                .any(|u| matches!(u, Update::Pr(_)))
        );
    }

    /// NEX-82: read-only mode refuses each write before the provider sees
    /// it, and passes reads through. Without it, writes go through.
    #[tokio::test]
    async fn read_only_refuses_every_write_before_it_is_sent() {
        use crate::provider::{Guarded, Provider};
        let state = Arc::new(State::default());
        let locked = Guarded::new(Fake(state.clone()), true);
        let w = write(WriteKind::Approve);
        let refused = locked.write(&w).await.unwrap_err();
        assert_eq!(refused.code(), crate::error::ErrorCode::ReadOnly);
        assert!(!refused.may_have_applied());
        // NEX-167: merge, close, reopen and review requests too.
        for kind in [
            WriteKind::Merge,
            WriteKind::Close,
            WriteKind::Reopen,
            WriteKind::RequestReview,
        ] {
            let refused = locked.write(&write(kind)).await.unwrap_err();
            assert_eq!(refused.code(), crate::error::ErrorCode::ReadOnly);
        }
        let refused = locked.rerun_failed("org/app", 7).await.unwrap_err();
        assert_eq!(refused.code(), crate::error::ErrorCode::ReadOnly);
        // NEX-297: and Viewed marks.
        let marks = [crate::viewed::Mark {
            path: "a.rs".into(),
            viewed: true,
        }];
        let refused = locked.set_viewed("PR_1", &marks).await.unwrap_err();
        assert_eq!(refused.code(), crate::error::ErrorCode::ReadOnly);
        assert!(state.writes.lock().unwrap().is_empty(), "no write sent");
        assert!(state.reruns.lock().unwrap().is_empty(), "no re-run sent");
        assert!(state.marked.lock().unwrap().is_empty(), "no mark sent");
        state.contexts.lock().unwrap().push_back(Ok(context(false)));
        assert!(
            locked.write_context("PR_1", None).await.is_ok(),
            "reads pass"
        );

        let open = Guarded::new(Fake(state.clone()), false);
        open.write(&w).await.unwrap();
        open.rerun_failed("org/app", 7).await.unwrap();
        open.set_viewed("PR_1", &marks).await.unwrap();
        assert_eq!(state.marked.lock().unwrap().len(), 1);
        assert_eq!(*state.writes.lock().unwrap(), [WriteKind::Approve]);
        assert_eq!(*state.reruns.lock().unwrap(), [7]);
    }
}

mod since_review {
    use super::*;
    use crate::review::{FileChange, FileChangeKind, ReviewedAt, SinceReview};

    const REVIEWED: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";

    fn reviewed() -> ReviewedAt {
        ReviewedAt {
            commit_oid: REVIEWED.into(),
            submitted_at_ms: 1_000,
        }
    }

    /// PR 1's detail with the viewer's review on `REVIEWED` and `head`.
    fn detail_at(head: &str) -> PrDetailRecord {
        let mut d = detail_of(1, "SUCCESS");
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: Some(Some(reviewed())),
            review_decision: None,
            ci_state: None,
            head_sha: Some(head.into()),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d
    }

    fn changes() -> SinceReview {
        SinceReview {
            reviewed: reviewed(),
            head_oid: HEAD.into(),
            new_commits: None,
            force_pushes: 1,
            reviewed_found: true,
            files: vec![FileChange {
                path: "src/a.rs".into(),
                kind: FileChangeKind::Modified,
                dir: false,
                in_pr: None,
            }],
            files_complete: true,
        }
    }

    /// NEX-212: a cache read that fails after a fresh detail is logged
    /// (it skips the fast merge-state retry), and so is a failure a view
    /// shows. No line holds host text.
    #[tokio::test(start_paused = true)]
    async fn cache_failures_reach_the_log() {
        fresh_clock();
        let logs = Logs::new();
        let _logging = logs.install();
        let (mut run, state, dir) = open_session("cache-failures-logged").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        state.details.lock().unwrap().push_back(Ok(detail_at(HEAD)));
        state.since.lock().unwrap().push_back(Ok(changes()));
        // The detail job read the PR before this; the session reads it
        // again after the job, and needs the file lists for that.
        let path = cache.path().to_owned();
        *state.since_hook.lock().unwrap() = Some(Box::new(move || {
            rusqlite::Connection::open(path)
                .unwrap()
                .execute_batch("ALTER TABLE pr_file_lists RENAME TO pr_file_lists_gone")
                .unwrap();
        }));
        run.send(Command::Open(pr_id(1))).await;
        let line = logs
            .until(&mut run, "cannot read the PR after its detail")
            .await;
        let conn = rusqlite::Connection::open(cache.path()).unwrap();
        conn.execute_batch("ALTER TABLE pr_file_lists_gone RENAME TO pr_file_lists")
            .unwrap();
        assert!(line.contains("code="), "{line}");

        conn.execute_batch("ALTER TABLE pr_diffs RENAME TO pr_diffs_gone")
            .unwrap();
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
        logs.until(&mut run, "cannot read the stored diff").await;
        conn.execute_batch("ALTER TABLE pr_diffs_gone RENAME TO pr_diffs")
            .unwrap();
        assert!(
            logs.lines().iter().all(|l| !l.contains("PR 1")),
            "{:#?}",
            logs.lines()
        );
    }

    fn shown(u: &Update) -> Option<&SinceReview> {
        match u {
            Update::Pr(p) => p.since_review.as_ref(),
            _ => None,
        }
    }

    /// NEX-38: when the head moved since the review, the changes are
    /// fetched once for the pair of commits, stored and shown; the next
    /// refresh with the same pair does not ask again.
    #[tokio::test(start_paused = true)]
    async fn changes_are_fetched_once_per_pair_of_commits() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("since-once").await;
        state
            .details
            .lock()
            .unwrap()
            .extend([Ok(detail_at(HEAD)), Ok(detail_at(HEAD))]);
        state.since.lock().unwrap().push_back(Ok(changes()));
        run.send(Command::Open(pr_id(1))).await;
        let u = run.until(|u| shown(u).is_some()).await;
        assert_eq!(shown(&u).unwrap().files[0].path, "src/a.rs");
        let seen_before = state.detail_calls.lock().unwrap().len();
        run.send(Command::Refresh).await;
        run.until(|u| matches!(u, Update::Pr(_) | Update::DetailFailed { .. }))
            .await;
        while state.detail_calls.lock().unwrap().len() == seen_before {
            run.until(|u| matches!(u, Update::Pr(_) | Update::DetailFailed { .. }))
                .await;
        }
        run.send(Command::Close).await;
        run.sync_done().await;
        let asked_again = run.seen.iter().any(|u| {
            matches!(u, Update::DetailFailed { message, .. } if message.contains("since-review"))
        });
        assert!(!asked_again, "{:?}", kinds(&run.seen));
    }

    /// No new commit since the review: nothing to fetch.
    #[tokio::test(start_paused = true)]
    async fn an_unmoved_head_fetches_nothing() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("since-same").await;
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(detail_at(REVIEWED)));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| conclusion(u).is_some()).await;
        assert!(
            !run.seen
                .iter()
                .any(|u| matches!(u, Update::DetailFailed { .. })),
            "since_review was called: {:?}",
            kinds(&run.seen)
        );
    }

    /// A failed fetch of the changes is reported; the detail stays.
    #[tokio::test(start_paused = true)]
    async fn a_failed_fetch_is_reported_and_the_detail_stays() {
        fresh_clock();
        let (mut run, state, dir) = open_session("since-fail").await;
        state.details.lock().unwrap().push_back(Ok(detail_at(HEAD)));
        state.since.lock().unwrap().push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
        assert!(pr.detail.is_some(), "the detail is kept");
        assert!(pr.since_review.is_none());
    }

    /// NEX-299: `i` in the diff. After a plain push the compare is read
    /// in the user lane and stored, then GitHub's patches of the push; the
    /// answer says what GitHub said came after my review. The next time
    /// the stored compare serves. A reviewed commit GitHub no longer has
    /// is not known (force push), with nothing read; so is a range whose
    /// older head the compare cannot find.
    #[tokio::test(start_paused = true)]
    async fn the_change_since_my_review_is_read_for_the_diff() {
        use crate::provider::Lane;
        use crate::xray::compare::{Compare, HEAD_GONE, How, Lines, OwnChange, OwnFile};
        use crate::xray::since::{NotKnown, Pushes, Shown};
        fresh_clock();
        let (mut run, state, dir) = open_session("since-diff").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), detail_at(HEAD))
            .await
            .unwrap();
        let mut c = changes();
        c.force_pushes = 0;
        let line = |o: &str| crate::review::CommitLine {
            oid: o.repeat(40),
            headline: "Drop the guard".into(),
        };
        c.new_commits = Some(vec![line("3"), line("4")]);
        cache
            .record_since_review(pr_id(1), clock(), c.clone())
            .await
            .unwrap();
        let pushed = Compare {
            a: REVIEWED.into(),
            b: HEAD.into(),
            base_oid: "f".repeat(40),
            a_base: Some("0".repeat(40)),
            b_base: Some("0".repeat(40)),
            how: How::Pushed,
            files: Vec::new(),
            complete: true,
            own_complete: None,
            fetched_at_ms: clock(),
        };
        let own = || OwnChange {
            files: vec![OwnFile {
                path: "src/a.rs".into(),
                previous_path: None,
                status: crate::diff::FileStatus::Modified,
                blob: None,
                lines: Lines::Counted {
                    additions: 1,
                    deletions: 0,
                },
                patch: Some("@@ -1 +1,2 @@\n a\n+b".into()),
            }],
            complete: true,
        };
        state.compares.lock().unwrap().push_back(Ok(pushed));
        state.owns.lock().unwrap().extend([Ok(own()), Ok(own())]);
        let ask = |from: &str| Command::SinceDiff {
            id: pr_id(1),
            from: from.into(),
            to: HEAD.into(),
        };
        let answer = async |run: &mut Run| {
            run.until(|u| matches!(u, Update::SinceDiff { .. } | Update::SinceDiffFailed { .. }))
                .await
        };
        for _ in 0..2 {
            run.send(ask(REVIEWED)).await;
            let u = answer(&mut run).await;
            let Update::SinceDiff { since, .. } = &u else {
                panic!("{u:?}")
            };
            let Shown::Rows { how, rows } = &since.shown else {
                panic!("{u:?}")
            };
            assert_eq!(*how, How::Pushed);
            let f = &rows.files()[0];
            assert_eq!((f.path.as_str(), f.additions), ("src/a.rs", 1));
            assert_eq!(
                since.pushes,
                Some(Pushes {
                    commits: Some(2),
                    force_pushes: 0,
                })
            );
        }
        assert_eq!(state.compare_calls.lock().unwrap().len(), 1, "then stored");
        assert_eq!(state.lanes_of("compare_versions"), [Lane::User]);
        assert_eq!(state.lanes_of("own_change"), [Lane::User; 2]);
        assert_eq!(
            state.own_calls.lock().unwrap()[0],
            (REVIEWED.to_owned(), HEAD.to_owned()),
            "the push alone"
        );
        // GitHub no longer has the reviewed commit.
        c.reviewed_found = false;
        c.new_commits = None;
        c.files.clear();
        cache
            .record_since_review(pr_id(1), clock() + 1, c)
            .await
            .unwrap();
        run.send(ask(REVIEWED)).await;
        let u = answer(&mut run).await;
        assert!(
            matches!(&u, Update::SinceDiff { since, .. }
                if matches!(since.shown, Shown::NotKnown(NotKnown::ForcePush))),
            "{u:?}"
        );
        // A head the compare cannot find.
        let gone = "5".repeat(40);
        state
            .compares
            .lock()
            .unwrap()
            .push_back(Err(Error::NotFound {
                what: HEAD_GONE.into(),
            }));
        run.send(ask(&gone)).await;
        let u = answer(&mut run).await;
        assert!(
            matches!(&u, Update::SinceDiff { since, from, .. }
                if *from == gone
                    && since.pushes.is_none()
                    && matches!(since.shown, Shown::NotKnown(NotKnown::ForcePush))),
            "{u:?}"
        );
        assert_eq!(state.compare_calls.lock().unwrap().len(), 2);
        // Another failure is said as it is.
        state
            .compares
            .lock()
            .unwrap()
            .push_back(Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }));
        run.send(ask(&gone)).await;
        let u = answer(&mut run).await;
        assert!(
            matches!(&u, Update::SinceDiffFailed { message, .. } if message.contains("timed out")),
            "{u:?}"
        );
    }
}

mod diffs {
    use super::*;
    use crate::diff::{FileDiff, FileStatus, PrDiff};

    const HEAD: &str = "2222222222222222222222222222222222222222";

    fn diff(head: &str) -> PrDiff {
        PrDiff {
            head_oid: head.into(),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![FileDiff {
                path: "a.rs".into(),
                previous_path: None,
                status: FileStatus::Modified,
                additions: 1,
                deletions: 0,
                patch: Some("@@ -1 +1,2 @@\n a\n+b".into()),
                blob_oid: None,
            }],
            files_total: 1,
            fetched_at_ms: 0,
            blob_oids_known: true,
        }
    }

    fn with_head(head: &str) -> PrDetailRecord {
        let mut d = detail_of(1, "SUCCESS");
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: Some(None),
            review_decision: None,
            ci_state: None,
            head_sha: Some(head.into()),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d
    }

    fn got(u: &Update) -> Option<(String, bool)> {
        match u {
            Update::Diff { diff, current, .. } => Some((diff.diff.head_oid.clone(), *current)),
            _ => None,
        }
    }

    /// Two files, the second larger: `O` largest first swaps them.
    fn two_files(head: &str) -> PrDiff {
        let mut d = diff(head);
        d.files.push(FileDiff {
            path: "big.rs".into(),
            additions: 9,
            patch: Some("@@ -1 +1,2 @@\n x\n+y".into()),
            ..d.files[0].clone()
        });
        d.files_total = 2;
        d
    }

    fn paths(u: &Update) -> Vec<String> {
        match u {
            Update::Diff { diff, .. } => diff.files().iter().map(|f| f.path.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// NEX-258: `O` sends the stored diff again in the new order, with no
    /// read from the host, and saves the order. A fetch that ends after
    /// `O` comes in the new order too, and so does the diff after a
    /// restart.
    #[tokio::test(start_paused = true)]
    async fn the_diff_comes_again_in_the_order_chosen() {
        use crate::diff::order::Order;
        fresh_clock();
        let state_dir = Dir::new("diff-order-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, state, dir) = open_session("diff-order").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let old = "1".repeat(40);
        cache
            .record_pr_diff(pr_id(1), clock(), two_files(&old))
            .await
            .unwrap();
        let (answer, gate) = oneshot::channel();
        *state.diff_gate.lock().unwrap() = Some(gate);
        state.diffs.lock().unwrap().push_back(Ok(two_files(HEAD)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let stored = run.until(|u| got(u).is_some()).await;
        assert_eq!(paths(&stored), ["a.rs", "big.rs"]);
        // The fetch of the new head waits at the gate.
        diff_calls_reach(&state, 1, Duration::from_secs(5)).await;
        run.send(Command::DiffOrder {
            id: pr_id(1),
            order: Order::Largest,
        })
        .await;
        let again = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&again), Some((old, false)));
        assert_eq!(paths(&again), ["big.rs", "a.rs"]);
        answer.send(()).unwrap();
        let fetched = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&fetched), Some((HEAD.to_owned(), true)));
        assert_eq!(paths(&fetched), ["big.rs", "a.rs"], "fetched during `O`");
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 1);
        drop(run);

        let file = crate::prefs::file(&state_dir.0, &owner().account);
        assert_eq!(crate::prefs::load(&file).diff_order(), Order::Largest);
        let (connect, _) = connects(vec![]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Section(_))).await;
        run.send(Command::OpenDiff(pr_id(1))).await;
        let reopened = run.until(|u| got(u).is_some()).await;
        assert_eq!(paths(&reopened), ["big.rs", "a.rs"], "after a restart");
        // Back from another PR's diff, the diff on top asked for nothing:
        // `O` still sends it (review of #347).
        run.send(Command::OpenDiff(pr_id(9))).await;
        run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
        run.send(Command::DiffOrder {
            id: pr_id(1),
            order: Order::Path,
        })
        .await;
        let back = run.until(|u| got(u).is_some()).await;
        assert_eq!(paths(&back), ["a.rs", "big.rs"]);
    }

    /// NEX-29: the first open fetches and stores the diff; the next open of
    /// the same head shows it from the cache without asking the host.
    #[tokio::test(start_paused = true)]
    async fn a_diff_is_fetched_once_per_head() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-once").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run
            .until(|u| got(u).is_some() || matches!(u, Update::DiffFailed { .. }))
            .await;
        assert_eq!(got(&u), Some((HEAD.to_owned(), true)), "{u:?}");
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run
            .until(|u| got(u).is_some() || matches!(u, Update::DiffFailed { .. }))
            .await;
        assert_eq!(got(&u), Some((HEAD.to_owned(), true)));
        // Let any fetch run: a scheduled sync passes a minute.
        run.sync_done().await;
        assert_eq!(
            state.diff_calls.load(Ordering::SeqCst),
            1,
            "asked the host again"
        );
    }

    /// NEX-261: the head of each diff the user is shown is kept as
    /// looked: the stored one, then the fetched one. A failed fetch keeps
    /// the head that was on screen.
    #[tokio::test(start_paused = true)]
    async fn the_diff_shown_is_kept_as_looked() {
        fresh_clock();
        let state_dir = Dir::new("looked-diff-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, state, dir) = open_session("looked-diff").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let old = "1".repeat(40);
        cache
            .record_pr_detail(clock(), with_head(&old))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(&old)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| got(u).is_some()).await;
        let file = crate::seen::file(&state_dir.0, &owner().account);
        let looked = || {
            crate::seen::load(&file)
                .remove(&pr_id(1).to_string())
                .and_then(|e| e.looked)
                .map(|l| l.head)
        };
        assert_eq!(looked(), Some(old.clone()));
        // A push: the stored diff shows first, then the new one.
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| got(u).is_some_and(|(h, _)| h == HEAD)).await;
        assert_eq!(looked(), Some(HEAD.to_owned()));
        // Another push whose fetch fails: the head on screen stays.
        cache
            .record_pr_detail(clock(), with_head(&"3".repeat(40)))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
        assert_eq!(looked(), Some(HEAD.to_owned()));
        STATE_DIR.with(|s| *s.borrow_mut() = None);
    }

    /// NEX-299: opening a diff sends the head the user looked at before,
    /// ahead of the diff: showing the diff keeps its own head as looked.
    #[tokio::test(start_paused = true)]
    async fn the_head_looked_at_before_comes_ahead_of_the_diff() {
        fresh_clock();
        let state_dir = Dir::new("since-looked-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, state, dir) = open_session("since-looked").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let old = "1".repeat(40);
        cache
            .record_pr_detail(clock(), with_head(&old))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(&old)));
        let opened = async |run: &mut Run| {
            let looked = run
                .until(|u| matches!(u, Update::DiffLooked { .. } | Update::Diff { .. }))
                .await;
            let Update::DiffLooked { looked, .. } = looked else {
                panic!("the diff came first: {looked:?}")
            };
            run.until(|u| matches!(u, Update::Diff { .. })).await;
            looked.map(|l| l.head)
        };
        run.send(Command::OpenDiff(pr_id(1))).await;
        assert_eq!(opened(&mut run).await, None, "never looked");
        // A push, its diff read ahead (NEX-217), and the diff again: the
        // head looked at before, not the one it shows now.
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), diff(HEAD))
            .await
            .unwrap();
        run.send(Command::OpenDiff(pr_id(1))).await;
        assert_eq!(opened(&mut run).await, Some(old));
        run.send(Command::OpenDiff(pr_id(1))).await;
        assert_eq!(
            opened(&mut run).await,
            Some(HEAD.to_owned()),
            "then this one"
        );
        STATE_DIR.with(|s| *s.borrow_mut() = None);
    }

    /// Review of #367: a fetch that ends after the user left the diff
    /// showed nothing, so its head is not kept; one that ends during `O`
    /// is shown, so it is.
    #[tokio::test(start_paused = true)]
    async fn only_a_diff_on_screen_counts_as_looked() {
        fresh_clock();
        let state_dir = Dir::new("looked-left-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, state, dir) = open_session("looked-left").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let old = "1".repeat(40);
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), diff(&old))
            .await
            .unwrap();
        let file = crate::seen::file(&state_dir.0, &owner().account);
        let looked = || {
            crate::seen::load(&file)
                .remove(&pr_id(1).to_string())
                .and_then(|e| e.looked)
                .map(|l| l.head)
        };
        // Open, see the stored diff, leave while the new head is fetched.
        let (answer, gate) = oneshot::channel();
        *state.diff_gate.lock().unwrap() = Some(gate);
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| got(u).is_some()).await;
        // The fetch starts once the shown head is saved.
        diff_calls_reach(&state, 1, Duration::from_secs(5)).await;
        assert_eq!(looked(), Some(old.clone()));
        run.send(Command::DiffLeft(pr_id(1))).await;
        // Commands run in order: once `:next` answers, the leave is done.
        run.send(Command::Next { sync: false }).await;
        run.until(|u| matches!(u, Update::Next { .. })).await;
        answer.send(()).unwrap();
        run.until(|u| got(u).is_some_and(|(h, _)| h == HEAD)).await;
        assert_eq!(looked(), Some(old.clone()), "left before it came");

        // Open again with a new head on its way, and press `O` meanwhile.
        cache
            .record_pr_detail(clock(), with_head(&"3".repeat(40)))
            .await
            .unwrap();
        let (answer, gate) = oneshot::channel();
        *state.diff_gate.lock().unwrap() = Some(gate);
        state
            .diffs
            .lock()
            .unwrap()
            .push_back(Ok(diff(&"3".repeat(40))));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| got(u).is_some()).await;
        diff_calls_reach(&state, 2, Duration::from_secs(5)).await;
        run.send(Command::DiffOrder {
            id: pr_id(1),
            order: crate::diff::order::Order::Largest,
        })
        .await;
        run.until(|u| got(u).is_some()).await;
        answer.send(()).unwrap();
        run.until(|u| got(u).is_some_and(|(h, _)| h == "3".repeat(40)))
            .await;
        assert_eq!(looked(), Some("3".repeat(40)), "shown during `O`");
        STATE_DIR.with(|s| *s.borrow_mut() = None);
    }

    /// After a push, the stored diff shows as not current, then the new
    /// one comes. A failed fetch says so; the old diff stays stored.
    #[tokio::test(start_paused = true)]
    async fn a_moved_head_shows_the_old_diff_then_the_new_one() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-moved").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), diff(&"1".repeat(40)))
            .await
            .unwrap();
        state.diffs.lock().unwrap().extend([
            Ok(diff(HEAD)),
            Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }),
        ]);
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&first), Some(("1".repeat(40), false)));
        let second = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&second), Some((HEAD.to_owned(), true)));

        cache
            .record_pr_detail(clock() + 1, with_head(&"3".repeat(40)))
            .await
            .unwrap();
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
        assert_eq!(
            cache.get_pr_diff(pr_id(1)).await.unwrap().unwrap().head_oid,
            HEAD,
            "a failed fetch keeps the stored diff"
        );
    }

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A diff whose `a.rs` needs its text (blob `OID`) and whose added
    /// `b.rs` does not: its hunk is the whole file.
    fn named_diff() -> PrDiff {
        let mut d = diff(HEAD);
        d.files[0].patch = Some("@@ -2 +2 @@\n-let x = 1;\n+let x = 2;".into());
        d.files[0].blob_oid = Some(OID.into());
        d.files.push(FileDiff {
            path: "b.rs".into(),
            previous_path: None,
            status: FileStatus::Added,
            additions: 1,
            deletions: 0,
            patch: Some("@@ -0,0 +1 @@\n+fn b() {}".into()),
            blob_oid: Some("f".repeat(40)),
        });
        d
    }

    fn colours(u: &Update) -> Option<Vec<(String, usize)>> {
        match u {
            Update::Colours {
                head_oid, files, ..
            } if head_oid == HEAD => Some(
                files
                    .iter()
                    .map(|(p, lines)| (p.clone(), lines.iter().flatten().count()))
                    .collect(),
            ),
            _ => None,
        }
    }

    /// NEX-72: the host is asked for a blob once; after that it comes from
    /// the cache. A file whose hunk is the whole file needs no blob.
    #[tokio::test(start_paused = true)]
    async fn colour_reads_each_blob_once() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-once").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), named_diff())
            .await
            .unwrap();
        state.blobs.lock().unwrap().push_back(Ok(vec![(
            OID.into(),
            Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
        )]));
        let paths = vec!["a.rs".to_owned(), "b.rs".to_owned()];
        for _ in 0..2 {
            run.send(Command::Colour {
                id: pr_id(1),
                paths: paths.clone(),
                ahead: vec![],
            })
            .await;
            let u = run
                .until(|u| colours(u).is_some() || matches!(u, Update::ColoursFailed { .. }))
                .await;
            // Every line of both files has colours.
            assert_eq!(
                colours(&u),
                Some(vec![("a.rs".into(), 2), ("b.rs".into(), 1)]),
                "{u:?}"
            );
        }
        assert_eq!(*state.blob_calls.lock().unwrap(), [vec![OID.to_owned()]]);
    }

    /// NEX-206: a file's text for the lines around its hunks comes from
    /// the host once, then from the cache: split, cleaned and coloured. A
    /// failed read says so and stores nothing; a removed file is refused
    /// before the host is asked.
    #[tokio::test(start_paused = true)]
    async fn a_files_text_is_read_once_for_its_context() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("context-once").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let mut d = named_diff();
        d.files.push(FileDiff {
            path: "gone.rs".into(),
            previous_path: None,
            status: FileStatus::Removed,
            additions: 0,
            deletions: 1,
            patch: Some("@@ -1 +0,0 @@\n-x".into()),
            blob_oid: Some("e".repeat(40)),
        });
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        state.blobs.lock().unwrap().extend([
            Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }),
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\n\tlet x = 2;\n".into())),
            )]),
        ]);
        let ask = |path: &str| Command::Context {
            id: pr_id(1),
            path: path.into(),
            colour: true,
        };
        let answer =
            |u: &Update| matches!(u, Update::Context { .. } | Update::ContextFailed { .. });
        run.send(ask("a.rs")).await;
        let u = run.until(answer).await;
        assert!(
            matches!(&u, Update::ContextFailed { path, .. } if path == "a.rs"),
            "{u:?}"
        );
        assert!(
            cache.get_blobs(vec![OID.into()]).await.unwrap().is_empty(),
            "nothing stored"
        );
        for _ in 0..2 {
            run.send(ask("a.rs")).await;
            match run.until(answer).await {
                Update::Context {
                    head_oid,
                    path,
                    text,
                    ..
                } => {
                    assert_eq!((head_oid.as_str(), path.as_str()), (HEAD, "a.rs"));
                    assert_eq!(text.lines, ["fn a() {}", "    let x = 2;"]);
                    assert_eq!(text.paint.as_ref().map(Vec::len), Some(2));
                }
                u => panic!("{u:?}"),
            }
        }
        assert_eq!(
            state.blob_calls.lock().unwrap().len(),
            2,
            "the failed read and one more"
        );
        run.send(ask("gone.rs")).await;
        let u = run.until(answer).await;
        assert!(
            matches!(&u, Update::ContextFailed { path, .. } if path == "gone.rs"),
            "{u:?}"
        );
        assert_eq!(
            state.blob_calls.lock().unwrap().len(),
            2,
            "never asked for a removed file"
        );
    }

    /// NEX-149: colour jobs read ahead for a PR the user left are
    /// dropped: `Close` (back to the list) empties the queue, so the
    /// queued file's blob is never read.
    #[tokio::test(start_paused = true)]
    async fn leaving_a_pr_drops_its_queued_colour_jobs() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-left").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let other = "abcdef0123456789abcdef0123456789abcdef01";
        let mut d = named_diff();
        d.files.push(FileDiff {
            path: "c.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some("@@ -2 +2 @@\n-y\n+z".into()),
            blob_oid: Some(other.into()),
        });
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        state.blobs.lock().unwrap().extend([
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
            )]),
            Ok(vec![(other.into(), Some(Blob::Text("q\nz\n".into())))]),
        ]);
        run.send(Command::Colour {
            id: pr_id(1),
            paths: vec!["a.rs".into()],
            ahead: vec!["c.rs".into()],
        })
        .await;
        run.send(Command::Close).await;
        let u = run
            .until(|u| colours(u).is_some() || matches!(u, Update::ColoursFailed { .. }))
            .await;
        assert_eq!(colours(&u), Some(vec![("a.rs".into(), 2)]), "{u:?}");
        // Give the session time to start a next job, if it had one.
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        assert_eq!(*state.blob_calls.lock().unwrap(), [vec![OID.to_owned()]]);
    }

    /// NEX-169: back from the diff to its PR, the PR stays open, but the
    /// diff's queued colour jobs are dropped: they would hold the user
    /// lane. The queued file's blob is never read.
    #[tokio::test(start_paused = true)]
    async fn leaving_a_diff_drops_its_queued_colour_jobs() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-diff-left").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let other = "abcdef0123456789abcdef0123456789abcdef01";
        let mut d = named_diff();
        d.files.push(FileDiff {
            path: "c.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some("@@ -2 +2 @@\n-y\n+z".into()),
            blob_oid: Some(other.into()),
        });
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        state.blobs.lock().unwrap().extend([
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
            )]),
            Ok(vec![(other.into(), Some(Blob::Text("q\nz\n".into())))]),
        ]);
        run.send(Command::Colour {
            id: pr_id(1),
            paths: vec!["a.rs".into()],
            ahead: vec!["c.rs".into()],
        })
        .await;
        run.send(Command::DiffLeft(pr_id(1))).await;
        let u = run
            .until(|u| colours(u).is_some() || matches!(u, Update::ColoursFailed { .. }))
            .await;
        assert_eq!(colours(&u), Some(vec![("a.rs".into(), 2)]), "{u:?}");
        // Give the session time to start a next job, if it had one.
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        assert_eq!(*state.blob_calls.lock().unwrap(), [vec![OID.to_owned()]]);
    }

    /// NEX-169 review: a colour job the user asked for keeps the turn of
    /// that moment while it waits in the queue. A newer ask (here `Find`)
    /// stays newer, so the old job never jumps ahead of it.
    #[tokio::test(start_paused = true)]
    async fn a_queued_colour_job_keeps_the_turn_of_its_ask() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-turn").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let other = "abcdef0123456789abcdef0123456789abcdef01";
        let mut d = named_diff();
        d.files.push(FileDiff {
            path: "c.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some("@@ -2 +2 @@\n-y\n+z".into()),
            blob_oid: Some(other.into()),
        });
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        state.blobs.lock().unwrap().extend([
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
            )]),
            Ok(vec![(other.into(), Some(Blob::Text("q\nz\n".into())))]),
        ]);
        // Each request takes 1 s: c.rs waits in the queue behind a.rs.
        *state.serial.lock().unwrap() = Some(SEC);
        for path in ["a.rs", "c.rs"] {
            run.send(Command::Colour {
                id: pr_id(1),
                paths: vec![path.into()],
                ahead: vec![],
            })
            .await;
        }
        run.send(Command::Find(target("org/app", 99))).await;
        run.until(|u| matches!(u, Update::Found { .. } | Update::FindFailed { .. }))
            .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        let turns = state.turns.lock().unwrap().clone();
        let of = |m: &str| -> Vec<u64> {
            turns
                .iter()
                .filter(|(x, _)| *x == m)
                .map(|(_, t)| *t)
                .collect()
        };
        let (blobs, find) = (of("blobs"), of("pr_by_number"));
        assert_eq!(blobs.len(), 2, "{turns:?}");
        assert!(blobs[1] < find[0], "c.rs took a newer turn: {turns:?}");
    }

    /// NEX-156: the file the user lands on is coloured first, in the user
    /// lane; the files read ahead after it, in the background lane.
    #[tokio::test(start_paused = true)]
    async fn colour_ahead_goes_after_the_screen_in_the_background_lane() {
        use crate::diff::Blob;
        use crate::provider::Lane::{Background, User};
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-ahead").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let other = "abcdef0123456789abcdef0123456789abcdef01";
        let mut d = named_diff();
        d.files.push(FileDiff {
            path: "c.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some("@@ -2 +2 @@\n-y\n+z".into()),
            blob_oid: Some(other.into()),
        });
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        state.blobs.lock().unwrap().extend([
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
            )]),
            Ok(vec![(other.into(), Some(Blob::Text("q\nz\n".into())))]),
        ]);
        run.send(Command::Colour {
            id: pr_id(1),
            paths: vec!["a.rs".into()],
            ahead: vec!["c.rs".into()],
        })
        .await;
        for want in ["a.rs", "c.rs"] {
            let u = run
                .until(|u| colours(u).is_some() || matches!(u, Update::ColoursFailed { .. }))
                .await;
            assert_eq!(colours(&u), Some(vec![(want.into(), 2)]), "{u:?}");
        }
        assert_eq!(
            *state.blob_calls.lock().unwrap(),
            [vec![OID.to_owned()], vec![other.to_owned()]]
        );
        assert_eq!(state.lanes_of("blobs"), [User, Background]);
    }

    /// NEX-169 round review: a file read ahead waits in the background
    /// lane, here behind a section walk. A file the user then scrolls to is
    /// coloured in the user lane at once: it never waits for the read-ahead
    /// job.
    #[tokio::test(start_paused = true)]
    async fn colour_on_screen_never_waits_for_a_read_ahead_job() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-ahead-slot").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let (c_oid, d_oid) = (
            "abcdef0123456789abcdef0123456789abcdef01",
            "abcdef0123456789abcdef0123456789abcdef02",
        );
        let mut d = named_diff();
        for (path, oid) in [("c.rs", c_oid), ("d.rs", d_oid)] {
            d.files.push(FileDiff {
                path: path.into(),
                previous_path: None,
                status: FileStatus::Modified,
                additions: 1,
                deletions: 1,
                patch: Some("@@ -2 +2 @@\n-y\n+z".into()),
                blob_oid: Some(oid.into()),
            });
        }
        cache.record_pr_diff(pr_id(1), clock(), d).await.unwrap();
        // Answers go out in the order the fake host takes the calls: d.rs
        // is read while c.rs still waits in the background lane.
        state.blobs.lock().unwrap().extend([
            Ok(vec![(
                OID.into(),
                Some(Blob::Text("fn a() {}\nlet x = 2;\n".into())),
            )]),
            Ok(vec![(d_oid.into(), Some(Blob::Text("q\nz\n".into())))]),
            Ok(vec![(c_oid.into(), Some(Blob::Text("q\nz\n".into())))]),
        ]);
        // Each request takes 1 s; a section walk of 10 pages holds the
        // background lane.
        *state.serial.lock().unwrap() = Some(SEC);
        state.walk_pages.store(10, Ordering::SeqCst);
        run.send(Command::Refresh).await;
        run.until(|u| matches!(u, Update::Syncing(true))).await;
        run.send(Command::Colour {
            id: pr_id(1),
            paths: vec!["a.rs".into()],
            ahead: vec!["c.rs".into()],
        })
        .await;
        let u = run.until(|u| colours(u).is_some()).await;
        assert_eq!(colours(&u), Some(vec![("a.rs".into(), 2)]));
        let asked = clock();
        run.send(Command::Colour {
            id: pr_id(1),
            paths: vec!["d.rs".into()],
            ahead: vec![],
        })
        .await;
        let u = run.until(|u| colours(u).is_some()).await;
        assert_eq!(colours(&u), Some(vec![("d.rs".into(), 2)]), "{u:?}");
        let took = clock() - asked;
        assert!(took <= 1_100, "d.rs came {took} ms after the ask");
    }

    fn marks(at: i64, files: &[(&str, crate::diff::Viewed)]) -> crate::diff::ViewedFiles {
        crate::diff::ViewedFiles {
            head_oid: HEAD.into(),
            files: files.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect(),
            complete: true,
            fetched_at_ms: at,
        }
    }

    fn viewed_files(u: &Update) -> Option<Vec<(String, crate::diff::Viewed)>> {
        match u {
            Update::Viewed { viewed, .. } => Some(viewed.files.clone()),
            _ => None,
        }
    }

    /// NEX-156: a diff that needs no fetch sends the stored Viewed marks,
    /// then reads them in the user lane and stores them. A failed read
    /// says so and keeps the stored marks. Without stored marks, a failed
    /// read stores nothing: unknown, never "unviewed".
    #[tokio::test(start_paused = true)]
    async fn the_diff_reads_viewed_marks_and_a_failure_keeps_them() {
        use crate::diff::Viewed;
        use crate::provider::Lane::User;
        fresh_clock();
        let (mut run, state, dir) = open_session("viewed-read").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), diff(HEAD))
            .await
            .unwrap();
        state
            .viewed
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| matches!(u, Update::ViewedFailed { .. }))
            .await;
        assert_eq!(cache.get_pr_viewed(pr_id(1)).await.unwrap(), None);
        assert!(!run.seen.iter().any(|u| viewed_files(u).is_some()));

        let old = marks(clock() - 1_000, &[("a.rs", Viewed::Viewed)]);
        cache
            .record_pr_viewed(pr_id(1), clock() - 1_000, old.clone())
            .await
            .unwrap();
        let fresh = marks(clock(), &[("a.rs", Viewed::Changed)]);
        state.viewed.lock().unwrap().push_back(Ok(fresh.clone()));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| viewed_files(u).is_some()).await;
        assert_eq!(viewed_files(&first), Some(old.files));
        let second = run.until(|u| viewed_files(u).is_some()).await;
        assert_eq!(viewed_files(&second), Some(fresh.files.clone()));
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files, fresh.files);

        state
            .viewed
            .lock()
            .unwrap()
            .push_back(Err(Error::Internal("boom".into())));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.until(|u| matches!(u, Update::ViewedFailed { .. }))
            .await;
        assert_eq!(cache.get_pr_viewed(pr_id(1)).await.unwrap(), Some(stored));
        assert_eq!(state.lanes_of("viewed_files"), [User, User, User]);
    }

    /// NEX-156: a fetched diff is followed by a read of its Viewed marks.
    #[tokio::test(start_paused = true)]
    async fn a_fetched_diff_reads_its_viewed_marks_after_it() {
        use crate::diff::Viewed;
        fresh_clock();
        let (mut run, state, dir) = open_session("viewed-after").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        let fresh = marks(clock(), &[("a.rs", Viewed::Viewed)]);
        state.viewed.lock().unwrap().push_back(Ok(fresh.clone()));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run.until(|u| viewed_files(u).is_some()).await;
        assert_eq!(viewed_files(&u), Some(fresh.files));
        let kinds: Vec<&str> = run
            .seen
            .iter()
            .filter(|u| matches!(u, Update::Diff { .. } | Update::Viewed { .. }))
            .map(Update::kind)
            .collect();
        assert_eq!(kinds, ["Diff", "Viewed"], "the diff first");
    }

    /// NEX-169 round review: `d` on PR 1 starts a slow fetch; the user goes
    /// to PR 2, whose stored diff is current, and its Viewed marks are
    /// read. PR 1's fetch ends later and reads no marks: it never replaces
    /// PR 2's read.
    #[tokio::test(start_paused = true)]
    async fn a_late_diff_does_not_replace_the_newer_diffs_viewed_read() {
        use crate::diff::Viewed;
        fresh_clock();
        let (mut run, state, dir) = open_session("viewed-late").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let mut second = with_head(HEAD);
        let mut p2 = pr(2);
        p2.details = second.pr.details.clone();
        second.pr = p2;
        cache.record_pr_detail(clock(), second).await.unwrap();
        cache
            .record_pr_diff(pr_id(2), clock(), diff(HEAD))
            .await
            .unwrap();
        *state.serial.lock().unwrap() = Some(SEC);
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        let fresh = marks(clock(), &[("a.rs", Viewed::Viewed)]);
        state.viewed.lock().unwrap().push_back(Ok(fresh.clone()));
        run.send(Command::OpenDiff(pr_id(1))).await;
        run.send(Command::OpenDiff(pr_id(2))).await;
        let u = run
            .until(|u| matches!(u, Update::Viewed { id, .. } if *id == pr_id(2)))
            .await;
        assert_eq!(viewed_files(&u), Some(fresh.files));
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        assert_eq!(state.viewed_calls.load(Ordering::SeqCst), 1);
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 1);
    }

    /// NEX-72: a refused, missing or rate-limited blob read says so; the
    /// stored diff and blobs stay as they were.
    #[tokio::test(start_paused = true)]
    async fn a_failed_blob_read_says_so_and_changes_nothing() {
        fresh_clock();
        let (mut run, state, dir) = open_session("colour-fails").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), named_diff())
            .await
            .unwrap();
        let stored = cache.get_pr_diff(pr_id(1)).await.unwrap();
        let host = || "github.com".to_owned();
        state.blobs.lock().unwrap().extend([
            Err(Error::Host {
                host: host(),
                message: "HTTP 403: Resource not accessible".into(),
            }),
            Err(Error::NotFound {
                what: "repository org/repo".into(),
            }),
            Err(Error::RateLimited {
                host: host(),
                retry_after_secs: 60,
            }),
        ]);
        for want in ["403", "not found", "rate limited"] {
            run.send(Command::Colour {
                id: pr_id(1),
                paths: vec!["a.rs".into()],
                ahead: vec![],
            })
            .await;
            let u = run
                .until(|u| colours(u).is_some() || matches!(u, Update::ColoursFailed { .. }))
                .await;
            match &u {
                Update::ColoursFailed { message, .. } => {
                    assert!(message.contains(want), "{message}");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(cache.get_pr_diff(pr_id(1)).await.unwrap(), stored);
            assert_eq!(cache.get_blobs(vec![OID.into()]).await.unwrap(), []);
        }
    }

    /// NEX-72: a diff stored before blob oids were asked for is shown,
    /// then fetched again once.
    #[tokio::test(start_paused = true)]
    async fn a_diff_without_blob_oids_is_fetched_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-no-oids").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let mut old = diff(HEAD);
        old.blob_oids_known = false;
        cache.record_pr_diff(pr_id(1), clock(), old).await.unwrap();
        state.diffs.lock().unwrap().push_back(Ok(named_diff()));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&first), Some((HEAD.to_owned(), false)));
        let second = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&second), Some((HEAD.to_owned(), true)));
        let now = cache.get_pr_diff(pr_id(1)).await.unwrap().unwrap();
        assert_eq!((now.files, now.blob_oids_known), (named_diff().files, true));
    }

    /// NEX-107: a fetched diff the cache refused (it holds a newer one) is
    /// not sent as current: the view shows what the cache kept, marked old.
    #[tokio::test(start_paused = true)]
    async fn a_diff_the_cache_refused_is_not_current() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-refused").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        // Stored by another process whose fetch started a minute later.
        let other = "3".repeat(40);
        let mut newer = diff(&other);
        newer.fetched_at_ms = clock() + 60_000;
        cache
            .record_pr_diff(pr_id(1), clock() + 60_000, newer)
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&first), Some((other.clone(), false)));
        let second = run.until(|u| got(u).is_some()).await;
        assert_eq!(
            got(&second),
            Some((other, false)),
            "the cache kept the newer one"
        );
    }

    /// NEX-70: a page whose parts fail their checks is never opened; the
    /// session says so. (A good page would start a real browser here; its
    /// URL and command are tested in `web`.)
    #[tokio::test(start_paused = true)]
    async fn a_page_from_bad_parts_is_not_opened() {
        fresh_clock();
        let (mut run, _state, _dir) = open_session("browse-bad").await;
        for page in [
            crate::web::Page::Pr {
                repo: "../evil".into(),
                number: 1,
                files: false,
            },
            crate::web::Page::Commit {
                repo: "cli/cli".into(),
                oid: "main; rm -rf ~".into(),
            },
        ] {
            run.send(Command::Browse(page)).await;
            let u = run
                .until(|u| matches!(u, Update::Browsing { .. } | Update::BrowseFailed { .. }))
                .await;
            assert!(
                matches!(&u, Update::BrowseFailed { message } if message.starts_with("nothing to open")),
                "{u:?}"
            );
        }
    }

    /// Review of #709: a connect says how many accounts of the host have a
    /// cache on this machine, when there are two or more. Another host's
    /// account does not count.
    #[tokio::test(start_paused = true)]
    async fn a_connect_counts_the_accounts_of_its_host() {
        // From the last session's cache, and from a first connect.
        for (name, kept, others, want) in [
            ("one", true, vec![], None),
            ("two", true, vec![("github.com", 99)], Some(2)),
            ("two-first", false, vec![("github.com", 99)], Some(2)),
            ("other-host", true, vec![("ghe.example.com", 99)], None),
        ] {
            fresh_clock();
            let dir = Dir::new(&format!("accounts-{name}"));
            let cache = Cache::open(&dir.0, &owner()).unwrap();
            for (host, user_db_id) in others {
                let mut other = owner();
                other.account = AccountId {
                    host: Host::parse(host).unwrap(),
                    user_db_id,
                };
                drop(Cache::open(&dir.0, &other).unwrap());
            }
            let state = Arc::new(State::default());
            let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
            let shown = kept.then(|| (cache, "me@github.com".into()));
            let mut run = Run::start(shown, connect);
            run.sync_done().await;
            let said = run.seen.iter().find_map(|u| match u {
                Update::AccountsOnHost(n) => Some(*n),
                _ => None,
            });
            assert_eq!(said, want, "{name}");
        }
    }

    /// NEX-84: a page whose parts fail their checks is never copied. (A
    /// good page would fill this machine's clipboard here; the bytes are
    /// tested in `ngt/tests/terminal.rs` over SSH.)
    #[tokio::test(start_paused = true)]
    async fn a_page_from_bad_parts_is_not_copied() {
        fresh_clock();
        let (mut run, _state, _dir) = open_session("copy-bad").await;
        for what in [
            CopyWhat::Url,
            CopyWhat::Label,
            CopyWhat::Number,
            CopyWhat::Checkout,
            CopyWhat::AgentContext(None),
            CopyWhat::Title("t".into()),
        ] {
            let page = crate::web::Page::Commit {
                repo: "cli/cli".into(),
                oid: "main; rm -rf ~".into(),
            };
            run.send(Command::Copy { page, what }).await;
            let u = run
                .until(|u| matches!(u, Update::Copied { .. } | Update::CopyFailed { .. }))
                .await;
            assert!(
                matches!(&u, Update::CopyFailed { message } if message.starts_with("nothing to copy")),
                "{u:?}"
            );
        }
    }

    /// A doctor report with nothing in it.
    fn empty_report(online: bool) -> crate::doctor::Report {
        let mut report = crate::doctor::Report {
            version: "0.0.0",
            os: "linux",
            arch: "x86_64",
            paths: crate::doctor::Paths::new(
                std::path::Path::new("/cfg/config.toml"),
                std::path::Path::new("/cache"),
                std::path::Path::new("/state"),
            ),
            config: crate::doctor::ConfigState::default(),
            selected_account: None,
            gh_host: None,
            last_account: None,
            gh: crate::doctor::Gh::default(),
            hosts: Vec::new(),
            accounts: Vec::new(),
            sections: Vec::new(),
            last_run: None,
            online,
            checks: Vec::new(),
            ok: false,
            checked_at_ms: 0,
        };
        crate::doctor::evaluate(&mut report, 0);
        report
    }

    /// NEX-153: `:doctor` runs gh and reads files: the session runs it
    /// on the blocking pool, never on the loop's thread (here the test's
    /// own: the runtime has one thread). The loop answers other commands
    /// while doctor runs.
    #[tokio::test(start_paused = true)]
    async fn doctor_runs_on_the_blocking_pool() {
        fresh_clock();
        let ran_on = Arc::new(std::sync::Mutex::new(None));
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        DOCTOR.with(|d| {
            let ran_on = Arc::clone(&ran_on);
            *d.borrow_mut() = Some(crate::doctor::Runner::new(None, move |args| {
                *ran_on.lock().unwrap() = Some(std::thread::current().id());
                // A bound, so a doctor run on the loop fails the test, not hangs it.
                let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(5));
                empty_report(args.online)
            }));
        });
        let (mut run, _state, _dir) = open_session("doctor-pool").await;
        let args = crate::grammar::DoctorArgs {
            online: true,
            full: false,
            verify: false,
        };
        run.send(Command::Doctor(args.clone())).await;
        // Doctor waits; the loop still answers.
        run.send(Command::Search {
            seq: 7,
            query: "x".into(),
        })
        .await;
        run.until(|u| {
            matches!(
                u,
                Update::Searched { seq: 7, .. } | Update::SearchFailed { seq: 7, .. }
            )
        })
        .await;
        release.send(()).unwrap();
        let u = run.until(|u| matches!(u, Update::Doctor(_))).await;
        let Update::Doctor(shown) = u else {
            unreachable!()
        };
        assert_eq!(shown.args, args);
        assert!(shown.report.online);
        assert!(
            shown.text.contains("  warn  gh CLI: gh is not installed"),
            "{}",
            shown.text
        );
        let ran_on = ran_on.lock().unwrap().expect("doctor ran");
        assert_ne!(
            ran_on,
            std::thread::current().id(),
            "doctor ran on the loop"
        );
    }

    /// NEX-153: without a runner (a front-end that has none), `:doctor`
    /// says where it runs.
    #[tokio::test(start_paused = true)]
    async fn doctor_without_a_runner_says_where_it_runs() {
        fresh_clock();
        let (mut run, _state, _dir) = open_session("doctor-none").await;
        run.send(Command::Doctor(crate::grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        }))
        .await;
        let u = run.until(|u| matches!(u, Update::DoctorFailed(_))).await;
        assert!(
            matches!(&u, Update::DoctorFailed(m) if m.contains("ngt doctor")),
            "{u:?}"
        );
    }

    /// NEX-60 (P7): a stacked PR retargeted to another base keeps its
    /// head, but its files change: the stored diff is not current.
    #[tokio::test(start_paused = true)]
    async fn a_retargeted_pr_fetches_its_diff_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-retarget").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut detail = with_head(HEAD);
        detail.pr.details.as_mut().unwrap().base_ref = Some("release".into());
        cache.record_pr_detail(clock(), detail).await.unwrap();
        let mut stored = diff(HEAD);
        stored.base_ref = Some("feature-a".into());
        let at = stored.fetched_at_ms;
        cache.record_pr_diff(pr_id(1), at, stored).await.unwrap();
        let mut fresh = diff(HEAD);
        fresh.base_ref = Some("release".into());
        state.diffs.lock().unwrap().push_back(Ok(fresh));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&first), Some((HEAD.to_owned(), false)), "not current");
        let second = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&second), Some((HEAD.to_owned(), true)));
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 1);
    }

    /// PR 1's detail as the host reads it: head `HEAD`, `files` changed.
    fn sized(files: u64) -> PrDetailRecord {
        let mut d = with_head(HEAD);
        d.pr.details.as_mut().unwrap().size = Some(Some(crate::cache::Size {
            additions: 1,
            deletions: 0,
            changed_files: files,
        }));
        d
    }

    /// Wait until `n` diff fetches came, or fail after `within`.
    async fn diff_calls_reach(state: &State, n: u32, within: Duration) {
        let end = tokio::time::Instant::now() + within;
        while state.diff_calls.load(Ordering::SeqCst) < n {
            assert!(
                tokio::time::Instant::now() < end,
                "fewer than {n} diff fetches"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// NEX-217: after the open PR's detail read, its diff is fetched in
    /// the background lane. `d` then shows it as current at once, with no
    /// request.
    #[tokio::test(start_paused = true)]
    async fn the_open_prs_diff_is_fetched_ahead_in_the_background() {
        use crate::provider::Lane::{Background, User};
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-ahead").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        state.details.lock().unwrap().push_back(Ok(sized(1)));
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::Open(pr_id(1))).await;
        diff_calls_reach(&state, 1, MIN).await;
        assert_eq!(state.lanes_of("pr_detail"), [User]);
        assert_eq!(state.lanes_of("pr_diff"), [Background]);
        let end = tokio::time::Instant::now() + MIN;
        while cache.get_pr_diff(pr_id(1)).await.unwrap().is_none() {
            assert!(tokio::time::Instant::now() < end, "no diff stored");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Nothing the user did not ask for reaches the screen.
        assert!(!run.seen.iter().any(|u| got(u).is_some()));
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run
            .until(|u| got(u).is_some() || matches!(u, Update::DiffFailed { .. }))
            .await;
        assert_eq!(got(&u), Some((HEAD.to_owned(), true)), "{u:?}");
        run.sync_done().await;
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 1, "asked again");
    }

    /// NEX-217: a diff fetched ahead that fails says nothing on screen and
    /// keeps the stored diff; `d` shows that one as not current and asks
    /// the host itself.
    #[tokio::test(start_paused = true)]
    async fn a_failed_diff_ahead_is_silent_and_keeps_the_stored_diff() {
        use crate::provider::Lane::{Background, User};
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-ahead-failed").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let old = "1".repeat(40);
        cache
            .record_pr_diff(pr_id(1), clock(), diff(&old))
            .await
            .unwrap();
        state.details.lock().unwrap().push_back(Ok(sized(1)));
        state.diffs.lock().unwrap().extend([
            Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }),
            Ok(diff(HEAD)),
        ]);
        run.send(Command::Open(pr_id(1))).await;
        diff_calls_reach(&state, 1, MIN).await;
        run.send(Command::OpenDiff(pr_id(1))).await;
        let first = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&first), Some((old, false)), "the stored diff stays");
        let second = run.until(|u| got(u).is_some()).await;
        assert_eq!(got(&second), Some((HEAD.to_owned(), true)));
        assert!(
            !run.seen
                .iter()
                .any(|u| matches!(u, Update::DiffFailed { .. })),
            "the failure ahead reached the screen"
        );
        assert_eq!(state.lanes_of("pr_diff"), [Background, User]);
    }

    /// NEX-217: no diff is fetched ahead while a rate limit holds the
    /// account (stored by another process here), or when the PR changes
    /// more files than one page holds.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_or_a_big_pr_skips_the_diff_ahead() {
        fresh_clock();
        let (mut run, state, dir) = open_session("diff-ahead-held").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        // A fresh stored detail: the open reads none, and only the diff
        // ahead is due (NEX-371 holds the detail's read too).
        cache.record_pr_detail(clock(), sized(1)).await.unwrap();
        cache
            .hold_sections(Section::review_queue().key, clock() + 600_000)
            .await
            .unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| matches!(u, Update::Pr(p) if p.summary.details.as_ref().is_some_and(|d| d.size.is_some())))
            .await;
        tokio::time::sleep(10 * SEC).await;
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 0, "held");

        let (mut run, state, _big) = open_session("diff-ahead-big").await;
        state.details.lock().unwrap().push_back(Ok(sized(101)));
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::Open(pr_id(1))).await;
        detail_calls_reach(&state, 1, MIN).await;
        run.until(|u| matches!(u, Update::Pr(p) if p.summary.details.as_ref().is_some_and(|d| d.size.is_some())))
            .await;
        tokio::time::sleep(10 * SEC).await;
        assert_eq!(state.diff_calls.load(Ordering::SeqCst), 0, "101 files");
    }

    /// NEX-229: a stored wait further ahead than the client's longest is
    /// from before a backward clock step (NEX-91), as in `events::held`:
    /// it does not stop the diff ahead.
    #[tokio::test(start_paused = true)]
    async fn a_wait_from_before_a_clock_step_does_not_skip_the_diff_ahead() {
        fresh_clock();
        let (run, state, dir) = open_session("diff-ahead-clock-step").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let beyond = MAX_WAIT_MS + crate::time::CLOCK_STEP_MS + 60_000;
        cache
            .hold_sections(Section::review_queue().key, clock() + beyond)
            .await
            .unwrap();
        cache.record_pr_detail(clock(), sized(1)).await.unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::Open(pr_id(1))).await;
        diff_calls_reach(&state, 1, 5 * SEC).await;
    }

    /// NEX-371: the other reads a user starts near an open PR wait for a
    /// stored rate limit too, and say why: the diff and its Viewed marks, a
    /// PR by number, and the X-ray's commits.
    #[tokio::test(start_paused = true)]
    async fn the_users_reads_wait_for_a_rate_limit_another_process_stored() {
        fresh_clock();
        let (mut run, state, dir) = open_session("user-reads-hold").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        held_elsewhere(&dir, 600_000).await;
        let asked = state.lanes.lock().unwrap().len();

        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run.until(|u| matches!(u, Update::DiffFailed { .. })).await;
        assert!(matches!(&u, Update::DiffFailed { message, .. } if says_held(message)));

        // The stored diff is current: only its marks are asked for.
        cache.record_pr_detail(clock(), sized(1)).await.unwrap();
        cache
            .record_pr_diff(pr_id(1), clock(), diff(HEAD))
            .await
            .unwrap();
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run
            .until(|u| matches!(u, Update::ViewedFailed { .. }))
            .await;
        assert!(matches!(&u, Update::ViewedFailed { message, .. } if says_held(message)));

        let target = PrTarget::parse("org/app#77").unwrap();
        run.send(Command::Find(target)).await;
        let u = run.until(|u| matches!(u, Update::FindFailed { .. })).await;
        assert!(matches!(&u, Update::FindFailed { message, .. } if says_held(message)));

        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let u = run.until(|u| matches!(u, Update::XrayFailed { .. })).await;
        assert!(matches!(&u, Update::XrayFailed { message, .. } if says_held(message)));

        tokio::time::sleep(10 * SEC).await;
        assert_eq!(state.lanes.lock().unwrap().len(), asked, "nothing is sent");
    }

    /// NEX-217 review: a PR opened while its stored detail is fresh (the
    /// list's prefetch, NEX-94, makes this common) reads no detail now.
    /// Its diff is fetched ahead at once, not after the next refresh.
    #[tokio::test(start_paused = true)]
    async fn a_fresh_detail_fetches_the_diff_ahead_on_open() {
        use crate::provider::Lane::Background;
        fresh_clock();
        let (run, state, dir) = open_session("diff-ahead-fresh").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache.record_pr_detail(clock(), sized(1)).await.unwrap();
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        run.send(Command::Open(pr_id(1))).await;
        diff_calls_reach(&state, 1, 5 * SEC).await;
        assert_eq!(state.lanes_of("pr_diff"), [Background]);
        assert!(
            state.lanes_of("pr_detail").is_empty(),
            "the detail is fresh"
        );
    }

    /// NEX-217 review: while the user's own fetch of the diff runs, the
    /// detail read that ends does not fetch it again in the background.
    #[tokio::test(start_paused = true)]
    async fn the_users_diff_fetch_is_not_fetched_again_ahead() {
        use crate::provider::Lane::User;
        fresh_clock();
        let (mut run, state, _dir) = open_session("diff-ahead-asked").await;
        let (open, gate) = oneshot::channel();
        *state.detail_gate.lock().unwrap() = Some(gate);
        let (answer, diff_gate) = oneshot::channel();
        *state.diff_gate.lock().unwrap() = Some(diff_gate);
        state.details.lock().unwrap().push_back(Ok(sized(1)));
        // Two answers: a second fetch fails the lanes, not the wait.
        state
            .diffs
            .lock()
            .unwrap()
            .extend([Ok(diff(HEAD)), Ok(diff(HEAD))]);
        run.send(Command::Open(pr_id(1))).await;
        detail_calls_reach(&state, 1, MIN).await;
        run.send(Command::OpenDiff(pr_id(1))).await;
        diff_calls_reach(&state, 1, MIN).await;
        // The detail read ends while the user's diff still runs.
        let _ = open.send(());
        run.until(|u| matches!(u, Update::Pr(p) if p.summary.details.as_ref().is_some_and(|d| d.size.is_some())))
            .await;
        tokio::time::sleep(SEC).await;
        let _ = answer.send(());
        run.until(|u| got(u).is_some()).await;
        tokio::time::sleep(10 * SEC).await;
        assert_eq!(state.lanes_of("pr_diff"), [User]);
    }

    /// NEX-154, NEX-169: a long section walk and a prefetch take turns in
    /// the background lane. A diff the user asks for waits for none of
    /// them: only its own request.
    #[tokio::test(start_paused = true)]
    async fn a_diff_goes_before_a_long_background_walk() {
        use crate::provider::Lane::{Background, User};
        fresh_clock();
        let dir = Dir::new("lane-diff");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let prs: Vec<PrRecord> = (1..=6).map(pr).collect();
        seed(&cache, prs.clone(), 10 * MIN).await;
        cache
            .record_pr_detail(clock(), with_head(HEAD))
            .await
            .unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(prs);
        state.auto_details.store(true, Ordering::SeqCst);
        state.diffs.lock().unwrap().push_back(Ok(diff(HEAD)));
        // Each request takes 1 s; the search walks 10 pages.
        *state.serial.lock().unwrap() = Some(SEC);
        state.walk_pages.store(10, Ordering::SeqCst);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.send(Command::Prefetch(
            (2..=6).map(|n| PrefetchWant::Id(pr_id(n))).collect(),
        ))
        .await;
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        let asked = clock();
        run.send(Command::OpenDiff(pr_id(1))).await;
        let u = run.until(|u| got(u).is_some()).await;
        let took = clock() - asked;
        assert_eq!(got(&u), Some((HEAD.to_owned(), true)));
        // Its own request (1 s), not the one in flight.
        assert!(took <= 1_100, "the diff came {took} ms after the key");
        assert!(
            !kinds(&run.seen).contains(&"syncing false".to_owned()),
            "the walk still runs"
        );
        run.sync_done().await;
        assert_eq!(state.lanes_of("pr_diff"), [User]);
        assert!(
            state
                .lanes_of("search_prs")
                .iter()
                .all(|l| *l == Background)
        );
        let prefetched = state.lanes_of("pr_detail");
        assert!(!prefetched.is_empty() && prefetched.iter().all(|l| *l == Background));
    }

    /// NEX-154: the open PR's detail is in the user lane when the user
    /// opens the PR or presses `r`, and in the background lane when the
    /// schedule refreshes it.
    #[tokio::test(start_paused = true)]
    async fn the_open_prs_detail_is_a_user_request_on_open_and_r() {
        use crate::provider::Lane::{Background, User};
        fresh_clock();
        let (mut run, state, _dir) = open_session("lane-detail").await;
        state.auto_details.store(true, Ordering::SeqCst);
        run.send(Command::Open(pr_id(1))).await;
        detail_calls_reach(&state, 1, MIN).await;
        assert_eq!(state.lanes_of("pr_detail"), [User]);
        // The scheduled refresh, a minute later.
        detail_calls_reach(&state, 2, 2 * MIN).await;
        assert_eq!(state.lanes_of("pr_detail"), [User, Background]);
        run.send(Command::Refresh).await;
        detail_calls_reach(&state, 3, MIN).await;
        assert_eq!(state.lanes_of("pr_detail"), [User, Background, User]);
        run.until(|u| matches!(u, Update::Pr(_))).await;
    }
}

mod events {
    use super::*;
    use crate::events::{ActivityPage, EventRecord};

    fn ev(id: u64) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 7,
            kind: "push".into(),
            git_ref: "refs/heads/main".into(),
            before_oid: None,
            after_oid: None,
            actor_login: Some("lena".into()),
            actor_db_id: Some(3),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: clock() - 1_000,
        }
    }

    /// NEX-169: a repo's first world sync stores its first page as it
    /// comes and tells the feeds, before its other pages; the whole read is
    /// told before the landed step. Pages take 2 s, the landed step 5 s.
    #[tokio::test(start_paused = true)]
    async fn a_first_world_sync_shows_its_first_page_at_once() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-first-page").await;
        *state.activity_delay.lock().unwrap() = Duration::from_secs(2);
        *state.history_delay.lock().unwrap() = Duration::from_secs(5);
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(3)],
                next: Some("c1".into()),
                etag: Some("E".into()),
            }),
            Ok(ActivityPage::Page {
                events: vec![ev(2), ev(1)],
                next: None,
                etag: None,
            }),
        ]);
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        let start = clock();
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        assert!(clock() - start < 4_000, "told after the first page");
        assert_eq!(read_feed(&mut run).await.total, 1, "the first page");
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        assert!(clock() - start < 6_000, "told before the landed step ended");
        assert_eq!(read_feed(&mut run).await.total, 3, "the whole read");
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        assert_eq!(state.activity_calls.lock().unwrap().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_later_world_sync_shows_new_events_before_its_walk_finishes() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events-later-page").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(1)],
                next: None,
                etag: Some("old".into()),
            }));
        run.world_synced().await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let before = cache.event_state(7).await.unwrap();
        *state.activity_delay.lock().unwrap() = 2 * SEC;
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(3), ev(2)],
                next: Some("c1".into()),
                etag: Some("new".into()),
            }),
            Err(Error::Network {
                host: "github.com".into(),
                message: "timeout on page 2".into(),
            }),
        ]);
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        let started = clock();
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        let feed = read_feed(&mut run).await;
        assert!(
            clock() - started < 4_000,
            "new rows show before page 2 ends"
        );
        assert_eq!(feed.total, 3);
        assert_eq!(
            cache.event_state(7).await.unwrap(),
            before,
            "an unfinished sync keeps its watermark and ETag"
        );
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        let failed = read_feed(&mut run).await;
        assert_eq!(
            (failed.total, failed.failing),
            (3, 1),
            "the failed page keeps known events and shows the failure"
        );
        assert_eq!(failed.synced_at_ms, feed.synced_at_ms, "no false freshness");
    }

    /// NEX-48: after connecting, the session reads the events of my
    /// world's repos (here repo 7, from the section) and stores them; the
    /// next read, minutes later, sends the ETag and a 304 changes nothing.
    #[tokio::test(start_paused = true)]
    async fn my_worlds_events_are_read_and_then_polled_with_the_etag() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events").await;
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(2), ev(1)],
                next: None,
                etag: Some("E".into()),
            }),
            Ok(ActivityPage::NotModified),
        ]);
        run.world_synced().await;
        run.world_synced().await;
        let calls = state.activity_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            [(7, None, None), (7, None, Some("E".into()))],
            "first read, then a poll with the ETag"
        );
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let stored = cache.event_state(7).await.unwrap();
        assert_eq!(stored.newest_key.as_deref(), Some("activity:2"));
        assert_eq!(stored.etag.as_deref(), Some("E"));
    }

    /// Founder report 2026-11-06: one sync reads the PRs of at most
    /// `PUSHES_PER_SYNC` pushes, newest first; the next sync reads the
    /// rest. A push read with no PR is not asked again within the hour,
    /// and once more after it: a PR is often opened after its first push.
    #[tokio::test(start_paused = true)]
    async fn push_pr_reads_are_capped_and_no_pr_is_asked_again_hourly() {
        use crate::events::PUSHES_PER_SYNC;
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-push-cap").await;
        let n = PUSHES_PER_SYNC as u64 + 1;
        let events: Vec<EventRecord> = (1..=n)
            .map(|id| EventRecord {
                git_ref: format!("refs/heads/f{id}"),
                after_oid: Some(format!("{id:040x}")),
                occurred_at_ms: clock() - id as i64 * 1_000,
                ..ev(id)
            })
            .collect();
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events,
                next: None,
                etag: Some("E".into()),
            }),
            Ok(ActivityPage::NotModified),
            Ok(ActivityPage::NotModified),
            Ok(ActivityPage::NotModified),
        ]);
        let key = |id: u64| format!("activity:{id}");
        let calls = || state.push_pr_calls.lock().unwrap().clone();
        feed_after_sync(&mut run).await;
        assert_eq!(
            calls(),
            [(1..n).map(key).collect::<Vec<_>>()],
            "newest first, at most the cap"
        );
        feed_after_sync(&mut run).await;
        assert_eq!(calls()[1], [key(n)], "the rest");
        feed_after_sync(&mut run).await;
        assert_eq!(calls().len(), 2, "no PR: not again within the hour");
        tokio::time::advance(crate::events::NO_PR_AGAIN).await;
        feed_after_sync(&mut run).await;
        assert_eq!(calls()[2], (1..n).map(key).collect::<Vec<_>>());
    }

    /// Review of #430: a read that finds what the last one found tells
    /// no feed. Push 1 is read with no PR; push 2 on its branch finds
    /// PR #9 and so makes push 1 due again; its read again finds no PR.
    /// That sync sends as many `EventsChanged` as a sync that reads
    /// nothing.
    #[tokio::test(start_paused = true)]
    async fn an_unchanged_push_read_tells_no_feed() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-push-unchanged").await;
        let push = |id: u64, after: char| EventRecord {
            git_ref: "refs/heads/f".into(),
            after_oid: Some(after.to_string().repeat(40)),
            occurred_at_ms: clock() - 60_000 + id as i64,
            ..ev(id)
        };
        let page = |id: u64, after: char| {
            Ok(ActivityPage::Page {
                events: vec![push(id, after)],
                next: None,
                etag: Some(format!("E{id}")),
            })
        };
        state.activity.lock().unwrap().extend([
            page(1, '1'),
            page(2, '2'),
            Ok(ActivityPage::NotModified),
            Ok(ActivityPage::NotModified),
        ]);
        state.push_prs.lock().unwrap().extend([
            Ok(vec![crate::events::PushPr {
                event_key: "activity:1".into(),
                pr: None,
            }]),
            Ok(vec![crate::events::PushPr {
                event_key: "activity:2".into(),
                pr: Some(crate::events::PrRead {
                    number: 9,
                    head_oid: "2".repeat(40),
                    size: None,
                }),
            }]),
        ]);
        feed_after_sync(&mut run).await;
        feed_after_sync(&mut run).await;
        let told = |run: &Run| {
            run.seen
                .iter()
                .filter(|u| matches!(u, Update::EventsChanged))
                .count()
        };
        run.seen.clear();
        feed_after_sync(&mut run).await;
        let again = told(&run);
        run.seen.clear();
        feed_after_sync(&mut run).await;
        let nothing = told(&run);
        let keys =
            |ids: &[u64]| -> Vec<String> { ids.iter().map(|i| format!("activity:{i}")).collect() };
        assert_eq!(
            *state.push_pr_calls.lock().unwrap(),
            [keys(&[1]), keys(&[2]), keys(&[1])],
            "push 1 is read again once"
        );
        assert_eq!(again, nothing, "the same answer tells no feed");
    }

    fn all() -> crate::events::Filter {
        crate::events::Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: crate::events::Since::Ago(crate::events::DEFAULT_SINCE),
        }
    }

    /// Wait for the next world sync's `EventsChanged`, then read the feed.
    async fn feed_after_sync(run: &mut Run) -> crate::events::Feed {
        run.send(Command::Active).await;
        run.world_synced().await;
        read_feed(run).await
    }

    /// The feed after the session told it to read again, also for a
    /// world sync another process ran.
    async fn feed_after_tell(run: &mut Run) -> crate::events::Feed {
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        read_feed(run).await
    }

    async fn read_feed(run: &mut Run) -> crate::events::Feed {
        run.send(Command::Activity {
            filter: all(),
            pinned: Some(None),
        })
        .await;
        let Update::Activity(feed) = run.until(|u| matches!(u, Update::Activity(_))).await else {
            unreachable!()
        };
        *feed
    }

    /// NEX-144: every world sync tells the feed to read again, also when
    /// it brings no new rows. A repo that fails, recovers with a 304, then
    /// polls a quiet 304: the feed shows the failure, then none with a
    /// newer sync time, then a newer one again. The rows stay.
    #[tokio::test(start_paused = true)]
    async fn every_world_sync_refreshes_the_feed() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-quiet").await;
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(2), ev(1)],
                next: None,
                etag: Some("E".into()),
            }),
            Err(Error::NotFound {
                what: "repository".into(),
            }),
            Ok(ActivityPage::NotModified),
            Ok(ActivityPage::NotModified),
        ]);
        let first = feed_after_sync(&mut run).await;
        assert_eq!((first.total, first.failing), (2, 0));
        let failed = feed_after_sync(&mut run).await;
        assert_eq!((failed.total, failed.failing), (2, 1), "the 404 shows");
        let back = feed_after_sync(&mut run).await;
        assert_eq!((back.total, back.failing), (2, 0), "the recovery shows");
        assert!(back.synced_at_ms > first.synced_at_ms, "{back:?}");
        let quiet = feed_after_sync(&mut run).await;
        assert_eq!(quiet.total, 2);
        assert!(
            quiet.synced_at_ms > back.synced_at_ms,
            "a 304 moves the age"
        );
    }

    /// NEX-338: a quiet world sync of 12 repos took 30 s and more, so
    /// the stalest repo's read was older than the feeds' STALE limit when
    /// the sync ended. The feed carries when the last good world sync
    /// ended; STALE counts from there. A stopped sync leaves it as it was.
    #[tokio::test(start_paused = true)]
    async fn the_feed_says_when_the_last_world_sync_ended() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-ended").await;
        *state.activity_delay.lock().unwrap() = Duration::from_secs(40);
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(2), ev(1)],
                next: None,
                etag: Some("E".into()),
            }),
            Err(Error::Auth {
                message: "the token was revoked".into(),
                remediation: "Run `gh auth login`.".into(),
            }),
        ]);
        let good = feed_after_sync(&mut run).await;
        let (read, ended) = (good.synced_at_ms.unwrap(), good.sync_ended_ms.unwrap());
        assert!(ended - read >= 40_000, "the end, not the read: {good:?}");
        assert!(ended <= clock());
        let stopped = feed_after_tell(&mut run).await;
        assert!(stopped.problem.is_some_and(|p| p.contains("stopped")));
        assert_eq!(
            stopped.sync_ended_ms,
            Some(ended),
            "a stopped sync keeps it"
        );
    }

    /// NEX-157: a world sync says it runs, so the feeds say "updating"
    /// meanwhile; it says so no longer once it ended.
    #[tokio::test(start_paused = true)]
    async fn a_world_sync_says_it_runs() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-reading").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
    }

    /// NEX-185: on a first run the world sync waited for the section's
    /// whole first sync (or 20 s). A feed read while repos of my world
    /// were never tried starts it at once, here while the section's walk
    /// still runs. A repo that fails stores its failure: later feed reads
    /// start no sync again.
    #[tokio::test(start_paused = true)]
    async fn a_feed_on_a_first_run_syncs_my_world_at_once() {
        fresh_clock();
        let dir = Dir::new("events-feed-first");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        // A first sync of 40 PRs: pages of 10, 25 and 5, 10 s apart.
        *state.fallback.lock().unwrap() = Some((1..=40).map(pr).collect());
        *state.page_gap.lock().unwrap() = Duration::from_secs(10);
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Err(Error::NotFound {
                what: "repository".into(),
            }));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let start = clock();
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Section(v) if v.prs.len() == 10))
            .await;
        assert!(clock() - start < 1_000, "the walk still runs");
        let calls = |state: &State| state.activity_calls.lock().unwrap().len();
        let asked = clock();
        run.send(Command::Activity {
            filter: all(),
            pinned: Some(None),
        })
        .await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        assert!(clock() - asked < 1_000, "the world sync started at once");
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        assert_eq!(calls(&state), 1);
        for _ in 0..3 {
            run.send(Command::Activity {
                filter: all(),
                pinned: Some(None),
            })
            .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        run.drain();
        assert_eq!(calls(&state), 1, "a failed repo is not tried again");
    }

    /// NEX-185 review: feed reads follow every section update and every
    /// sync. A repo that joins while this process holds the world-sync
    /// claim (repo 8, on the second page) must not make them start the
    /// world sync again and again: a feed brings it forward once.
    #[tokio::test(start_paused = true)]
    async fn feed_reads_never_loop_the_world_sync() {
        fresh_clock();
        let dir = Dir::new("events-feed-loop");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let mut prs: Vec<PrRecord> = (1..=10).map(pr).collect();
        prs.push(pr_in(8, 11));
        *state.fallback.lock().unwrap() = Some(prs);
        *state.page_gap.lock().unwrap() = Duration::from_secs(10);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        let read = || Command::Activity {
            filter: all(),
            pinned: Some(None),
        };
        let end = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut told = 0;
        while let Ok(Some(u)) = tokio::time::timeout_at(end, run.updates.recv()).await {
            match u {
                Update::EventsChanged => {
                    told += 1;
                    run.send(read()).await;
                }
                Update::Section(_) => run.send(read()).await,
                _ => {}
            }
            if told > 50 {
                break;
            }
        }
        // A bounded number of scheduled tells; a feedback loop gives over 50.
        assert!(told <= 5, "{told} feed tells in 30 seconds");
        let repos: std::collections::BTreeSet<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0)
            .collect();
        assert!(repos.contains(&8), "repo 8 synced: {repos:?}");
    }

    /// NEX-185 review: another process holds the world-sync claim on a
    /// first run. Feed reads after every section update and every tell
    /// bring the world sync forward once, never in a loop.
    #[tokio::test(start_paused = true)]
    async fn feed_reads_never_loop_on_another_process_claim() {
        fresh_clock();
        let dir = Dir::new("events-feed-other-claim");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        assert!(
            cache
                .claim_events(clock(), clock() + 600_000, false)
                .await
                .unwrap()
        );
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some((1..=10).map(pr).collect());
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        let end = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut told = 0;
        while let Ok(Some(u)) = tokio::time::timeout_at(end, run.updates.recv()).await {
            match u {
                Update::EventsChanged => told += 1,
                Update::Section(_) => {}
                _ => continue,
            }
            run.send(Command::Activity {
                filter: all(),
                pinned: Some(None),
            })
            .await;
            if told > 50 {
                break;
            }
        }
        assert!(told <= 5, "{told} feed tells in 30 seconds");
        assert!(state.activity_calls.lock().unwrap().is_empty());
    }

    /// NEX-185 review: feed reads during a first world sync leave its
    /// history pace alone: older pages follow a minute later, not at the
    /// 5-minute schedule.
    #[tokio::test(start_paused = true)]
    async fn feed_reads_keep_the_history_pace() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-feed-pace").await;
        *state.activity_delay.lock().unwrap() = Duration::from_secs(2);
        // 10 pages to the cap and 20 older ones: 15 days, history left.
        state.activity.lock().unwrap().extend(half_days(7, 1, 31));
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state.activity.lock().unwrap().extend(half_days(7, 31, 32));
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        let read = || Command::Activity {
            filter: all(),
            pinned: Some(None),
        };
        // The TUI's feed reads while the sync runs.
        loop {
            match run.updates.recv().await {
                Some(Update::EventsChanged) => run.send(read()).await,
                Some(Update::Reading(r)) if !r.feeds => break,
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
        let ended = clock();
        run.send(read()).await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        let gap = clock() - ended;
        assert!(gap < 90_000, "the next history read came after {gap} ms");
    }

    /// NEX-169 round review: a first sync stores its first page, then a
    /// later page fails. The next sync is a first sync again: it reads past
    /// the stored page, never takes it as the known part, and never calls
    /// 90 days complete from it.
    #[tokio::test(start_paused = true)]
    async fn a_failed_first_sync_leaves_no_gap_behind_its_first_page() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events-first-failed").await;
        let at = |id: u64, ago: Duration| {
            let mut e = ev(id);
            e.occurred_at_ms = clock() - ms_of(ago);
            e
        };
        let hour = Duration::from_secs(3600);
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![at(3, hour)],
                next: Some("c1".into()),
                etag: Some("E".into()),
            }),
            Err(Error::Internal("page 2 failed".into())),
        ]);
        run.send(Command::Active).await;
        run.world_synced().await;
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![at(4, MIN), at(3, hour)],
                next: Some("c2".into()),
                etag: Some("E".into()),
            }),
            Ok(ActivityPage::Page {
                events: vec![at(2, 2 * hour), at(1, 3 * hour)],
                next: None,
                etag: None,
            }),
        ]);
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let asked: Vec<Option<String>> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.1.clone())
            .collect();
        assert_eq!(asked, [None, Some("c1".into()), None, Some("c2".into())]);
        assert_eq!(read_feed(&mut run).await.total, 4, "no gap");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state7 = cache.event_state(7).await.unwrap();
        assert!(state7.last_success_ms.is_some());
    }

    /// #691: a later sync stores its first page early too, and then its
    /// second page fails. The page stored early is no known part: the
    /// next sync reads down to the newest event of the last whole walk,
    /// so the events behind that page are not lost.
    #[tokio::test(start_paused = true)]
    async fn a_failed_later_sync_leaves_no_gap_behind_its_first_page() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events-later-failed").await;
        let at = |id: u64, ago: Duration| {
            let mut e = ev(id);
            e.occurred_at_ms = clock() - ms_of(ago);
            e
        };
        let hour = Duration::from_secs(3600);
        // Sync 1: whole, one old event.
        state
            .activity
            .lock()
            .unwrap()
            .extend([Ok(ActivityPage::Page {
                events: vec![at(1, 9 * hour)],
                next: None,
                etag: Some("E1".into()),
            })]);
        run.send(Command::Active).await;
        run.world_synced().await;
        // Sync 2: page 1 is stored early, page 2 fails.
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![at(4, hour), at(3, 2 * hour)],
                next: Some("c1".into()),
                etag: Some("E2".into()),
            }),
            Err(Error::Internal("page 2 failed".into())),
        ]);
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let known = cache.event_state(7).await.unwrap();
        assert_eq!(known.newest_key.as_deref(), Some("activity:1"));
        assert_eq!(known.newest_at_ms, Some(clock() - ms_of(9 * hour)));
        // Sync 3: the host has event 2 behind the page stored early.
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![at(5, MIN), at(4, hour), at(3, 2 * hour)],
                next: Some("c2".into()),
                etag: Some("E3".into()),
            }),
            Ok(ActivityPage::Page {
                events: vec![at(2, 3 * hour), at(1, 9 * hour)],
                next: None,
                etag: None,
            }),
        ]);
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let asked: Vec<Option<String>> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.1.clone())
            .collect();
        assert_eq!(
            asked,
            [None, None, Some("c1".into()), None, Some("c2".into())]
        );
        assert_eq!(read_feed(&mut run).await.total, 5, "no gap behind page 1");
        let whole = cache.event_state(7).await.unwrap();
        assert_eq!(whole.newest_key.as_deref(), Some("activity:5"));
    }

    /// Act as the TUI with the feed open, for `until` of paused time:
    /// answer every `EventsChanged` with a feed read, press no key.
    async fn answer_feeds(run: &mut Run, until: Duration) {
        let end = tokio::time::Instant::now() + until;
        while let Ok(Some(u)) = tokio::time::timeout_at(end, run.updates.recv()).await {
            if matches!(u, Update::EventsChanged) {
                run.send(Command::Activity {
                    filter: all(),
                    pinned: Some(None),
                })
                .await;
            }
        }
    }

    /// NEX-144 review: the TUI answers every `EventsChanged` with a feed
    /// read. That read is no sign of the user, so a feed left open on a
    /// quiet world still lets an unfocused session stop polling.
    #[tokio::test(start_paused = true)]
    async fn an_unfocused_feed_does_not_keep_the_session_awake() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-idle").await;
        run.send(Command::Focus(false)).await;
        let calls = |state: &State| state.activity_calls.lock().unwrap().len();
        answer_feeds(&mut run, Duration::from_secs(3600)).await;
        let after_an_hour = calls(&state);
        answer_feeds(&mut run, Duration::from_secs(2 * 3600)).await;
        assert_eq!(calls(&state), after_an_hour, "polling stopped");
    }

    #[tokio::test(start_paused = true)]
    async fn a_focused_feed_keeps_checking_without_keys() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-watch").await;
        run.send(Command::Focus(true)).await;
        answer_feeds(&mut run, 40 * MIN).await;
        assert!(
            state.activity_calls.lock().unwrap().len() >= 159,
            "watching keeps the 15-second poll beyond the old idle stop"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn focus_changes_keep_the_event_interval_and_rate_limit() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-focus-holds").await;
        run.world_synced().await;
        let calls = || state.activity_calls.lock().unwrap().len();
        let first = calls();
        for _ in 0..10 {
            run.send(Command::Focus(false)).await;
            run.send(Command::Focus(true)).await;
        }
        answer_feeds(&mut run, 4 * SEC).await;
        assert_eq!(calls(), first, "focus changes do not force a fresh poll");
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 3600,
            }));
        let waiting = clock();
        run.world_synced().await;
        assert!(
            clock() - waiting <= 15_000,
            "focus return keeps the cadence"
        );
        let limited = calls();
        run.send(Command::Focus(false)).await;
        answer_feeds(&mut run, 2 * MIN).await;
        run.send(Command::Focus(true)).await;
        answer_feeds(&mut run, MIN).await;
        assert_eq!(calls(), limited, "returning keeps the host's wait");
    }

    #[tokio::test(start_paused = true)]
    async fn returning_to_the_terminal_refreshes_old_events_at_once() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-return").await;
        run.send(Command::Focus(false)).await;
        run.world_synced().await;
        answer_feeds(&mut run, 2 * MIN).await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(1)],
                next: None,
                etag: Some("new".into()),
            }));
        let returned = clock();
        run.send(Command::Focus(true)).await;
        run.world_synced().await;
        assert!(clock() - returned < 1_000, "old events sync on return");
        assert_eq!(read_feed(&mut run).await.total, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_activity_feed_gets_new_events_within_fifteen_seconds() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-fifteen-seconds").await;
        run.world_synced().await;
        let first = clock();
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(1)],
                next: None,
                etag: Some("new".into()),
            }));
        // No key or manual sync: only the view's response to worker updates.
        loop {
            let u = run
                .until(|u| matches!(u, Update::EventsChanged | Update::Activity(_)))
                .await;
            match u {
                Update::EventsChanged => {
                    run.send(Command::Activity {
                        filter: all(),
                        pinned: Some(None),
                    })
                    .await
                }
                Update::Activity(feed) if feed.total == 1 => break,
                _ => {}
            }
        }
        assert!(
            clock() - first <= 15_000,
            "new events arrived after {} ms",
            clock() - first
        );
    }

    /// NEX-172: `r` in a feed reads the host now, also within 5 minutes
    /// of the last world sync, when this process's own claim still holds.
    /// A rate limit still holds it: `r` then asks for nothing.
    #[tokio::test(start_paused = true)]
    async fn r_in_a_feed_syncs_my_world_now_but_never_past_a_rate_limit() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-r").await;
        let calls = |state: &State| state.activity_calls.lock().unwrap().len();
        let page = || {
            Ok(ActivityPage::Page {
                events: vec![ev(1)],
                next: None,
                etag: Some("E".into()),
            })
        };
        state.activity.lock().unwrap().push_back(page());
        run.send(Command::Active).await;
        run.world_synced().await;
        let first = calls(&state);
        assert!(first > 0, "the first world sync read the host");

        state.activity.lock().unwrap().push_back(page());
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let after_r = calls(&state);
        assert!(after_r > first, "r read the host: {after_r} calls");

        state
            .activity
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 3_600,
            }));
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let limited = calls(&state);
        run.send(Command::SyncEvents).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        run.drain();
        assert_eq!(calls(&state), limited, "the rate limit holds");
    }

    /// NEX-183: a rate limit stored by another process holds `r` in a
    /// feed, before any request. A's world sync meets the limit and
    /// stores it; B then asks the host for nothing. A section's limit
    /// holds the world sync too: its landed step reads the same GraphQL
    /// bucket.
    #[tokio::test(start_paused = true)]
    async fn a_stored_rate_limit_holds_r_in_a_feed() {
        fresh_clock();
        let (mut a, a_state, dir) = open_session("events-held").await;
        a_state
            .activity
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 600,
            }));
        a.send(Command::Active).await;
        a.until(|u| matches!(u, Update::EventsChanged)).await;
        assert_eq!(a_state.activity_calls.lock().unwrap().len(), 1);

        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let b_state = Arc::new(State::default());
        *b_state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&b_state, &cache, "me@github.com")]);
        let mut b = Run::start(Some((cache, "me@github.com".into())), connect);
        b.send(Command::Active).await;
        // `r` before the connect asks for nothing anyway: press it after.
        b.until(|u| matches!(u, Update::Reading(r) if r.connecting))
            .await;
        b.until(|u| matches!(u, Update::Reading(r) if !r.connecting))
            .await;
        b.send(Command::SyncEvents).await;
        b.until(|u| matches!(u, Update::EventsChanged)).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        b.drain();
        assert!(
            b_state.activity_calls.lock().unwrap().is_empty(),
            "A's stored limit holds B"
        );
        // It binds the account: the sections and a resync wait too.
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let held = cache
            .schedule_state(Section::review_queue().key)
            .await
            .unwrap();
        assert!(held.next_allowed_at_ms.is_some_and(|t| t > clock()));
        b.send(Command::Resync(None)).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        b.drain();
        assert!(b_state.activity_calls.lock().unwrap().is_empty());

        // A section's limit, with no world-sync limit stored. Mark the repo's
        // event state fresh before starting the session, so its automatic
        // first-run follow-up cannot race the limit written below. The manual
        // world sync then proves that the stored section limit holds it.
        let dir = Dir::new("events-held-section");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 7,
                    events: Vec::new(),
                    etag: Some("E".into()),
                    complete_since_ms: Some(clock() - crate::events::RETENTION.as_millis() as i64),
                    not_modified: false,
                    older_cursor: Some(None),
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.sync_done().await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .hold_sections(Section::review_queue().key, clock() + 600_000)
            .await
            .unwrap();
        run.send(Command::Active).await;
        run.send(Command::SyncEvents).await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        run.drain();
        assert!(
            state.activity_calls.lock().unwrap().is_empty(),
            "a section's limit holds the world sync"
        );
    }

    /// NEX-183: `r` in a feed syncs at most once per `MANUAL_GAP`, as
    /// `r` in a section does. A second press within it waits.
    #[tokio::test(start_paused = true)]
    async fn r_in_a_feed_syncs_at_most_once_per_gap() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-gap").await;
        let calls = |state: &State| state.activity_calls.lock().unwrap().len();
        for _ in 0..3 {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
        }
        run.send(Command::Active).await;
        run.world_synced().await;
        run.send(Command::SyncEvents).await;
        run.world_synced().await;
        let after_r = calls(&state);
        let pressed = clock();
        run.send(Command::SyncEvents).await;
        tokio::time::sleep(schedule::MANUAL_GAP - Duration::from_secs(1)).await;
        run.drain();
        assert_eq!(calls(&state), after_r, "the second r waits for the gap");
        run.world_synced().await;
        assert!(calls(&state) > after_r, "then it syncs");
        assert!(clock() - pressed < ms_of(schedule::MANUAL_GAP) + 1_000);
    }

    /// NEX-144: two ngt on one cache. A holds the world sync and stores
    /// the events; B loses the claim, but its feed still reads again on
    /// its tick and shows A's rows. B asks the host for nothing.
    #[tokio::test(start_paused = true)]
    async fn a_feed_shows_what_another_process_synced() {
        fresh_clock();
        let (mut a, a_state, dir) = open_session("events-two").await;
        a_state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(2), ev(1)],
                next: None,
                etag: Some("E".into()),
            }));
        a.send(Command::Active).await;
        a.until(|u| matches!(u, Update::EventsChanged)).await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let b_state = Arc::new(State::default());
        *b_state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&b_state, &cache, "me@github.com")]);
        // B may not sync its section at all: A just did, and the
        // schedule is shared. Wait only for the feed.
        let mut b = Run::start(Some((cache, "me@github.com".into())), connect);
        let feed = feed_after_tell(&mut b).await;
        assert_eq!(feed.total, 2, "A's rows");
        assert!(b_state.activity_calls.lock().unwrap().is_empty());
    }

    /// NEX-52: a stopped event sync reaches the feed, so the view can say
    /// why it is stale; open views are told to read again.
    #[tokio::test(start_paused = true)]
    async fn a_stopped_event_sync_is_shown_in_the_feed() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-stopped").await;
        state.activity.lock().unwrap().push_back(Err(Error::Auth {
            message: "the token was revoked".into(),
            remediation: "Run `gh auth login`.".into(),
        }));
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.send(Command::Activity {
            filter: crate::events::Filter {
                limit: crate::events::FEED_LIMIT,
                repo: None,
                actor: None,
                kinds: vec![],
                since: crate::events::Since::Ago(crate::events::DEFAULT_SINCE),
            },
            pinned: Some(None),
        })
        .await;
        let Update::Activity(feed) = run.until(|u| matches!(u, Update::Activity(_))).await else {
            unreachable!()
        };
        let problem = feed.problem.expect("the feed says why it is stale");
        assert!(problem.contains("stopped"), "{problem}");
    }

    /// NEX-353: a stopped world sync stays on the feed only until a
    /// repo's events are read after it. The next world sync stores repo
    /// by repo for minutes on a first run, or another process reads them:
    /// the feed then shows fresh rows, and "the last event sync stopped"
    /// is no longer true.
    #[tokio::test(start_paused = true)]
    async fn a_later_good_read_ends_a_stopped_event_sync() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events-stopped-ended").await;
        state.activity.lock().unwrap().push_back(Err(Error::Auth {
            message: "the token was revoked".into(),
            remediation: "Run `gh auth login`.".into(),
        }));
        let feed = feed_after_tell(&mut run).await;
        assert!(feed.problem.is_some_and(|p| p.contains("stopped")));
        // Another process reads repo 7's events after the stop.
        tokio::time::sleep(Duration::from_millis(10)).await;
        let other = Cache::open(&dir.0, &owner()).unwrap();
        other
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 7,
                    events: vec![ev(1)],
                    etag: Some("E".into()),
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        let feed = read_feed(&mut run).await;
        assert_eq!(feed.total, 1, "the other process's row");
        assert_eq!(feed.problem, None);
    }

    /// NEX-92: a resync that cannot run says why in the feeds, and open
    /// views are told to read again.
    #[tokio::test(start_paused = true)]
    async fn a_failed_resync_is_shown_in_the_feed() {
        fresh_clock();
        let (mut run, _state, _dir) = open_session("resync-failed").await;
        run.send(Command::Resync(Some("org/nope".into()))).await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.send(Command::Activity {
            filter: crate::events::Filter {
                limit: crate::events::FEED_LIMIT,
                repo: None,
                actor: None,
                kinds: vec![],
                since: crate::events::Since::Ago(crate::events::DEFAULT_SINCE),
            },
            pinned: Some(None),
        })
        .await;
        let Update::Activity(feed) = run.until(|u| matches!(u, Update::Activity(_))).await else {
            unreachable!()
        };
        let problem = feed.problem.expect("the feed says the resync stopped");
        assert!(problem.contains("the resync stopped"), "{problem}");
        assert!(problem.contains("org/nope"), "{problem}");
    }

    /// NEX-52: a config repo that cannot be looked up is reported by name,
    /// not only logged; the other repos go on.
    #[tokio::test(start_paused = true)]
    async fn a_config_repo_that_cannot_be_found_is_reported() {
        fresh_clock();
        let dir = Dir::new("events-unknown-repo");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        let state = Arc::new(State::default());
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        let w = crate::events::sync_world(
            &Fake(state.clone()),
            &cache,
            &["org/unknown".to_owned()],
            clock,
        )
        .await
        .unwrap();
        let names: Vec<&str> = w.unknown_config.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["org/unknown"]);
        assert_eq!(w.repos, 1, "repo 7 still synced");
    }

    /// NEX-312: the config repos GitHub did not find are stored with the
    /// time ngt looked, so a later run without a sync still knows. A
    /// later find removes the row, and so does the name leaving the
    /// config.
    #[tokio::test(start_paused = true)]
    async fn a_config_repo_github_did_not_find_is_stored_until_found() {
        fresh_clock();
        let dir = Dir::new("events-not-found-stored");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        let state = Arc::new(State::default());
        let sync = |config: &[&str]| {
            for _ in 0..4 {
                state
                    .activity
                    .lock()
                    .unwrap()
                    .push_back(Ok(ActivityPage::NotModified));
            }
            let config: Vec<String> = config.iter().map(|c| (*c).to_owned()).collect();
            let fake = Fake(state.clone());
            let cache = &cache;
            async move {
                crate::events::sync_world(&fake, cache, &config, clock)
                    .await
                    .unwrap();
            }
        };
        let first = clock();
        sync(&["org/unknown", "Org/Other"]).await;
        assert_eq!(
            cache.config_not_found().await.unwrap(),
            [
                ("Org/Other".to_owned(), first),
                ("org/unknown".to_owned(), first)
            ]
        );
        // GitHub finds org/unknown now (here: another read stored it).
        tokio::time::advance(std::time::Duration::from_secs(60)).await;
        cache
            .record_repo(
                RepoRecord {
                    db_id: 8,
                    node_id: "R_8".into(),
                    full_name: "org/unknown".into(),
                    is_private: false,
                },
                clock(),
            )
            .await
            .unwrap();
        let second = clock();
        sync(&["org/unknown", "org/other"]).await;
        assert_eq!(
            cache.config_not_found().await.unwrap(),
            [("org/other".to_owned(), second)]
        );
        // org/other leaves the config.
        sync(&["org/unknown"]).await;
        assert_eq!(cache.config_not_found().await.unwrap(), []);
    }

    /// NEX-312: a lookup that fails another way (here the network) says
    /// nothing of the name: it adds no row, and a stored row stays.
    #[tokio::test(start_paused = true)]
    async fn a_failed_config_repo_lookup_keeps_what_is_stored() {
        fresh_clock();
        let dir = Dir::new("events-not-found-network");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        let at = clock() - 60_000;
        let config = vec!["down/stored".to_owned(), "down/new".to_owned()];
        cache
            .record_config_lookups(config.clone(), vec![], vec![("down/stored".into(), at)])
            .await
            .unwrap();
        let state = Arc::new(State::default());
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &config, clock)
            .await
            .unwrap();
        assert_eq!(w.unknown_config.len(), 2, "both reported for this run");
        assert_eq!(
            cache.config_not_found().await.unwrap(),
            [("down/stored".to_owned(), at)]
        );
    }

    /// The repos one `sync_world` run read, in ID order.
    async fn synced(state: &Arc<State>, cache: &Cache, config: &[String]) -> Vec<u64> {
        state.activity_calls.lock().unwrap().clear();
        crate::events::sync_world(&Fake(state.clone()), cache, config, clock)
            .await
            .unwrap();
        let mut ids: Vec<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// One page of `repo`'s activity with a push to main, event `id`,
    /// `age` ago: a landing to map.
    fn page_of(repo: u64, id: u64, age: Duration, next: Option<&str>) -> Result<ActivityPage> {
        Ok(ActivityPage::Page {
            events: vec![EventRecord {
                repo_db_id: repo,
                occurred_at_ms: clock() - ms_of(age),
                ..ev(id)
            }],
            next: next.map(Into::into),
            etag: Some(format!("E{repo}")),
        })
    }

    fn answer(state: &State, repo: u64, pages: Vec<Result<ActivityPage>>) {
        state
            .activity_of
            .lock()
            .unwrap()
            .entry(repo)
            .or_default()
            .extend(pages);
    }

    /// NEX-337: the newest page of every repo goes first, then the rest
    /// of each repo's new pages and its landings. A repo never read goes
    /// before the repos read before; repo 8's second page waits for the
    /// newest pages of 9 and 7.
    #[tokio::test(start_paused = true)]
    async fn every_repos_newest_page_goes_first_and_a_new_repo_before_the_others() {
        fresh_clock();
        let dir = Dir::new("events-newest-first");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        let state = Arc::new(State::default());
        answer(&state, 7, vec![page_of(7, 71, MIN, None)]);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        seed(&cache, vec![pr(1), pr_in(8, 2), pr_in(9, 3)], MIN).await;
        answer(&state, 7, vec![Ok(ActivityPage::NotModified)]);
        answer(
            &state,
            8,
            vec![
                page_of(8, 81, MIN, Some("c2")),
                page_of(8, 82, 2 * MIN, None),
            ],
        );
        answer(&state, 9, vec![page_of(9, 91, MIN, None)]);
        state.world_log.lock().unwrap().clear();
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(w.new_events, 3, "{w:?}");
        assert_eq!(
            *state.world_log.lock().unwrap(),
            [
                "events 8",
                "events 9",
                "events 7",
                "events 8 c2",
                "landed R_8",
                "landed R_9",
                "landed R_7"
            ]
        );
        // Each repo's events are whole: the paused walk read on.
        let all = crate::events::Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: crate::events::Since::Ago(crate::events::RETENTION),
        };
        let window = crate::cache::Window {
            since_ms: Some(clock() - ms_of(crate::events::RETENTION)),
            after: None,
            marks: Default::default(),
            now_ms: clock(),
        };
        let feed = cache.event_feed(all, window, vec![7, 8, 9]).await.unwrap();
        assert_eq!((feed.total, feed.unsynced, feed.failing), (4, 0, 0));
    }

    /// NEX-337: the repo the feed on screen asks for goes first, with all
    /// its reads, also when the feed opens while the sync runs: here after
    /// repo 7's newest page.
    #[tokio::test(start_paused = true)]
    async fn the_repo_the_feed_asks_for_goes_first_with_its_landings() {
        fresh_clock();
        let dir = Dir::new("events-focus-first");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1), pr_in(8, 2), pr_in(9, 3)], MIN).await;
        let state = Arc::new(State::default());
        for repo in [7, 8, 9] {
            answer(
                &state,
                repo,
                vec![
                    page_of(repo, repo * 10 + 1, MIN, Some("c2")),
                    page_of(repo, repo * 10 + 2, 2 * MIN, None),
                ],
            );
        }
        let calls = state.clone();
        let focus = move || {
            (!calls.activity_calls.lock().unwrap().is_empty()).then(|| "org/repo9".to_owned())
        };
        crate::events::sync_world_with(&Fake(state.clone()), &cache, &[], clock, &|| {}, &focus)
            .await
            .unwrap();
        assert_eq!(
            *state.world_log.lock().unwrap(),
            [
                "events 7",
                "events 9",
                "events 9 c2",
                "landed R_9",
                "events 8",
                "events 7 c2",
                "landed R_7",
                "events 8 c2",
                "landed R_8"
            ]
        );
    }

    /// NEX-337: the TUI tells the session which feed is on screen; the
    /// world sync reads its repo first.
    #[tokio::test(start_paused = true)]
    async fn the_feed_on_screen_puts_its_repo_first() {
        fresh_clock();
        let (mut run, state, _dir) = open_two("events-feed-on-screen").await;
        answer(&state, 7, vec![page_of(7, 71, MIN, None)]);
        answer(&state, 8, vec![page_of(8, 81, MIN, None)]);
        run.send(Command::FeedOnScreen(Some(crate::events::OnScreen {
            repo: Some("org/repo8".into()),
        })))
        .await;
        run.send(Command::Active).await;
        run.world_synced().await;
        let repos: Vec<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(repos, [8, 7]);
    }

    /// NEX-337: a repo just added to `[changes] repos` is in my world only
    /// after the world sync looks it up. A feed on screen brings that
    /// sync forward, as for a repo of my world never read (NEX-185).
    #[tokio::test(start_paused = true)]
    async fn a_new_config_repo_brings_the_world_sync_forward() {
        fresh_clock();
        let dir = Dir::new("events-new-config-repo");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        // Repo 7 was read before: only the config repo is new.
        answer(&state, 7, vec![page_of(7, 71, MIN, None)]);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        answer(&state, 7, vec![Ok(ActivityPage::NotModified)]);
        answer(&state, 9, vec![page_of(9, 91, MIN, None)]);
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        REPOS.with(|r| *r.borrow_mut() = vec!["found/9".into()]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        REPOS.with(|r| r.borrow_mut().clear());
        run.sync_done().await;
        let opened = clock();
        let feed = read_feed(&mut run).await;
        assert_eq!(feed.total, 1, "repo 7's event");
        run.world_synced().await;
        assert!(
            clock() - opened < ms_of(Duration::from_secs(5)),
            "the sync came {} ms after the feed opened",
            clock() - opened
        );
        let feed = read_feed(&mut run).await;
        assert_eq!(feed.total, 2, "repo 9's event too");
    }

    /// NEX-337: a feed of one repo that covers none says why: ngt does
    /// not read it, it waits in `[changes] repos` for the world sync, or
    /// GitHub did not find it. A repo the feed covers says nothing.
    #[tokio::test(start_paused = true)]
    async fn a_feed_of_a_repo_not_read_says_why() {
        fresh_clock();
        let dir = Dir::new("events-asked");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        // Hold the world sync, as another process would, until the checks
        // of "before" are done (NEX-395): the paused clock jumps ahead
        // while a cache read runs on the blocking pool, and the sync due
        // 20 s after the connect read repo 9 early on CI. Under
        // `CLOCK_STEP_MS`: a claim further ahead counts as a clock step
        // and is taken over.
        let held = clock() + ms_of(Duration::from_secs(14 * 60));
        assert!(cache.claim_events(clock(), held, false).await.unwrap());
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        REPOS.with(|r| *r.borrow_mut() = vec!["found/9".into(), "Org/Gone".into()]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        REPOS.with(|r| r.borrow_mut().clear());
        run.sync_done().await;
        let asked = async |run: &mut Run, repo: &str| {
            let landed = crate::landed::Filter {
                repo: Some(repo.into()),
                ..Default::default()
            };
            run.send(Command::Landed {
                filter: landed,
                pinned: None,
            })
            .await;
            let Update::Landed(l) = run.until(|u| matches!(u, Update::Landed(_))).await else {
                unreachable!()
            };
            let filter = crate::events::Filter {
                repo: Some(repo.into()),
                ..all()
            };
            run.send(Command::Activity {
                filter,
                pinned: Some(None),
            })
            .await;
            let Update::Activity(a) = run.until(|u| matches!(u, Update::Activity(_))).await else {
                unreachable!()
            };
            assert_eq!(a.asked, l.asked, "{repo}: both feeds say the same");
            a.asked
        };
        use crate::events::RepoAsked;
        assert_eq!(
            asked(&mut run, "org/app").await,
            RepoAsked::Read,
            "in a section"
        );
        assert_eq!(asked(&mut run, "astral-sh/uv").await, RepoAsked::NotRead);
        assert_eq!(asked(&mut run, "Found/9").await, RepoAsked::Queued);
        assert_eq!(asked(&mut run, "org/gone").await, RepoAsked::Queued);
        // The world sync looks the config repos up: repo 9 is read, and
        // GitHub does not find org/gone.
        answer(&state, 7, vec![page_of(7, 71, MIN, None)]);
        answer(&state, 9, vec![page_of(9, 91, MIN, None)]);
        cache.release_events(held).await.unwrap();
        run.send(Command::Active).await;
        run.world_synced().await;
        assert_eq!(asked(&mut run, "found/9").await, RepoAsked::Read);
        assert_eq!(asked(&mut run, "org/gone").await, RepoAsked::NotFound);
        assert_eq!(asked(&mut run, "astral-sh/uv").await, RepoAsked::NotRead);
    }

    /// NEX-106: a repo stays in my world for 14 days after its last PR
    /// leaves my sections, then leaves. Its own syncs do not renew the
    /// stay; a PR back in a section and a config repo do.
    #[tokio::test(start_paused = true)]
    async fn a_repo_leaves_the_world_when_its_stay_ends() {
        fresh_clock();
        let dir = Dir::new("events-stay");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let config = ["org/config".to_owned()];
        cache
            .record_repo(
                RepoRecord {
                    db_id: 8,
                    node_id: "R_8".into(),
                    full_name: "org/config".into(),
                    is_private: false,
                },
                clock(),
            )
            .await
            .unwrap();
        let state = Arc::new(State::default());
        let day = Duration::from_secs(24 * 3600);
        for round in ["first", "back in a section"] {
            seed(&cache, vec![pr(1)], MIN).await;
            assert_eq!(synced(&state, &cache, &config).await, [7, 8], "{round}");
            // The PR leaves the section.
            seed(&cache, vec![], Duration::ZERO).await;
            for d in 1..=14 {
                tokio::time::advance(day).await;
                let ids = synced(&state, &cache, &config).await;
                assert_eq!(ids, [7, 8], "{round}, day {d}: still in the world");
            }
            tokio::time::advance(day).await;
            let ids = synced(&state, &cache, &config).await;
            assert_eq!(ids, [8], "{round}, day 15: gone, the config repo stays");
            // The feeds read the stored world: the same repos.
            let since = clock() - ms_of(crate::events::STAY);
            assert_eq!(cache.world_repos(since).await.unwrap(), [8], "{round}");
        }
    }

    /// A rate limit stops the run: every next request would fail too. A
    /// config repo that cannot be found is skipped, not fatal.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_stops_the_run_and_a_missing_config_repo_does_not() {
        fresh_clock();
        let dir = Dir::new("events-stop");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut other = pr(2);
        other.repo.db_id = 8;
        other.repo.node_id = "R_8".into();
        other.repo.full_name = "org/other".into();
        seed(&cache, vec![pr(1), other], MIN).await;
        let state = Arc::new(State::default());
        state
            .activity
            .lock()
            .unwrap()
            .extend([rate_limited(30).map(|_| ActivityPage::NotModified)]);
        let err = crate::events::sync_world(
            &Fake(state.clone()),
            &cache,
            &["org/unknown".to_owned()],
            clock,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited);
        assert_eq!(
            state.activity_calls.lock().unwrap().len(),
            1,
            "stopped after the first repo"
        );
        assert!(
            cache
                .event_state(7)
                .await
                .unwrap()
                .last_success_ms
                .is_none()
        );
    }

    const DAY: i64 = 24 * 3600 * 1000;

    /// A branch event of `repo`, `age` old: no landing, so landed reads
    /// nothing for it.
    fn branch_event(repo: u64, id: u64, age: i64) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: repo,
            kind: "branch_creation".into(),
            git_ref: format!("refs/heads/topic-{id}"),
            before_oid: None,
            after_oid: None,
            actor_login: Some("lena".into()),
            actor_db_id: Some(3),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: clock() - age,
        }
    }

    /// Pages `from..to` of `repo`'s activity, one event each, half a day
    /// apart; page `n` points on to cursor `c<n+1>`.
    fn half_days(repo: u64, from: u64, to: u64) -> Vec<Result<ActivityPage>> {
        (from..to)
            .map(|p| {
                Ok(ActivityPage::Page {
                    events: vec![branch_event(repo, repo * 1000 + p, p as i64 * DAY / 2)],
                    next: Some(format!("c{}", p + 1)),
                    etag: Some("E".into()),
                })
            })
            .collect()
    }

    /// A PR of repo `repo`.
    fn pr_in(repo: u64, number: u64) -> PrRecord {
        let mut p = pr(number);
        p.repo.db_id = repo;
        p.repo.node_id = format!("R_{repo}");
        p.repo.full_name = format!("org/repo{repo}");
        p
    }

    /// NEX-162: a repo that joins my world (here through the section) is
    /// read at once, before the next scheduled world sync.
    #[tokio::test(start_paused = true)]
    async fn a_repo_that_joins_my_world_syncs_at_once() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("events-join").await;
        state.activity.lock().unwrap().extend([
            Ok(ActivityPage::Page {
                events: vec![ev(1)],
                next: None,
                etag: Some("E".into()),
            }),
            // Repo 8, never read, goes first (NEX-337).
            Ok(ActivityPage::Page {
                events: vec![branch_event(8, 81, MIN.as_millis() as i64)],
                next: None,
                etag: Some("E8".into()),
            }),
            Ok(ActivityPage::NotModified),
        ]);
        run.send(Command::Active).await;
        run.world_synced().await;
        assert_eq!(state.activity_calls.lock().unwrap().len(), 1);
        // A section sync brings repo 8 before the next world poll. Keep
        // the fake's per-call answers clear of an unrelated timed poll.
        run.send(Command::Focus(false)).await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr_in(8, 2)]);
        run.send(Command::Refresh).await;
        loop {
            run.send(Command::Active).await;
            run.sync_done().await;
            if last_section(&run.seen).prs.len() == 2 {
                break;
            }
        }
        let joined = clock();
        run.world_synced().await;
        let repos: Vec<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(repos, [7, 8, 7]);
        assert!(
            clock() - joined < ms_of(MIN),
            "read {} ms after it joined",
            clock() - joined
        );
    }

    /// The landed feed over the whole reach, as the TUI asks for it.
    async fn landed_reach(run: &mut Run) -> crate::landed::Feed {
        run.send(Command::Landed {
            filter: crate::landed::Filter {
                limit: crate::landed::FEED_LIMIT,
                repo: None,
                since: crate::events::Since::Ago(crate::landed::REACH),
            },
            pinned: None,
        })
        .await;
        let Update::Landed(feed) = run.until(|u| matches!(u, Update::Landed(_))).await else {
            unreachable!()
        };
        *feed
    }

    /// NEX-162: a busy repo whose first sync stops at the page cap reads
    /// its older pages in the next syncs, a minute apart, until 30 days
    /// are complete. Until then the feeds say how far it is, and never
    /// that the history is complete.
    #[tokio::test(start_paused = true)]
    async fn a_capped_repo_fills_its_history_over_later_syncs() {
        fresh_clock();
        let (mut run, state, dir) = open_session("events-history").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let reach = |at: i64| at - ms_of(crate::events::HISTORY);
        // Run 1: 10 pages to the cap (5 days), then 20 older ones (15
        // days). Run 2: a 304, then 20 more (25 days). Run 3: a 304, then
        // pages 51 to 61, where day 30 is passed.
        {
            let mut queue = state.activity.lock().unwrap();
            queue.extend(half_days(7, 1, 31));
            queue.push_back(Ok(ActivityPage::NotModified));
            queue.extend(half_days(7, 31, 51));
            queue.push_back(Ok(ActivityPage::NotModified));
            queue.extend(half_days(7, 51, 62));
        }
        let mut ends = Vec::new();
        for want in [Some("c31"), Some("c51"), None] {
            // Each run stores its older pages in one write, at its end.
            let stored = loop {
                run.send(Command::Active).await;
                run.until(|u| matches!(u, Update::EventsChanged)).await;
                let stored = cache.event_state(7).await.unwrap();
                let done = stored
                    .complete_since_ms
                    .is_some_and(|c| c <= reach(clock()));
                if stored.older_cursor.as_deref() == want && (want.is_some() || done) {
                    break stored;
                }
                assert!(!done, "complete before the reach was read: {stored:?}");
            };
            ends.push(clock());
            let feed = landed_reach(&mut run).await;
            if want.is_some() {
                assert!(
                    stored.complete_since_ms.unwrap() > reach(clock()),
                    "not complete at {want:?}"
                );
                assert_eq!(feed.history.done, 0, "{want:?}: {:?}", feed.history);
                let (name, from) = feed.history.behind.clone().expect("named");
                assert_eq!(name, "org/app");
                assert_eq!(from, stored.complete_since_ms);
                assert!(feed.history.reading);
            } else {
                assert_eq!((feed.history.done, feed.history.repos), (1, 1));
                assert_eq!(feed.history.behind, None);
            }
        }
        // Older pages start from the stored cursor, and go out with no
        // ETag.
        let asked = state.activity_calls.lock().unwrap().clone();
        assert_eq!(asked[10], (7, Some("c11".into()), None));
        assert_eq!(asked[31], (7, Some("c31".into()), None));
        for pair in ends.windows(2) {
            assert!(
                pair[1] - pair[0] < 2 * ms_of(MIN),
                "the next read came {} ms later",
                pair[1] - pair[0]
            );
        }
    }

    /// A session whose world is repos 7 and 8.
    async fn open_two(name: &str) -> (Run, Arc<State>, Dir) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let prs = vec![pr(1), pr_in(8, 2)];
        seed(&cache, prs.clone(), 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(prs);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.sync_done().await;
        (run, state, dir)
    }

    /// The first world sync of repos 7 and 8: each reads 10 pages to the
    /// cap, the first with a push to a branch (`activity:71`, `:81`), then
    /// its last, older page.
    fn two_repos_with_pushes(state: &State) {
        let mut queues = state.activity_of.lock().unwrap();
        for repo in [7, 8] {
            let mut pages = half_days(repo, 1, 11);
            if let Some(Ok(ActivityPage::Page { events, .. })) = pages.first_mut() {
                let id = repo * 10 + 1;
                events.insert(
                    0,
                    EventRecord {
                        repo_db_id: repo,
                        git_ref: format!("refs/heads/f{id}"),
                        after_oid: Some(format!("{id:040x}")),
                        occurred_at_ms: clock() - ms_of(MIN),
                        ..ev(id)
                    },
                );
            }
            let queue = queues.entry(repo).or_default();
            queue.extend(pages);
            queue.push_back(Ok(ActivityPage::Page {
                events: Vec::new(),
                next: None,
                etag: None,
            }));
        }
    }

    fn told(seen: &[Update]) -> usize {
        seen.iter()
            .filter(|u| matches!(u, Update::EventsChanged))
            .count()
    }

    /// Second review of #430: a server failure on repo 7's push read
    /// (the client already sent it 3 times) ends the push reads: repo 8's
    /// are not sent. The sync goes on: it reads each repo's older events,
    /// tells the feeds and fails no repo. Repo 8's push is read at the
    /// next sync; repo 7's waits its hour, with no strike.
    #[tokio::test(start_paused = true)]
    async fn a_host_down_ends_the_push_reads_not_the_sync() {
        fresh_clock();
        let (mut run, state, _dir) = open_two("events-push-host-down").await;
        two_repos_with_pushes(&state);
        state.push_prs.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        run.seen.clear();
        let feed = feed_after_sync(&mut run).await;
        let keys =
            |ids: &[u64]| -> Vec<String> { ids.iter().map(|i| format!("activity:{i}")).collect() };
        assert_eq!(*state.push_pr_calls.lock().unwrap(), [keys(&[71])]);
        let older: Vec<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.1.as_deref() == Some("c11"))
            .map(|c| c.0)
            .collect();
        assert_eq!(older, [7, 8], "each repo's older events are read");
        assert!(told(&run.seen) > 0);
        assert_eq!(feed.failing, 0, "{feed:?}");

        state
            .activity
            .lock()
            .unwrap()
            .extend([Ok(ActivityPage::NotModified), Ok(ActivityPage::NotModified)]);
        feed_after_sync(&mut run).await;
        assert_eq!(
            *state.push_pr_calls.lock().unwrap(),
            [keys(&[71]), keys(&[81])]
        );
    }

    /// Review of #430: push reads wait for every repo's new events. Repo
    /// 7's push read waits; repo 8's new events reach the feed before it
    /// ends. Each repo whose reads change a row tells the feeds once: a
    /// sync that finds both PRs sends 2 `EventsChanged` more than the same
    /// sync that finds none.
    #[tokio::test(start_paused = true)]
    async fn push_reads_wait_for_every_repos_new_events() {
        use crate::events::{PrRead, PushPr};
        fresh_clock();
        let none = {
            let (mut run, state, _dir) = open_two("events-push-order-none").await;
            two_repos_with_pushes(&state);
            run.seen.clear();
            feed_after_sync(&mut run).await;
            told(&run.seen)
        };

        let (mut run, state, _dir) = open_two("events-push-order").await;
        two_repos_with_pushes(&state);
        let found = |id: u64| {
            Ok(vec![PushPr {
                event_key: format!("activity:{id}"),
                pr: Some(PrRead {
                    number: id,
                    head_oid: format!("{id:040x}"),
                    size: None,
                }),
            }])
        };
        state
            .push_prs
            .lock()
            .unwrap()
            .extend([found(71), found(81)]);
        let (open, held) = oneshot::channel();
        *state.push_prs_gate.lock().unwrap() = Some(held);
        run.seen.clear();
        run.send(Command::Active).await;
        // Without it the session stalls here.
        loop {
            run.until(|u| matches!(u, Update::EventsChanged)).await;
            let feed = read_feed(&mut run).await;
            if feed.rows.iter().any(|r| r.event.key == "activity:81") {
                break;
            }
        }
        assert!(
            !run.seen
                .iter()
                .any(|u| matches!(u, Update::Reading(r) if !r.feeds)),
            "the sync has not ended"
        );
        open.send(()).unwrap();
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        let feed = read_feed(&mut run).await;
        let pr_of = |id: u64| {
            let key = format!("activity:{id}");
            feed.rows
                .iter()
                .find(|r| r.event.key == key)
                .and_then(|r| r.pr)
        };
        assert_eq!((pr_of(71), pr_of(81)), (Some(71), Some(81)));
        assert_eq!(
            *state.push_pr_calls.lock().unwrap(),
            [["activity:71"], ["activity:81"]]
        );
        assert_eq!(
            told(&run.seen),
            none + 2,
            "once per repo whose reads changed a row"
        );
    }

    /// NEX-162: a failed older page keeps every stored event and where
    /// the history stands; the failure is recorded. A rate limit stops
    /// the run: the next repo's older page is not asked for.
    #[tokio::test(start_paused = true)]
    async fn a_failed_older_page_keeps_the_history_and_a_rate_limit_stops() {
        fresh_clock();
        let dir = Dir::new("events-older-failed");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1), pr_in(8, 2)], MIN).await;
        let state = Arc::new(State::default());
        {
            let mut queues = state.activity_of.lock().unwrap();
            for repo in [7, 8] {
                let queue = queues.entry(repo).or_default();
                queue.extend(half_days(repo, 1, 11));
                queue.push_back(Err(Error::Host {
                    host: "github.com".into(),
                    message: "HTTP 502".into(),
                }));
            }
        }
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(w.failed.len(), 2, "{w:?}");
        assert_eq!(w.history_left, 0);
        let all = crate::events::Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec!["branch_creation".into()],
            since: crate::events::Since::Ago(crate::events::RETENTION),
        };
        // The stored events, each repo's history state, and the repos
        // whose last try failed.
        let stored = |cache: Cache, all: crate::events::Filter| async move {
            let since = clock() - ms_of(crate::events::RETENTION);
            let feed = cache
                .event_feed(
                    all,
                    crate::cache::Window {
                        since_ms: Some(since),
                        after: None,
                        marks: Default::default(),
                        now_ms: 0,
                    },
                    vec![7, 8],
                )
                .await
                .unwrap();
            let s7 = cache.event_state(7).await.unwrap();
            let s8 = cache.event_state(8).await.unwrap();
            let keep = |s: crate::events::EventState| (s.complete_since_ms, s.older_cursor);
            ((feed.total, keep(s7), keep(s8)), feed.failing)
        };
        let (before, failing) = stored(cache.clone(), all.clone()).await;
        assert_eq!(before.0, 20);
        assert_eq!(before.1.1.as_deref(), Some("c11"));
        assert_eq!(before.2.1.as_deref(), Some("c11"));
        assert_eq!(failing, 2, "the failures are recorded");
        // Run 2: both 304, then one older page of repo 7 and a rate limit
        // on the next: the page read before the limit is not stored.
        {
            let mut queue = state.activity.lock().unwrap();
            queue.push_back(Ok(ActivityPage::NotModified));
            queue.push_back(Ok(ActivityPage::NotModified));
            queue.extend(half_days(7, 11, 12));
            queue.push_back(rate_limited(30).map(|_| ActivityPage::NotModified));
        }
        state.activity_calls.lock().unwrap().clear();
        let err = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited);
        let asked: Vec<u64> = state
            .activity_calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(asked, [7, 8, 7, 7], "repo 8's older page is not asked for");
        assert_eq!(
            stored(cache.clone(), all).await.0,
            before,
            "nothing changed"
        );
    }
}

mod activity {
    use super::*;
    use crate::events::{EventRecord, Feed, Filter, RepoEvents, Since};

    fn filter(since: Since) -> Filter {
        Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since,
        }
    }

    fn feed(u: &Update) -> Option<&Feed> {
        match u {
            Update::Activity(f) => Some(f),
            _ => None,
        }
    }

    /// Store one event of repo 7 (the section's repo) with a host time
    /// `ago` before now.
    async fn store(cache: &Cache, id: u64, ago: Duration) {
        store_in(cache, 7, id, ago).await;
    }

    async fn store_in(cache: &Cache, repo: u64, id: u64, ago: Duration) {
        store_by(cache, repo, id, ago, "lena", "push").await;
    }

    async fn store_by(cache: &Cache, repo: u64, id: u64, ago: Duration, actor: &str, kind: &str) {
        let e = EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: repo,
            kind: kind.into(),
            git_ref: "refs/heads/main".into(),
            before_oid: None,
            after_oid: None,
            actor_login: Some(actor.into()),
            actor_db_id: Some(3),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: clock() - ms_of(ago),
        };
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: repo,
                    events: vec![e],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
    }

    /// NEX-60: "new since I last looked" is by insertion: an event GitHub
    /// timed before my look but that ngt stored after it is new (P2). A
    /// refresh with the pinned look keeps the window (P1). The look
    /// survives a restart. NEX-158: reading is not looking; leaving the
    /// feed (`Looked`) is, and only for the cache on screen.
    #[tokio::test(start_paused = true)]
    async fn new_means_stored_after_my_look_and_refreshes_keep_the_window() {
        fresh_clock();
        let state_dir = Dir::new("looked-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("looked").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        store(&cache, 1, MIN).await;
        let ask = |pinned| Command::Activity {
            filter: filter(Since::LastLooked),
            pinned,
        };
        let left = |f: &crate::events::Feed| Command::Looked {
            marks: f.looked(|_| true),
            cache_id: f.cache_id.clone(),
        };

        run.send(ask(None)).await;
        let first = run.until(|u| feed(u).is_some()).await;
        let first = feed(&first).unwrap().clone();
        assert_eq!(first.last_looked, None, "never looked before");
        assert_eq!(first.rows.len(), 1, "no look yet: the default window");
        run.send(ask(None)).await;
        let again = run.until(|u| feed(u).is_some()).await;
        assert_eq!(
            feed(&again).unwrap().last_looked,
            None,
            "a second read is no look"
        );
        run.send(left(&first)).await;

        // Pushed 10 minutes ago, stored only now: after my look.
        tokio::time::sleep(MIN).await;
        store(&cache, 2, 10 * MIN).await;
        run.send(ask(None)).await;
        let second = run.until(|u| feed(u).is_some()).await;
        let second = feed(&second).unwrap().clone();
        let first_look = second.last_looked.clone().expect("leaving saved a look");
        assert_eq!(
            (
                first_look.mark(7).map(|m| m.cursor),
                first_look.cache_id.as_str()
            ),
            (Some(first.cursor), first.cache_id.as_str())
        );
        let keys: Vec<(&str, bool)> = second
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.new))
            .collect();
        assert_eq!(
            keys,
            [("activity:2", true)],
            "stored after the look, whatever its time"
        );
        assert_eq!(second.new_count, 1);

        // A refresh pinned to the look this view opened with keeps it,
        // although the saved look moved on.
        store(&cache, 3, 30 * MIN).await;
        run.send(ask(Some(Some(first_look.clone())))).await;
        let refresh = run.until(|u| feed(u).is_some()).await;
        let refresh = feed(&refresh).unwrap();
        assert_eq!(refresh.last_looked, Some(first_look));
        assert_eq!(refresh.new_count, 2, "events 2 and 3 are still new");
        let second_look_cursor = second.cursor;
        run.send(left(&second)).await;
        // A look from another cache means nothing here: not saved.
        run.send(Command::Looked {
            marks: vec![(7, second_look_cursor + 100)],
            cache_id: "another cache".into(),
        })
        .await;
        run.send(ask(None)).await;
        run.until(|u| feed(u).is_some()).await;
        drop(run);

        let cache2 = Cache::open(&dir.0, &owner()).unwrap();
        let (connect, _) = connects(vec![]);
        let mut run = Run::start(Some((cache2, "me@github.com".into())), connect);
        run.send(ask(None)).await;
        let u = run.until(|u| feed(u).is_some()).await;
        let restarted = feed(&u).unwrap();
        assert_eq!(
            restarted
                .last_looked
                .as_ref()
                .and_then(|l| l.mark(7))
                .map(|m| m.cursor),
            Some(second_look_cursor),
            "kept across a restart"
        );
        assert_eq!(restarted.new_count, 1, "only event 3 is new since then");
    }

    /// NEX-66: a rebuilt cache starts its sequence again. A look from the
    /// old cache must not hide the new events; the feed says the look is
    /// lost.
    #[tokio::test(start_paused = true)]
    async fn a_look_from_a_rebuilt_cache_hides_nothing() {
        fresh_clock();
        let state_dir = Dir::new("looked-rebuild-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("looked-rebuild").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        for id in 1..=3 {
            store(&cache, id, MIN).await;
        }
        let ask = Command::Activity {
            filter: filter(Since::LastLooked),
            pinned: None,
        };
        run.send(ask.clone()).await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        run.send(Command::Looked {
            marks: f.looked(|_| true),
            cache_id: f.cache_id.clone(),
        })
        .await;
        run.send(ask.clone()).await;
        run.until(|u| feed(u).is_some()).await;
        drop(run);

        // The cache is rebuilt in place, as `Cache::open` does for other
        // token scopes, and back: new tables, new sequence. One event
        // arrives. Not by deleting the file: Windows cannot delete a file
        // that is open, and the old session may still hold it (NEX-165).
        drop(cache);
        let other = Owner {
            scopes: "read:org".into(),
            ..owner()
        };
        drop(Cache::open(&dir.0, &other).unwrap());
        let rebuilt = Cache::open(&dir.0, &owner()).unwrap();
        seed(&rebuilt, vec![pr(1)], MIN).await;
        store(&rebuilt, 9, MIN).await;
        let (connect, _) = connects(vec![]);
        let mut run = Run::start(Some((rebuilt, "me@github.com".into())), connect);
        run.send(ask).await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        assert!(f.look_lost);
        assert_eq!(f.last_looked, None);
        let keys: Vec<&str> = f.rows.iter().map(|r| r.event.key.as_str()).collect();
        assert_eq!(keys, ["activity:9"], "the new event shows");
    }

    /// NEX-66: deleting the repo that holds the newest event must not make
    /// the next event reuse its number and read as seen.
    #[tokio::test(start_paused = true)]
    async fn an_event_after_a_repo_delete_is_still_new() {
        fresh_clock();
        let state_dir = Dir::new("looked-prune-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("looked-prune").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_repo(
                RepoRecord {
                    db_id: 8,
                    node_id: "R_8".into(),
                    full_name: "org/gone".into(),
                    is_private: false,
                },
                clock(),
            )
            .await
            .unwrap();
        store(&cache, 1, MIN).await;
        store_in(&cache, 8, 2, MIN).await;
        let ask = Command::Activity {
            filter: filter(Since::Ago(crate::events::DEFAULT_SINCE)),
            pinned: None,
        };
        run.send(ask.clone()).await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        run.send(Command::Looked {
            marks: f.looked(|_| true),
            cache_id: f.cache_id.clone(),
        })
        .await;

        // The repo with the newest event goes (a prune does this).
        let conn = rusqlite::Connection::open(cache.path()).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON; DELETE FROM repos WHERE repo_db_id = 8;")
            .unwrap();
        drop(conn);
        store(&cache, 3, MIN).await;
        run.send(ask).await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        let rows: Vec<(&str, bool)> = f
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.new))
            .collect();
        assert_eq!(rows, [("activity:3", true), ("activity:1", false)]);
    }

    /// The keys of the feed's rows marked new.
    fn news(f: &Feed) -> Vec<&str> {
        f.rows
            .iter()
            .filter(|r| r.new)
            .map(|r| r.event.key.as_str())
            .collect()
    }

    /// A second repo in my world: acme/web, repo 8.
    async fn web(cache: &Cache) {
        let web = RepoRecord {
            db_id: 8,
            node_id: "R_8".into(),
            full_name: "acme/web".into(),
            is_private: false,
        };
        cache.record_repo(web, clock()).await.unwrap();
        cache.mark_world(vec![8], clock()).await.unwrap();
    }

    /// Read the feed, then leave it as the view does with every row shown.
    async fn read_and_leave(run: &mut Run, filter: Filter) -> Feed {
        run.send(Command::Activity {
            filter,
            pinned: None,
        })
        .await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap().clone();
        run.send(Command::Looked {
            marks: f.looked(|_| true),
            cache_id: f.cache_id.clone(),
        })
        .await;
        f
    }

    /// NEX-336: one mark per repo. Leaving a feed narrowed by `--repo`,
    /// `--actor` or `--type` moves the marks of the repos it showed, up
    /// to the newest event it showed, and never past an event it hid.
    /// The other repos keep their new events; the whole feed clears what
    /// it showed.
    #[tokio::test(start_paused = true)]
    async fn a_narrowed_feed_keeps_the_marks_it_did_not_show() {
        fresh_clock();
        let state_dir = Dir::new("looked-narrow-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("looked-narrow").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        web(&cache).await;
        let all = || filter(Since::Ago(crate::events::DEFAULT_SINCE));
        store(&cache, 1, MIN).await;
        store_in(&cache, 8, 2, MIN).await;
        read_and_leave(&mut run, all()).await;

        store_by(&cache, 7, 3, MIN, "bob", "push").await;
        store_in(&cache, 8, 4, MIN).await;
        store_in(&cache, 7, 5, MIN).await;
        let app = Filter {
            repo: Some("org/app".into()),
            ..all()
        };
        assert_eq!(
            news(&read_and_leave(&mut run, app).await),
            ["activity:5", "activity:3"]
        );
        run.send(Command::Activity {
            filter: all(),
            pinned: None,
        })
        .await;
        let u = run.until(|u| feed(u).is_some()).await;
        assert_eq!(
            news(feed(&u).unwrap()),
            ["activity:4"],
            "acme/web keeps its mark"
        );

        // Bob's push in org/app comes before Lena's: a feed of Lena's
        // events moves org/app's mark only up to Bob's.
        store_by(&cache, 7, 6, MIN, "bob", "push").await;
        store_in(&cache, 7, 7, MIN).await;
        store_by(&cache, 8, 8, MIN, "bob", "pr_merge").await;
        let lena = Filter {
            actor: Some("lena".into()),
            ..all()
        };
        assert_eq!(
            news(&read_and_leave(&mut run, lena).await),
            ["activity:7", "activity:4"]
        );
        let merges = Filter {
            kinds: vec!["pr_merge".into()],
            ..all()
        };
        assert_eq!(
            news(&read_and_leave(&mut run, merges).await),
            ["activity:8"]
        );
        let f = read_and_leave(&mut run, all()).await;
        assert_eq!(
            news(&f),
            ["activity:7", "activity:6"],
            "Bob's push was never shown, and Lena's after it stays new"
        );
        assert_eq!(f.new_count, 2);

        run.send(Command::Activity {
            filter: all(),
            pinned: None,
        })
        .await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        assert_eq!(
            (news(f), f.new_count),
            (vec![], 0),
            "the whole feed was shown"
        );
    }

    /// NEX-336: a feed under a scope moves only the marks of the repos it
    /// showed. `--since last` reads from the oldest mark of the repos it
    /// covers, and marks only each repo's own new events.
    #[tokio::test(start_paused = true)]
    async fn a_scoped_feed_keeps_the_marks_of_the_repos_it_hides() {
        use crate::scope::Saved;
        fresh_clock();
        let state_dir = Dir::new("looked-scope-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("looked-scope").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        web(&cache).await;
        let all = || filter(Since::Ago(crate::events::DEFAULT_SINCE));
        store(&cache, 1, MIN).await;
        store_in(&cache, 8, 2, MIN).await;
        read_and_leave(&mut run, all()).await;

        store_in(&cache, 8, 3, MIN).await;
        store(&cache, 4, MIN).await;
        // Read late, from before the window: org/app's feed did not show
        // it, but it was stored before the look, so it is not new.
        store(&cache, 5, 8 * 24 * 60 * MIN).await;
        run.send(Command::Scope(Some(Saved::Typed("org".into()))))
            .await;
        assert_eq!(news(&read_and_leave(&mut run, all()).await), ["activity:4"]);
        run.send(Command::Scope(None)).await;
        run.send(Command::Activity {
            filter: filter(Since::LastLooked),
            pinned: None,
        })
        .await;
        let u = run.until(|u| feed(u).is_some()).await;
        let f = feed(&u).unwrap();
        let rows: Vec<(&str, bool)> = f
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.new))
            .collect();
        assert_eq!(
            rows,
            [
                ("activity:4", false),
                ("activity:3", true),
                ("activity:5", false)
            ],
            "acme/web's push stays new; org/app's was shown under the scope"
        );
        assert_eq!(f.new_count, 1);
    }

    /// NEX-321: the feed reads my world under the TUI's scope and counts
    /// the repos it hides; `--repo` asks for one whatever the scope; off,
    /// the feed is whole again.
    #[tokio::test(start_paused = true)]
    async fn the_feed_follows_the_scope() {
        use crate::scope::Saved;
        fresh_clock();
        let (mut run, _state, dir) = open_session("scope-feed").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let web = RepoRecord {
            db_id: 8,
            node_id: "R_8".into(),
            full_name: "acme/web".into(),
            is_private: false,
        };
        cache.record_repo(web, clock()).await.unwrap();
        cache.mark_world(vec![8], clock()).await.unwrap();
        store(&cache, 1, MIN).await;
        store_in(&cache, 8, 2, MIN).await;
        let ask = |repo: Option<&str>| Command::Activity {
            filter: Filter {
                repo: repo.map(Into::into),
                ..filter(Since::Ago(crate::events::DEFAULT_SINCE))
            },
            pinned: None,
        };
        let read = async |run: &mut Run, cmd| {
            run.send(cmd).await;
            let u = run.until(|u| feed(u).is_some()).await;
            let f = feed(&u).unwrap();
            let keys: Vec<String> = f.rows.iter().map(|r| r.event.key.clone()).collect();
            (keys, f.outside)
        };
        assert_eq!(
            read(&mut run, ask(None)).await,
            (vec!["activity:2".into(), "activity:1".into()], 0)
        );

        run.send(Command::Scope(Some(Saved::Typed("org".into()))))
            .await;
        assert_eq!(
            read(&mut run, ask(None)).await,
            (vec!["activity:1".into()], 1),
            "acme/web is outside the scope, and counted"
        );
        assert_eq!(
            read(&mut run, ask(Some("acme/web"))).await,
            (vec!["activity:2".into()], 0),
            "an explicit ask wins"
        );

        run.send(Command::Scope(None)).await;
        assert_eq!(read(&mut run, ask(None)).await.1, 0);
    }
}

mod landed {
    use super::*;
    use crate::events::{ActivityPage, EventRecord};
    use crate::landed::{
        Ci, Filter, MainCommit, MainHistory, MergedPr, MergedPrs, PrLink, RunsPage, WorkflowRun,
    };

    fn o(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn ev(
        id: u64,
        kind: &str,
        git_ref: &str,
        before: char,
        after: char,
        ago: Duration,
    ) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 7,
            kind: kind.into(),
            git_ref: git_ref.into(),
            before_oid: Some(o(before)),
            after_oid: Some(o(after)),
            actor_login: Some("lena".into()),
            actor_db_id: Some(3),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: clock() - ms_of(ago),
        }
    }

    fn commit(oid: char, parent: char) -> MainCommit {
        MainCommit {
            oid: o(oid),
            parent: Some(o(parent)),
            headline: format!("commit {oid}"),
            author_login: Some("lena".into()),
            reverts: None,
            committed_at_ms: None,
        }
    }

    fn run(id: u64, workflow: u64, sha: char, conclusion: &str, ago: Duration) -> WorkflowRun {
        WorkflowRun {
            run_id: id,
            workflow_id: workflow,
            name: format!("w{workflow}"),
            event: "push".into(),
            head_sha: o(sha),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            attempt: 1,
            started_at_ms: None,
            updated_at_ms: None,
            created_at_ms: clock() - ms_of(ago),
        }
    }

    async fn setup(name: &str) -> (Dir, Cache, Arc<State>) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        (dir, cache, Arc::new(State::default()))
    }

    async fn feed(cache: &Cache) -> crate::landed::Feed {
        let since = Duration::from_secs(24 * 3600);
        cache
            .landed_feed(
                Filter {
                    limit: crate::landed::FEED_LIMIT,
                    repo: None,
                    since: crate::events::Since::Ago(since),
                },
                clock() - ms_of(since),
                clock(),
                vec![7],
                true,
            )
            .await
            .unwrap()
    }

    /// The first sync of a repo with a merge and a push on main: history
    /// maps each event to its commits (first parents only, the feature
    /// branch ignored), the merge's PR comes from the merged list, the
    /// push's from the host's association, and CI from the runs lists.
    fn first_sync(state: &State) {
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![
                    ev(3, "pr_merge", "refs/heads/main", 'b', 'c', 60 * MIN),
                    ev(2, "push", "refs/heads/feature", 'x', 'y', 90 * MIN),
                    ev(1, "push", "refs/heads/main", 'a', 'b', 120 * MIN),
                ],
                next: None,
                etag: Some("E".into()),
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('c'),
            commits: vec![
                commit('c', 'b'),
                commit('d', 'a'),
                commit('b', 'a'),
                commit('a', '9'),
            ],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![MergedPr {
                number: 42,
                merge_oid: o('c'),
                facts: crate::landed::PrFacts {
                    title: "Fix the race".into(),
                    author_login: Some("lena".into()),
                    author_kind: ngt_proto::AuthorKind::User,
                },
            }],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('b'), PrLink::None)]));
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![
                    run(11, 1, 'c', "success", 50 * MIN),
                    run(12, 2, 'c', "failure", 50 * MIN),
                    run(13, 1, 'b', "success", 110 * MIN),
                ],
                last: true,
                etag: Some("P".into()),
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: Some("Q".into()),
            }),
        ]);
    }

    /// One landing of repo 7, mapped now: its event `ago` before now and
    /// one commit, `id` as its oid.
    async fn land(cache: &Cache, id: u64, ago: Duration) {
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 7,
                    events: vec![ev(id, "push", "refs/heads/main", 'a', 'b', ago)],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        let key = format!("activity:{id}");
        let landed = crate::landed::RepoLanded {
            repo_db_id: 7,
            branch: None,
            commits: vec![crate::landed::LandedCommit {
                oid: format!("{id:040}"),
                event_key: key.clone(),
                position: 0,
                headline: format!("landing {id}"),
                author_login: Some("lena".into()),
                pr: PrLink::None,
                pr_facts: None,
                reverts: None,
            }],
            events: vec![(key, crate::landed::EventState::Done)],
            runs: vec![],
            push: None,
            queue: None,
            runs_full: false,
            chain: None,
            releases: None,
            frontier: crate::landed::Frontier::Keep,
            chain_below: None,
            sizes: Vec::new(),
            closes: Default::default(),
            run_facts: Default::default(),
            rollups: Default::default(),
        };
        cache.record_landed(landed, clock(), clock()).await.unwrap();
    }

    /// NEX-380: Landed marks what was mapped after my last look, as
    /// activity marks what was stored after it: reading is not looking,
    /// leaving is (`LandedLooked`, in Landed's own file, so activity's
    /// marks stay). A merge from days ago that ngt mapped only after the
    /// look is new, and `--since last` reads it. A refresh pinned to the
    /// looks the view opened with keeps its marks.
    #[tokio::test(start_paused = true)]
    async fn new_means_mapped_after_my_look() {
        fresh_clock();
        let state_dir = Dir::new("landed-looked-state");
        STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
        let (mut run, _state, dir) = open_session("landed-looked").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        land(&cache, 1, 60 * MIN).await;
        let ask = |since, pinned| Command::Landed {
            filter: Filter {
                since,
                ..Filter::default()
            },
            pinned,
        };
        let read = async |run: &mut Run, cmd: Command| {
            run.send(cmd).await;
            let Update::Landed(f) = run.until(|u| matches!(u, Update::Landed(_))).await else {
                unreachable!()
            };
            *f
        };
        let shown = |f: &crate::landed::Feed| -> Vec<(String, bool)> {
            f.rows.iter().map(|r| (r.headline.clone(), r.new)).collect()
        };
        let last = crate::events::Since::LastLooked;

        let first = read(&mut run, ask(last, None)).await;
        assert_eq!(first.last_looked, None, "never looked before");
        assert_eq!(first.looked_at_ms, None);
        assert_eq!(
            shown(&first),
            [("landing 1".to_owned(), false)],
            "no look yet: the default window, nothing new"
        );
        run.send(Command::LandedLooked {
            marks: first.looked(|_| true),
            cache_id: first.cache_id.clone(),
        })
        .await;

        // Mapped after the look: one landed 10 minutes ago, one 5 days ago.
        tokio::time::sleep(MIN).await;
        land(&cache, 2, 5 * 24 * 60 * MIN).await;
        land(&cache, 3, 10 * MIN).await;
        let second = read(&mut run, ask(last, None)).await;
        let look = second.last_looked.clone().expect("leaving saved a look");
        assert_eq!(look.mark(7).map(|m| m.cursor), Some(first.cursor));
        assert!(second.looked_at_ms.is_some());
        assert_eq!(
            shown(&second),
            [
                ("landing 3".to_owned(), true),
                ("landing 2".to_owned(), true)
            ],
            "mapped after the look, whatever its time"
        );
        assert_eq!(second.new_count, 2);
        let day = crate::events::Since::Ago(crate::landed::DEFAULT_SINCE);
        let window = read(&mut run, ask(day, None)).await;
        assert_eq!(
            shown(&window),
            [
                ("landing 3".to_owned(), true),
                ("landing 1".to_owned(), false)
            ]
        );

        // Activity keeps its own marks: Landed's look is not one.
        run.send(Command::Activity {
            filter: crate::events::Filter::default(),
            pinned: None,
        })
        .await;
        let Update::Activity(a) = run.until(|u| matches!(u, Update::Activity(_))).await else {
            unreachable!()
        };
        assert_eq!(a.last_looked, None);

        // A refresh pinned to the first look keeps it, though the saved
        // look moves on.
        run.send(Command::LandedLooked {
            marks: second.looked(|_| true),
            cache_id: second.cache_id.clone(),
        })
        .await;
        land(&cache, 4, 5 * MIN).await;
        let pinned = read(&mut run, ask(last, Some(Some(look.clone())))).await;
        assert_eq!(pinned.last_looked, Some(look));
        assert_eq!(pinned.new_count, 3, "landings 2 to 4 are still new");
        let fresh = read(&mut run, ask(last, None)).await;
        assert_eq!(shown(&fresh), [("landing 4".to_owned(), true)]);
    }

    /// Wait for the next world sync's `EventsChanged`, then read landed.
    async fn landed_after_sync(run: &mut Run) -> crate::landed::Feed {
        run.send(Command::Active).await;
        run.world_synced().await;
        run.send(Command::Landed {
            filter: Filter {
                limit: crate::landed::FEED_LIMIT,
                repo: None,
                since: crate::events::Since::Ago(Duration::from_secs(24 * 3600)),
            },
            pinned: None,
        })
        .await;
        let Update::Landed(feed) = run.until(|u| matches!(u, Update::Landed(_))).await else {
            unreachable!()
        };
        *feed
    }

    /// NEX-144, the landed twin: a quiet poll whose landed read fails
    /// stores the failure with no new rows. The world sync still tells
    /// the feed to read again, and the feed shows the failing repo.
    #[tokio::test(start_paused = true)]
    async fn a_landed_failure_without_new_rows_reaches_the_feed() {
        fresh_clock();
        let dir = Dir::new("landed-quiet-fail");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        // The next poll: no new events; the runs read fails (no answer).
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        let first = landed_after_sync(&mut run).await;
        assert_eq!(first.failing, 0, "{first:?}");
        assert!(first.total > 0);
        let quiet = landed_after_sync(&mut run).await;
        assert_eq!(quiet.failing, 1, "the failed runs read shows");
        assert_eq!(quiet.total, first.total, "the rows stay");
    }

    /// NEX-290, AGENTS.md's failure paths: a sync whose runs read answers
    /// 403, 429, a timeout or malformed JSON stores the failure. A
    /// landing's stored runs stay as they were, and its answer says the
    /// sync failed.
    #[tokio::test(start_paused = true)]
    async fn a_failed_sync_keeps_a_landings_runs_and_says_so() {
        let host = |message: &str| Error::Host {
            host: "github.com".into(),
            message: message.into(),
        };
        for (name, e) in [
            ("403", host("HTTP 403: Forbidden")),
            (
                "429",
                Error::RateLimited {
                    host: "github.com".into(),
                    retry_after_secs: 60,
                },
            ),
            (
                "timeout",
                Error::Network {
                    host: "github.com".into(),
                    message: "timed out".into(),
                },
            ),
            ("malformed", host("unexpected answer: bad JSON")),
        ] {
            fresh_clock();
            let dir = Dir::new(&format!("landing-sync-{name}"));
            let cache = Cache::open(&dir.0, &owner()).unwrap();
            seed(&cache, vec![pr(1)], MIN).await;
            let state = Arc::new(State::default());
            *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
            first_sync(&state);
            let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
            let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
            run.sync_done().await;
            let first = landed_after_sync(&mut run).await;
            assert_eq!(first.failing, 0, "{name}: {first:?}");
            let stored = || cache.landing_runs("org/app".into(), o('c'));
            let before = stored().await.unwrap();
            assert!(!before.runs.is_empty(), "{name}");
            assert!(!before.sync_failed, "{name}");
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state.runs.lock().unwrap().push_back(Err(e));
            run.send(Command::SyncEvents).await;
            run.world_synced().await;
            let after = stored().await.unwrap();
            assert!(after.sync_failed, "{name}: {after:?}");
            assert_eq!(
                crate::landed::LandingRuns {
                    sync_failed: false,
                    ..after
                },
                before,
                "{name}: the rows stay"
            );
        }
    }

    /// Founder report 2026-11-05 ("on Landed I only see `?`"):
    /// a landed PR that is not in the PR list's cache gets its size from
    /// the landed sync. A failed size read keeps the landing and its size
    /// unknown; the next sync reads it again. A size read once is not read
    /// again, and a direct push has none to read.
    #[tokio::test(start_paused = true)]
    async fn landed_prs_get_their_size_from_the_landed_sync() {
        use crate::landed::PrSize;
        fresh_clock();
        let (_dir, cache, state) = setup("landed-pr-sizes").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let size = crate::cache::Size {
            additions: 120,
            deletions: 30,
            changed_files: 4,
        };
        state.sizes.lock().unwrap().extend([
            Err(Error::Host {
                host: "github.com".into(),
                message: "HTTP 502".into(),
            }),
            Ok(vec![PrSize {
                number: 42,
                size: Some(size),
            }]),
        ]);
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let row = |feed: &crate::landed::Feed, oid: char| {
            feed.rows
                .iter()
                .find(|r| r.oid == o(oid))
                .unwrap_or_else(|| panic!("no {oid} in {:?}", feed.rows))
                .clone()
        };

        let failed = landed_after_sync(&mut s).await;
        assert_eq!(failed.failing, 0, "a failed size read fails no landing");
        assert_eq!(row(&failed, 'c').pr, PrLink::Pr(42));
        assert_eq!(row(&failed, 'c').size, None, "not known yet");
        assert_eq!(row(&failed, 'b').pr, PrLink::None);

        quiet();
        let read = landed_after_sync(&mut s).await;
        assert_eq!(row(&read, 'c').size, Some(size));
        assert_eq!(row(&read, 'b').size, None, "a direct push has no PR size");

        quiet();
        let again = landed_after_sync(&mut s).await;
        assert_eq!(row(&again, 'c').size, Some(size));
        assert_eq!(
            *state.size_calls.lock().unwrap(),
            [vec![42], vec![42]],
            "read once it holds; no PR, nothing to ask"
        );
    }

    /// #613 (live check of NEX-426: both cli/cli release heads said
    /// `fixes ? not known`): the landed sync reads the closing links of
    /// a landed PR that is not in the PR list's cache. A failed read keeps
    /// them not known; the next sync reads them, then not again while
    /// they hold for the PR's last update. A later update makes the PR
    /// due again; a low GraphQL budget holds the read. A failed read
    /// (403, a timeout, malformed JSON) and a rate limit change nothing
    /// stored, and a rate limit holds the account.
    #[tokio::test(start_paused = true)]
    async fn landed_prs_get_their_closing_links_from_the_landed_sync() {
        use crate::landed::PrCloses;
        fresh_clock();
        let (_dir, cache, state) = setup("landed-pr-closes").await;
        first_sync(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.0.0", 'c', 30 * MIN)]));
        let host = |message: &str| Error::Host {
            host: "github.com".into(),
            message: message.into(),
        };
        state
            .closes
            .lock()
            .unwrap()
            .push_back(Err(host("HTTP 502")));
        let sync = || async {
            crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
                .await
                .unwrap()
        };
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let shown = || async {
            let f = feed(&cache).await;
            let row = f.rows.iter().find(|r| r.oid == o('c')).unwrap().clone();
            let fixed = f.facts.unwrap().releases[0].fixed[0].clone().unwrap();
            (row.pr, row.closes, fixed.issues)
        };
        let stored = || async {
            cache
                .call(|c| {
                    let mut s = c
                        .prepare(
                            "SELECT pr_number, updated_ms, read_ms, more, issues_json
                             FROM landed_pr_closes ORDER BY pr_number",
                        )
                        .unwrap();
                    let rows = s
                        .query_map([], |r| {
                            Ok(format!(
                                "{} {} {} {} {}",
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, i64>(3)?,
                                r.get::<_, String>(4)?
                            ))
                        })
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap();
                    Ok(rows)
                })
                .await
                .unwrap()
        };
        let calls = || state.closes_calls.lock().unwrap().clone();

        let w = sync().await;
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(calls(), [vec![42]]);
        assert_eq!(
            shown().await,
            (PrLink::Pr(42), Vec::new(), Vec::new()),
            "a failed read: not known"
        );
        assert!(stored().await.is_empty(), "nothing stored, never none");

        quiet();
        let seven = ("org/app".to_owned(), 7);
        state
            .closes
            .lock()
            .unwrap()
            .push_back(Ok(crate::landed::ClosesRead {
                reads: vec![PrCloses {
                    number: 42,
                    updated_ms: 41,
                    issues: vec![seven.clone()],
                    more: false,
                }],
                ..Default::default()
            }));
        sync().await;
        assert_eq!(
            shown().await,
            (PrLink::Pr(42), vec![seven.clone()], vec![seven.clone()])
        );
        let read = stored().await;
        assert_eq!(read.len(), 1);

        quiet();
        sync().await;
        assert_eq!(calls().len(), 2, "read once it holds");

        // The PR list stores #42 at a later update: due again. A low
        // budget holds the read.
        seed(&cache, vec![pr(1), pr(42)], MIN).await;
        *state.budget.lock().unwrap() = Some(crate::provider::Budget {
            remaining: 10,
            limit: 5_000,
            reset_ms: clock() + ms_of(30 * MIN),
        });
        quiet();
        sync().await;
        assert_eq!(calls().len(), 2, "the budget is low");
        *state.budget.lock().unwrap() = None;
        assert_eq!(
            shown().await.1,
            Vec::new(),
            "read for an older update: not known"
        );

        for (name, e) in [
            ("403", host("HTTP 403: Forbidden")),
            (
                "timeout",
                Error::Network {
                    host: "github.com".into(),
                    message: "timed out".into(),
                },
            ),
            ("malformed", host("unexpected answer: bad JSON")),
        ] {
            quiet();
            state.closes.lock().unwrap().push_back(Err(e));
            let w = sync().await;
            assert!(w.failed.is_empty(), "{name}: {:?}", w.failed);
            assert_eq!(stored().await, read, "{name}");
        }
        assert_eq!(calls().len(), 5);
        quiet();
        state
            .closes
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 600,
            }));
        let e = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::RateLimited, "{e}");
        assert_eq!(stored().await, read, "rate limited");
        assert!(
            cache
                .world_hold()
                .await
                .unwrap()
                .is_some_and(|t| t > clock()),
            "a rate limit holds the account"
        );
    }

    /// Review of #613: an organization that keeps data from the token
    /// (SAML, OAuth app restrictions) fails no landed sync: the landings,
    /// runs and tags read before the closing links stay, and the next
    /// sync reads the links again. A PR whose list it hid in part is
    /// stored `more`: its release head says "more not known".
    #[tokio::test(start_paused = true)]
    async fn an_org_denial_in_the_closing_links_fails_no_landed_sync() {
        use crate::landed::{ClosesRead, PrCloses};
        fresh_clock();
        let (_dir, cache, state) = setup("landed-pr-closes-denied").await;
        first_sync(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.0.0", 'c', 30 * MIN)]));
        state
            .closes
            .lock()
            .unwrap()
            .push_back(Err(Error::org_denial(
                "the issues of a PR",
                "authorize the token".into(),
            )));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        assert_eq!(
            f.rows.iter().map(|r| r.oid.clone()).collect::<Vec<_>>(),
            [o('c'), o('b')],
            "the landings stay"
        );
        assert_eq!(release_of(&f)[0], (o('c'), released("v1.0.0")));
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        let seven = ("org/app".to_owned(), 7);
        state.closes.lock().unwrap().push_back(Ok(ClosesRead {
            reads: vec![PrCloses {
                number: 42,
                updated_ms: 41,
                issues: vec![seven.clone()],
                more: true,
            }],
            ..ClosesRead::default()
        }));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(*state.closes_calls.lock().unwrap(), [vec![42], vec![42]]);
        let fixed = feed(&cache).await.facts.unwrap().releases[0].fixed[0]
            .clone()
            .unwrap();
        assert_eq!(
            fixed,
            crate::landed::ReleaseFixes {
                issues: vec![seven],
                whole: false,
            },
            "more not known"
        );
    }

    /// NEX-335 (astral-sh/uv f4dc197fe): the runs list gives a re-run's
    /// newest attempt only. The next landed sync reads the attempt before
    /// it once; a failed one makes the landing "passed on retry".
    #[tokio::test(start_paused = true)]
    async fn the_landed_sync_reads_a_reruns_earlier_attempt_once() {
        use crate::landed::RunAttempt;
        fresh_clock();
        let (_dir, cache, state) = setup("landed-earlier-attempt").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        if let Some(Ok(RunsPage::Page { runs, .. })) = state.runs.lock().unwrap().front_mut() {
            runs[2].attempt = 2;
        }
        state.run_attempts.lock().unwrap().push_back(Ok(RunAttempt {
            status: "completed".into(),
            conclusion: Some("failure".into()),
        }));
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let retried = |feed: &crate::landed::Feed| {
            feed.rows
                .iter()
                .find(|r| r.oid == o('b'))
                .map(|r| r.passed_on_retry.clone())
        };
        let first = landed_after_sync(&mut s).await;
        assert_eq!(retried(&first), Some(vec![]), "not known yet");
        quiet();
        let read = landed_after_sync(&mut s).await;
        assert_eq!(retried(&read), Some(vec!["w1".to_owned()]));
        quiet();
        let _ = landed_after_sync(&mut s).await;
        assert_eq!(*state.attempts_asked.lock().unwrap(), [(13, 1)]);
    }

    /// NEX-333 (oven-sh/bun 750f232af): the push workflow passed, and a
    /// Buildkite status failed. The landed sync reads GitHub's rollup of
    /// the new landings, and the failed checks of a failure with each
    /// read. A rollup read that fails keeps what is stored, and the sync
    /// still ends well.
    #[tokio::test(start_paused = true)]
    async fn the_landed_sync_reads_every_check() {
        use crate::landed::{FailedCheck, RollupContext, RollupRead};
        fresh_clock();
        let (_dir, cache, state) = setup("landed-every-check").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let failing = || {
            Ok(vec![
                RollupRead {
                    oid: o('b'),
                    state: Some("FAILURE".into()),
                    found: true,
                },
                RollupRead {
                    oid: o('c'),
                    state: Some("FAILURE".into()),
                    found: true,
                },
            ])
        };
        state.landed_rollups.lock().unwrap().push_back(failing());
        state.rollup_contexts.lock().unwrap().push_back(Ok(vec![
            (
                o('b'),
                vec![
                    RollupContext::Run {
                        app_id: None,
                        id: 129_540_029_319,
                        name: "Source lints".into(),
                        conclusion: Some("SUCCESS".into()),
                        app: Some("GitHub Actions".into()),
                        workflow: Some("source-lints".into()),
                        event: Some("push".into()),
                    },
                    RollupContext::Status {
                        context: "buildkite/bun".into(),
                        state: "FAILURE".into(),
                    },
                ],
            ),
            (o('c'), vec![]),
        ]));
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let ci = |feed: &crate::landed::Feed, c: char| {
            feed.rows
                .iter()
                .find(|r| r.oid == o(c))
                .map(|r| (r.ci, r.failed.clone(), r.failed_checks.clone()))
        };
        let buildkite = vec![FailedCheck {
            name: "buildkite/bun".into(),
            failed: 1,
        }];
        let first = landed_after_sync(&mut s).await;
        assert_eq!(ci(&first, 'b'), Some((Ci::Fail, vec![], buildkite.clone())));
        assert_eq!(
            ci(&first, 'c'),
            Some((Ci::Fail, vec!["w2".to_owned()], vec![])),
            "its Actions run failed"
        );
        let mut asked = state.rollups_asked.lock().unwrap()[0].clone();
        asked.sort();
        assert_eq!(asked, [o('b'), o('c')]);
        // A failure is read again later. The read fails: what is stored
        // stays.
        tokio::time::advance(Duration::from_secs(3600)).await;
        quiet();
        state
            .landed_rollups
            .lock()
            .unwrap()
            .push_back(Err(Error::Host {
                host: "github.com".into(),
                message: "HTTP 502".into(),
            }));
        let failed = landed_after_sync(&mut s).await;
        assert_eq!(
            ci(&failed, 'b'),
            Some((Ci::Fail, vec![], buildkite.clone()))
        );
        assert_eq!(failed.failing, 0, "the sync itself ended well");
        // Read again with the same state: CodSpeed failed since, so the
        // names are read again with it (review of #497).
        tokio::time::advance(Duration::from_secs(3600)).await;
        quiet();
        state.landed_rollups.lock().unwrap().push_back(failing());
        state.rollup_contexts.lock().unwrap().push_back(Ok(vec![(
            o('b'),
            vec![RollupContext::Run {
                app_id: None,
                id: 129_540_029_400,
                name: "CodSpeed Performance Analysis".into(),
                conclusion: Some("FAILURE".into()),
                app: Some("CodSpeed".into()),
                workflow: None,
                event: None,
            }],
        )]));
        let again = landed_after_sync(&mut s).await;
        let codspeed = vec![FailedCheck {
            name: "CodSpeed".into(),
            failed: 1,
        }];
        assert_eq!(ci(&again, 'b'), Some((Ci::Fail, vec![], codspeed)));
        assert_eq!(
            *state.contexts_asked.lock().unwrap(),
            [vec![o('b'), o('c')], vec![o('b'), o('c')]]
        );
        assert_eq!(state.rollups_asked.lock().unwrap().len(), 3, "one per sync");
    }

    /// NEX-335 (astral-sh/uv 6d9249ab6): a newer push cancelled a helper
    /// workflow before any job ran; GitHub's rollup does not count it. The
    /// next landed sync reads its job count once: with none, the landing
    /// passes.
    #[tokio::test(start_paused = true)]
    async fn the_landed_sync_reads_a_cancelled_runs_jobs_once() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-cancelled-jobs").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        if let Some(Ok(RunsPage::Page { runs, .. })) = state.runs.lock().unwrap().front_mut() {
            runs.push(run(14, 2, 'b', "cancelled", 110 * MIN));
        }
        state.attempt_jobs.lock().unwrap().push_back(Ok(0));
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let ci = |feed: &crate::landed::Feed| {
            feed.rows
                .iter()
                .find(|r| r.oid == o('b'))
                .map(|r| (r.ci, r.cancelled.clone()))
        };
        let first = landed_after_sync(&mut s).await;
        assert_eq!(
            ci(&first),
            Some((Ci::Cancelled, vec!["w2".to_owned()])),
            "not known yet"
        );
        quiet();
        let read = landed_after_sync(&mut s).await;
        assert_eq!(ci(&read), Some((Ci::Pass, vec![])));
        quiet();
        let _ = landed_after_sync(&mut s).await;
        assert_eq!(*state.jobs_asked.lock().unwrap(), [(14, 1)]);
    }

    /// Review of #493: GitHub deleted a cancelled run, so its job count
    /// answers 404. The runs after it are still read, and the deleted one
    /// is asked again later. A rate limit on the read keeps the cache as
    /// it was.
    #[tokio::test(start_paused = true)]
    async fn a_deleted_cancelled_run_does_not_stop_the_job_counts() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-cancelled-gone").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        if let Some(Ok(RunsPage::Page { runs, .. })) = state.runs.lock().unwrap().front_mut() {
            runs.push(run(14, 2, 'b', "cancelled", 110 * MIN));
            runs.push(run(15, 3, 'c', "cancelled", 40 * MIN));
        }
        let gone = || Err(Error::NotFound { what: "run".into() });
        state
            .attempt_jobs
            .lock()
            .unwrap()
            .extend([gone(), Ok(0), gone()]);
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let ci = |feed: &crate::landed::Feed, c: char| {
            feed.rows
                .iter()
                .find(|r| r.oid == o(c))
                .map(|r| (r.ci, r.cancelled.clone()))
        };
        let first = landed_after_sync(&mut s).await;
        assert_eq!(
            ci(&first, 'b'),
            Some((Ci::Cancelled, vec!["w2".to_owned()]))
        );
        quiet();
        let read = landed_after_sync(&mut s).await;
        assert_eq!(
            ci(&read, 'b'),
            Some((Ci::Pass, vec![])),
            "read past the 404"
        );
        quiet();
        let again = landed_after_sync(&mut s).await;
        assert_eq!(
            *state.jobs_asked.lock().unwrap(),
            [(15, 1), (14, 1), (15, 1)]
        );
        let rows = |feed: &crate::landed::Feed| {
            feed.rows
                .iter()
                .map(|r| (r.oid.clone(), r.ci, r.cancelled.clone()))
                .collect::<Vec<_>>()
        };
        state
            .attempt_jobs
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 300,
            }));
        quiet();
        let limited = landed_after_sync(&mut s).await;
        assert_eq!(state.jobs_asked.lock().unwrap().len(), 4);
        assert_eq!(rows(&limited), rows(&again), "the cache is unchanged");
    }

    /// Founder report 2026-11-06 ("Landed showed the sizes only after I
    /// opened a PR and came back"): a landed sync that stores only sizes
    /// tells the open feeds at once, not only when the sync of every repo
    /// of my world ends. Here the push read after it waits.
    #[tokio::test(start_paused = true)]
    async fn stored_sizes_reach_the_feeds_before_the_sync_ends() {
        use crate::landed::PrSize;
        fresh_clock();
        let (_dir, cache, state) = setup("landed-sizes-told").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let size = crate::cache::Size {
            additions: 120,
            deletions: 30,
            changed_files: 4,
        };
        let failed = || Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        };
        state.sizes.lock().unwrap().extend([
            Err(failed()),
            Ok(vec![PrSize {
                number: 42,
                size: Some(size),
            }]),
        ]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let tip = |feed: &crate::landed::Feed| {
            feed.rows
                .iter()
                .find(|r| r.oid == o('c'))
                .unwrap_or_else(|| panic!("no tip in {:?}", feed.rows))
                .size
        };
        assert_eq!(tip(&landed_after_sync(&mut s).await), None);

        // A new push, whose read waits.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(4, "push", "refs/heads/feature", 'w', 'z', MIN)],
                next: None,
                etag: Some("E2".into()),
            }));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        let (open, held) = oneshot::channel();
        *state.push_prs_gate.lock().unwrap() = Some(held);
        s.seen.clear();
        s.send(Command::Active).await;
        // The new push is told first, then the stored size. Without it
        // the session stalls here.
        loop {
            s.until(|u| matches!(u, Update::EventsChanged)).await;
            s.send(Command::Landed {
                filter: Filter {
                    limit: crate::landed::FEED_LIMIT,
                    repo: None,
                    since: crate::events::Since::Ago(Duration::from_secs(24 * 3600)),
                },
                pinned: None,
            })
            .await;
            let Update::Landed(feed) = s.until(|u| matches!(u, Update::Landed(_))).await else {
                unreachable!()
            };
            if tip(&feed) == Some(size) {
                break;
            }
        }
        assert!(
            !s.seen
                .iter()
                .any(|u| matches!(u, Update::Reading(r) if !r.feeds)),
            "the sync has not ended"
        );
        open.send(()).unwrap();
        s.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
    }

    /// The feed after the next world sync told it to read again, as the
    /// TUI's Activity does on `EventsChanged`.
    async fn activity_after_sync(run: &mut Run) -> crate::events::Feed {
        run.send(Command::Active).await;
        run.until(|u| matches!(u, Update::Reading(r) if r.feeds))
            .await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        run.send(Command::Activity {
            filter: crate::events::Filter::default(),
            pinned: Some(None),
        })
        .await;
        let Update::Activity(feed) = run.until(|u| matches!(u, Update::Activity(_))).await else {
            unreachable!()
        };
        *feed
    }

    /// Founder report 2026-11-06 ("Activity rows still show `?`"): the
    /// world sync reads the PR of each push to a branch after the
    /// landings, and the feed read after it shows the size. A landing
    /// shows its merged PR's size. A failed read keeps the push unknown
    /// and is asked again after an hour; a push read with its PR is
    /// not asked again. A new push on the PR is, and its read gives an
    /// older push of the PR the newer size, as later.
    #[tokio::test(start_paused = true)]
    async fn activity_rows_get_their_pr_size_from_the_world_sync() {
        use crate::events::{PrRead, PushPr};
        use crate::landed::PrSize;
        fresh_clock();
        let (_dir, cache, state) = setup("activity-push-sizes").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let size = |additions| crate::cache::Size {
            additions,
            deletions: 3,
            changed_files: 2,
        };
        state.sizes.lock().unwrap().push_back(Ok(vec![PrSize {
            number: 42,
            size: Some(size(120)),
        }]));
        // The read of push 2 finds the PR at a later head, `7`: its push
        // is not in the activity feed yet.
        let read = |id: u64, head: char, additions| PushPr {
            event_key: format!("activity:{id}"),
            pr: Some(PrRead {
                number: 60,
                head_oid: o(head),
                size: Some(size(additions)),
            }),
        };
        state.push_prs.lock().unwrap().extend([
            Err(Error::Host {
                host: "github.com".into(),
                message: "HTTP 502".into(),
            }),
            Ok(vec![read(2, '7', 12)]),
            Ok(vec![read(4, '8', 20)]),
        ]);
        let runs = || {
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        };
        let quiet = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            runs();
        };
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let row = |feed: &crate::events::Feed, id: u64| {
            let key = format!("activity:{id}");
            feed.rows
                .iter()
                .find(|r| r.event.key == key)
                .map(|r| (r.pr, r.pr_size, r.pr_size_later))
                .unwrap_or_else(|| panic!("no {key} in {:?}", feed.rows))
        };

        let failed = activity_after_sync(&mut s).await;
        assert_eq!(
            row(&failed, 3),
            (Some(42), Some(size(120)), false),
            "a landing: its merged PR's size"
        );
        assert_eq!(row(&failed, 2), (None, None, false), "the read failed");

        // A failed read waits an hour (review of #430).
        quiet();
        tokio::time::advance(crate::events::FAILED_AGAIN[0]).await;
        let read_now = activity_after_sync(&mut s).await;
        assert_eq!(row(&read_now, 2), (Some(60), Some(size(12)), true));

        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(4, "push", "refs/heads/feature", '7', '8', MIN)],
                next: None,
                etag: Some("E2".into()),
            }));
        runs();
        let moved = activity_after_sync(&mut s).await;
        assert_eq!(
            row(&moved, 4),
            (Some(60), Some(size(20)), false),
            "its head"
        );
        assert_eq!(
            row(&moved, 2),
            (Some(60), Some(size(20)), true),
            "the newest"
        );

        quiet();
        activity_after_sync(&mut s).await;
        let keys =
            |ids: &[u64]| -> Vec<String> { ids.iter().map(|i| format!("activity:{i}")).collect() };
        assert_eq!(
            *state.push_pr_calls.lock().unwrap(),
            [keys(&[2]), keys(&[2]), keys(&[4])],
            "a failed read is asked again; a read one is not"
        );
    }

    const HOUR_AGO: Duration = Duration::from_secs(3_600);

    /// What the top line got so far (NEX-292).
    fn red_said(s: &Run) -> Vec<Vec<crate::ci::RedMain>> {
        s.seen
            .iter()
            .filter_map(|u| match u {
                Update::RedMains(red) => Some(red.clone()),
                _ => None,
            })
            .collect()
    }

    /// How often a main turned red, as the top line heard it (NEX-268).
    fn turned_red(s: &Run) -> usize {
        s.seen
            .iter()
            .filter(|u| matches!(u, Update::MainTurnedRed))
            .count()
    }

    /// NEX-292: a world sync that stores a red main tells the top line
    /// which repo and since when. A sync that changes nothing says
    /// nothing, also when it fails: the red branch stays. A green run on
    /// the tip takes it away.
    #[tokio::test(start_paused = true)]
    async fn the_top_line_hears_when_main_turns_red_and_green() {
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        // Workflow 2 was green before `c`: it turned red there.
        if let Some(Ok(RunsPage::Page { runs, .. })) = state.runs.lock().unwrap().front_mut() {
            runs.push(run(15, 2, 'b', "success", 110 * MIN));
        }
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        assert!(red_said(&s).is_empty(), "nothing is red before the sync");

        let first = landed_after_sync(&mut s).await;
        let tip = &first.rows[0];
        assert_eq!(tip.ci, crate::landed::Ci::Fail, "{tip:?}");
        assert_eq!(
            red_said(&s),
            [[crate::ci::RedMain {
                repo: tip.repo.clone(),
                since_ms: Some(tip.landed_at_ms),
                synced_at_ms: first.synced_at_ms,
            }]]
        );

        // No new events, and the runs read fails (no answer).
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        let failed = landed_after_sync(&mut s).await;
        assert_eq!(failed.failing, 1, "the failed read shows");
        assert_eq!(red_said(&s).len(), 1, "a failed read changes nothing");

        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![run(14, 2, 'c', "success", 40 * MIN)],
                last: true,
                etag: Some("R".into()),
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: Some("S".into()),
            }),
        ]);
        let green = landed_after_sync(&mut s).await;
        assert_eq!(green.rows[0].ci, crate::landed::Ci::Pass);
        let said = red_said(&s);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].is_empty(), "{said:?}");
        assert_eq!(turned_red(&s), 0, "the first read is no change");

        // NEX-268: the commit it was red at fails again: red, and no news.
        let same = Ok(ActivityPage::NotModified);
        state.activity.lock().unwrap().push_back(same);
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![run(16, 2, 'c', "failure", 30 * MIN)],
                last: true,
                etag: Some("R2".into()),
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: Some("S".into()),
            }),
        ]);
        let red = landed_after_sync(&mut s).await;
        assert_eq!(red.rows[0].ci, crate::landed::Ci::Fail);
        assert_eq!(red_said(&s).len(), 3);
        assert_eq!(turned_red(&s), 0);
    }

    /// NEX-268: main passed and a newer commit fails: the top line hears
    /// that it turned red, once, after the branch. That commit's CI runs
    /// again (the commit before it decides: passing) and fails again: no
    /// news. The next commit that fails after a pass is news.
    #[tokio::test(start_paused = true)]
    async fn the_top_line_hears_once_that_a_commit_turned_main_red() {
        fresh_clock();
        let (_dir, cache, state) = setup("main-turned-red").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        // Another process syncs the world.
        let far = clock() + 600_000;
        assert!(cache.claim_events(clock(), far, false).await.unwrap());
        store_main(&cache, 7, "success").await;
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        assert!(red_said(&s).is_empty());
        let half = HOUR_AGO / 2;
        for (c, attempt, conclusion, red, turned) in [
            ('c', 1, Some("failure"), 1, 1),
            ('c', 2, None, 0, 1),
            ('c', 2, Some("failure"), 1, 1),
            ('c', 3, Some("success"), 0, 1),
            ('d', 1, Some("failure"), 1, 2),
        ] {
            let (id, ago) = if c == 'c' { (30, half) } else { (31, half / 2) };
            store_tip(&cache, (7, id), c, (attempt, conclusion), ago).await;
            let said = red_said(&s).len();
            s.send(Command::Active).await;
            while red_said(&s).len() == said {
                s.until(|u| matches!(u, Update::RedMains(_))).await;
            }
            assert_eq!(red_said(&s).last().unwrap().len(), red, "{c} {attempt}");
            if turned > turned_red(&s) {
                s.until(|u| matches!(u, Update::MainTurnedRed)).await;
            }
            assert_eq!(turned_red(&s), turned, "{c} {attempt} {conclusion:?}");
        }
        let news: Vec<_> = s
            .seen
            .iter()
            .filter(|u| matches!(u, Update::RedMains(_) | Update::MainTurnedRed))
            .collect();
        for (i, u) in news.iter().enumerate() {
            if matches!(u, Update::MainTurnedRed) {
                assert!(
                    matches!(news[i - 1], Update::RedMains(r) if r.len() == 1),
                    "{news:?}"
                );
            }
        }
        assert!(clock() < far, "it waited for a world sync of its own");
    }

    /// NEX-321: the red badge and landed count only what the scope
    /// holds. A scope that hides the red repo takes the badge away at
    /// once; off, it is back.
    #[tokio::test(start_paused = true)]
    async fn the_red_badge_and_landed_follow_the_scope() {
        use crate::scope::Saved;
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains-scope").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        if let Some(Ok(RunsPage::Page { runs, .. })) = state.runs.lock().unwrap().front_mut() {
            runs.push(run(15, 2, 'b', "success", 110 * MIN));
        }
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let first = landed_after_sync(&mut s).await;
        assert_eq!(red_said(&s).len(), 1);
        assert!(!first.rows.is_empty());

        s.send(Command::Scope(Some(Saved::Typed("-org/app".into()))))
            .await;
        s.until(|u| matches!(u, Update::RedMains(r) if r.is_empty()))
            .await;
        s.send(Command::Landed {
            filter: Filter {
                limit: crate::landed::FEED_LIMIT,
                repo: None,
                since: crate::events::Since::Ago(Duration::from_secs(24 * 3600)),
            },
            pinned: None,
        })
        .await;
        let Update::Landed(hidden) = s.until(|u| matches!(u, Update::Landed(_))).await else {
            unreachable!()
        };
        assert!(hidden.rows.is_empty(), "{:?}", hidden.rows);
        assert_eq!(hidden.outside, 1);

        s.send(Command::Scope(None)).await;
        s.until(|u| matches!(u, Update::RedMains(r) if r.len() == 1))
            .await;
        // NEX-268: a scope is no news about the branch.
        s.send(Command::Active).await;
        s.world_synced().await;
        assert_eq!(turned_red(&s), 0);
    }

    /// NEX-292: CI that runs, or a commit with no run, says nothing about
    /// the branch: the top line hears nothing.
    #[tokio::test(start_paused = true)]
    async fn unknown_ci_never_reaches_the_top_line() {
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains-unknown").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let mut running = run(11, 1, 'c', "success", 50 * MIN);
        running.status = "in_progress".into();
        running.conclusion = None;
        state.runs.lock().unwrap().clear();
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![running],
                last: true,
                etag: Some("P".into()),
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: Some("Q".into()),
            }),
        ]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        let feed = landed_after_sync(&mut s).await;
        assert!(
            feed.rows
                .iter()
                .all(|r| !matches!(r.ci, crate::landed::Ci::Pass | crate::landed::Ci::Fail)),
            "{:?}",
            feed.rows
        );
        assert!(feed.total > 0);
        assert!(red_said(&s).is_empty());
    }

    /// NEX-292: while main stays red and syncs are healthy, the top line
    /// gets a newer sync time, so it never reads as stale; but not at each
    /// sync (15 s): at most once in 30 s.
    #[tokio::test(start_paused = true)]
    async fn healthy_syncs_keep_the_top_lines_time_new_without_an_update_each() {
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains-times").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        first_sync(&state);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        landed_after_sync(&mut s).await;
        const SYNCS: usize = 8;
        for _ in 0..SYNCS {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .runs
                .lock()
                .unwrap()
                .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
            s.send(Command::Active).await;
            s.world_synced().await;
        }
        s.drain();
        let said = red_said(&s);
        assert!(
            said.len() >= 3 && said.len() <= 1 + SYNCS / 2,
            "{} updates in {SYNCS} syncs",
            said.len()
        );
        let times: Vec<Option<i64>> = said.iter().map(|r| r[0].synced_at_ms).collect();
        assert!(times.windows(2).all(|t| t[0] < t[1]), "{times:?}");
    }

    /// A red tip of `repo` in `cache`, as a world sync stores it.
    async fn store_red(cache: &Cache, repo: u64) {
        store_main(cache, repo, "failure").await;
    }

    /// As `store_red`, with its run's conclusion.
    async fn store_main(cache: &Cache, repo: u64, conclusion: &str) {
        store_tip(cache, (repo, repo), 'b', (1, Some(conclusion)), HOUR_AGO).await;
    }

    /// Commit `c` of a repo's main, pushed `ago` as event and run `id`,
    /// with its run's attempt and conclusion.
    async fn store_tip(
        cache: &Cache,
        (repo, id): (u64, u64),
        c: char,
        (attempt, conclusion): (u32, Option<&str>),
        ago: Duration,
    ) {
        let at = clock() - ms_of(ago);
        let key = format!("activity:{id}");
        let mut main_run = run(id, 1, c, conclusion.unwrap_or("success"), ago);
        main_run.attempt = attempt;
        if conclusion.is_none() {
            main_run.status = "in_progress".into();
            main_run.conclusion = None;
        }
        // A pass needs GitHub's own answer (NEX-333).
        let rollups = crate::landed::RollupsRead {
            states: vec![crate::landed::RollupRead::found(
                o(c),
                Some(conclusion.unwrap_or("pending").to_uppercase()),
            )],
            ..Default::default()
        };
        let mut event = ev(id, "push", "refs/heads/main", 'a', c, ago);
        event.repo_db_id = repo;
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: repo,
                    events: vec![event],
                    etag: None,
                    complete_since_ms: Some(0),
                    not_modified: false,
                    older_cursor: None,
                },
                at,
                at,
            )
            .await
            .unwrap();
        cache
            .record_landed(
                crate::landed::RepoLanded {
                    repo_db_id: repo,
                    branch: Some("main".into()),
                    commits: vec![crate::landed::LandedCommit {
                        oid: o(c),
                        event_key: key.clone(),
                        position: 0,
                        headline: "Land".into(),
                        author_login: None,
                        pr: PrLink::None,
                        pr_facts: None,
                        reverts: None,
                    }],
                    events: vec![(key, crate::landed::EventState::Done)],
                    runs: vec![main_run],
                    push: None,
                    queue: None,
                    runs_full: false,
                    chain: None,
                    releases: None,
                    frontier: crate::landed::Frontier::Keep,
                    chain_below: None,
                    sizes: Vec::new(),
                    closes: Default::default(),
                    run_facts: Default::default(),
                    rollups,
                },
                at,
                at,
            )
            .await
            .unwrap();
    }

    /// A PR of repo `id`, numbered as the repo.
    fn in_repo(id: u64) -> PrRecord {
        let mut p = pr(id);
        p.repo.db_id = id;
        p.repo.node_id = format!("R_{id}");
        p.repo.full_name = format!("org/repo{id}");
        p
    }

    /// NEX-292: each red repo carries its own last sync, whatever the
    /// order of the world and of the red rows.
    #[tokio::test(start_paused = true)]
    async fn each_red_repo_has_its_own_sync_time() {
        fresh_clock();
        let dir = Dir::new("red-mains-own-time");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![in_repo(7), in_repo(8)], MIN).await;
        store_red(&cache, 7).await;
        tokio::time::sleep(MIN).await;
        store_red(&cache, 8).await;
        let red = cache.red_mains(vec![7, 8], clock()).await.unwrap().red;
        let time_of = |repo: &str| {
            red.iter()
                .find(|r| r.repo == repo)
                .and_then(|r| r.synced_at_ms)
                .expect("a stored time")
        };
        assert_eq!(red.len(), 2, "{red:?}");
        assert_eq!(time_of("org/repo8") - time_of("org/repo7"), ms_of(MIN));
    }

    /// Alice's cache holds `alice`, Bob's `bob`, each with a red tip in
    /// that repo. Returns what the top line got, in order.
    async fn two_accounts(name: &str, alice: u64, bob: u64) -> Vec<Vec<crate::ci::RedMain>> {
        let dir = Dir::new(name);
        let a = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
        seed(&a, vec![in_repo(alice)], 10 * MIN).await;
        store_red(&a, alice).await;
        let b = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        seed(&b, vec![in_repo(bob)], 10 * MIN).await;
        store_red(&b, bob).await;
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .push_back(found(vec![in_repo(bob)]));
        let (connect, _) = connects(vec![ok(&state, &b, "bob@github.com")]);
        let mut s = Run::start(Some((a, "alice@github.com".into())), connect);
        s.sync_done().await;
        let at = |want: &str| {
            kinds(&s.seen)
                .iter()
                .position(|k| k.starts_with(want))
                .unwrap_or(usize::MAX)
        };
        assert!(at("RedMains") < at("account bob"), "{:?}", kinds(&s.seen));
        red_said(&s)
    }

    /// NEX-292: the badge shows from the cache before any sync, and each
    /// account hears its own branches.
    #[tokio::test(start_paused = true)]
    async fn each_account_hears_its_own_red_branches_before_any_sync() {
        local(async {
            fresh_clock();
            let said = two_accounts("red-mains-switch", 7, 8).await;
            let repos: Vec<Vec<&str>> = said
                .iter()
                .map(|red| red.iter().map(|r| r.repo.as_str()).collect())
                .collect();
            assert_eq!(repos, [["org/repo7"], ["org/repo8"]]);
        })
        .await;
    }

    /// NEX-292: the front-end drops the old account's branches, so the
    /// same repo red in the next account is said again.
    #[tokio::test(start_paused = true)]
    async fn the_same_red_repo_in_the_next_account_is_said_again() {
        local(async {
            fresh_clock();
            let said = two_accounts("red-mains-same", 7, 7).await;
            assert_eq!(said.len(), 2, "{said:?}");
            assert_eq!(said[0], said[1]);
        })
        .await;
    }

    /// NEX-268: a main that passes in one account's cache and is red in
    /// the next account's did not turn red.
    #[tokio::test(start_paused = true)]
    async fn another_accounts_passing_main_is_no_read_before() {
        local(async {
            fresh_clock();
            let dir = Dir::new("main-turned-red-accounts");
            let a = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
            seed(&a, vec![in_repo(7)], 10 * MIN).await;
            store_main(&a, 7, "success").await;
            let mains = a.red_mains(vec![7], clock()).await.unwrap();
            assert_eq!(mains.passing, ["org/repo7"]);
            let b = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
            seed(&b, vec![in_repo(7)], 10 * MIN).await;
            store_red(&b, 7).await;
            let state = Arc::new(State::default());
            let answer = found(vec![in_repo(7)]);
            state.answers.lock().unwrap().push_back(answer);
            let (connect, _) = connects(vec![ok(&state, &b, "bob@github.com")]);
            let mut s = Run::start(Some((a, "alice@github.com".into())), connect);
            s.sync_done().await;
            assert_eq!(red_said(&s).len(), 1);
            assert_eq!(turned_red(&s), 0);
        })
        .await;
    }

    /// NEX-292: a world sync another process ran reaches the top line:
    /// this one holds no claim, so no sync of its own ends here.
    #[tokio::test(start_paused = true)]
    async fn a_world_sync_elsewhere_reaches_the_top_line() {
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains-elsewhere").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let far = clock() + 600_000;
        assert!(cache.claim_events(clock(), far, false).await.unwrap());
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        store_red(&cache, 7).await;
        s.send(Command::Active).await;
        s.until(|u| matches!(u, Update::RedMains(_))).await;
        assert!(clock() < far, "it waited for a world sync of its own");
    }

    /// NEX-292: what a resync stores reaches the top line when it ends,
    /// not at the held world sync's next tick.
    #[tokio::test(start_paused = true)]
    async fn a_resync_reaches_the_top_line() {
        fresh_clock();
        let (_dir, cache, state) = setup("red-mains-resync").await;
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let held = clock() + 600_000;
        assert!(cache.claim_events(clock(), held, false).await.unwrap());
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut s = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        s.sync_done().await;
        first_sync(&state);
        let asked = clock();
        s.send(Command::Resync(None)).await;
        s.until(|u| matches!(u, Update::RedMains(_))).await;
        assert!(clock() - asked < 1_000, "it waited for a later tick");
    }

    /// NEX-92: a resync reads a repo's events and landings again and swaps
    /// them in: the same history comes back, under a new cache ID, so
    /// agent cursors answer `cursor_gone` once. A resync that fails part
    /// way changes nothing.
    #[tokio::test(start_paused = true)]
    async fn a_resync_replaces_a_repos_history() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-resync").await;
        first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let oids = |f: &crate::landed::Feed| -> Vec<String> {
            f.rows.iter().map(|r| r.oid.clone()).collect()
        };
        let before = oids(&feed(&cache).await);
        assert!(!before.is_empty());
        let id = cache.cache_id().await.unwrap();

        // No answers from the host: the resync fails, nothing changes.
        let failed = crate::events::resync(&Fake(state.clone()), &cache, None, clock)
            .await
            .unwrap();
        assert!(failed[0].1.is_err(), "{failed:?}");
        assert_eq!(cache.cache_id().await.unwrap(), id);
        assert_eq!(oids(&feed(&cache).await), before);

        first_sync(&state);
        let done = crate::events::resync(&Fake(state.clone()), &cache, None, clock)
            .await
            .unwrap();
        let (name, result) = &done[0];
        assert_eq!(name, "org/app");
        assert_eq!(result.as_ref().unwrap().events, 3);
        assert_ne!(cache.cache_id().await.unwrap(), id, "cursors are gone");
        assert_eq!(oids(&feed(&cache).await), before, "the same history");
    }

    /// NEX-69: the merge `c` reverts the push `b`: `c` says what it
    /// reverts, `b` what reverted it. A commit off the stored branch is
    /// no link. A row stored before revert links makes "reverted by"
    /// unknown, never "none".
    #[tokio::test(start_paused = true)]
    async fn a_revert_links_both_landed_commits() {
        use crate::landed::RevertLink;
        fresh_clock();
        let (dir, cache, state) = setup("landed-revert").await;
        first_sync(&state);
        {
            let mut h = state.history.lock().unwrap();
            let page = h.front_mut().unwrap().as_mut().unwrap();
            page.commits[0].reverts = Some(o('b'));
            // `d` is on the feature branch, not the default branch.
            page.commits[2].reverts = Some(o('d'));
        }
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        let links: Vec<(char, RevertLink, RevertLink)> = f
            .rows
            .iter()
            .map(|r| {
                (
                    r.oid.chars().next().unwrap(),
                    r.reverts.clone(),
                    r.reverted_by.clone(),
                )
            })
            .collect();
        assert_eq!(
            links,
            [
                (
                    'c',
                    RevertLink::Commit {
                        oid: o('b'),
                        pr: PrLink::None
                    },
                    RevertLink::None
                ),
                (
                    'b',
                    RevertLink::None,
                    RevertLink::Commit {
                        oid: o('c'),
                        pr: PrLink::Pr(42)
                    }
                ),
            ]
        );
        // A row from before this step: nothing it names is known.
        let path = cache.path().to_owned();
        tokio::task::spawn_blocking(move || {
            rusqlite::Connection::open(path)
                .unwrap()
                .execute(
                    "UPDATE landed_commits SET reverts_known = 0, reverts_oid = NULL
                     WHERE oid = ?1",
                    [o('c')],
                )
                .unwrap();
        })
        .await
        .unwrap();
        let f = feed(&cache).await;
        assert_eq!(f.rows[0].reverts, RevertLink::Unknown);
        assert_eq!(f.rows[1].reverted_by, RevertLink::Unknown);
        drop(dir);
    }

    /// NEX-75: each world repo's CI retention is read once a day and kept
    /// with its rows; "no runs" past it reads unknown.
    #[tokio::test(start_paused = true)]
    async fn ci_retention_is_read_once_a_day() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-retention").await;
        first_sync(&state);
        state.retention.lock().unwrap().push_back(Ok(Some(30)));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.retention_calls.lock().unwrap().len(), 1);
        let f = feed(&cache).await;
        assert_eq!(f.rows[0].retention.days, Some(30));
        // The same day: not asked again.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.retention_calls.lock().unwrap().len(), 1);
        // 31 days on, a commit with no runs would be unknown.
        let mut row = f.rows[1].clone();
        row.ci = Ci::NoRuns;
        assert_eq!(
            row.ci_at(row.landed_at_ms + 29 * crate::ci::DAY_MS),
            Ci::NoRuns
        );
        assert_eq!(
            row.ci_at(row.landed_at_ms + 31 * crate::ci::DAY_MS),
            Ci::Unknown
        );
    }

    #[tokio::test(start_paused = true)]
    async fn landings_get_their_commits_prs_and_ci_and_a_poll_is_free() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed").await;
        first_sync(&state);
        // The runs' times: a later answer gives each run the same time.
        let t0 = clock();
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        let rows: Vec<(String, PrLink, Ci, Vec<String>, u32)> = f
            .rows
            .iter()
            .map(|r| (r.oid.clone(), r.pr, r.ci, r.failed.clone(), r.position))
            .collect();
        assert_eq!(
            rows,
            [
                (o('c'), PrLink::Pr(42), Ci::Fail, vec!["w2".to_owned()], 0),
                (o('b'), PrLink::None, Ci::Pass, vec![], 0),
            ]
        );
        assert_eq!((f.total, f.pending, f.unreached, f.gone), (2, 0, 0, 0));
        assert_eq!(f.rows[0].kind, "pr_merge");
        // The merged list reaches back past the oldest landing.
        let oldest = clock() - ms_of(120 * MIN) - ms_of(crate::events::OVERLAP);
        assert_eq!(*state.merged_calls.lock().unwrap(), [oldest]);
        assert_eq!(*state.commit_pr_calls.lock().unwrap(), [vec![o('b')]]);

        // Minutes later: no new events, both runs lists unchanged. No
        // history or PR query; the runs lists are asked with their ETags.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        tokio::time::sleep(5 * MIN).await;
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!((w.new_events, w.landed), (0, 0));
        assert_eq!(state.history_calls.lock().unwrap().len(), 1);
        let calls = state.runs_calls.lock().unwrap().clone();
        let etags: Vec<Option<String>> = calls[2..].iter().map(|c| c.4.clone()).collect();
        assert_eq!(etags, [Some("P".into()), Some("Q".into())]);
        assert_eq!(calls[0].0, "push");
        assert_eq!(calls[1].0, "merge_group");
        assert_eq!(feed(&cache).await.rows.len(), 2, "kept");

        // A 304 keeps the stored ETags for the next poll.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let calls = state.runs_calls.lock().unwrap().clone();
        let etags: Vec<Option<String>> = calls[4..].iter().map(|c| c.4.clone()).collect();
        assert_eq!(etags, [Some("P".into()), Some("Q".into())]);

        // NEX-91 (G5): run 12 failed, and someone re-ran it. A re-run keeps
        // its ID and its place, so page 1 still answers 304. 15 minutes
        // after the last full read, the lists are read again in full,
        // without their ETags, and the re-run's success shows.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        let at = |mut r: WorkflowRun, ago: Duration| {
            r.created_at_ms = t0 - ms_of(ago);
            r
        };
        let mut rerun = at(run(12, 2, 'c', "success", MIN), 50 * MIN);
        rerun.attempt = 2;
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![
                    at(run(11, 1, 'c', "success", MIN), 50 * MIN),
                    rerun,
                    at(run(13, 1, 'b', "success", MIN), 110 * MIN),
                ],
                last: true,
                etag: Some("P".into()),
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: Some("Q".into()),
            }),
        ]);
        tokio::time::sleep(6 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let calls = state.runs_calls.lock().unwrap().clone();
        let etags: Vec<Option<String>> = calls[6..].iter().map(|c| c.4.clone()).collect();
        assert_eq!(etags, [None, None], "read in full");
        assert_eq!(feed(&cache).await.rows[0].ci, Ci::Pass, "the re-run shows");
    }

    /// NEX-175: a first sync whose walk from the tip stops at the page cap.
    /// The push of `b` lies below the ten pages (`f` down to `4`): it is
    /// unreached, and `4` is where a later sync reads on.
    fn deep_first_sync(state: &State) {
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![
                    ev(2, "push", "refs/heads/main", 'e', 'f', 60 * MIN),
                    ev(1, "push", "refs/heads/main", 'a', 'b', 120 * MIN),
                ],
                next: None,
                etag: Some("E".into()),
            }));
        let chain = ['f', 'e', 'd', 'c', '9', '8', '7', '6', '5', '4', '3'];
        state
            .history
            .lock()
            .unwrap()
            .extend(chain.windows(2).map(|w| {
                Ok(MainHistory {
                    branch: "main".into(),
                    tip: o('f'),
                    commits: vec![commit(w[0], w[1])],
                    next: Some("older".into()),
                })
            }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('f'), PrLink::None)]));
        quiet_runs(state);
    }

    /// Both runs lists, unchanged.
    fn quiet_runs(state: &State) {
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
    }

    /// The history below `4`: `b` and the push before it.
    fn below_four() -> crate::landed::HistoryPage {
        crate::landed::HistoryPage {
            commits: vec![
                commit('4', '3'),
                commit('3', 'b'),
                commit('b', 'a'),
                commit('a', '0'),
            ],
            next: Some("deeper".into()),
        }
    }

    /// The stored chain, newest first, and the frontier.
    async fn chain_of(cache: &Cache) -> (Vec<char>, Option<char>) {
        let path = cache.path().to_owned();
        tokio::task::spawn_blocking(move || {
            let c = rusqlite::Connection::open(path).unwrap();
            let chain = c
                .prepare("SELECT oid FROM main_chain WHERE repo_db_id = 7 ORDER BY seq DESC")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|o| o.unwrap().chars().next().unwrap())
                .collect();
            let frontier: Option<String> = c
                .query_row(
                    "SELECT frontier_oid FROM landed_sync WHERE repo_db_id = 7",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            (chain, frontier.map(|f| f.chars().next().unwrap()))
        })
        .await
        .unwrap()
    }

    fn rows(f: &crate::landed::Feed) -> Vec<char> {
        f.rows
            .iter()
            .map(|r| r.oid.chars().next().unwrap())
            .collect()
    }

    /// NEX-175: a landing below the first walk's ten pages is mapped by a
    /// later sync, which reads on below the stored frontier. Its PR comes
    /// from a search over its merge time, and the chain grows under the
    /// stored one, so its release can be placed. Then nothing is left to
    /// read below.
    #[tokio::test(start_paused = true)]
    async fn a_landing_below_the_first_walk_is_mapped_by_a_later_sync() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below").await;
        deep_first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!(rows(&f), ['f']);
        assert_eq!(f.unreached, 1);
        let (chain, frontier) = chain_of(&cache).await;
        assert_eq!(chain.len(), 10);
        assert_eq!(frontier, Some('4'));

        // A later sync: no new event. It reads below `4` and maps `b`.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .below
            .lock()
            .unwrap()
            .push_back(Ok(Some(below_four())));
        state.between.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![MergedPr {
                number: 7,
                merge_oid: o('b'),
                facts: crate::landed::PrFacts {
                    title: "Old fix".into(),
                    author_login: Some("lena".into()),
                    author_kind: ngt_proto::AuthorKind::User,
                },
            }],
            complete: true,
        }));
        quiet_runs(&state);
        // Releases are read again: from the tip, which meets the chain.
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('f'),
            commits: vec![commit('f', 'e')],
            next: Some("older".into()),
        }));
        tokio::time::sleep(5 * MIN).await;
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(*state.below_calls.lock().unwrap(), [(o('4'), None)]);
        let between = state.between_calls.lock().unwrap().clone();
        let landed = clock() - ms_of(5 * MIN) - ms_of(120 * MIN);
        let overlap = ms_of(crate::events::OVERLAP);
        assert_eq!(between.len(), 1);
        assert_eq!(
            (between[0].1.as_str(), between[0].2, between[0].3),
            ("main", landed - overlap, landed + overlap)
        );
        assert!(!between[0].0.is_empty(), "the repo's name");
        assert_eq!(
            state.commit_pr_calls.lock().unwrap().len(),
            1,
            "all matched"
        );
        let f = feed(&cache).await;
        assert_eq!(rows(&f), ['f', 'b']);
        assert_eq!(f.rows[1].pr, PrLink::Pr(7));
        assert_eq!(f.rows[1].pr_facts.as_ref().unwrap().title, "Old fix");
        assert_eq!(f.unreached, 0);
        // The chain goes on under `4` down to `b`, the oldest landing.
        let (chain, frontier) = chain_of(&cache).await;
        assert_eq!(
            chain,
            ['f', 'e', 'd', 'c', '9', '8', '7', '6', '5', '4', '3', 'b']
        );
        assert_eq!(frontier, None);

        // Nothing waits below: no more reads there.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        quiet_runs(&state);
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.below_calls.lock().unwrap().len(), 1);
        assert_eq!(rows(&feed(&cache).await), ['f', 'b']);
    }

    /// NEX-175, as seen live on microsoft/vscode: the first sync maps every
    /// landing it has, and the chain is stored down to the oldest. Older
    /// events come later (the events read goes back 30 days over several
    /// syncs). The walk for them from the tip stops at the page cap below
    /// the stored chain: the chain goes on under it down to the frontier,
    /// so the frontier is stored, and the sync after maps the push below.
    #[tokio::test(start_paused = true)]
    async fn an_older_event_read_later_is_mapped_below_the_stored_chain() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-later").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(2, "push", "refs/heads/main", 'e', 'f', 60 * MIN)],
                next: None,
                etag: Some("E".into()),
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('f'),
            commits: vec![commit('f', 'e'), commit('e', 'd')],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('f'), PrLink::None)]));
        quiet_runs(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(chain_of(&cache).await, (vec!['f'], None), "pruned to `f`");

        // The older push of `b` arrives; the walk from the tip stops at
        // ten pages, at `4`.
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 7,
                    events: vec![ev(1, "push", "refs/heads/main", 'a', 'b', 120 * MIN)],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        deep_first_sync(&state);
        {
            let mut a = state.activity.lock().unwrap();
            a.clear();
            a.push_back(Ok(ActivityPage::NotModified));
        }
        state.merged.lock().unwrap().clear();
        state.commit_prs.lock().unwrap().clear();
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f'], 1));
        let (chain, frontier) = chain_of(&cache).await;
        assert_eq!(chain, ['f', 'e', 'd', 'c', '9', '8', '7', '6', '5', '4']);
        assert_eq!(frontier, Some('4'));

        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .below
            .lock()
            .unwrap()
            .push_back(Ok(Some(below_four())));
        state.between.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('b'), PrLink::None)]));
        quiet_runs(&state);
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('f'),
            commits: vec![commit('f', 'e')],
            next: Some("older".into()),
        }));
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f', 'b'], 0));
    }

    /// NEX-379, as seen live on oven-sh/bun: the first sync knows only a
    /// day of events (the newest 300), and the chain is pruned to the
    /// oldest landing it maps. An older event read later is mapped by a
    /// walk from the tip that leaves nothing behind. The chain goes on
    /// under the stored one down to that landing too: else it stays
    /// below the chain, and its CI streaks are not known.
    #[tokio::test(start_paused = true)]
    async fn an_older_landing_mapped_from_the_tip_goes_on_the_chain() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-older-on-chain").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(2, "push", "refs/heads/main", 'e', 'f', 60 * MIN)],
                next: None,
                etag: Some("E".into()),
            }));
        let page = || {
            Ok(MainHistory {
                branch: "main".into(),
                tip: o('f'),
                commits: vec![
                    commit('f', 'e'),
                    commit('e', 'd'),
                    commit('d', 'c'),
                    commit('c', 'b'),
                ],
                next: Some("older".into()),
            })
        };
        state.history.lock().unwrap().push_back(page());
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('f'), PrLink::None)]));
        quiet_runs(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(chain_of(&cache).await, (vec!['f'], None), "pruned to `f`");

        // The older push of `d` arrives; one page from the tip maps it.
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 7,
                    events: vec![ev(1, "push", "refs/heads/main", 'c', 'd', 120 * MIN)],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state.history.lock().unwrap().push_back(page());
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('d'), PrLink::None)]));
        quiet_runs(&state);
        tokio::time::sleep(5 * MIN).await;
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f', 'd'], 0));
        // Down to `d`, the oldest landing; `c` and `b` are pruned.
        assert_eq!(chain_of(&cache).await, (vec!['f', 'e', 'd'], None));

        // A new push of `g`: nothing it maps is below the chain, so it
        // adds no rows there. A release at `b`, under the chain, keeps
        // its place 0 (holds no landing); rows put under the chain would
        // make it not known again at each sync.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(3, "push", "refs/heads/main", 'f', 'g', 30 * MIN)],
                next: None,
                etag: Some("F".into()),
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('g'),
            commits: vec![
                commit('g', 'f'),
                commit('f', 'e'),
                commit('e', 'd'),
                commit('d', 'c'),
                commit('c', 'b'),
                commit('b', 'a'),
            ],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('g'), PrLink::None)]));
        quiet_runs(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(Ok(crate::landed::TagList {
                source: crate::landed::TagSource::Releases,
                tags: vec![crate::landed::Tag {
                    name: "v1.0".into(),
                    commit_oid: o('b'),
                    at_ms: clock() - ms_of(240 * MIN),
                    prerelease: false,
                }],
                complete_from_ms: crate::landed::tags_from(clock()),
            }));
        tokio::time::sleep(5 * MIN).await;
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(chain_of(&cache).await, (vec!['g', 'f', 'e', 'd'], None));
        let path = cache.path().to_owned();
        let place: Option<i64> = tokio::task::spawn_blocking(move || {
            rusqlite::Connection::open(path)
                .unwrap()
                .query_row(
                    "SELECT base_seq FROM release_tags WHERE repo_db_id = 7 AND name = 'v1.0'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(place, Some(0));
    }

    /// NEX-175: a failed read of releases on the first sync leaves no
    /// chain from releases. The walk's own chain is stored instead, so
    /// the frontier is kept and a later sync reads on.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_of_releases_still_keeps_the_frontier() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-tags").await;
        deep_first_sync(&state);
        state.tags.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let (chain, frontier) = chain_of(&cache).await;
        assert_eq!((chain.len(), frontier), (10, Some('4')));
    }

    /// The chain below `from`, one commit a page: `from` on the first
    /// page, then each next char.
    fn pages_below(chars: &[char]) -> Vec<Result<Option<crate::landed::HistoryPage>>> {
        chars
            .windows(2)
            .map(|w| {
                Ok(Some(crate::landed::HistoryPage {
                    commits: vec![commit(w[0], w[1])],
                    next: Some("deeper".into()),
                }))
            })
            .collect()
    }

    /// NEX-175: a push whose `before` is off the chain (a merge with the
    /// old tip as its second parent) runs off every read. The frontier
    /// moves on below it rather than reading the same pages each sync;
    /// the push stays unreached.
    #[tokio::test(start_paused = true)]
    async fn a_walk_that_never_ends_does_not_pin_the_frontier() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-pinned").await;
        deep_first_sync(&state);
        {
            let mut a = state.activity.lock().unwrap();
            let Some(Ok(ActivityPage::Page { events, .. })) = a.back_mut() else {
                unreachable!()
            };
            events[1] = ev(1, "push", "refs/heads/main", 'z', 'b', 120 * MIN);
        }
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let chars = ['4', '3', 'b', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n'];
        for (from, then) in [(0, 'b'), (2, 'o')] {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            quiet_runs(&state);
            let mut pages: Vec<char> = chars[from..].to_vec();
            pages.extend(['o', 'p', 'q']);
            state
                .below
                .lock()
                .unwrap()
                .extend(pages_below(&pages[..=MAX_PAGES]));
            tokio::time::sleep(5 * MIN).await;
            crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
                .await
                .unwrap();
            state.below.lock().unwrap().clear();
            assert_eq!(chain_of(&cache).await.1, Some(then));
        }
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f'], 1));
    }

    const MAX_PAGES: usize = crate::landed::MAX_HISTORY_PAGES;

    /// NEX-175: a sync that only reads below finds `b`, then reads the tip
    /// to check the frontier, even in a repo with no release to place. A
    /// force push replaced the whole chain: nothing found below is stored.
    /// A failed read of releases also leaves the finds for a later sync.
    #[tokio::test(start_paused = true)]
    async fn finds_below_are_checked_against_the_tip() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-check").await;
        deep_first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let tip = |page: MainHistory| {
            state.history.lock().unwrap().push_back(Ok(page));
        };
        let again = || {
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state
                .below
                .lock()
                .unwrap()
                .push_back(Ok(Some(below_four())));
            state.between.lock().unwrap().push_back(Ok(MergedPrs {
                prs: vec![],
                complete: true,
            }));
            state
                .commit_prs
                .lock()
                .unwrap()
                .push_back(Ok(vec![(o('b'), PrLink::None)]));
            quiet_runs(&state);
        };
        // The releases read fails: `b` waits, the frontier stays.
        again();
        tip(MainHistory {
            branch: "main".into(),
            tip: o('f'),
            commits: vec![commit('f', 'e')],
            next: Some("older".into()),
        });
        state.tags.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f'], 1));
        assert_eq!(chain_of(&cache).await.1, Some('4'));

        // The tip no longer meets the chain: a force push replaced it.
        again();
        tip(MainHistory {
            branch: "main".into(),
            tip: o('2'),
            commits: vec![
                commit('2', '1'),
                MainCommit {
                    parent: None,
                    ..commit('1', '0')
                },
            ],
            next: None,
        });
        tokio::time::sleep(20 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.below_calls.lock().unwrap().len(), 2);
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f'], 1));
        assert_eq!(chain_of(&cache).await, (vec!['2', '1'], None));
    }

    /// NEX-175: a failed read below the frontier fails the repo's landed
    /// sync, which the feed shows, and keeps everything: the event stays
    /// unreached, the frontier stays, and the next sync reads there again.
    /// A rate limit stops the whole sync and changes nothing.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_below_the_walk_keeps_the_frontier() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-fail").await;
        deep_first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let before = (feed(&cache).await, chain_of(&cache).await);
        for error in [
            Error::Host {
                host: "github.com".into(),
                message: "HTTP 502".into(),
            },
            Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 300,
            },
        ] {
            let stops = error.stops_all();
            state
                .activity
                .lock()
                .unwrap()
                .push_back(Ok(ActivityPage::NotModified));
            state.below.lock().unwrap().push_back(Err(error));
            tokio::time::sleep(5 * MIN).await;
            let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock).await;
            assert_eq!(w.is_err(), stops);
            if let Ok(w) = w {
                assert_eq!(w.failed.len(), 1, "the repo's landed sync failed");
            }
            let f = feed(&cache).await;
            assert_eq!(rows(&f), rows(&before.0));
            assert_eq!((f.unreached, f.failing), (1, 1));
            assert_eq!(chain_of(&cache).await, before.1);
        }
        assert_eq!(state.below_calls.lock().unwrap().len(), 2);
    }

    /// NEX-175: below the frontier, a page whose first parents were all
    /// committed over a day before the oldest unreached landing ends the
    /// walk: that push is not on the branch. It stays unreached, and no
    /// later sync reads there again.
    #[tokio::test(start_paused = true)]
    async fn a_walk_below_stops_at_commits_older_than_its_landings() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-old").await;
        deep_first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let old = clock() - ms_of(120 * MIN) - ms_of(crate::landed::DEEP_SLACK) - 1;
        let page = |at: i64| crate::landed::HistoryPage {
            commits: ['4', '3', '2']
                .windows(2)
                .map(|w| MainCommit {
                    committed_at_ms: Some(at),
                    ..commit(w[0], w[1])
                })
                .collect(),
            next: Some("deeper".into()),
        };
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        quiet_runs(&state);
        // One day before the landing: it could still be the push's.
        state
            .below
            .lock()
            .unwrap()
            .extend([Ok(Some(page(old + 2))), Ok(Some(page(old)))]);
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let calls = state.below_calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            [(o('4'), None), (o('4'), Some("deeper".into()))],
            "two pages, then the stop"
        );
        let f = feed(&cache).await;
        assert_eq!((rows(&f), f.unreached), (vec!['f'], 1));
        assert_eq!(chain_of(&cache).await.1, None);
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        quiet_runs(&state);
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.below_calls.lock().unwrap().len(), 2);
    }

    /// NEX-175: a force push that replaced the whole stored chain also
    /// replaced the frontier. What the walk below it found is not on the
    /// branch: nothing of it is stored, and the push stays unreached.
    #[tokio::test(start_paused = true)]
    async fn a_force_push_past_the_frontier_drops_what_was_found_below() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-below-force").await;
        deep_first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(3, "force_push", "refs/heads/main", 'f', '2', 30 * MIN)],
                next: None,
                etag: Some("E2".into()),
            }));
        // The new branch: `2` on `1`, a root. It meets no stored commit.
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('2'),
            commits: vec![
                commit('2', '1'),
                MainCommit {
                    parent: None,
                    ..commit('1', '0')
                },
            ],
            next: None,
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('2'), PrLink::None)]));
        state
            .below
            .lock()
            .unwrap()
            .push_back(Ok(Some(below_four())));
        state.between.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('b'), PrLink::None)]));
        quiet_runs(&state);
        tokio::time::sleep(5 * MIN).await;
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.below_calls.lock().unwrap().len(), 1, "it read below");
        let f = feed(&cache).await;
        assert_eq!(rows(&f), ['2', 'f']);
        assert_eq!(f.unreached, 1);
        assert_eq!(chain_of(&cache).await, (vec!['2'], None));
    }

    /// A repo where nothing landed in reach is read, not waiting: the
    /// view does not say "not all repos synced yet" for ever.
    #[tokio::test(start_paused = true)]
    async fn a_repo_with_nothing_landed_counts_as_synced() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-quiet").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(1, "push", "refs/heads/feature", 'a', 'b', MIN)],
                next: None,
                etag: None,
            }));
        // The first sync learns the default branch; nothing landed on it.
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('m'),
            commits: vec![commit('m', 'l')],
            next: Some("older".into()),
        }));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!((f.repos, f.unsynced, f.failing, f.pending), (1, 0, 0, 0));
        assert!(f.synced_at_ms.is_some());
        // Later syncs know the branch: a feature push needs no query.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        tokio::time::sleep(5 * MIN).await;
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(state.history_calls.lock().unwrap().len(), 1);
        assert!(
            state.runs_calls.lock().unwrap().is_empty(),
            "nothing landed"
        );
    }

    /// An event whose commits lie past the first history page is read
    /// from the next page, with the cursor.
    #[tokio::test(start_paused = true)]
    async fn history_is_read_until_every_landing_is_found() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-deep").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![
                    ev(3, "pr_merge", "refs/heads/main", 'b', 'c', 60 * MIN),
                    ev(1, "push", "refs/heads/main", 'a', 'b', 120 * MIN),
                ],
                next: None,
                etag: None,
            }));
        state.history.lock().unwrap().extend([
            Ok(MainHistory {
                branch: "main".into(),
                tip: o('c'),
                commits: vec![commit('c', 'b')],
                next: Some("p2".into()),
            }),
            Ok(MainHistory {
                branch: "main".into(),
                tip: o('c'),
                commits: vec![commit('b', 'a'), commit('a', '9')],
                next: Some("p3".into()),
            }),
        ]);
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('c'), PrLink::None), (o('b'), PrLink::None)]));
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: None,
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: None,
            }),
        ]);
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(
            *state.history_calls.lock().unwrap(),
            [None, Some("p2".to_owned())]
        );
        let oids: Vec<String> = feed(&cache).await.rows.into_iter().map(|r| r.oid).collect();
        assert_eq!(oids, [o('c'), o('b')]);
    }

    /// A failed sync stores nothing and keeps what is there; the feed
    /// says the repo is failing. A runs list that does not reach back to
    /// a landing leaves its CI unknown, not "no runs".
    #[tokio::test(start_paused = true)]
    async fn failures_keep_the_data_and_short_runs_lists_mean_unknown() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-fail").await;
        first_sync(&state);
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let before = feed(&cache).await;

        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(4, "push", "refs/heads/main", 'c', 'e', MIN)],
                next: None,
                etag: Some("E2".into()),
            }));
        state.history.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(w.failed.len(), 1);
        let after = feed(&cache).await;
        assert_eq!(after.rows, before.rows, "nothing lost");
        assert_eq!((after.failing, after.pending), (1, 1));

        // The next try maps the push. Five full pages of runs, all newer
        // than the push: with no run stored for e, its CI is unknown, not
        // "no runs". Runs stored earlier for c and b still count.
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('e'),
            commits: vec![commit('e', 'c'), commit('c', 'b')],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('e'), PrLink::Unknown)]));
        for page in 0..crate::landed::MAX_RUN_PAGES {
            let runs = (0..100)
                .map(|i| {
                    run(
                        1_000 + u64::from(page) * 100 + i,
                        9,
                        'f',
                        "success",
                        30 * SEC,
                    )
                })
                .collect();
            state.runs.lock().unwrap().push_back(Ok(RunsPage::Page {
                runs,
                last: false,
                etag: None,
            }));
        }
        state
            .runs
            .lock()
            .unwrap()
            .push_back(Ok(RunsPage::NotModified));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        let rows: Vec<(String, PrLink, Ci)> =
            f.rows.iter().map(|r| (r.oid.clone(), r.pr, r.ci)).collect();
        assert_eq!(
            rows,
            [
                (o('e'), PrLink::Unknown, Ci::Unknown),
                (o('c'), PrLink::Pr(42), Ci::Fail),
                (o('b'), PrLink::None, Ci::Pass),
            ],
            "the push list reaches back only 30 seconds"
        );
        assert_eq!((f.failing, f.pending), (0, 0));
    }

    fn tag(name: &str, at: char, ago: Duration) -> crate::landed::Tag {
        crate::landed::Tag {
            name: name.into(),
            commit_oid: o(at),
            at_ms: clock() - ms_of(ago),
            prerelease: name.contains("rc"),
        }
    }

    fn releases(tags: Vec<crate::landed::Tag>) -> Result<crate::landed::TagList> {
        Ok(crate::landed::TagList {
            source: crate::landed::TagSource::Releases,
            tags,
            complete_from_ms: 0,
        })
    }

    fn released(name: &str) -> crate::landed::Release {
        crate::landed::Release::Tag {
            name: name.into(),
            prerelease: name.contains("rc"),
        }
    }

    fn release_of(f: &crate::landed::Feed) -> Vec<(String, crate::landed::Release)> {
        f.rows
            .iter()
            .map(|r| (r.oid.clone(), r.release.clone()))
            .collect()
    }

    /// Nothing new since the last sync, but the releases are due.
    fn quiet_sync(state: &State, tip: char, commits: Vec<MainCommit>) {
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o(tip),
            commits,
            next: Some("older".into()),
        }));
    }

    /// NEX-65: a tag on the chain needs no compare; one off the chain is
    /// placed by its merge base; a name without a digit moves; the first
    /// release is the earliest that holds the commit. A tag seen at a new
    /// commit moves, and a placed tag is not compared again.
    #[tokio::test(start_paused = true)]
    async fn each_commit_gets_the_first_release_that_holds_it() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-releases").await;
        first_sync(&state);
        state.tags.lock().unwrap().push_back(releases(vec![
            // Earlier than rc.1: only its moving name keeps it out.
            tag("nightly", 'c', 50 * MIN),
            tag("v1.1.0-rc.1", 'r', 20 * MIN),
            tag("v1.0.0", 'b', 30 * MIN),
            // Published before the reach: it cannot hold a commit in it,
            // so it costs no compare.
            tag("v0.9.0", 'q', 40 * 24 * 60 * MIN),
        ]));
        state.bases.lock().unwrap().push_back(Ok(o('c')));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(
            release_of(&feed(&cache).await),
            [
                (o('c'), released("v1.1.0-rc.1")),
                (o('b'), released("v1.0.0")),
            ]
        );
        assert_eq!(*state.base_calls.lock().unwrap(), [(o('c'), o('r'))]);
        let from = clock() - ms_of(crate::landed::REACH) - 86_400_000;
        assert_eq!(*state.tags_calls.lock().unwrap(), [from]);

        // Fifteen minutes later the list is due again. v1.0.0 now points
        // at c: it moved, so it holds nothing; rc.1 keeps its place.
        // v0.9.1 points at a: a first parent below the stored chain, so it
        // holds no commit in reach and needs no compare.
        tokio::time::sleep(crate::landed::TAGS_EVERY).await;
        quiet_sync(
            &state,
            'c',
            vec![commit('c', 'b'), commit('b', 'a'), commit('a', '9')],
        );
        state.tags.lock().unwrap().push_back(releases(vec![
            tag("v1.1.0-rc.1", 'r', 35 * MIN),
            tag("v1.0.0", 'c', 45 * MIN),
            tag("v0.9.1", 'a', 70 * MIN),
        ]));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(
            release_of(&feed(&cache).await),
            [
                (o('c'), released("v1.1.0-rc.1")),
                (o('b'), released("v1.1.0-rc.1")),
            ]
        );
        assert_eq!(state.base_calls.lock().unwrap().len(), 1, "no new compare");

        // Later still, the same list: every release is placed, so no
        // history is read.
        tokio::time::sleep(crate::landed::TAGS_EVERY).await;
        let reads = state.history_calls.lock().unwrap().len();
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::NotModified));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        state.tags.lock().unwrap().push_back(releases(vec![
            tag("v1.1.0-rc.1", 'r', 65 * MIN),
            tag("v1.0.0", 'c', 75 * MIN),
            tag("v0.9.1", 'a', 100 * MIN),
        ]));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.history_calls.lock().unwrap().len(), reads);
        let f = feed(&cache).await;
        assert_eq!(f.releases_failing, 0);
        assert_eq!(
            release_of(&f),
            [
                (o('c'), released("v1.1.0-rc.1")),
                (o('b'), released("v1.1.0-rc.1")),
            ]
        );
    }

    /// Founder report 2026-11-06 (a private repo): each release is a merge
    /// of the last release and a commit of the branch, and the release
    /// line is merged back. Its merge base with the tip is the release
    /// itself, off the first-parent chain. Its history places it: the
    /// newest chain commit in it, proved by one compare with the next one
    /// up. Before, each such release held nothing, and every commit
    /// showed "unreleased".
    #[tokio::test]
    async fn a_release_merged_back_is_placed_by_its_history() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-release-line").await;
        first_sync(&state);
        // c landed 60 minutes ago and b 120; the chain is c, b, a.
        state.tags.lock().unwrap().push_back(releases(vec![
            tag("v2", 'r', 20 * MIN),
            tag("v1", 'q', 90 * MIN),
        ]));
        state.bases.lock().unwrap().extend([
            // v2: merged back, so it is its own merge base. c is the top.
            Ok(o('r')),
            // v1: its own merge base too; it does not hold c.
            Ok(o('q')),
            Ok(o('b')),
        ]);
        state.ancestors.lock().unwrap().extend([
            Ok(Some(vec![o('r'), o('c'), o('q'), o('b'), o('a')])),
            Ok(Some(vec![o('q'), o('p'), o('b'), o('a')])),
        ]);
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(
            release_of(&feed(&cache).await),
            [(o('c'), released("v2")), (o('b'), released("v1"))]
        );
        assert_eq!(
            *state.base_calls.lock().unwrap(),
            [(o('c'), o('r')), (o('c'), o('q')), (o('q'), o('c'))]
        );
        assert_eq!(*state.ancestor_calls.lock().unwrap(), [o('r'), o('q')]);
    }

    /// Each answer `place` can give, and what each costs. The chain is c
    /// (3), b (2), a (1); 9 is a first parent read below it.
    #[tokio::test]
    async fn a_release_off_the_chain_is_placed_only_when_proved() {
        fresh_clock();
        let (_dir, _cache, state) = setup("landed-place").await;
        let (a, b, c, nine) = (o('a'), o('b'), o('c'), o('9'));
        let seqs: std::collections::HashMap<&str, i64> =
            [(c.as_str(), 3), (b.as_str(), 2), (a.as_str(), 1)].into();
        let on = crate::landed::Chain {
            by_seq: seqs.iter().map(|(o, s)| (*s, *o)).collect(),
            first: [c.as_str(), b.as_str(), a.as_str(), nine.as_str()].into(),
            seqs,
        };
        let empty = crate::landed::Chain {
            seqs: Default::default(),
            by_seq: Default::default(),
            first: Default::default(),
        };
        let fake = Fake(state.clone());
        let place = async |on: &crate::landed::Chain<'_>| {
            crate::landed::place(&fake, 7, "R_7", &c, &o('t'), on).await
        };
        let answer = |bases: Vec<char>, ancestors: Option<Option<Vec<char>>>| {
            state.base_calls.lock().unwrap().clear();
            state.ancestor_calls.lock().unwrap().clear();
            state
                .bases
                .lock()
                .unwrap()
                .extend(bases.into_iter().map(|x| Ok(o(x))));
            if let Some(list) = ancestors {
                state
                    .ancestors
                    .lock()
                    .unwrap()
                    .push_back(Ok(list.map(|l| l.into_iter().map(o).collect())));
            }
        };
        let calls = || {
            (
                state.base_calls.lock().unwrap().len(),
                state.ancestor_calls.lock().unwrap().len(),
            )
        };
        // Its merge base is on the chain: one compare.
        answer(vec!['b'], None);
        assert_eq!(place(&on).await.unwrap(), Some(2));
        assert_eq!(calls(), (1, 0));
        // A first parent below the chain holds nothing in it.
        answer(vec!['9'], None);
        assert_eq!(place(&on).await.unwrap(), Some(0));
        assert_eq!(calls(), (1, 0));
        // Off the chain: its newest chain commit is b, and it does not
        // hold c.
        answer(vec!['t', 'b'], Some(Some(vec!['t', 's', 'b', 'a'])));
        assert_eq!(place(&on).await.unwrap(), Some(2));
        assert_eq!(
            *state.base_calls.lock().unwrap().last().unwrap(),
            (o('t'), c.clone())
        );
        assert_eq!(calls(), (2, 1));
        // Two best merge bases (a criss-cross merge): GitHub names m, off
        // the chain, which holds only a. The release itself holds b, so
        // its own history is read and the proof goes with it.
        answer(vec!['m', 'b'], Some(Some(vec!['t', 'm', 'b', 'a'])));
        assert_eq!(place(&on).await.unwrap(), Some(2));
        assert_eq!(*state.ancestor_calls.lock().unwrap(), [o('t')]);
        assert_eq!(
            *state.base_calls.lock().unwrap(),
            [(c.clone(), o('t')), (o('t'), c.clone())]
        );
        // It holds c after all (clock skew hid it): not known.
        answer(vec!['t', 'c'], Some(Some(vec!['t', 's', 'b', 'a'])));
        assert_eq!(place(&on).await.unwrap(), None);
        // The top of the chain needs no proof.
        answer(vec!['t'], Some(Some(vec!['t', 'c', 'b'])));
        assert_eq!(place(&on).await.unwrap(), Some(3));
        assert_eq!(calls(), (1, 1));
        // No chain commit among its newest ancestors, and it does not hold
        // the lowest: it holds none.
        answer(vec!['t', '8'], Some(Some(vec!['t', 's', '8'])));
        assert_eq!(place(&on).await.unwrap(), Some(0));
        assert_eq!(
            *state.base_calls.lock().unwrap().last().unwrap(),
            (o('t'), a.clone())
        );
        // It holds the lowest: its chain commits are further down. Not
        // known.
        answer(vec!['t', 'a'], Some(Some(vec!['t', 's'])));
        assert_eq!(place(&on).await.unwrap(), None);
        // The host has no such commit.
        answer(vec!['t'], Some(None));
        assert_eq!(place(&on).await.unwrap(), None);
        // No chain stored: nothing it could hold, and no history read.
        answer(vec!['t'], None);
        assert_eq!(place(&empty).await.unwrap(), Some(0));
        assert_eq!(calls(), (1, 0));
        // A failed read fails the placement, and the list with it.
        answer(vec!['t'], None);
        state
            .ancestors
            .lock()
            .unwrap()
            .push_back(Err(Error::Internal("down".into())));
        assert!(place(&on).await.is_err());
    }

    /// One sync places at most `PLACES_PER_SYNC` releases off the chain,
    /// newest first; the rest stay not known until the next read places
    /// them. A release on the chain costs nothing and is never held back.
    #[tokio::test(start_paused = true)]
    async fn releases_off_the_chain_are_placed_a_few_per_sync() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-place-cap").await;
        first_sync(&state);
        let n = crate::landed::PLACES_PER_SYNC;
        // Releases off the chain that hold b, published after b landed
        // (120 minutes ago), newest first: the oldest is the last placed.
        // The newest is on the chain.
        let list = |ago: u32| {
            let mut tags = vec![tag("v2.0", 'c', (ago - n as u32 - 1) * MIN)];
            tags.extend(
                (0..=n)
                    .rev()
                    .map(|i| tag(&format!("v1.{i}"), 'q', (ago - i as u32) * MIN)),
            );
            tags
        };
        state.tags.lock().unwrap().push_back(releases(list(100)));
        state
            .bases
            .lock()
            .unwrap()
            .extend((0..n).map(|_| Ok(o('b'))));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.base_calls.lock().unwrap().len(), n);
        // b: v1.0 (the oldest) is not placed, so the first release that
        // holds it is not known.
        assert_eq!(
            release_of(&feed(&cache).await)[1],
            (o('b'), crate::landed::Release::Unknown)
        );

        tokio::time::sleep(crate::landed::TAGS_EVERY).await;
        quiet_sync(
            &state,
            'c',
            vec![commit('c', 'b'), commit('b', 'a'), commit('a', '9')],
        );
        state.tags.lock().unwrap().push_back(releases(list(85)));
        state.bases.lock().unwrap().push_back(Ok(o('b')));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(state.base_calls.lock().unwrap().len(), n + 1);
        assert_eq!(
            *state.base_calls.lock().unwrap().last().unwrap(),
            (o('c'), o('q'))
        );
        assert_eq!(
            release_of(&feed(&cache).await)[1],
            (o('b'), released("v1.0"))
        );
    }

    /// "Unreleased" needs a list read after the landing. A failed read
    /// keeps the stored list and says so; a commit that landed after the
    /// last good read is unknown.
    #[tokio::test(start_paused = true)]
    async fn unreleased_needs_a_good_read_and_a_failed_one_keeps_the_last() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-unreleased").await;
        first_sync(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.0.0", 'a', 180 * MIN)]));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        let f = feed(&cache).await;
        assert_eq!(
            release_of(&f),
            [
                (o('c'), crate::landed::Release::NotYet),
                (o('b'), crate::landed::Release::NotYet),
            ]
        );
        assert_eq!(f.releases_failing, 0);

        // A push lands e; the list fails to read. The CI and the commit
        // are stored; c and b keep their answer, e is unknown.
        tokio::time::sleep(5 * MIN).await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(4, "push", "refs/heads/main", 'c', 'e', MIN)],
                next: None,
                etag: Some("E2".into()),
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('e'),
            commits: vec![commit('e', 'c'), commit('c', 'b')],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('e'), PrLink::None)]));
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![run(21, 1, 'e', "success", 30 * SEC)],
                last: true,
                etag: None,
            }),
            Ok(RunsPage::NotModified),
        ]);
        state.tags.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        assert_eq!(
            release_of(&f),
            [
                (o('e'), crate::landed::Release::Unknown),
                (o('c'), crate::landed::Release::NotYet),
                (o('b'), crate::landed::Release::NotYet),
            ]
        );
        assert_eq!(f.rows[0].ci, Ci::Pass, "the rest is stored");
        assert_eq!((f.releases_failing, f.failing), (1, 0));
    }

    /// A force push drops the chain above the commit it starts from, and
    /// tags placed there are placed again: c left the branch, so its
    /// release is unknown; v1.1.0 still holds b by ancestry.
    #[tokio::test(start_paused = true)]
    async fn a_force_push_places_the_tags_above_it_again() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-force").await;
        first_sync(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.1.0", 'c', 10 * MIN)]));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert_eq!(
            release_of(&feed(&cache).await)[0],
            (o('c'), released("v1.1.0"))
        );

        tokio::time::sleep(5 * MIN).await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(5, "force_push", "refs/heads/main", 'c', 'x', MIN)],
                next: None,
                etag: Some("E3".into()),
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('x'),
            commits: vec![commit('x', 'b'), commit('b', 'a')],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('x'), PrLink::None)]));
        state
            .runs
            .lock()
            .unwrap()
            .extend([Ok(RunsPage::NotModified), Ok(RunsPage::NotModified)]);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.1.0", 'c', 15 * MIN)]));
        state.bases.lock().unwrap().push_back(Ok(o('b')));
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        assert_eq!(*state.base_calls.lock().unwrap(), [(o('x'), o('c'))]);
        assert_eq!(
            release_of(&feed(&cache).await),
            [
                (o('x'), crate::landed::Release::NotYet),
                (o('c'), crate::landed::Release::Unknown),
                (o('b'), released("v1.1.0")),
            ]
        );
    }

    /// A merged PR as a detail fetch stores it, with the host's merge
    /// commit.
    async fn merged(cache: &Cache, number: u64, merge: Option<char>) {
        let mut d = detail_of(number, "SUCCESS");
        d.pr.state = PrState::Merged;
        d.merge_oid = merge.map(o);
        cache.record_pr_detail(clock(), d).await.unwrap();
    }

    /// NEX-51: a merged PR's view holds its commits on the default branch
    /// with their CI and release, found by its number or by the host's
    /// merge commit. A merged PR not in the landed history has none; an
    /// open PR has no landing at all.
    #[tokio::test(start_paused = true)]
    async fn a_merged_pr_shows_where_it_landed() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-pr").await;
        first_sync(&state);
        state
            .tags
            .lock()
            .unwrap()
            .push_back(releases(vec![tag("v1.0.0", 'c', 10 * MIN)]));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        // #42 is c's PR in the landed history; the host names b as #43's
        // merge commit, though the landed history found no PR for b.
        merged(&cache, 42, Some('c')).await;
        merged(&cache, 43, Some('b')).await;
        merged(&cache, 44, None).await;
        let landing = |n| {
            let cache = cache.clone();
            async move { cache.get_pr(pr_id(n)).await.unwrap().unwrap().landing }
        };
        let l = landing(42).await.expect("merged");
        let rows: Vec<(String, Ci, crate::landed::Release)> = l
            .commits
            .iter()
            .map(|r| (r.oid.clone(), r.ci, r.release.clone()))
            .collect();
        assert_eq!(rows, [(o('c'), Ci::Fail, released("v1.0.0"))]);
        assert_eq!((l.branch.as_deref(), l.synced), (Some("main"), true));
        let l = landing(43).await.expect("merged");
        assert_eq!(l.commits.len(), 1);
        assert_eq!(l.commits[0].oid, o('b'));
        assert!(landing(44).await.expect("merged").commits.is_empty());
        assert_eq!(landing(1).await, None, "open");
    }

    /// A rebase merge lands several commits of one PR: all are its, newest
    /// first.
    #[tokio::test(start_paused = true)]
    async fn a_rebase_merge_shows_each_commit_it_landed() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-rebase").await;
        first_sync(&state);
        // b's PR is #42 too: the host associates both commits with it.
        state.commit_prs.lock().unwrap().clear();
        state
            .commit_prs
            .lock()
            .unwrap()
            .push_back(Ok(vec![(o('b'), PrLink::Pr(42))]));
        crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        merged(&cache, 42, Some('c')).await;
        let l = cache.get_pr(pr_id(42)).await.unwrap().unwrap().landing;
        let oids: Vec<String> = l
            .expect("merged")
            .commits
            .into_iter()
            .map(|r| r.oid)
            .collect();
        assert_eq!(oids, [o('c'), o('b')]);
    }

    /// NEX-68: a red workflow on a landed commit says what changed since
    /// it was last green (commits without a run join the range), and
    /// where it was green again. A workflow that is green stays quiet.
    #[tokio::test(start_paused = true)]
    async fn a_red_commit_shows_the_changes_since_the_last_green_run() {
        fresh_clock();
        let (_dir, cache, state) = setup("landed-red").await;
        state
            .activity
            .lock()
            .unwrap()
            .push_back(Ok(ActivityPage::Page {
                events: vec![ev(1, "push", "refs/heads/main", 'a', 'e', 60 * MIN)],
                next: None,
                etag: None,
            }));
        state.history.lock().unwrap().push_back(Ok(MainHistory {
            branch: "main".into(),
            tip: o('e'),
            commits: vec![
                commit('e', 'd'),
                commit('d', 'c'),
                commit('c', 'b'),
                commit('b', 'a'),
                commit('a', '9'),
            ],
            next: Some("older".into()),
        }));
        state.merged.lock().unwrap().push_back(Ok(MergedPrs {
            prs: vec![],
            complete: true,
        }));
        state.commit_prs.lock().unwrap().push_back(Ok(vec![
            (o('e'), PrLink::Pr(9)),
            (o('d'), PrLink::Pr(8)),
            (o('c'), PrLink::None),
            (o('b'), PrLink::Pr(6)),
        ]));
        // Workflow 2: green on b, cancelled on c (no result), red on d,
        // green on e.
        state.runs.lock().unwrap().extend([
            Ok(RunsPage::Page {
                runs: vec![
                    run(21, 2, 'b', "success", 50 * MIN),
                    run(25, 2, 'c', "cancelled", 45 * MIN),
                    run(22, 2, 'd', "failure", 40 * MIN),
                    run(23, 2, 'e', "success", 30 * MIN),
                    run(24, 1, 'd', "success", 40 * MIN),
                ],
                last: true,
                etag: None,
            }),
            Ok(RunsPage::Page {
                runs: vec![],
                last: true,
                etag: None,
            }),
        ]);
        let w = crate::events::sync_world(&Fake(state.clone()), &cache, &[], clock)
            .await
            .unwrap();
        assert!(w.failed.is_empty(), "{:?}", w.failed);
        let f = feed(&cache).await;
        let d = f.rows.iter().find(|r| r.oid == o('d')).expect("d landed");
        assert_eq!(d.ci, Ci::Fail);
        assert_eq!(
            d.red,
            [crate::landed::RedWorkflow {
                name: "w2".into(),
                red_since: None,
                last_green: Some(o('b')),
                runs_from_ms: d.red[0].runs_from_ms,
                changes: vec![
                    crate::landed::Change {
                        oid: o('d'),
                        pr: PrLink::Pr(8),
                    },
                    crate::landed::Change {
                        oid: o('c'),
                        pr: PrLink::None,
                    },
                ],
                changes_total: 2,
                green_again: Some(o('e')),
                green_on_retry: None,
                still_red: false,
                // NEX-162: it turned red here, so it is red since d landed.
                first_red_at_ms: Some(d.landed_at_ms),
            }]
        );
        assert!(d.red[0].runs_from_ms.is_some());
        assert!(
            f.rows
                .iter()
                .filter(|r| r.oid != o('d'))
                .all(|r| r.red.is_empty())
        );
    }
}

/// NEX-261: a sync of the review-requested search reads when my review
/// was asked, 25 PRs per query, and stores it; another section reads
/// none. A failed read keeps the sync, and the rows show no wait.
#[tokio::test(start_paused = true)]
async fn a_sync_of_my_review_requests_reads_when_they_were_asked() {
    use crate::provider::{Asked, ReviewAsks};
    fresh_clock();
    let dir = Dir::new("asks-sync");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let queue = Section::review_queue();
    let mine = crate::next::Source::Mine.section();
    let keys = vec![queue.key.clone(), mine.key.clone()];
    let state = Arc::new(State::default());
    let fake = Fake(state.clone());
    // As a list read stores them: with their details.
    let listed = |n: u64| {
        let mut p = pr(n);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: None,
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        p
    };
    let prs: Vec<PrRecord> = (1..=30).map(listed).collect();
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(prs.clone()), found(prs.clone()), found(prs)]);
    let asks = |n: u64, at: i64| ReviewAsks {
        node_id: format!("PR_{n}"),
        open: Some(vec![Asked::Login("me".into())]),
        events: vec![(Asked::Login("me".into()), at)],
        older: false,
    };
    state.asks.lock().unwrap().extend([
        // The newest first; an answer for a PR not asked is dropped. #29
        // asks two teams; I am in one of them (NEX-273).
        Ok(vec![
            asks(30, 111),
            asks(1, 99),
            ReviewAsks {
                node_id: "PR_29".into(),
                open: Some(vec![
                    Asked::Team("org/a".into()),
                    Asked::Team("org/b".into()),
                ]),
                events: vec![
                    (Asked::Team("org/a".into()), 50),
                    (Asked::Team("org/b".into()), 70),
                ],
                older: false,
            },
        ]),
        Err(Error::Internal("the read failed".into())),
    ]);
    state
        .teams
        .lock()
        .unwrap()
        .push_back(Ok(Some(vec!["org/b".into()])));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(*state.teams_calls.lock().unwrap(), ["me"], "once per read");
    let calls = state.asks_calls.lock().unwrap().clone();
    assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [25, 5]);
    assert_eq!(calls[0][0], "PR_30", "most recently updated first");
    let view = cache.section(queue.key.clone(), 100).await.unwrap();
    let asked = |n: u64| {
        let p = view.prs.iter().find(|p| p.id.number == n).unwrap();
        p.details.as_ref().and_then(|d| d.asked_at_ms)
    };
    assert_eq!(asked(30), Some(111));
    assert_eq!(asked(29), Some(70), "through my team");
    assert_eq!(asked(28), None, "not in the answer");
    assert_eq!(asked(1), None, "its read failed");
    let error = |cache: &Cache| {
        let (cache, key) = (cache.clone(), queue.key.clone());
        async move {
            cache
                .section(key, 1)
                .await
                .unwrap()
                .sync
                .unwrap()
                .asks_error
        }
    };
    assert!(error(&cache).await.is_some(), "the section says why");
    sync_section(&fake, &cache, &mine, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(state.asks_calls.lock().unwrap().len(), 2, "mine reads none");

    // A failed read keeps what is stored; a read that works clears the
    // reason.
    state
        .answers
        .lock()
        .unwrap()
        .push_back(found((1..=30).map(listed).collect()));
    state
        .asks
        .lock()
        .unwrap()
        .push_back(Err(Error::Internal("the read failed".into())));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    let view = cache.section(queue.key.clone(), 100).await.unwrap();
    let kept = view.prs.iter().find(|p| p.id.number == 30).unwrap();
    assert_eq!(kept.details.as_ref().unwrap().asked_at_ms, Some(111));
    assert!(error(&cache).await.is_some());
    state
        .answers
        .lock()
        .unwrap()
        .push_back(found((1..=30).map(listed).collect()));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(error(&cache).await, None, "read again");
}

/// NEX-261 (founder 2026-11-02): a sync of the review-requested or the
/// reviewed-by-me search reads what changed since my review of its rows
/// whose head moved since: 25 PRs per query, the most recently updated
/// first. A row shows what was read only for its head, my review and its
/// update. A failed read keeps what is stored and says why; a rate limit
/// stops the sync and changes nothing stored.
#[tokio::test(start_paused = true)]
async fn a_sync_reads_what_changed_since_my_reviews() {
    use crate::provider::SinceMyReview;
    use crate::review::{Dismissal, ReviewedAt, Since};
    fresh_clock();
    let dir = Dir::new("since-sync");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let queue = Section::review_queue();
    let reviewed = crate::next::Source::Reviewed.section();
    let mine = crate::next::Source::Mine.section();
    let keys = vec![queue.key.clone(), reviewed.key.clone(), mine.key.clone()];
    let state = Arc::new(State::default());
    let fake = Fake(state.clone());
    let (old, new) = ("a".repeat(40), "b".repeat(40));
    // Odd PRs: I reviewed `old` and the head is `new`. #1: I reviewed the
    // head. Even PRs: I never reviewed them.
    let listed = |n: u64| {
        let mut p = pr(n);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: Some((n % 2 == 1).then(|| ReviewedAt {
                commit_oid: if n == 1 { new.clone() } else { old.clone() },
                submitted_at_ms: 10,
            })),
            review_decision: None,
            ci_state: None,
            head_sha: Some(new.clone()),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        p
    };
    let prs: Vec<PrRecord> = (1..=60).map(listed).collect();
    let since = |n: u64, commits, forced| SinceMyReview {
        node_id: format!("PR_{n}"),
        head_oid: new.clone(),
        review_oid: old.clone(),
        review_at_ms: 10,
        review_state: if n == 57 { "DISMISSED" } else { "APPROVED" }.into(),
        dismissed_from: (n == 57).then(|| "APPROVED".to_owned()),
        dismissed_by_push: (n == 57).then_some(true),
        commits,
        forced,
        forced_more: false,
    };
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(prs.clone()), found(prs.clone())]);
    state.since_my.lock().unwrap().extend([
        // The newest first; an answer for a PR not asked is dropped.
        Ok(vec![
            since(59, Some(3), 0),
            since(57, Some(1), 0),
            since(2, Some(9), 0),
        ]),
        Err(Error::Internal("the read failed".into())),
    ]);
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    let calls = state.since_my_calls.lock().unwrap().clone();
    // 29 odd PRs moved since my review (#1 did not), in two queries.
    assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [25, 4]);
    assert_eq!(calls[0][0], "PR_59", "most recently updated first");
    assert!(calls.concat().iter().all(|id| id != "PR_1" && id != "PR_2"));
    let shown = |cache: &Cache, n: u64| {
        let (cache, key) = (cache.clone(), queue.key.clone());
        async move {
            let view = cache.section(key, 100).await.unwrap();
            let p = view.prs.iter().find(|p| p.id.number == n).unwrap().clone();
            p.details.and_then(|d| d.since)
        }
    };
    assert_eq!(
        shown(&cache, 59).await,
        Some(Since {
            commits: Some(3),
            forced: 0,
            forced_more: false,
            dismissed: None,
        })
    );
    assert_eq!(
        shown(&cache, 57).await.and_then(|s| s.dismissed),
        Some(Dismissal {
            was_approval: Some(true),
            by_push: Some(true),
        })
    );
    assert_eq!(shown(&cache, 3).await, None, "its read failed");
    assert_eq!(shown(&cache, 2).await, None, "not asked");
    let error = |cache: &Cache| {
        let (cache, key) = (cache.clone(), queue.key.clone());
        async move {
            cache
                .section(key, 1)
                .await
                .unwrap()
                .sync
                .unwrap()
                .since_error
        }
    };
    assert!(error(&cache).await.is_some(), "the section says why");
    // Read for this head and update: not due again; my own PRs read none.
    sync_section(&fake, &cache, &mine, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(
        state.since_my_calls.lock().unwrap().len(),
        2,
        "mine reads none"
    );

    // A rate limit stops the sync and changes nothing stored.
    state.answers.lock().unwrap().push_back(found(prs.clone()));
    state
        .since_my
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 300,
        }));
    let failure = sync_section(&fake, &cache, &reviewed, &keys, clock, 0)
        .await
        .unwrap_err();
    assert!(matches!(failure.error, Error::RateLimited { .. }));
    assert_eq!(shown(&cache, 59).await.map(|s| s.commits), Some(Some(3)));

    // A new head: what was read is for another one, so it shows nothing
    // until it is read again. The limit is over.
    tokio::time::advance(301 * SEC).await;
    let mut moved = prs;
    for p in &mut moved {
        p.updated_at_ms += 1;
        p.details.as_mut().unwrap().head_sha = Some("c".repeat(40));
    }
    state.answers.lock().unwrap().push_back(found(moved));
    state.since_my.lock().unwrap().push_back(Ok(Vec::new()));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(shown(&cache, 59).await, None, "another head");
}

/// NEX-261 (founder 2026-11-02): a sync of any of `:next`'s searches
/// reads the issues its rows close, 25 PRs per query, the most recently
/// updated first, and then the checks of the PRs in a group only (two
/// open PRs or more on one issue). A row shows a read only for its
/// update. A failed chunk keeps what is stored and says why; a read is
/// due again after 30 minutes, as another PR can link the issue; a rate
/// limit stops the sync and changes nothing stored.
#[tokio::test(start_paused = true)]
async fn a_sync_reads_the_issues_its_rows_close() {
    use crate::links::{Issue, LinkingPr, Links};
    use crate::provider::IssueLinks;
    fresh_clock();
    let dir = Dir::new("links-sync");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let queue = Section::review_queue();
    let mine = crate::next::Source::Mine.section();
    let keys = vec![queue.key.clone(), mine.key.clone()];
    let state = Arc::new(State::default());
    let fake = Fake(state.clone());
    let listed = |n: u64| {
        let mut p = pr(n);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: None,
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        p
    };
    let prs: Vec<PrRecord> = (1..=30).map(listed).collect();
    let linking = |id: &str, number: u64| LinkingPr {
        node_id: id.into(),
        repo: "o/r".into(),
        number,
        title: format!("Fix {number}"),
        author: Some("someone".into()),
        author_kind: ngt_proto::AuthorKind::User,
        draft: false,
        created_at_ms: 10,
        review: Some(None),
        ci: None,
    };
    let issue = |number: u64, prs: Vec<LinkingPr>| Issue {
        repo: "o/r".into(),
        number,
        prs,
        more: false,
    };
    let links = |n: u64, issues: Vec<Issue>| IssueLinks {
        node_id: format!("PR_{n}"),
        links: Links {
            issues,
            more_issues: false,
        },
    };
    state.answers.lock().unwrap().push_back(found(prs.clone()));
    // The newest first. #30 is in a group with #99, which is not in the
    // queue; #29 alone closes its issue; the others close none.
    let mut first = vec![
        links(
            30,
            vec![issue(7, vec![linking("PR_30", 30), linking("PR_99", 99)])],
        ),
        links(29, vec![issue(8, vec![linking("PR_29", 29)])]),
    ];
    first.extend((6..=28).map(|n| links(n, vec![])));
    state
        .links
        .lock()
        .unwrap()
        .extend([Ok(first), Err(Error::Internal("the read failed".into()))]);
    state.rollups.lock().unwrap().push_back(Ok(vec![
        ("PR_30".into(), Some(Some(CiState::Failure))),
        ("PR_99".into(), Some(None)),
    ]));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    let calls = state.links_calls.lock().unwrap().clone();
    assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [25, 5]);
    assert_eq!(calls[0][0], "PR_30", "most recently updated first");
    assert_eq!(
        state.rollups_calls.lock().unwrap().clone(),
        [vec!["PR_30".to_owned(), "PR_99".to_owned()]],
        "the checks of a group's PRs only"
    );
    let shown = |cache: &Cache, n: u64| {
        let (cache, key) = (cache.clone(), queue.key.clone());
        async move {
            let view = cache.section(key, 100).await.unwrap();
            let p = view.prs.iter().find(|p| p.id.number == n).unwrap().clone();
            p.details.and_then(|d| d.links).map(|(l, _)| l)
        }
    };
    let group = shown(&cache, 30).await.expect("read");
    let ci: Vec<_> = group.issues[0].prs.iter().map(|p| p.ci).collect();
    assert_eq!(ci, [Some(Some(CiState::Failure)), Some(None)]);
    assert_eq!(
        shown(&cache, 28).await,
        Some(Links::default()),
        "none: read"
    );
    assert_eq!(shown(&cache, 3).await, None, "its chunk failed");
    let error = |cache: &Cache, key: String| {
        let cache = cache.clone();
        async move {
            cache
                .section(key, 1)
                .await
                .unwrap()
                .sync
                .unwrap()
                .links_error
        }
    };
    assert!(error(&cache, queue.key.clone()).await.is_some(), "says why");

    // The next sync reads only what failed, and clears the error.
    state.answers.lock().unwrap().push_back(found(prs.clone()));
    sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap();
    let calls = state.links_calls.lock().unwrap().clone();
    assert_eq!(calls[2].len(), 5, "{calls:?}");
    assert_eq!(error(&cache, queue.key.clone()).await, None);
    assert!(
        shown(&cache, 30).await.is_some(),
        "an empty answer drops nothing"
    );

    // After 30 minutes, every row is due again: another PR may link it.
    tokio::time::advance(std::time::Duration::from_secs(31 * 60)).await;
    state.answers.lock().unwrap().push_back(found(prs.clone()));
    state
        .links
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 300,
        }));
    let failure = sync_section(&fake, &cache, &queue, &keys, clock, 0)
        .await
        .unwrap_err();
    assert!(matches!(failure.error, Error::RateLimited { .. }));
    assert_eq!(state.links_calls.lock().unwrap()[3].len(), 25);
    assert!(shown(&cache, 30).await.is_some(), "a rate limit keeps it");

    // A new update: the read is for another one, so it shows nothing
    // until it is read again.
    let mut moved = prs;
    for p in &mut moved {
        p.updated_at_ms += 1;
    }
    tokio::time::advance(std::time::Duration::from_secs(600)).await;
    state.answers.lock().unwrap().push_back(found(moved));
    sync_section(&fake, &cache, &mine, &keys, clock, 0)
        .await
        .unwrap();
    assert_eq!(shown(&cache, 30).await, None, "another update");
}

/// NEX-89, #658: a sync reads the waiting workflows of every head whose
/// CI needs it, newest first, 10 PRs per query, also past 60: no row ends
/// as passing with no answer. The list says "expected" while workflows
/// wait. Then at most 60 heads that
/// still wait are read again. A failed read keeps the rows and the sync.
#[tokio::test(start_paused = true)]
async fn a_sync_reads_the_workflows_that_wait_for_approval() {
    local(async {
        fresh_clock();
        let dir = Dir::new("waiting-sync");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let head = "a".repeat(40);
        let passing = |n: u64| {
            let mut p = pr(n);
            p.details = Some(PrDetails {
                stack: None,
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: Some(CiState::Success),
                head_sha: Some(head.clone()),
                ci_known: true,
                head_at_ms: None,
                review_known: true,
                opinions: None,
                size: None,
                mergeable: None,
            });
            p
        };
        let prs: Vec<PrRecord> = (1..=62).map(passing).collect();
        let read = |n: u64, waiting| crate::provider::Waiting {
            node_id: format!("PR_{n}"),
            head_sha: head.clone(),
            ci_state: Some(CiState::Success),
            ci_known: true,
            waiting: Some(waiting),
        };
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .extend((0..4).map(|_| found(prs.clone())));
        let first: Vec<_> = (53..=62).map(|n| read(n, u64::from(n != 61))).collect();
        state.waiting.lock().unwrap().push_back(Ok(first));
        *state.waiting_of.lock().unwrap() =
            Some((1..=62).map(|n| (format!("PR_{n}"), 1)).collect());
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;

        let calls = state.waiting_calls.lock().unwrap().clone();
        assert_eq!(
            calls.iter().map(Vec::len).collect::<Vec<_>>(),
            [10, 10, 10, 10, 10, 10, 2]
        );
        assert_eq!(calls[0][0], "PR_62", "most recently updated first");
        let ci = |v: &SectionView, n: u64| {
            let p = v.prs.iter().find(|p| p.id.number == n).unwrap();
            p.details.as_ref().unwrap().ci(clock())
        };
        let known = |s| crate::ci::CiNow::Known(Some(s));
        assert_eq!(ci(last_section(&run.seen), 62), known(CiState::Expected));
        assert_eq!(ci(last_section(&run.seen), 61), known(CiState::Success));
        for n in 1..=52 {
            assert_eq!(ci(last_section(&run.seen), n), known(CiState::Expected));
        }

        // Next sync: the heads that still wait.
        state.waiting.lock().unwrap().push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "the read failed".into(),
        }));
        run.sync_done().await;
        let calls = state.waiting_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 8, "the failed read ends this round");
        assert_eq!(calls[7][0], "PR_62");
        assert!(!calls[7].iter().any(|a| a == "PR_61"), "61 was read");
        assert_eq!(ci(last_section(&run.seen), 62), known(CiState::Expected));
        assert!(!kinds(&run.seen).iter().any(|k| k.starts_with("Blocked")));
        // NEX-104: the section says why.
        let why = |seen: &[Update]| last_section(seen).sync.clone().unwrap().waiting_error;
        assert!(
            why(&run.seen).is_some_and(|w| w.contains("the read failed")),
            "{:?}",
            why(&run.seen)
        );
        // A good read clears it. All but one still wait: at most 60 are
        // read again.
        let before = state.waiting_calls.lock().unwrap().len();
        run.sync_done().await;
        assert_eq!(why(&run.seen), None);
        let calls = state.waiting_calls.lock().unwrap().clone();
        let again: Vec<usize> = calls[before..].iter().map(Vec::len).collect();
        assert_eq!(again, [10, 10, 10, 10, 10, 10]);
    })
    .await;
}

/// A connected session whose section lists `n` passing PRs, with no check
/// stored; each check takes `delay`.
fn unchecked_session(name: &str, n: u64, delay: Duration) -> (Run, Arc<State>, Cache, Dir) {
    fresh_clock();
    unchecked_session_of(name, n, delay)
}

/// The same, with the sections the test set.
fn unchecked_session_of(name: &str, n: u64, delay: Duration) -> (Run, Arc<State>, Cache, Dir) {
    let dir = Dir::new(name);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let listed = |n| {
        let mut p = waiting_pr(n);
        // A known head and base: its file list is due.
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        p
    };
    *state.fallback.lock().unwrap() = Some((1..=n).map(listed).collect());
    *state.waiting_of.lock().unwrap() = Some(std::collections::HashMap::new());
    *state.waiting_delay.lock().unwrap() = delay;
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    (run, state, cache, dir)
}

/// Wait until `state` was asked for `n` approval checks.
async fn checks_reach(state: &State, n: usize) {
    for _ in 0..10_000 {
        if state.waiting_calls.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no check {n}");
}

/// #658 review: a query that fails for its own heads leaves them, and the
/// next ones are read: before, the order is fixed, so one bad query kept
/// every later row "not checked" for ever. The section says why.
#[tokio::test(start_paused = true)]
async fn one_bad_check_does_not_keep_the_later_rows() {
    let (mut run, state, _cache, _dir) = unchecked_session("bad-check", 35, Duration::ZERO);
    state.waiting.lock().unwrap().push_back(Err(Error::Host {
        host: "github.com".into(),
        message: "a bad shape".into(),
    }));
    run.sync_done().await;
    let calls = state.waiting_calls.lock().unwrap().clone();
    assert_eq!(
        calls.iter().map(Vec::len).collect::<Vec<_>>(),
        [10, 10, 10, 5]
    );
    let last = last_section(&run.seen);
    assert_eq!(unknown_and_passing(last), (10, 25));
    let why = last.sync.as_ref().unwrap().waiting_error.clone();
    assert!(why.is_some_and(|w| w.contains("a bad shape")));
}

/// #658 review: a PR whose suites ask too much, or that is gone, is
/// "not counted" for its head: the next sync does not ask again.
#[tokio::test(start_paused = true)]
async fn a_pr_the_host_never_answers_for_is_asked_once() {
    let (mut run, state, _cache, _dir) = unchecked_session("uncounted", 3, Duration::ZERO);
    *state.waiting_uncounted.lock().unwrap() = vec!["PR_2".into()];
    run.sync_done().await;
    let ci = |v: &SectionView, n: u64| {
        let p = v.prs.iter().find(|p| p.id.number == n).unwrap();
        p.details.as_ref().unwrap().ci(clock())
    };
    use crate::ci::{CiNow, Why};
    assert_eq!(
        ci(last_section(&run.seen), 2),
        CiNow::Unknown(Why::NotCounted)
    );
    assert_eq!(
        ci(last_section(&run.seen), 1),
        CiNow::Known(Some(CiState::Success))
    );
    run.sync_done().await;
    assert_eq!(state.waiting_calls.lock().unwrap().len(), 1);
}

/// #658 review: heads the host leaves out of its answers (hidden, mid
/// push, too slow) go last and one query of them a sync: they keep no
/// other head back.
#[tokio::test(start_paused = true)]
async fn heads_with_no_answer_go_last() {
    let (mut run, state, _cache, _dir) = unchecked_session("left-out", 40, Duration::ZERO);
    // The newest 15: first in the order.
    let left: Vec<String> = (26..=40).map(|n| format!("PR_{n}")).collect();
    *state.waiting_left_out.lock().unwrap() = left.clone();
    run.sync_done().await;
    assert_eq!(unknown_and_passing(last_section(&run.seen)), (15, 25));
    let from = state.waiting_calls.lock().unwrap().len();
    // Six heads are new, one of them of a PR left out before: a new head
    // is asked with the others.
    let moved = |n: u64| {
        let mut p = waiting_pr(n);
        if n <= 5 || n == 40 {
            p.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
        }
        p
    };
    *state.fallback.lock().unwrap() = Some((1..=40).map(moved).collect());
    *state.waiting_left_out.lock().unwrap() = left[1..].to_vec();
    run.sync_done().await;
    let calls = state.waiting_calls.lock().unwrap()[from..].to_vec();
    assert_eq!(calls.iter().map(Vec::len).collect::<Vec<_>>(), [6, 10]);
    let old = |n: &&String| left.contains(n);
    assert_eq!(calls[0].iter().filter(old).collect::<Vec<_>>(), ["PR_40"]);
}

/// #658 review: a host that keeps timing out ends the checks of a sync:
/// what it answered is stored, and the section says why.
#[tokio::test(start_paused = true)]
async fn a_host_that_times_out_ends_the_checks() {
    let (mut run, state, _cache, _dir) = unchecked_session("check-slow", 40, Duration::ZERO);
    *state.waiting_left_out.lock().unwrap() = vec!["PR_40".into()];
    // One of a first query ends nothing; the next one of the sync does.
    let slow = || Error::Host {
        host: "github.com".into(),
        message: "the query took too long".into(),
    };
    state
        .waiting_timeouts
        .lock()
        .unwrap()
        .extend([vec![slow()], vec![slow()]]);
    run.sync_done().await;
    assert_eq!(state.waiting_calls.lock().unwrap().len(), 2);
    let last = last_section(&run.seen);
    assert_eq!(unknown_and_passing(last), (21, 19));
    let why = last.sync.as_ref().unwrap().waiting_error.clone();
    assert!(why.is_some_and(|w| w.contains("took too long")));
    // The next sync goes on with the others, then asks again.
    run.sync_done().await;
    let calls = state.waiting_calls.lock().unwrap().clone();
    assert_eq!(
        calls[2..].iter().map(Vec::len).collect::<Vec<_>>(),
        [10, 10, 1]
    );
}

/// #658 review: the section's other reads come after the first 60 heads,
/// not after hundreds; a sync asks for at most 300, and the next one goes
/// on.
#[tokio::test(start_paused = true)]
async fn a_long_check_comes_last_and_ends_at_its_cap() {
    let (mut run, state, _cache, _dir) = unchecked_session("check-cap", 320, Duration::ZERO);
    run.sync_done().await;
    let names: Vec<&str> = state
        .lanes
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| *m)
        .collect();
    let files = names
        .iter()
        .position(|m| *m == "pr_files")
        .expect("file lists");
    let before = names[..files]
        .iter()
        .filter(|m| **m == "waiting_workflows")
        .count();
    assert_eq!(before, 6, "60 heads first");
    let asked = |state: &State| {
        state
            .waiting_calls
            .lock()
            .unwrap()
            .iter()
            .map(Vec::len)
            .sum::<usize>()
    };
    assert_eq!(asked(&state), 300);
    assert_eq!(unknown_and_passing(last_section(&run.seen)), (20, 300));
    run.sync_done().await;
    assert_eq!(asked(&state), 320);
    assert_eq!(unknown_and_passing(last_section(&run.seen)), (0, 320));
}

/// #658 review: the checks hold the only sync slot. A section the user
/// shows, and `r`, wait for the check that runs, not for the rest.
#[tokio::test(start_paused = true)]
async fn the_users_next_sync_does_not_wait_for_the_checks() {
    for show in [true, false] {
        let name = format!("check-slot-{show}");
        fresh_clock();
        two_sections();
        let dir = Dir::new(&name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some((1..=250).map(waiting_pr).collect());
        *state.waiting_of.lock().unwrap() = Some(std::collections::HashMap::new());
        *state.waiting_delay.lock().unwrap() = Duration::from_millis(1_200);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        // In the rest of the checks, past the first 60 heads.
        checks_reach(&state, 8).await;
        let searches =
            || state.lanes_of("search_prs").len() + state.lanes_of("search_prs_paged").len();
        let before = searches();
        run.send(if show {
            Command::Show(1)
        } else {
            Command::Refresh
        })
        .await;
        let asked = clock();
        while searches() == before {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(clock() - asked < 30_000, "the slot stays held");
        }
        assert!(
            clock() - asked <= 1_500,
            "{name}: waited {} ms",
            clock() - asked
        );
        // The sync that `r` started checks the rest.
        if !show {
            run.sync_done().await;
            run.sync_done().await;
            assert_eq!(unknown_and_passing(last_section(&run.seen)), (0, 250));
        }
    }
}

/// #658 review: while a round of `R` is left, its sections check their
/// first 60 heads, and do not hold the slot with the rest; the last one
/// checks the rest. An `r` pressed meanwhile waits for no check of it.
#[tokio::test(start_paused = true)]
async fn a_round_of_syncs_checks_the_rest_in_its_last_section() {
    fresh_clock();
    two_sections();
    let (mut run, state, _cache, _dir) =
        unchecked_session_of("check-round", 250, Duration::from_millis(1_200));
    checks_reach(&state, 8).await;
    let from = state.lanes.lock().unwrap().len();
    run.send(Command::SyncSections).await;
    for _ in 0..3 {
        run.sync_done().await;
    }
    // Both sections hold the same PRs. The checks after each search.
    let checks = |from: usize| -> Vec<usize> {
        let lanes = state.lanes.lock().unwrap()[from..].to_vec();
        lanes
            .split(|(m, _)| m.starts_with("search_prs"))
            .skip(1)
            .map(|l| l.iter().filter(|(m, _)| *m == "waiting_workflows").count())
            .collect()
    };
    let all = checks(from);
    assert_eq!(all[0], 6, "{all:?}");
    assert!(all[1] >= 10, "{all:?}");
}

/// #658 review: `r` pressed while a round's section runs waits for no
/// check of the round's last section.
#[tokio::test(start_paused = true)]
async fn r_in_a_round_waits_for_no_check_of_its_last_section() {
    fresh_clock();
    two_sections();
    let (mut run, state, _cache, _dir) =
        unchecked_session_of("check-round-r", 250, Duration::from_millis(1_200));
    checks_reach(&state, 8).await;
    let searches = || state.lanes_of("search_prs").len();
    let before = searches();
    run.send(Command::SyncSections).await;
    while searches() == before {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The first section of the round runs its checks.
    tokio::time::sleep(SEC).await;
    run.send(Command::Refresh).await;
    for _ in 0..3 {
        run.sync_done().await;
    }
    let lanes = state.lanes.lock().unwrap().clone();
    let checks: Vec<usize> = lanes
        .split(|(m, _)| m.starts_with("search_prs"))
        .skip(before + 1)
        .map(|l| l.iter().filter(|(m, _)| *m == "waiting_workflows").count())
        .collect();
    assert!(checks[0] <= 2, "{checks:?}");
    assert_eq!(checks[1], 0, "{checks:?}");
}

/// #658 review: a head with no answer is asked for again also when it is
/// alone on a page of the walk, and when more heads still wait than one
/// sync reads.
#[tokio::test(start_paused = true)]
async fn a_head_with_no_answer_is_asked_for_in_every_sync() {
    for (n, waits) in [(41, 0), (81, 1)] {
        let name = format!("again-{n}");
        let (mut run, state, _cache, _dir) = unchecked_session(&name, n, Duration::ZERO);
        *state.page_gap.lock().unwrap() = Duration::from_secs(2);
        let newest = format!("PR_{n}");
        *state.waiting_left_out.lock().unwrap() = vec![newest.clone()];
        *state.waiting_of.lock().unwrap() =
            Some((1..n).map(|n| (format!("PR_{n}"), waits)).collect());
        let asked = || {
            let calls = state.waiting_calls.lock().unwrap().concat();
            calls.iter().filter(|c| **c == newest).count()
        };
        run.sync_done().await;
        assert_eq!(asked(), 1, "{n}");
        run.sync_done().await;
        assert_eq!(asked(), 2, "{n}");
    }
}

/// #658 review: the stored failure of the checks goes only after a read
/// that worked, or when none is due: a sync that reads nothing (the user
/// wants the slot) says nothing new.
#[tokio::test(start_paused = true)]
async fn a_failed_check_is_said_until_one_works() {
    fresh_clock();
    let dir = Dir::new("check-said");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let key = Section::review_queue().key;
    seed(&cache, vec![waiting_pr(1)], SEC).await;
    cache
        .record_waiting_error(key.clone(), Some("it failed".into()))
        .await
        .unwrap();
    let said = async || {
        let view = cache.section(key.clone(), 1).await.unwrap();
        view.sync.unwrap().waiting_error
    };
    Approvals::new().record(&cache, &key, clock).await.unwrap();
    assert_eq!(said().await.as_deref(), Some("it failed"), "no read");
    let mut read = Approvals::new();
    assert!(read.next(&cache, &key, clock, 60).await.is_some(), "due");
    read.record(&cache, &key, clock).await.unwrap();
    assert!(said().await.is_some(), "due, not read");
    let answered = crate::provider::Waiting {
        node_id: "PR_1".into(),
        head_sha: "a".repeat(40),
        ci_state: Some(CiState::Success),
        ci_known: true,
        waiting: Some(0),
    };
    cache.record_waiting(clock(), vec![answered]).await.unwrap();
    let mut read = Approvals::new();
    assert!(read.next(&cache, &key, clock, 60).await.is_none());
    read.record(&cache, &key, clock).await.unwrap();
    assert_eq!(said().await, None, "none is due");
}

/// #658 review: a rate limit another process stores ends the checks, and
/// is not stored again (its end would move).
#[tokio::test(start_paused = true)]
async fn the_checks_end_at_a_rate_limit_another_process_stored() {
    let (mut run, state, cache, dir) =
        unchecked_session("check-held", 100, Duration::from_millis(1_200));
    checks_reach(&state, 3).await;
    let other = Cache::open(&dir.0, &owner()).unwrap();
    let until = clock() + 600_500;
    other.hold_events(until).await.unwrap();
    run.sync_done().await;
    assert_eq!(state.waiting_calls.lock().unwrap().len(), 3);
    assert_eq!(cache.world_hold().await.unwrap(), Some(until));
    let why = last_section(&run.seen).sync.clone().unwrap().waiting_error;
    assert!(why.is_some_and(|w| w.contains("rate limited")));
    assert!(
        state.lanes_of("pr_files").is_empty(),
        "nothing more is sent"
    );
}

/// #658 review: each query asks what the cache says is due then: heads
/// another process checked meanwhile are not asked again.
#[tokio::test(start_paused = true)]
async fn the_checks_skip_what_another_process_checked() {
    let (mut run, state, _cache, dir) =
        unchecked_session("check-shared", 40, Duration::from_millis(1_200));
    checks_reach(&state, 2).await;
    let other = Cache::open(&dir.0, &owner()).unwrap();
    let read = |n: u64| crate::provider::Waiting {
        node_id: format!("PR_{n}"),
        head_sha: "a".repeat(40),
        ci_state: Some(CiState::Success),
        ci_known: true,
        waiting: Some(0),
    };
    let reads = (1..=20).map(read).collect();
    other.record_waiting(clock(), reads).await.unwrap();
    run.sync_done().await;
    let asked: Vec<String> = state.waiting_calls.lock().unwrap().concat();
    assert_eq!(asked.len(), 20, "{asked:?}");
    assert_eq!(unknown_and_passing(last_section(&run.seen)), (0, 40));
}

/// NEX-154: the rows show as soon as the search is stored, while the
/// waiting workflows are still read. A head with no answer says "not checked",
/// never "passing". A failed read changes no stored row.
#[tokio::test(start_paused = true)]
async fn rows_show_before_the_waiting_workflows_are_read() {
    local(async {
        fresh_clock();
        let dir = Dir::new("waiting-early");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut p = pr(1);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        let state = Arc::new(State::default());
        state
            .answers
            .lock()
            .unwrap()
            .push_back(found(vec![p, pr(2)]));
        let (release, held) = oneshot::channel();
        *state.waiting_gate.lock().unwrap() = Some(held);
        let (started, at_waiting) = oneshot::channel();
        *state.waiting_started.lock().unwrap() = Some(started);
        state
            .waiting
            .lock()
            .unwrap()
            .push_back(Err(Error::Internal("the read failed".into())));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        // The read of waiting workflows is held: these rows came first.
        let early = run
            .until(|u| matches!(u, Update::Section(v) if !v.prs.is_empty()))
            .await;
        let Update::Section(early) = early else {
            unreachable!()
        };
        assert_eq!(numbers(&early), [2, 1]);
        let ci = |v: &SectionView, n: u64| {
            let p = v.prs.iter().find(|p| p.id.number == n).unwrap();
            p.details.as_ref().unwrap().ci(clock())
        };
        assert_eq!(
            ci(&early, 1),
            crate::ci::CiNow::Unknown(crate::ci::Why::NotChecked)
        );
        let key = Section::review_queue().key;
        // The session stored the list and now reads waiting workflows.
        at_waiting.await.unwrap();
        let stored = cache.section(key.clone(), 10).await.unwrap().prs;
        release.send(()).unwrap();
        run.sync_done().await;
        assert_eq!(state.waiting_calls.lock().unwrap().len(), 1);
        assert_eq!(cache.section(key, 10).await.unwrap().prs, stored);
        // The last update is the stored one, and says why it may be wrong.
        let last = last_section(&run.seen);
        assert_eq!(
            ci(last, 1),
            crate::ci::CiNow::Unknown(crate::ci::Why::NotChecked),
            "#658: the read failed, so it is still not known"
        );
        assert!(last.sync.as_ref().unwrap().waiting_error.is_some());
    })
    .await;
}

/// NEX-104: a rate limit on the waiting-workflow read holds the next sync
/// of every section, here and in other processes, as after a search.
#[tokio::test(start_paused = true)]
async fn a_rate_limited_waiting_read_holds_the_sections() {
    local(async {
        fresh_clock();
        let dir = Dir::new("waiting-rate-limit");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut p = pr(1);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        let state = Arc::new(State::default());
        // A partial search leaves one member unseen. Its follow-up state
        // read must also wait after the waiting-workflow rate limit.
        seed(&cache, vec![p.clone(), pr(2)], MIN).await;
        state.answers.lock().unwrap().push_back(Ok(SearchResult {
            prs: vec![p],
            total: 2,
            complete: false,
            hidden: None,
            read_all: false,
        }));
        state
            .waiting
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 600,
            }));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;
        assert_eq!(state.waiting_calls.lock().unwrap().len(), 1);
        assert!(
            state.state_calls.lock().unwrap().is_empty(),
            "no unseen-member request may follow a rate limit"
        );
        assert_eq!(
            cache
                .section(Section::review_queue().key, 10)
                .await
                .unwrap()
                .prs
                .len(),
            2
        );
        let sync = last_section(&run.seen).sync.clone().unwrap();
        assert!(sync.last_error.is_none(), "the list itself is good");
        assert!(sync.waiting_error.is_some());
        let held = cache
            .schedule_state(Section::review_queue().key)
            .await
            .unwrap()
            .next_allowed_at_ms;
        assert!(
            held.is_some_and(|at| at >= clock() + 590_000),
            "held until {held:?}"
        );
    })
    .await;
}

/// NEX-79: GitHub computes the merge state lazily. An open PR whose state
/// is UNKNOWN is read again after 5 s, at most 3 times in a row; then the
/// usual 15 seconds.
#[tokio::test(start_paused = true)]
async fn an_unknown_merge_state_is_read_again_soon() {
    assert_eq!(
        merge_read_gaps("merge-unknown", PrState::Open).await,
        [5, 5, 5, 15]
    );
    // NEX-180: a merged PR says UNKNOWN for good: the usual interval.
    assert_eq!(
        merge_read_gaps("merge-unknown-merged", PrState::Merged).await,
        [15, 15, 15, 15]
    );
}

/// The seconds between the detail reads of a PR with `pr_state` while
/// GitHub says UNKNOWN four times, then CLEAN.
async fn merge_read_gaps(name: &str, pr_state: PrState) -> Vec<i64> {
    fresh_clock();
    let (mut run, state, _dir) = open_session(name).await;
    // The section syncs must store the PR with the detail's state.
    // `detail_done` reads the state back after the detail write, and a
    // search that starts later wins a tie of `updatedAt`. With the open
    // `pr(1)` of `open_session`, a sync between the write and the read
    // made a merged PR open, and it got the 5 s retry (NEX-241).
    let mut listed = pr(1);
    listed.state = pr_state;
    *state.fallback.lock().unwrap() = Some(vec![listed]);
    let with_state = |s: &str| {
        let mut d = detail_of(1, "SUCCESS");
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d.merge = Some(crate::merge::MergeFacts {
            state: Some(s.into()),
            ..crate::merge::MergeFacts::default()
        });
        d.pr.state = pr_state;
        d
    };
    let answers = ["UNKNOWN", "UNKNOWN", "UNKNOWN", "UNKNOWN", "CLEAN"].map(|s| Ok(with_state(s)));
    state.details.lock().unwrap().extend(answers);
    run.send(Command::Open(pr_id(1))).await;
    // Each fetch shows the PR with its detail; the user stays here.
    let mut fetched_at = None;
    for _ in 0..5 {
        run.send(Command::Active).await;
        // A section update can also re-send the open PR. Count only a
        // new detail snapshot, not another delivery of the stored one.
        let Update::Pr(pr) = run
            .until(|u| {
                matches!(u, Update::Pr(p)
            if p.detail.as_ref().is_some_and(|d| Some(d.fetched_at_ms) != fetched_at))
            })
            .await
        else {
            unreachable!()
        };
        fetched_at = pr.detail.as_ref().map(|d| d.fetched_at_ms);
    }
    let calls = state.detail_calls.lock().unwrap().clone();
    calls.windows(2).map(|w| (w[1] - w[0]) / 1000).collect()
}

/// NEX-101: `ngt pr status --sync` reads again while GitHub says UNKNOWN,
/// at most 3 more times, so one call gives an answer.
#[tokio::test(start_paused = true)]
async fn pr_status_sync_reads_again_while_the_state_is_unknown() {
    fresh_clock();
    let dir = Dir::new("pr-status-sync");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let with_state = |s: &str| {
        let mut d = detail_of(1, "SUCCESS");
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d.merge = Some(crate::merge::MergeFacts {
            state: Some(s.into()),
            ..crate::merge::MergeFacts::default()
        });
        d
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let verdict = |cache: &Cache| {
        let cache = cache.clone();
        async move {
            let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
            crate::merge::of(&pr.summary, pr.detail.as_ref()).0
        }
    };

    let state = Arc::new(State::default());
    let answers = ["UNKNOWN", "UNKNOWN", "CLEAN"].map(|s| Ok(with_state(s)));
    state.by_number.lock().unwrap().extend(answers);
    crate::agent::fetch_pr(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 3);
    assert_eq!(verdict(&cache).await, crate::merge::Verdict::Ready);

    // Still UNKNOWN after 3 more reads: it says so, and stops.
    let state = Arc::new(State::default());
    let answers = ["UNKNOWN"; 5].map(|s| Ok(with_state(s)));
    state.by_number.lock().unwrap().extend(answers);
    crate::agent::fetch_pr(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 4);
    assert_eq!(verdict(&cache).await, crate::merge::Verdict::Unknown);

    // NEX-180: a merged PR says UNKNOWN for good (cli/cli#14592): one
    // read, not 15 s of them after `ngt pr merge`.
    let state = Arc::new(State::default());
    let merged = ["UNKNOWN"; 5].map(|s| {
        let mut d = with_state(s);
        d.pr.state = ngt_proto::PrState::Merged;
        Ok(d)
    });
    state.by_number.lock().unwrap().extend(merged);
    crate::agent::fetch_pr(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 1);
}

/// NEX-96: quitting while a sync runs gives its claim back, so the next
/// start syncs at once instead of waiting for the claim to run out.
#[tokio::test(start_paused = true)]
async fn quitting_mid_sync_releases_the_claim() {
    local(async {
        fresh_clock();
        let dir = Dir::new("quit-mid-sync");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (_gate, held) = oneshot::channel::<()>();
        *state.gate.lock().unwrap() = Some(held);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.until(|u| matches!(u, Update::Syncing(true))).await;
        let key = Section::review_queue().key;
        let claimed = cache.schedule_state(key.clone()).await.unwrap();
        assert!(
            claimed.next_due_at_ms.is_some_and(|t| t > clock()),
            "claimed"
        );
        run.quit().await;
        // The claim comes before the search: a quit before the search
        // took the gate must not leave it to the next start's search,
        // which would wait for good (seen on CI after NEX-169 part 1 put
        // a cache read before the search).
        state.gate.lock().unwrap().take();
        let after = cache.schedule_state(key).await.unwrap();
        assert_eq!(after.next_due_at_ms, None, "the claim is given back");

        // The next start syncs at once.
        let restart = clock();
        let before = state.calls.lock().unwrap().len();
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;
        let calls = state.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), before + 1, "one search for the restart");
        assert!(
            calls[before] - restart < 1_000,
            "synced after {} ms",
            calls[before] - restart
        );
    })
    .await;
}

/// A claim that is no longer ours (another process took the slot with
/// `r`) is never given back.
#[tokio::test]
async fn only_our_own_claim_is_given_back() {
    let dir = Dir::new("release-own-claim");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    assert!(
        cache
            .claim_sync("s".into(), 1_000, 55_000, false)
            .await
            .unwrap()
    );
    assert!(
        cache
            .claim_sync("s".into(), 2_000, 56_000, true)
            .await
            .unwrap()
    );
    cache.release_sync("s".into(), 55_000).await.unwrap();
    let held = cache.schedule_state("s".into()).await.unwrap();
    assert_eq!(held.next_due_at_ms, Some(56_000), "the other claim stays");
    cache.release_sync("s".into(), 56_000).await.unwrap();
    let held = cache.schedule_state("s".into()).await.unwrap();
    assert_eq!(held.next_due_at_ms, None);
}

/// NEX-91 (G3): after the clock steps back, the stored last attempt and
/// claim lie hours ahead. They must not hold the sync until the clock
/// catches up.
#[tokio::test(start_paused = true)]
async fn a_backward_clock_step_does_not_hold_the_sync() {
    local(async {
        fresh_clock();
        let dir = Dir::new("clock-step-sync");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let ahead = 2 * 3_600_000;
        // What a sync two hours "later" stored before the clock stepped back.
        cache
            .record_section_fetch(SectionFetch {
                section_key: Section::review_queue().key,
                started_ms: clock() + ahead,
                finished_ms: clock() + ahead,
                complete: true,
                total: 1,
                prs: vec![pr(1)],
                hidden: None,
                read_all: true,
            })
            .await
            .unwrap();
        cache
            .claim_sync(
                Section::review_queue().key,
                clock() + ahead,
                clock() + ahead + 60_000,
                true,
            )
            .await
            .unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
        let start = clock();
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;
        let calls = state.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0] - start < 1_000,
            "synced after {} ms",
            calls[0] - start
        );
        assert_eq!(numbers(last_section(&run.seen)), [2, 1], "the new PR shows");
    })
    .await;
}

/// NEX-103: a sync records when it ended, by the session's clock, so a
/// long sync of a big section does not read STALE.
#[tokio::test(start_paused = true)]
async fn a_sync_records_when_it_ended() {
    local(async {
        fresh_clock();
        let dir = Dir::new("sync-end");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (gate, held) = oneshot::channel();
        *state.gate.lock().unwrap() = Some(held);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.until(|u| matches!(u, Update::Syncing(true))).await;
        // The search takes 90 s, as a 534-PR section does.
        tokio::time::sleep(90 * SEC).await;
        gate.send(()).unwrap();
        run.sync_done().await;
        let s = last_section(&run.seen).sync.clone().unwrap();
        let (start, end) = (s.last_synced_at_ms.unwrap(), s.last_synced_end_ms.unwrap());
        assert!(
            (89_000..=91_000).contains(&(end - start)),
            "took {} ms",
            end - start
        );
    })
    .await;
}

/// Section sync against a model (NEX-92, ADR 0023).
mod model;

/// NEX-290: a landing's runs come from the cache; a run's jobs from the
/// host, named by their request, in the user's lane, and never stored.
mod landing_runs {
    use super::*;
    use crate::events::{EventRecord, RepoEvents};
    use crate::landed::{Ci, EventState, Frontier, LandedCommit, PrLink, RepoLanded, WorkflowRun};
    use crate::rerun::JobInfo;

    fn sha() -> String {
        "a".repeat(40)
    }

    fn job(id: u64, conclusion: &str) -> JobInfo {
        JobInfo {
            id,
            name: format!("job {id}"),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            started_at_ms: None,
            completed_at_ms: None,
        }
    }

    /// A session with a direct push on `org/app` and its red run.
    async fn session(name: &str) -> (Run, Arc<State>, Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 7,
                    events: vec![EventRecord {
                        key: "activity:1".into(),
                        repo_db_id: 7,
                        kind: "push".into(),
                        git_ref: "refs/heads/main".into(),
                        before_oid: Some("0".repeat(40)),
                        after_oid: Some(sha()),
                        actor_login: Some("lena".into()),
                        actor_db_id: Some(3),
                        actor_kind: ngt_proto::AuthorKind::Unknown,
                        occurred_at: "2026-09-26T10:00:00Z".into(),
                        occurred_at_ms: clock() - 1_000,
                    }],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        cache
            .record_landed(
                RepoLanded {
                    repo_db_id: 7,
                    branch: Some("main".into()),
                    commits: vec![LandedCommit {
                        oid: sha(),
                        event_key: "activity:1".into(),
                        position: 0,
                        headline: "Fix it".into(),
                        author_login: Some("lena".into()),
                        pr: PrLink::None,
                        pr_facts: None,
                        reverts: None,
                    }],
                    events: vec![("activity:1".into(), EventState::Done)],
                    runs: vec![WorkflowRun {
                        run_id: 42,
                        workflow_id: 1,
                        name: "Tests".into(),
                        event: "push".into(),
                        head_sha: sha(),
                        status: "completed".into(),
                        conclusion: Some("failure".into()),
                        attempt: 1,
                        created_at_ms: clock(),
                        started_at_ms: None,
                        updated_at_ms: None,
                    }],
                    push: None,
                    queue: None,
                    runs_full: false,
                    chain: None,
                    releases: None,
                    frontier: Frontier::Keep,
                    chain_below: None,
                    sizes: Vec::new(),
                    closes: Default::default(),
                    run_facts: Default::default(),
                    rollups: Default::default(),
                },
                clock(),
                clock(),
            )
            .await
            .unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        (run, state, dir, cache)
    }

    #[tokio::test(start_paused = true)]
    async fn a_landings_runs_name_their_request() {
        fresh_clock();
        let (mut run, _state, _dir, _cache) = session("landing-runs-read").await;
        run.send(Command::LandingRuns {
            repo: "org/app".into(),
            oid: sha(),
        })
        .await;
        let u = run.until(|u| matches!(u, Update::LandingRuns(_))).await;
        let Update::LandingRuns(got) = u else {
            panic!("{u:?}");
        };
        assert_eq!((got.repo.as_str(), got.oid.as_str()), ("org/app", &*sha()));
        assert_eq!(got.ci, Ci::Fail);
        assert_eq!(got.runs[0].run_id, 42);
    }

    /// The preview of a row with no PR (founder, 2026-11-05): the
    /// commit's stored runs and headline, from the cache only.
    #[tokio::test(start_paused = true)]
    async fn a_commit_preview_reads_the_landings_runs() {
        fresh_clock();
        let (mut run, state, _dir, _cache) = session("landing-runs-preview").await;
        let asked = state.lanes.lock().unwrap().len();
        run.send(Command::PreviewCommit {
            repo: "org/app".into(),
            oid: sha(),
        })
        .await;
        let u = run.until(|u| matches!(u, Update::LandingRuns(_))).await;
        let Update::LandingRuns(got) = u else {
            panic!("{u:?}");
        };
        assert_eq!(got.headline.as_deref(), Some("Fix it"));
        assert_eq!(got.runs[0].run_id, 42);
        assert_eq!(state.lanes.lock().unwrap().len(), asked, "no host read");
    }

    /// The user waits for the jobs: they go in the user's lane.
    #[tokio::test(start_paused = true)]
    async fn a_runs_jobs_name_their_request() {
        fresh_clock();
        let (mut run, state, _dir, _cache) = session("run-jobs-read").await;
        state
            .run_jobs
            .lock()
            .unwrap()
            .push_back(Ok(vec![job(7, "failure")]));
        run.send(Command::RunJobs {
            repo: "org/app".into(),
            run_id: 42,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::RunJobs { .. } | Update::RunJobsFailed { .. }))
            .await;
        let Update::RunJobs { repo, run_id, jobs } = u else {
            panic!("{u:?}");
        };
        assert_eq!((repo.as_str(), run_id), ("org/app", 42));
        assert_eq!(jobs[0].id, 7);
        assert_eq!(
            state.lanes_of("run_jobs"),
            [crate::provider::Lane::User],
            "the user waits"
        );
    }

    /// A failed jobs read names the run it was for, so the view that
    /// asked says why. Jobs are not stored: no cache to compare here.
    #[tokio::test(start_paused = true)]
    async fn a_failed_jobs_read_names_its_run() {
        fresh_clock();
        let (mut run, state, _dir, _cache) = session("run-jobs-failed").await;
        let e = Error::Host {
            host: "github.com".into(),
            message: "HTTP 403: Forbidden".into(),
        };
        let said = e.to_string();
        state.run_jobs.lock().unwrap().push_back(Err(e));
        run.send(Command::RunJobs {
            repo: "org/app".into(),
            run_id: 42,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::RunJobs { .. } | Update::RunJobsFailed { .. }))
            .await;
        assert!(
            matches!(&u, Update::RunJobsFailed { repo, run_id: 42, message }
                if repo == "org/app" && *message == said),
            "{u:?}"
        );
    }

    /// Before an account connects there is no host to read.
    #[tokio::test(start_paused = true)]
    async fn a_jobs_read_without_a_host_says_so() {
        fresh_clock();
        let (connect, _) = connects(vec![]);
        let mut run = Run::start(None, connect);
        run.send(Command::RunJobs {
            repo: "org/app".into(),
            run_id: 42,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::RunJobsFailed { .. }))
            .await;
        assert!(
            matches!(&u, Update::RunJobsFailed { run_id: 42, message, .. }
                if message == "not connected to the host"),
            "{u:?}"
        );
        run.send(Command::LandingRuns {
            repo: "org/app".into(),
            oid: sha(),
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::LandingRunsFailed { .. }))
            .await;
        assert!(
            matches!(&u, Update::LandingRunsFailed { repo, .. } if repo == "org/app"),
            "{u:?}"
        );
    }
}

/// NEX-31: a job's log is read on request, laid out off the UI loop, and
/// a job that still runs says so instead of failing.
mod job_logs {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_log_arrives_as_rows_that_open_at_its_first_error() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("job-log").await;
        let text = "\u{feff}2026-09-11T05:20:11.2Z ##[group]Run tests\n--- FAIL: TestA\n##[error]Process completed with exit code 1.\n";
        state
            .job_logs
            .lock()
            .unwrap()
            .push_back(Ok(crate::ci::JobLog {
                bytes: text.as_bytes().to_vec(),
                total: text.len() as u64,
                start: 0,
            }));
        run.send(Command::JobLog {
            repo: "o/r".into(),
            job_id: 7,
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::JobLog { .. } | Update::JobLogFailed { .. }))
            .await;
        let Update::JobLog { job_id, log } = u else {
            panic!("{u:?}");
        };
        assert_eq!(job_id, 7);
        assert_eq!(log.rows.len(), 3);
        assert_eq!(log.first_error, Some(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_job_is_not_ready_rather_than_failed() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("job-log-running").await;
        state
            .job_logs
            .lock()
            .unwrap()
            .push_back(Err(Error::NotFound {
                what: "the log of job 7".into(),
            }));
        state
            .job_logs
            .lock()
            .unwrap()
            .push_back(Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }));
        for not_ready in [true, false] {
            run.send(Command::JobLog {
                repo: "o/r".into(),
                job_id: 7,
            })
            .await;
            let u = run
                .until(|u| matches!(u, Update::JobLog { .. } | Update::JobLogFailed { .. }))
                .await;
            assert!(
                matches!(&u, Update::JobLogFailed { job_id: 7, not_ready: n, .. } if *n == not_ready),
                "{u:?}"
            );
        }
    }
}

/// NEX-297, ADR 0019: Viewed marks are prepared, confirmed and sent once,
/// and the marks read after it say what the host holds.
mod viewed_marks {
    use super::*;
    use crate::diff::{Viewed, ViewedFiles};
    use crate::viewed::{Answer, BATCH, Mark, Outcome, Plan, Sent};

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NEXT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn plan(marks: &[(&str, bool)]) -> Box<Plan> {
        Box::new(Plan {
            pr: pr_id(1),
            pr_ref: ngt_proto::PrRef {
                host: Host::github_com(),
                full_name: pr(1).repo.full_name,
                number: 1,
            },
            node_id: "PR_1".into(),
            head_oid: HEAD.into(),
            marks: marks
                .iter()
                .map(|(path, viewed)| Mark {
                    path: (*path).into(),
                    viewed: *viewed,
                })
                .collect(),
        })
    }

    fn context(head: &str) -> crate::review::WriteContext {
        crate::review::WriteContext {
            head_oid: head.into(),
            ..crate::review::WriteContext::default()
        }
    }

    fn marks(head: &str, files: &[(&str, Viewed)]) -> ViewedFiles {
        ViewedFiles {
            head_oid: head.into(),
            files: files.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect(),
            complete: true,
            fetched_at_ms: clock(),
        }
    }

    fn limited() -> Error {
        Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        }
    }

    fn lost() -> Error {
        Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }
    }

    async fn prepare(run: &mut Run, state: &State, head: &str, plan: &Plan) -> Update {
        state.contexts.lock().unwrap().clear();
        state.contexts.lock().unwrap().push_back(Ok(context(head)));
        run.send(Command::PrepareViewed(Box::new(plan.clone())))
            .await;
        run.until(|u| matches!(u, Update::ViewedPrepared(_) | Update::ViewedRefused { .. }))
            .await
    }

    /// Prepare `plan` and send it; the PR stays at its head. `read`: the
    /// marks read after it.
    async fn send(
        run: &mut Run,
        state: &State,
        plan: &Plan,
        read: Result<ViewedFiles>,
    ) -> (Sent, Option<String>) {
        let u = prepare(run, state, HEAD, plan).await;
        assert!(matches!(u, Update::ViewedPrepared(_)), "{u:?}");
        // The head is read again before each request.
        for _ in plan.marks.chunks(BATCH) {
            state.contexts.lock().unwrap().push_back(Ok(context(HEAD)));
        }
        send_now(run, state, plan, read).await
    }

    async fn send_now(
        run: &mut Run,
        state: &State,
        plan: &Plan,
        read: Result<ViewedFiles>,
    ) -> (Sent, Option<String>) {
        state.viewed.lock().unwrap().push_back(read);
        run.send(Command::SendViewed(Box::new(plan.clone()))).await;
        match run
            .until(|u| matches!(u, Update::ViewedSent { .. } | Update::ViewedRefused { .. }))
            .await
        {
            Update::ViewedSent {
                sent,
                refresh_failed,
                ..
            } => (sent, refresh_failed),
            u => panic!("{u:?}"),
        }
    }

    fn outcomes(sent: &Sent) -> Vec<&Outcome> {
        sent.files.iter().map(|(_, o)| o).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn prepared_marks_are_sent_once_and_read_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("marks-ok").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_viewed(
                pr_id(1),
                clock() - 1_000,
                marks(
                    HEAD,
                    &[("a.rs", Viewed::Unviewed), ("b.rs", Viewed::Viewed)],
                ),
            )
            .await
            .unwrap();
        let plan = plan(&[("a.rs", true), ("b.rs", false)]);
        let after = marks(
            HEAD,
            &[("a.rs", Viewed::Viewed), ("b.rs", Viewed::Unviewed)],
        );
        let (sent, failed) = send(&mut run, &state, &plan, Ok(after.clone())).await;
        assert_eq!(outcomes(&sent), [&Outcome::Done, &Outcome::Done]);
        assert_eq!((sent.moved_to, failed), (None, None));
        assert_eq!(
            *state.marked.lock().unwrap(),
            std::slice::from_ref(&plan.marks)
        );
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files, after.files);
        // The marks come before the outcome, so a diff shows them with it.
        let kinds: Vec<&str> = run
            .seen
            .iter()
            .filter(|u| matches!(u, Update::Viewed { .. } | Update::ViewedSent { .. }))
            .map(Update::kind)
            .collect();
        assert_eq!(kinds, ["Viewed", "ViewedSent"]);
        // Prepare is spent: the same plan again sends nothing.
        run.send(Command::SendViewed(plan)).await;
        let u = run
            .until(|u| matches!(u, Update::ViewedRefused { .. }))
            .await;
        assert!(format!("{u:?}").contains("nothing was sent"), "{u:?}");
        assert_eq!(state.marked.lock().unwrap().len(), 1);
    }

    /// A refused file says why; the others are done. The marks stored are
    /// those read after it: the refused file keeps its old mark.
    #[tokio::test(start_paused = true)]
    async fn a_refused_file_says_why_and_keeps_its_mark() {
        fresh_clock();
        let (mut run, state, dir) = open_session("marks-partial").await;
        state.marked_answers.lock().unwrap().push_back(Ok(Answer {
            files: vec![
                Ok(()),
                Err(Error::HostRefused {
                    host: "github.com".into(),
                    message: "Path is not in the diff".into(),
                }),
            ],
            head_oid: Some(HEAD.into()),
        }));
        let plan = plan(&[("a.rs", true), ("gone.rs", true)]);
        let after = marks(
            HEAD,
            &[("a.rs", Viewed::Viewed), ("gone.rs", Viewed::Changed)],
        );
        let (sent, _) = send(&mut run, &state, &plan, Ok(after)).await;
        let out = outcomes(&sent);
        assert_eq!(out[0], &Outcome::Done);
        assert!(
            matches!(out[1], Outcome::Failed(why) if why.contains("Path is not in the diff")),
            "{out:?}"
        );
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files[1].1, Viewed::Changed);
    }

    /// A 403 for the repo, and a rate limit: nothing is sent again, and
    /// the stored marks stay. After the rate limit the next files are not
    /// sent.
    #[tokio::test(start_paused = true)]
    async fn a_403_and_a_429_change_nothing_and_stop() {
        fresh_clock();
        let (mut run, state, dir) = open_session("marks-limits").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let old = marks(HEAD, &[("f0", Viewed::Unviewed)]);
        cache
            .record_pr_viewed(pr_id(1), clock() - 1_000, old.clone())
            .await
            .unwrap();
        let refused = Error::no_permission("github.com".into(), "Resource not accessible");
        assert!(!refused.may_have_applied());
        let names: Vec<String> = (0..=BATCH).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        let many = plan(&many);

        state.marked_answers.lock().unwrap().push_back(Err(refused));
        let read = || Err(Error::Internal("no read".into()));
        let one = plan(&[("f0", true)]);
        let (sent, failed) = send(&mut run, &state, &one, read()).await;
        assert!(
            matches!(outcomes(&sent)[0], Outcome::Failed(why)
            if why.contains("Resource not accessible")),
            "{sent:?}"
        );
        assert!(failed.is_some_and(|f| f.contains("no read")));
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files, old.files);

        state.marked.lock().unwrap().clear();
        state
            .marked_answers
            .lock()
            .unwrap()
            .push_back(Err(limited()));
        let (sent, _) = send(&mut run, &state, &many, read()).await;
        let out = outcomes(&sent);
        assert_eq!(out.len(), BATCH + 1);
        // The files of the limited request wait too: the next leave can
        // send them.
        assert!(
            out[..BATCH]
                .iter()
                .all(|o| matches!(o, Outcome::NotSent(why) if why.contains("rate limit")))
        );
        assert!(
            matches!(out[BATCH], Outcome::NotSent(why) if why.contains("rate limit")),
            "{:?}",
            out[BATCH]
        );
        assert_eq!(
            state.marked.lock().unwrap().len(),
            1,
            "one request, no retry"
        );
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files, old.files);
    }

    /// The host's rate limit can also come as one file's error: the next
    /// request is not sent.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_in_one_file_stops_the_next_request() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-limit-in-file").await;
        let names: Vec<String> = (0..=BATCH).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        let mut files: Vec<Result<()>> = (0..BATCH).map(|_| Ok(())).collect();
        files[BATCH - 1] = Err(limited());
        state.marked_answers.lock().unwrap().push_back(Ok(Answer {
            files,
            head_oid: Some(HEAD.into()),
        }));
        let (sent, _) = send(&mut run, &state, &plan(&many), Err(limited())).await;
        let out = outcomes(&sent);
        assert_eq!(sent.done(), BATCH - 1);
        assert!(
            matches!(out[BATCH], Outcome::NotSent(_)),
            "{:?}",
            out[BATCH]
        );
        assert_eq!(state.marked.lock().unwrap().len(), 1);
    }

    /// A lost answer is never sent again. The marks read after it say
    /// what happened; without them it is not known, and the stored marks
    /// stay.
    #[tokio::test(start_paused = true)]
    async fn a_lost_answer_is_known_from_the_marks_read_after_it() {
        fresh_clock();
        let (mut run, state, dir) = open_session("marks-lost").await;
        let plan = plan(&[("a.rs", true), ("b.rs", true), ("c.rs", false)]);
        state.marked_answers.lock().unwrap().push_back(Err(lost()));
        let after = marks(
            HEAD,
            &[
                ("a.rs", Viewed::Viewed),
                ("b.rs", Viewed::Unviewed),
                ("c.rs", Viewed::Unviewed),
            ],
        );
        let (sent, _) = send(&mut run, &state, &plan, Ok(after.clone())).await;
        let out = outcomes(&sent);
        assert_eq!((out[0], out[2]), (&Outcome::Done, &Outcome::Done));
        // A read that does not show the mark proves nothing: the write can
        // still come.
        assert!(matches!(out[1], Outcome::Unknown(why) if why.contains("the answer was lost")));

        state.marked_answers.lock().unwrap().push_back(Err(lost()));
        let (sent, failed) = send(&mut run, &state, &plan, Err(lost())).await;
        assert!(
            outcomes(&sent)
                .iter()
                .all(|o| matches!(o, Outcome::Unknown(_))),
            "{sent:?}"
        );
        assert!(failed.is_some());
        assert_eq!(state.marked.lock().unwrap().len(), 2, "each sent once");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let stored = cache.get_pr_viewed(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(stored.files, after.files);

        // Marks of another head do not say what the lost answer did.
        state.marked_answers.lock().unwrap().push_back(Err(lost()));
        let other = marks(NEXT, &[("a.rs", Viewed::Viewed)]);
        let (sent, _) = send(&mut run, &state, &plan, Ok(other)).await;
        assert!(
            matches!(outcomes(&sent)[0], Outcome::Unknown(_)),
            "{sent:?}"
        );
    }

    /// The marks are for the head the user read. A PR that moved since is
    /// refused before the question; one that moves while they are sent
    /// stops the rest and says so.
    #[tokio::test(start_paused = true)]
    async fn marks_are_bound_to_the_head_the_user_read() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-head").await;
        let one = plan(&[("a.rs", true)]);
        let u = prepare(&mut run, &state, NEXT, &one).await;
        assert!(
            matches!(&u, Update::ViewedRefused { message, .. }
                if message.contains("aaaaaaa then, bbbbbbb now")),
            "{u:?}"
        );
        run.send(Command::SendViewed(one)).await;
        run.until(|u| matches!(u, Update::ViewedRefused { .. }))
            .await;
        assert!(state.marked.lock().unwrap().is_empty());

        let names: Vec<String> = (0..=BATCH).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        state.marked_answers.lock().unwrap().push_back(Ok(Answer {
            files: (0..BATCH).map(|_| Ok(())).collect(),
            head_oid: Some(NEXT.into()),
        }));
        let (sent, _) = send(&mut run, &state, &plan(&many), Err(lost())).await;
        assert_eq!(sent.moved_to.as_deref(), Some(NEXT));
        assert!(matches!(outcomes(&sent)[BATCH], Outcome::NotSent(_)));
        assert_eq!(state.marked.lock().unwrap().len(), 1);
    }

    /// Only what was prepared is sent: not a changed plan, and not while
    /// another write runs. A read before it that fails says why.
    #[tokio::test(start_paused = true)]
    async fn only_prepared_marks_are_sent() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-unprepared").await;
        let mut one = plan(&[("a.rs", true)]);
        let u = prepare(&mut run, &state, HEAD, &one).await;
        assert!(matches!(u, Update::ViewedPrepared(_)), "{u:?}");
        one.marks[0].path = "other.rs".into();
        run.send(Command::SendViewed(one.clone())).await;
        run.until(|u| matches!(u, Update::ViewedRefused { .. }))
            .await;
        state.contexts.lock().unwrap().push_back(Err(lost()));
        run.send(Command::PrepareViewed(one)).await;
        let u = run
            .until(|u| matches!(u, Update::ViewedRefused { .. }))
            .await;
        assert!(format!("{u:?}").contains("timed out"), "{u:?}");
        assert!(state.marked.lock().unwrap().is_empty());
    }

    /// Read-only: the provider refuses, whatever asks (NEX-82).
    #[tokio::test]
    async fn read_only_sends_no_mark() {
        let state = Arc::new(State::default());
        let ready = || state.contexts.lock().unwrap().push_back(Ok(context(HEAD)));
        let locked = crate::provider::Guarded::new(Fake(state.clone()), true);
        ready();
        let sent = crate::viewed::send(&locked, &plan(&[("a.rs", true)])).await;
        assert!(
            matches!(outcomes(&sent)[0], Outcome::NotSent(why) if why.contains("read-only")),
            "{sent:?}"
        );
        assert!(state.marked.lock().unwrap().is_empty());
        let open = crate::provider::Guarded::new(Fake(state.clone()), false);
        ready();
        let sent = crate::viewed::send(&open, &plan(&[("a.rs", true)])).await;
        assert_eq!(sent.done(), 1);
    }

    /// Review of #656: the user can leave the question open for hours. The
    /// head is read again before each request, and another head than the
    /// one the user read sends nothing. Nothing sent: no marks are read.
    #[tokio::test(start_paused = true)]
    async fn the_head_is_checked_again_before_each_request() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-head-again").await;
        let next = || state.contexts.lock().unwrap().push_back(Ok(context(NEXT)));
        let one = plan(&[("a.rs", true)]);
        let u = prepare(&mut run, &state, HEAD, &one).await;
        assert!(matches!(u, Update::ViewedPrepared(_)), "{u:?}");
        next();
        let (sent, failed) = send_now(&mut run, &state, &one, Err(lost())).await;
        assert!(
            matches!(outcomes(&sent)[0], Outcome::NotSent(why)
                if why.contains("aaaaaaa then, bbbbbbb now")),
            "{sent:?}"
        );
        assert!(state.marked.lock().unwrap().is_empty());
        assert_eq!(
            (failed, state.viewed_calls.load(Ordering::SeqCst)),
            (None, 0)
        );

        // It moves between two requests: only the first one went.
        let names: Vec<String> = (0..=BATCH).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        let many = plan(&many);
        let u = prepare(&mut run, &state, HEAD, &many).await;
        assert!(matches!(u, Update::ViewedPrepared(_)), "{u:?}");
        state.contexts.lock().unwrap().push_back(Ok(context(HEAD)));
        next();
        let (sent, _) = send_now(&mut run, &state, &many, Err(lost())).await;
        assert_eq!(sent.done(), BATCH);
        assert!(
            matches!(outcomes(&sent)[BATCH], Outcome::NotSent(why) if why.contains("new commits")),
            "{:?}",
            outcomes(&sent)[BATCH]
        );
        assert_eq!(state.marked.lock().unwrap().len(), 1);

        // The head could not be read: nothing is sent.
        state.marked.lock().unwrap().clear();
        let u = prepare(&mut run, &state, HEAD, &one).await;
        assert!(matches!(u, Update::ViewedPrepared(_)), "{u:?}");
        state.contexts.lock().unwrap().push_back(Err(lost()));
        let (sent, _) = send_now(&mut run, &state, &one, Err(lost())).await;
        assert!(
            matches!(outcomes(&sent)[0], Outcome::NotSent(why) if why.contains("timed out")),
            "{sent:?}"
        );
        assert!(state.marked.lock().unwrap().is_empty());
    }

    /// Review of #656: the marks read after the send are the truth. A
    /// refused file the host shows as marked is done; a mark it does not
    /// show leaves the refusal. Marks of another head say nothing.
    #[tokio::test(start_paused = true)]
    async fn a_mark_the_host_shows_is_set() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-shown").await;
        let plan = plan(&[("a.rs", true), ("b.rs", true), ("c.rs", false)]);
        let refused = || {
            state.marked_answers.lock().unwrap().push_back(Ok(Answer {
                files: (0..3)
                    .map(|_| {
                        Err(Error::Host {
                            host: "github.com".into(),
                            message: "odd".into(),
                        })
                    })
                    .collect(),
                head_oid: None,
            }));
        };
        refused();
        let after = [
            ("a.rs", Viewed::Viewed),
            ("b.rs", Viewed::Unviewed),
            ("c.rs", Viewed::Unviewed),
        ];
        let (sent, _) = send(&mut run, &state, &plan, Ok(marks(HEAD, &after))).await;
        let out = outcomes(&sent);
        assert_eq!((out[0], out[2]), (&Outcome::Done, &Outcome::Done));
        assert!(matches!(out[1], Outcome::Failed(_)), "{out:?}");

        refused();
        let (sent, _) = send(&mut run, &state, &plan, Ok(marks(NEXT, &after))).await;
        assert!(
            outcomes(&sent)
                .iter()
                .all(|o| matches!(o, Outcome::Failed(_))),
            "{sent:?}"
        );
    }

    /// Review of #656: the viewer may not mark files in this repo, as a
    /// refusal of each file, of the request, or a plain HTTP 403: one
    /// request tells it, and no other goes out.
    #[tokio::test(start_paused = true)]
    async fn a_missing_permission_stops_the_send() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("marks-forbidden").await;
        let names: Vec<String> = (0..3 * BATCH).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        let many = plan(&many);
        let forbidden = || Error::no_permission("github.com".into(), "not allowed");
        let plain = Error::Host {
            host: "github.com".into(),
            message: "HTTP 403: Resource not accessible".into(),
        };
        let per_file = Answer {
            files: (0..BATCH).map(|_| Err(forbidden())).collect(),
            head_oid: None,
        };
        for answer in [Ok(per_file), Err(forbidden()), Err(plain)] {
            state.marked.lock().unwrap().clear();
            state.marked_answers.lock().unwrap().push_back(answer);
            let (sent, _) = send(&mut run, &state, &many, Err(lost())).await;
            assert_eq!(state.marked.lock().unwrap().len(), 1, "{:?}", sent.files[0]);
            let out = outcomes(&sent);
            assert!(matches!(out[0], Outcome::Failed(_)), "{:?}", out[0]);
            assert!(
                out[BATCH..]
                    .iter()
                    .all(|o| matches!(o, Outcome::NotSent(_))),
                "{:?}",
                out[BATCH]
            );
        }
    }

    /// The question names what is marked and what is taken off, the files
    /// cleaned, and the rest counted.
    #[test]
    fn the_question_names_the_files() {
        let lines = |p: &Plan| crate::viewed::describe(p);
        let two = lines(&plan(&[("a.rs", true), ("b\u{202e}\u{1b}.rs", true)]));
        assert_eq!(two[0], "Mark 2 files Viewed on GitHub?");
        assert!(two.contains(&"a.rs".to_owned()), "{two:?}");
        assert!(!two.concat().contains(['\u{202e}', '\u{1b}']), "{two:?}");
        let off = lines(&plan(&[("a.rs", false)]));
        assert_eq!(off[0], "Mark 1 file not Viewed on GitHub?");
        assert!(off.contains(&"a.rs (not Viewed)".to_owned()), "{off:?}");
        let both = lines(&plan(&[("a.rs", true), ("b.rs", false), ("c.rs", false)]));
        assert_eq!(
            both[0],
            "Mark 1 file Viewed and 2 files not Viewed on GitHub?"
        );
        let names: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
        let many: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), true)).collect();
        assert!(lines(&plan(&many)).contains(&"and 12 more".to_owned()));
    }
}

/// NEX-31, ADR 0024: a re-run is prepared, confirmed, sent once, and the
/// run's attempt says whether it started. Nothing unprepared is sent.
mod rerun {
    use super::*;
    use crate::rerun::{RerunOutcome, RunInfo};

    fn run(status: &str, attempt: u32) -> RunInfo {
        RunInfo {
            id: 42,
            name: "Lint".into(),
            attempt,
            status: status.into(),
            conclusion: Some("failure".into()),
            head_sha: "a".repeat(40),
        }
    }

    async fn prepared(run_: &mut Run) -> Update {
        run_.send(Command::PrepareRerun {
            pr: pr_id(1),
            job_id: 7,
        })
        .await;
        run_.until(|u| matches!(u, Update::RerunPrepared(_) | Update::RerunRefused { .. }))
            .await
    }

    async fn outcome(run_: &mut Run) -> Update {
        run_.until(|u| matches!(u, Update::Rerun { .. } | Update::RerunRefused { .. }))
            .await
    }

    #[tokio::test(start_paused = true)]
    async fn a_prepared_rerun_is_sent_once_and_its_attempt_proves_it() {
        fresh_clock();
        let (mut run_, state, _dir) = open_session("rerun-ok").await;
        state
            .run_infos
            .lock()
            .unwrap()
            .push_back(Ok(run("completed", 1)));
        state
            .failed_jobs
            .lock()
            .unwrap()
            .push_back(Ok(vec!["lint".into()]));
        let Update::RerunPrepared(plan) = prepared(&mut run_).await else {
            panic!("not prepared");
        };
        assert_eq!(plan.failed, ["lint"]);
        state
            .run_infos
            .lock()
            .unwrap()
            .push_back(Ok(run("queued", 2)));
        // NEX-200: the PR read after the re-run shows in the section.
        state.details.lock().unwrap().push_back(Ok(closed_detail()));
        let from = run_.seen.len();
        run_.send(Command::Rerun(plan)).await;
        let u = outcome(&mut run_).await;
        assert!(
            matches!(
                &u,
                Update::Rerun {
                    outcome: RerunOutcome::Started { attempt: 2 },
                    ..
                }
            ),
            "{u:?}"
        );
        assert_eq!(*state.reruns.lock().unwrap(), [42]);
        let after = &run_.seen[from..];
        assert_eq!(
            after.iter().find_map(row_state),
            Some(PrState::Closed),
            "{:?}",
            kinds(after)
        );
    }

    /// GitHub shows the new attempt a moment after its 201 (seen live on
    /// the sandbox): a later read still proves the start; none at all is
    /// "accepted", not "may have started".
    #[tokio::test(start_paused = true)]
    async fn a_new_attempt_that_shows_late_still_counts() {
        fresh_clock();
        let (mut run_, state, _dir) = open_session("rerun-late").await;
        for (reads, want) in [
            (vec![1, 2], RerunOutcome::Started { attempt: 2 }),
            (vec![1, 1, 1], RerunOutcome::Accepted),
        ] {
            state
                .run_infos
                .lock()
                .unwrap()
                .push_back(Ok(run("completed", 1)));
            state
                .failed_jobs
                .lock()
                .unwrap()
                .push_back(Ok(vec!["lint".into()]));
            let Update::RerunPrepared(plan) = prepared(&mut run_).await else {
                panic!("not prepared");
            };
            for a in reads {
                state
                    .run_infos
                    .lock()
                    .unwrap()
                    .push_back(Ok(run("queued", a)));
            }
            run_.send(Command::Rerun(plan)).await;
            let u = outcome(&mut run_).await;
            assert!(
                matches!(&u, Update::Rerun { outcome, .. } if *outcome == want),
                "{u:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_run_is_refused_and_nothing_is_sent() {
        fresh_clock();
        let (mut run_, state, _dir) = open_session("rerun-running").await;
        state
            .run_infos
            .lock()
            .unwrap()
            .push_back(Ok(run("in_progress", 1)));
        state.failed_jobs.lock().unwrap().push_back(Ok(vec![]));
        let u = prepared(&mut run_).await;
        assert!(matches!(u, Update::RerunRefused { .. }), "{u:?}");
        assert!(state.reruns.lock().unwrap().is_empty());
    }

    /// Only the plan the session prepared goes out; a changed one is
    /// refused (the user confirmed what was prepared, nothing else).
    #[tokio::test(start_paused = true)]
    async fn an_unprepared_rerun_is_never_sent() {
        fresh_clock();
        let (mut run_, state, _dir) = open_session("rerun-unprepared").await;
        state
            .run_infos
            .lock()
            .unwrap()
            .push_back(Ok(run("completed", 1)));
        state
            .failed_jobs
            .lock()
            .unwrap()
            .push_back(Ok(vec!["lint".into()]));
        let Update::RerunPrepared(mut plan) = prepared(&mut run_).await else {
            panic!("not prepared");
        };
        plan.run.id = 43;
        run_.send(Command::Rerun(plan)).await;
        let u = outcome(&mut run_).await;
        assert!(matches!(u, Update::RerunRefused { .. }), "{u:?}");
        assert!(state.reruns.lock().unwrap().is_empty());
    }

    /// NEX-127: a rate limit on the first of three re-runs stops the rest:
    /// they are not sent and say so. A refusal that is not a rate limit
    /// (a 403 for one repo) lets the next one go.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_stops_the_rest_of_the_reruns() {
        fresh_clock();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        let pr_ref = ngt_proto::PrRef {
            host: Host::github_com(),
            full_name: pr(1).repo.full_name.clone(),
            number: 1,
        };
        let plan = |id: u64| {
            let mut r = run("completed", 1);
            r.id = id;
            crate::rerun::RerunPlan {
                pr: pr_id(1),
                pr_ref: pr_ref.clone(),
                run: r,
                failed: vec!["lint".into()],
                pr_head: None,
            }
        };
        let refused = Error::Host {
            host: "github.com".into(),
            message: "HTTP 403: Resource not accessible by integration".into(),
        };
        let limited = Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        };
        state
            .rerun_answers
            .lock()
            .unwrap()
            .extend([Err(refused), Err(limited)]);
        let (out, stopped) = crate::rerun::send_all(&fake, vec![plan(1), plan(2), plan(3)]).await;
        assert_eq!(
            stopped,
            Some(crate::ErrorCode::RateLimited),
            "the exit status"
        );
        assert_eq!(*state.reruns.lock().unwrap(), [1, 2], "run 3 was not sent");
        let kinds: Vec<&str> = out.iter().map(|(_, o)| o.kind()).collect();
        assert_eq!(kinds, ["failed", "failed", "not_sent"]);
        let RerunOutcome::NotSent(why) = &out[2].1 else {
            unreachable!()
        };
        assert!(why.contains("rate limited"), "{why}");
    }

    /// `ngt ci rerun`: only ended runs with a job that did not pass become
    /// plans, each with its failed jobs; nothing is sent.
    #[tokio::test(start_paused = true)]
    async fn plans_are_the_ended_runs_with_failed_jobs() {
        fresh_clock();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        let mut green = run("completed", 1);
        green.id = 1;
        green.conclusion = Some("success".into());
        let mut busy = run("in_progress", 1);
        busy.id = 2;
        busy.conclusion = None;
        let mut red = run("completed", 1);
        red.id = 3;
        state
            .head_runs
            .lock()
            .unwrap()
            .push_back(Ok(vec![green, busy, red]));
        state
            .failed_jobs
            .lock()
            .unwrap()
            .push_back(Ok(vec!["lint".into()]));
        let pr = pr(1);
        let pr_ref = ngt_proto::PrRef {
            host: Host::github_com(),
            full_name: pr.repo.full_name.clone(),
            number: 1,
        };
        let plans = crate::rerun::plans(&fake, &pr_id(1), &pr_ref, &"a".repeat(40))
            .await
            .unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(
            (plans[0].run.id, plans[0].failed.clone()),
            (3, vec!["lint".to_owned()])
        );
        assert!(state.reruns.lock().unwrap().is_empty(), "nothing sent");
    }

    /// A lost answer is unknown, never a failure or a success; a 403 names
    /// the permission.
    #[tokio::test(start_paused = true)]
    async fn a_lost_answer_is_unknown_and_a_403_names_the_scope() {
        fresh_clock();
        let (mut run_, state, _dir) = open_session("rerun-errors").await;
        let answers = [
            Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            },
            Error::Host {
                host: "github.com".into(),
                message: "HTTP 403: Resource not accessible by integration".into(),
            },
        ];
        for (i, err) in answers.into_iter().enumerate() {
            state
                .run_infos
                .lock()
                .unwrap()
                .push_back(Ok(run("completed", 1)));
            state
                .failed_jobs
                .lock()
                .unwrap()
                .push_back(Ok(vec!["lint".into()]));
            let Update::RerunPrepared(plan) = prepared(&mut run_).await else {
                panic!("not prepared");
            };
            state.rerun_answers.lock().unwrap().push_back(Err(err));
            run_.send(Command::Rerun(plan)).await;
            let u = outcome(&mut run_).await;
            match (i, &u) {
                (
                    0,
                    Update::Rerun {
                        outcome: RerunOutcome::Unknown(why),
                        ..
                    },
                ) => {
                    assert!(why.contains("may have started"), "{why}");
                }
                (
                    1,
                    Update::Rerun {
                        outcome: RerunOutcome::Failed(why),
                        ..
                    },
                ) => {
                    assert!(why.contains("Actions write"), "{why}");
                }
                _ => panic!("{i}: {u:?}"),
            }
        }
        assert_eq!(state.reruns.lock().unwrap().len(), 2, "each sent once");
    }
}

/// `ngt sync` (NEX-128): a rate limit or a refused token stops the run.
mod sync_all {
    use super::*;
    use crate::agent::sync_all;
    use crate::grammar::SyncArgs;

    fn sections() -> Vec<Section> {
        vec![
            Section::new("A", "is:pr is:open author:a").unwrap(),
            Section::new("B", "is:pr is:open author:b").unwrap(),
        ]
    }

    async fn run(fake: &Fake, cache: &Cache) -> crate::agent::SyncReport {
        sync_all(fake, cache, &sections(), &[], &SyncArgs::default(), clock).await
    }

    fn searches(state: &State) -> usize {
        state.calls.lock().unwrap().len()
    }

    /// A 429 on the first section: no later request, the rest says why,
    /// and every section holds, so the next run sends nothing either.
    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_stops_the_run_and_holds_the_next() {
        fresh_clock();
        let dir = Dir::new("sync-all-limit");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let first = run(&fake, &cache).await;
        assert_eq!(first.exit_status(), 0);
        assert_eq!(searches(&state), 2);

        state.answers.lock().unwrap().push_back(rate_limited(60));
        let limited = run(&fake, &cache).await;
        assert_eq!(searches(&state), 3, "B was not searched");
        assert_eq!(limited.exit_status(), 5);
        let b = limited.sections[1].result.as_ref().unwrap_err();
        assert_eq!(b.code, ErrorCode::RateLimited);
        assert!(b.message.starts_with("not synced"), "{}", b.message);
        assert!(limited.world.is_err(), "my world was not tried");
        for key in sections().iter().map(|s| s.key.clone()) {
            let sync = cache.section(key, 0).await.unwrap().sync.unwrap();
            assert!(crate::session::rate_hold(&sync, clock()).is_some(), "held");
        }

        let held = run(&fake, &cache).await;
        assert_eq!(searches(&state), 3, "nothing sent during the hold");
        assert_eq!(held.exit_status(), 5);
    }

    /// NEX-129: a rate limit on B holds A too, though A's own last error
    /// was a 502: the next run sends nothing at all.
    #[tokio::test(start_paused = true)]
    async fn any_held_section_holds_the_whole_run() {
        fresh_clock();
        let dir = Dir::new("sync-all-held");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        state.answers.lock().unwrap().extend([
            Err(Error::Host {
                host: "github.com".into(),
                message: "HTTP 502".into(),
            }),
            rate_limited(60),
        ]);
        let first = run(&fake, &cache).await;
        assert_eq!(searches(&state), 2);
        assert_eq!(first.exit_status(), 1, "the first failure sets the status");
        let held = run(&fake, &cache).await;
        assert_eq!(searches(&state), 2, "A was not searched either");
        assert_eq!(held.exit_status(), 5);
    }

    /// NEX-143: A's list synced, then its waiting read hit a rate limit.
    /// A keeps its list facts and says what stopped the run; B is not
    /// searched. The record keeps `complete` and `total`.
    #[tokio::test(start_paused = true)]
    async fn a_stop_after_the_list_keeps_its_facts() {
        fresh_clock();
        let dir = Dir::new("sync-all-stopped");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![waiting_pr(1)]);
        state
            .waiting
            .lock()
            .unwrap()
            .push_back(rate_limited(60).map(|_| vec![]));
        let report = run(&fake, &cache).await;
        assert_eq!(searches(&state), 1, "B was not searched");
        assert_eq!(report.exit_status(), 5);
        let a = &report.sections[0];
        assert_eq!(a.result.as_ref().unwrap(), &(true, 1), "the list synced");
        assert_eq!(a.stopped.as_ref().unwrap().code, ErrorCode::RateLimited);
        let b = report.sections[1].result.as_ref().unwrap_err();
        assert!(b.message.starts_with("not synced"), "{}", b.message);
        let records = crate::agent::sync_records(
            "me@github.com",
            &report,
            clock(),
            &crate::records::Visibility::default(),
        );
        let a = &records[1];
        assert_eq!(a["type"], "section");
        assert_eq!(
            (a["complete"].clone(), a["total"].clone()),
            (true.into(), 1.into())
        );
        assert!(a["error"].is_null());
        assert_eq!(a["stopped"]["code"], "rate_limited");
        assert_eq!(records.last().unwrap()["ok"], false);
    }

    /// NEX-143 review: the same after the unseen-member read. A's list
    /// was incomplete, so its unseen member is read, and that read is
    /// rate limited. A keeps its list facts; B is not searched.
    #[tokio::test(start_paused = true)]
    async fn a_stop_in_the_unseen_read_keeps_the_facts() {
        fresh_clock();
        let dir = Dir::new("sync-all-unseen-stop");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
        assert_eq!(run(&fake, &cache).await.exit_status(), 0);
        tokio::time::advance(MIN).await;
        state.answers.lock().unwrap().push_back(Ok(SearchResult {
            total: 2,
            complete: false,
            prs: vec![pr(1)],
            hidden: None,
            read_all: false,
        }));
        state
            .states
            .lock()
            .unwrap()
            .push_back(rate_limited(60).map(|_| vec![]));
        let before = searches(&state);
        let report = run(&fake, &cache).await;
        assert_eq!(searches(&state), before + 1, "B was not searched");
        assert_eq!(report.exit_status(), 5);
        let a = &report.sections[0];
        assert_eq!(a.result.as_ref().unwrap(), &(false, 2));
        assert_eq!(a.stopped.as_ref().unwrap().code, ErrorCode::RateLimited);
    }

    /// A refused token stops the run too; an ordinary failure does not,
    /// and its backoff does not block the next explicit run.
    #[tokio::test(start_paused = true)]
    async fn only_a_refused_token_or_a_rate_limit_stops_the_run() {
        fresh_clock();
        let dir = Dir::new("sync-all-auth");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        state.answers.lock().unwrap().push_back(Err(Error::Auth {
            message: "bad credentials".into(),
            remediation: "log in".into(),
        }));
        let refused = run(&fake, &cache).await;
        assert_eq!(searches(&state), 1);
        assert_eq!(refused.exit_status(), 3);

        state.answers.lock().unwrap().push_back(Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        }));
        let failed = run(&fake, &cache).await;
        assert_eq!(searches(&state), 3, "B synced after A failed");
        assert!(failed.sections[1].result.is_ok());
        assert!(failed.world.is_ok());

        let again = run(&fake, &cache).await;
        assert_eq!(searches(&state), 5, "a backoff does not hold a command");
        assert_eq!(again.exit_status(), 0);
    }

    /// NEX-224: `ngt sync` says each step before it reads it: each
    /// section with its place, then my world, then with --full the
    /// history again.
    #[tokio::test(start_paused = true)]
    async fn each_step_is_said_before_it_reads() {
        use crate::agent::SyncStep;
        fresh_clock();
        let dir = Dir::new("sync-all-progress");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let fake = Fake(state.clone());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let said = std::sync::Mutex::new(Vec::new());
        let args = SyncArgs {
            full: true,
            repo: None,
        };
        crate::agent::sync_all_with(&fake, &cache, &sections(), &[], &args, clock, |step| {
            let step = match step {
                SyncStep::Section { at, of, title } => format!("section {at}/{of} {title}"),
                SyncStep::World => "world".to_owned(),
                SyncStep::Resync { repo } => format!("resync {repo:?}"),
            };
            said.lock().unwrap().push((step, searches(&state)));
        })
        .await;
        assert_eq!(
            said.into_inner().unwrap(),
            [
                ("section 1/2 A".to_owned(), 0),
                ("section 2/2 B".to_owned(), 1),
                ("world".to_owned(), 2),
                ("resync None".to_owned(), 2),
            ]
        );
    }
}

/// NEX-32: a search reads the cache of the account on screen and echoes
/// the query's number, so the view can drop an older answer.
#[tokio::test(start_paused = true)]
async fn a_search_answers_with_its_query_number() {
    fresh_clock();
    let (mut run, _state, _dir) = open_session("search").await;
    run.send(Command::Search {
        seq: 5,
        query: "body".into(),
    })
    .await;
    let Update::Searched { seq, found } = run.until(|u| matches!(u, Update::Searched { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(seq, 5);
    assert_eq!(found.total, 1);
    assert_eq!(found.hits[0].pr.id, pr_id(1));
    run.send(Command::Search {
        seq: 6,
        query: "nothing-like-it".into(),
    })
    .await;
    let Update::Searched { seq, found } = run.until(|u| matches!(u, Update::Searched { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((seq, found.total), (6, 0));
}

/// NEX-441: a search says how old what it reads is: the oldest of the
/// sections, `:next`'s searches too, and what of it was never read. A
/// query that does not parse is a usage error.
#[tokio::test(start_paused = true)]
async fn a_search_says_the_age_of_what_it_reads() {
    fresh_clock();
    let (mut run, _state, _dir) = open_session("search-age").await;
    let age = async |run: &mut Run, seq| {
        run.send(Command::Search {
            seq,
            query: "body".into(),
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::Searched { seq: s, .. } if *s == seq))
            .await;
        let Update::Searched { found, .. } = u else {
            unreachable!()
        };
        assert_eq!(found.total, 1);
        found.age
    };
    let first = age(&mut run, 1).await;
    assert!(first.oldest_ms.is_some(), "{first:?}");
    assert!(
        first.synced < first.sections,
        ":next was never synced: {first:?}"
    );
    let (shown, problem) = next_after_sync(&mut run).await;
    assert_eq!(problem, None);
    let oldest = (shown.queue.sources.iter())
        .map(|(_, s)| {
            s.as_ref()
                .and_then(|s| s.last_synced_at_ms)
                .expect("synced")
        })
        .min();
    let all = age(&mut run, 2).await;
    assert_eq!(all.synced, all.sections, "{all:?}");
    assert!(all.oldest_ms <= oldest, "{all:?} {oldest:?}");
    // The seeded PR's repo is in my world, and its landings were not read.
    assert!(all.repos > 0 && all.unread == all.repos, "{all:?}");
    run.send(Command::Search {
        seq: 3,
        query: "since:7".into(),
    })
    .await;
    let u = run
        .until(|u| matches!(u, Update::SearchFailed { seq: 3, .. }))
        .await;
    assert!(
        matches!(&u, Update::SearchFailed { code: "usage", .. }),
        "{u:?}"
    );
}

/// NEX-325: a search reads under the session's scope, as the feeds do,
/// and counts what it hides.
#[tokio::test(start_paused = true)]
async fn a_search_follows_the_scope() {
    use crate::scope::Saved;
    fresh_clock();
    let (mut run, _state, _dir) = open_session("search-scope").await;
    let search = async |run: &mut Run, seq| {
        run.send(Command::Search {
            seq,
            query: "body".into(),
        })
        .await;
        let u = run
            .until(|u| matches!(u, Update::Searched { seq: s, .. } if *s == seq))
            .await;
        let Update::Searched { found, .. } = u else {
            unreachable!()
        };
        (found.total, found.outside)
    };
    assert_eq!(search(&mut run, 1).await, (1, 0));
    run.send(Command::Scope(Some(Saved::Typed("acme/web".into()))))
        .await;
    assert_eq!(search(&mut run, 2).await, (0, 1), "outside, and counted");
    run.send(Command::Scope(None)).await;
    assert_eq!(search(&mut run, 3).await, (1, 0));
}

/// NEX-296: the diff's `/` runs in the session's worker and echoes its
/// number. Two sent at once: the newer replaces the older if the older
/// still runs. It may have ended by then, so its answer can come first
/// (NEX-305); the view drops it by its number.
#[tokio::test(start_paused = true)]
async fn a_diff_search_answers_the_newest_query() {
    fresh_clock();
    let (mut run, _state, _dir) = open_session("diff-search").await;
    let rows = std::sync::Arc::new(crate::diff::rows::DiffRows::new(crate::diff::PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files: vec![crate::diff::FileDiff {
            path: "src/lock.rs".into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: Some("@@ -1,0 +1,1 @@\n+let guard = lock();".into()),
            blob_oid: None,
        }],
        files_total: 1,
        fetched_at_ms: 0,
        blob_oids_known: true,
    }));
    let search = |seq, query: &str| Command::DiffSearch {
        seq,
        rows: std::sync::Arc::clone(&rows),
        threads: std::sync::Arc::default(),
        query: query.into(),
    };
    run.send(search(1, "guard")).await;
    run.send(search(2, "lock")).await;
    let found = loop {
        let Update::DiffSearched { seq, found } = run
            .until(|u| matches!(u, Update::DiffSearched { .. }))
            .await
        else {
            unreachable!()
        };
        if seq == 2 {
            break found;
        }
        assert_eq!(seq, 1);
    };
    assert_eq!(found.expect("searched").matches, 2, "lock() and lock.rs");
}

/// NEX-64: `:next` with stale searches sends the queue as stored, then
/// syncs the three built-in searches in the background and sends it again.
#[tokio::test(start_paused = true)]
async fn next_syncs_its_searches_when_stale() {
    fresh_clock();
    let (mut run, _state, _dir) = open_session("next-sync").await;
    run.send(Command::Next { sync: false }).await;
    let mut seen = Vec::new();
    loop {
        let Update::Next { shown, syncing, .. } =
            run.until(|u| matches!(u, Update::Next { .. })).await
        else {
            unreachable!()
        };
        let synced = shown.queue.sources.iter().all(|(_, s)| s.is_some());
        seen.push((syncing, synced));
        if !syncing && synced {
            break;
        }
    }
    assert_eq!(seen, [(false, false), (true, false), (false, true)]);
}

/// A visible :next asks again after each section update. Fresh cache
/// reads must not keep its host data at the old five-minute cadence.
#[tokio::test(start_paused = true)]
async fn a_visible_next_refreshes_at_the_focused_cadence() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("next-live").await;
    next_after_sync(&mut run).await;
    let before = state.queries.lock().unwrap().len();
    let end = Instant::now() + schedule::jitter(schedule::FOCUSED, 0.0);
    while tokio::time::timeout_at(end, run.updates.recv())
        .await
        .is_ok()
    {}
    run.send(Command::Next { sync: false }).await;
    let deadline = Instant::now() + SEC;
    let mut started = false;
    while let Ok(Some(update)) = tokio::time::timeout_at(deadline, run.updates.recv()).await {
        if matches!(update, Update::Next { syncing: true, .. }) {
            started = true;
            break;
        }
    }
    assert!(started, ":next must fetch current data, not only reread it");
    run.until(|u| matches!(u, Update::Next { syncing: false, .. }))
        .await;
    assert!(state.queries.lock().unwrap().len() >= before + 3);
}

/// NEX-278 (founder, 2026-11-02): `r` on the CI board syncs what it
/// shows: `:next`'s searches (my PRs) and my world's events (the default
/// branches).
#[tokio::test(start_paused = true)]
async fn r_on_the_ci_board_syncs_its_prs_and_branches() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("board-r").await;
    next_after_sync(&mut run).await;
    run.send(Command::Active).await;
    run.world_synced().await;
    let searches = state.queries.lock().unwrap().len();
    let events = state.activity_calls.lock().unwrap().len();

    let from = run.seen.len();
    let asked = clock();
    run.send(Command::SyncBoard).await;
    // The branches now, not at the world's next turn.
    run.world_synced().await;
    assert!(clock() - asked < 5_000, "{} ms later", clock() - asked);
    assert!(
        state.activity_calls.lock().unwrap().len() > events,
        "the branches"
    );
    // My PRs: a `:next` sync that started and ended.
    let next_done = |seen: &[Update]| {
        let mut started = false;
        seen.iter().any(|u| match u {
            Update::Next { syncing, .. } => {
                started |= *syncing;
                started && !*syncing
            }
            _ => false,
        })
    };
    while !next_done(&run.seen[from..]) {
        run.until(|u| matches!(u, Update::Next { .. })).await;
    }
    assert!(
        state.queries.lock().unwrap().len() >= searches + 3,
        "my PRs"
    );
}

/// The `:next` update after a sync: the first one that is not syncing
/// once `r` started a sync.
async fn next_after_sync(run: &mut Run) -> (Arc<crate::next::Shown>, Option<String>) {
    run.send(Command::Next { sync: true }).await;
    let mut synced = false;
    loop {
        let Update::Next {
            shown,
            syncing,
            problem,
        } = run.until(|u| matches!(u, Update::Next { .. })).await
        else {
            unreachable!()
        };
        synced |= syncing;
        if synced && !syncing {
            return (shown, problem);
        }
    }
}

/// A secondary host-wide failure must stop the next source too, while
/// keeping the successful list and its separate waiting-read error.
#[tokio::test(start_paused = true)]
async fn a_waiting_failure_stops_the_next_sources() {
    fresh_clock();
    for (name, error) in [
        (
            "next-waiting-limit",
            Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 600,
            },
        ),
        (
            "next-waiting-auth",
            Error::Auth {
                message: "token refused".into(),
                remediation: "authenticate again".into(),
            },
        ),
    ] {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        let mut p = pr(1);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        *state.fallback.lock().unwrap() = Some(vec![p]);
        let expected = error.code();
        state.waiting.lock().unwrap().push_back(Err(error));
        let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, false).await;
        assert_eq!(state.waiting_calls.lock().unwrap().len(), 1);
        assert_eq!(
            state.queries.lock().unwrap().len(),
            1,
            "no next source after {name}"
        );
        assert_eq!(result.unwrap_err().code(), expected);
        let section = cache
            .section(crate::next::Source::ReviewRequested.section().key, 10)
            .await
            .unwrap();
        assert_eq!(section.prs.len(), 1);
        let sync = section.sync.unwrap();
        assert!(sync.last_error.is_none(), "the list itself succeeded");
        assert!(sync.waiting_error.is_some());
    }
}

/// Review of NEX-426: a failed issue search of YOUR ISSUES does not
/// fail a full `:next` sync whose PR searches succeeded. Its error is
/// stored with its tab, where the lane and the header read it, and the
/// other issue search still runs.
#[tokio::test(start_paused = true)]
async fn a_failed_issue_search_keeps_the_next_sync_good() {
    fresh_clock();
    let dir = Dir::new("next-issue-search-fails");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    for _ in 0..3 {
        state.answers.lock().unwrap().push_back(found(vec![]));
    }
    state.issue_answers.lock().unwrap().extend([
        Err(Error::Network {
            host: "github.com".into(),
            message: "connection reset".into(),
        }),
        Ok(issues_found(vec![])),
    ]);
    let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, true).await;
    assert!(result.is_ok(), "{result:?}");
    let inputs = cache.next_inputs(10).await.unwrap();
    assert!(
        inputs
            .syncs
            .iter()
            .all(|(_, s)| s.as_ref().is_some_and(|s| s.last_error.is_none()))
    );
    let issue = |source: crate::next::IssueSource| {
        inputs
            .issues
            .syncs
            .iter()
            .find(|(s, _)| *s == source)
            .and_then(|(_, s)| s.clone())
            .unwrap()
    };
    assert!(
        issue(crate::next::IssueSource::Assigned)
            .last_error
            .is_some()
    );
    let mentioned = issue(crate::next::IssueSource::Mentioned);
    assert!(mentioned.last_error.is_none() && mentioned.last_synced_at_ms.is_some());
}

/// NEX-372 (review of #619): a host without GitHub's advanced search
/// refuses the search for PRs I reviewed or commented on every round. That
/// failure is stored with its section, and the sync goes on: my PRs'
/// details are read and the sync is good. A failed search of my PRs still
/// stops it.
#[tokio::test(start_paused = true)]
async fn a_refused_reviewed_search_keeps_the_next_sync_going() {
    fresh_clock();
    let refused = || {
        Err(Error::Usage(
            "this host does not support a search with OR or parentheses".into(),
        ))
    };
    let dir = Dir::new("next-reviewed-refused");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    // Review requested: none; mine: one PR; reviewed: refused.
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(vec![]), found(vec![pr(1)]), refused()]);
    let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, true).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "my PR's detail"
    );
    let inputs = cache.next_inputs(10).await.unwrap();
    let sync = |source: crate::next::Source| {
        inputs
            .syncs
            .iter()
            .find(|(s, _)| *s == source)
            .and_then(|(_, s)| s.clone())
    };
    let reviewed = sync(crate::next::Source::Reviewed).expect("the failure is stored");
    assert!(
        reviewed
            .last_error
            .as_ref()
            .is_some_and(|e| e.message.contains("does not support")),
        "{reviewed:?}"
    );
    assert!(sync(crate::next::Source::Mine).is_some_and(|s| s.last_error.is_none()));

    // The search of my PRs failing still fails the sync.
    let dir = Dir::new("next-mine-refused");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(vec![]), refused()]);
    let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, true).await;
    assert!(result.is_err(), "{result:?}");
}

/// NEX-343: a full `:next` sync reads the details of others' PRs I
/// reviewed that it has no threads for, for replies that wait on me. A
/// failed read is logged and the next one goes; a rate limit stops the
/// sync. The searches alone (the alert round) read no detail.
#[tokio::test(start_paused = true)]
async fn the_next_sync_reads_reviewed_prs_for_their_threads() {
    fresh_clock();
    for (name, details, first, calls) in [
        ("next-reviewed-searches", false, None, 0),
        (
            "next-reviewed-failed",
            true,
            Some(Error::Internal("no".into())),
            2,
        ),
        (
            "next-reviewed-limit",
            true,
            Some(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }),
            1,
        ),
    ] {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        // Review requested and mine: none; reviewed: two PRs.
        for prs in [vec![], vec![], vec![pr(1), pr(2)]] {
            state.answers.lock().unwrap().push_back(found(prs));
        }
        let limited = matches!(first, Some(Error::RateLimited { .. }));
        state.by_number.lock().unwrap().extend(first.map(Err));
        let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, details).await;
        let read: Vec<u64> = state
            .by_number_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, n)| *n)
            .collect();
        assert_eq!(read.len(), calls, "{name}: {read:?}");
        assert_eq!(result.is_err(), limited, "{name}");
    }
}

/// NEX-126: a rate limit on the first detail stops `:next`'s sync: no
/// more detail requests, and the view says why.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_stops_the_next_details_at_once() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("next-limit").await;
    *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2), pr(3)]);
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        }));
    let (_, problem) = next_after_sync(&mut run).await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "stopped at once"
    );
    assert!(
        problem
            .as_deref()
            .is_some_and(|p| p.contains("rate limited")),
        "{problem:?}"
    );
}

/// NEX-350: a rate limit that `:next`'s details pass meets binds the
/// account: it is stored, and the next `:next` sync, also another
/// process's, asks the host for nothing while it holds.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_in_the_next_details_holds_the_next_sync() {
    fresh_clock();
    let dir = Dir::new("next-details-held");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    // Review requested and mine: none; reviewed: one PR to read.
    for prs in [vec![], vec![], vec![pr(1)]] {
        state.answers.lock().unwrap().push_back(found(prs));
    }
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    let result = crate::next::sync(&Fake(state.clone()), &cache, &[], clock, true).await;
    assert_eq!(result.unwrap_err().code(), ErrorCode::RateLimited);
    assert!(
        cache
            .world_hold()
            .await
            .unwrap()
            .is_some_and(|t| t > clock()),
        "the limit is stored"
    );
    let other = Cache::open(&dir.0, &owner()).unwrap();
    let asked = state.queries.lock().unwrap().len();
    let result = crate::next::sync(&Fake(state.clone()), &other, &[], clock, true).await;
    assert_eq!(result.unwrap_err().code(), ErrorCode::RateLimited);
    assert_eq!(state.queries.lock().unwrap().len(), asked, "no search");
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 1, "no detail");
}

/// NEX-350: a stored rate limit holds `:next`'s sync, whether this
/// process or another one stored it. `r` and a stale view ask the host
/// for nothing and say why; the sync runs when the hold ends, unasked.
#[tokio::test(start_paused = true)]
async fn a_stored_rate_limit_holds_the_next_sync_until_it_ends() {
    fresh_clock();
    for (name, elsewhere) in [("next-held-here", false), ("next-held-elsewhere", true)] {
        let (mut run, state, dir) = open_session(name).await;
        let reviewed = |state: &State| {
            state
                .queries
                .lock()
                .unwrap()
                .iter()
                .filter(|q| q.contains("reviewed-by:@me"))
                .count()
        };
        let until = clock() + 600_000;
        if elsewhere {
            let other = Cache::open(&dir.0, &owner()).unwrap();
            other.hold_events(until).await.unwrap();
        } else {
            // This process meets the limit on its first search.
            state
                .answers
                .lock()
                .unwrap()
                .push_back(Err(Error::RateLimited {
                    host: "github.com".into(),
                    retry_after_secs: 600,
                }));
            next_after_sync(&mut run).await;
        }
        let asked = state.queries.lock().unwrap().len();
        let limited = |u: &Update| matches!(u, Update::Next { problem: Some(p), syncing: false, .. } if p.contains("rate limited"));
        // `r`, and a stale view that asks again.
        for sync in [true, false] {
            run.send(Command::Next { sync }).await;
            run.until(limited).await;
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        run.drain();
        assert_eq!(
            state.queries.lock().unwrap().len(),
            asked,
            "{name}: nothing asked during the hold"
        );
        assert!(state.by_number_calls.lock().unwrap().is_empty(), "{name}");
        assert_eq!(reviewed(&state), 0, "{name}");
        // The sync runs when the hold ends, with no new `r`.
        let end = tokio::time::Instant::now() + Duration::from_secs(600);
        while reviewed(&state) == 0 {
            assert!(
                tokio::time::Instant::now() < end,
                "{name}: no sync after the hold"
            );
            tokio::time::sleep(SEC).await;
        }
        assert!(clock() >= until, "{name}: not before the hold ends");
        run.until(|u| {
            matches!(
                u,
                Update::Next {
                    problem: None,
                    syncing: false,
                    ..
                }
            )
        })
        .await;
    }
}

/// NEX-126: a failed read of waiting workflows is in the cache, also
/// when another ngt synced. `:next` says so: rows it did not read stay
/// "not checked".
#[tokio::test(start_paused = true)]
async fn next_shows_a_stored_waiting_read_failure() {
    fresh_clock();
    let (mut run, _state, dir) = open_session("next-waiting").await;
    let (_, problem) = next_after_sync(&mut run).await;
    assert_eq!(problem, None);
    let other = Cache::open(&dir.0, &owner()).unwrap();
    other
        .record_waiting_error(
            crate::next::Source::Mine.section().key,
            Some("rate limited by github.com; retry in 60 s".into()),
        )
        .await
        .unwrap();
    run.send(Command::Next { sync: false }).await;
    let Update::Next { problem, .. } = run.until(|u| matches!(u, Update::Next { .. })).await else {
        unreachable!()
    };
    assert_eq!(
        problem.as_deref(),
        Some("waiting workflows not read: rate limited by github.com; retry in 60 s")
    );
}

/// Review of NEX-426: a failed issue search of YOUR ISSUES is stored
/// with its tab, also by another ngt; `:next`'s problem line names it as
/// the lane's.
#[tokio::test(start_paused = true)]
async fn next_shows_a_stored_issue_search_failure() {
    fresh_clock();
    let (mut run, _state, dir) = open_session("next-issue-failed").await;
    let (_, problem) = next_after_sync(&mut run).await;
    assert_eq!(problem, None);
    let other = Cache::open(&dir.0, &owner()).unwrap();
    other
        .record_issue_tab_failure(
            crate::next::IssueSource::Assigned.tab().key,
            clock(),
            &Error::Network {
                host: "github.com".into(),
                message: "connection reset".into(),
            },
            None,
        )
        .await
        .unwrap();
    run.send(Command::Next { sync: false }).await;
    let Update::Next { problem, .. } = run.until(|u| matches!(u, Update::Next { .. })).await else {
        unreachable!()
    };
    let problem = problem.unwrap_or_default();
    assert!(problem.starts_with("your issues not read: "), "{problem}");
}

/// NEX-126, NEX-129: when the cache cannot be read, `:next` still gets an
/// update that says why; the view keeps what it shows. The next good read
/// clears the problem: a read error is not a sync's problem.
#[tokio::test(start_paused = true)]
async fn next_says_when_the_cache_cannot_be_read() {
    fresh_clock();
    let (mut run, _state, dir) = open_session("next-unreadable").await;
    let (before, _) = next_after_sync(&mut run).await;
    assert!(!before.queue.sources.is_empty());
    let path = Cache::file_path(&dir.0, &owner().account);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE sync_state RENAME TO sync_state_gone")
        .unwrap();
    run.send(Command::Next { sync: false }).await;
    let Update::NextFailed { problem } = run
        .until(|u| matches!(u, Update::Next { .. } | Update::NextFailed { .. }))
        .await
    else {
        panic!("no NextFailed");
    };
    assert!(problem.contains("cache"), "{problem}");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE sync_state_gone RENAME TO sync_state")
        .unwrap();
    run.send(Command::Next { sync: false }).await;
    let Update::Next { problem, .. } = run.until(|u| matches!(u, Update::Next { .. })).await else {
        unreachable!()
    };
    assert_eq!(problem, None, "the read error is gone after a good read");
}

/// NEX-64: `z` puts a PR apart until it changes, and `z` in the snoozed
/// list brings it back. A snooze taken at an older state wakes at once and
/// leaves the file. A snooze that cannot be saved says so.
#[tokio::test(start_paused = true)]
async fn a_snooze_moves_a_pr_apart_until_it_changes() {
    fresh_clock();
    let state_dir = Dir::new("next-snooze-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, state, _dir) = open_session("next-snooze").await;
    // Review requested holds PR 1; my PRs and my reviews are empty.
    *state.fallback.lock().unwrap() = Some(Vec::new());
    state.answers.lock().unwrap().push_back(found(vec![pr(1)]));
    // The answer once no sync runs and every search has synced.
    let next = async |run: &mut Run, command: Command| {
        run.send(command).await;
        loop {
            let Update::Next {
                shown,
                syncing,
                problem,
            } = run.until(|u| matches!(u, Update::Next { .. })).await
            else {
                unreachable!()
            };
            if !syncing && shown.queue.sources.iter().all(|(_, s)| s.is_some()) {
                return (shown, problem);
            }
        }
    };
    let (shown, problem) = next(&mut run, Command::Next { sync: false }).await;
    assert_eq!(problem, None);
    let row = shown.queue.rows[0].pr.clone();
    let id = row.id.to_string();
    let snooze = |f: Option<String>| Command::Snooze {
        id: row.id.clone(),
        fingerprint: f,
    };
    let file = crate::next::snooze::file(&state_dir.0, &owner().account);

    let (shown, _) = next(&mut run, snooze(Some(crate::next::fingerprint(&row)))).await;
    assert!(shown.queue.rows.iter().all(|r| r.pr.id != row.id));
    assert_eq!(shown.snoozed[0].pr.id, row.id);
    assert!(crate::next::snooze::load(&file).contains_key(&id));

    let (shown, _) = next(&mut run, snooze(None)).await;
    assert!(shown.snoozed.is_empty());
    assert_eq!(shown.queue.rows[0].pr.id, row.id);
    assert!(crate::next::snooze::load(&file).is_empty());

    let (shown, _) = next(&mut run, snooze(Some("an older head|ci|review".into()))).await;
    assert!(shown.snoozed.is_empty(), "changed since: awake");
    assert!(crate::next::snooze::load(&file).is_empty(), "and forgotten");

    // A file where the snoozes' directory should be.
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file.parent().unwrap(), "").unwrap();
    let (shown, problem) = next(&mut run, snooze(Some(crate::next::fingerprint(&row)))).await;
    assert!(shown.snoozed.is_empty());
    assert!(
        problem.is_some_and(|p| p.starts_with("cannot save the snooze")),
        "the failure shows"
    );
    STATE_DIR.with(|s| *s.borrow_mut() = None);
}

/// NEX-261: `:next`'s rows carry the head of the diff last opened, from
/// the local state; a PR never opened carries none.
#[tokio::test(start_paused = true)]
async fn next_rows_carry_the_looked_head() {
    fresh_clock();
    let state_dir = Dir::new("next-looked-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, state, _dir) = open_session("next-looked").await;
    *state.fallback.lock().unwrap() = Some(Vec::new());
    state
        .answers
        .lock()
        .unwrap()
        .push_back(found(vec![pr(1), pr(2)]));
    let file = crate::seen::file(&state_dir.0, &owner().account);
    let mut seen = crate::seen::Seen::new();
    crate::seen::look(&mut seen, &pr_id(1).to_string(), "abc", 7);
    crate::seen::save(&file, &seen).unwrap();
    run.send(Command::Next { sync: false }).await;
    let shown = loop {
        let Update::Next { shown, syncing, .. } =
            run.until(|u| matches!(u, Update::Next { .. })).await
        else {
            unreachable!()
        };
        if !syncing && !shown.queue.rows.is_empty() {
            break shown;
        }
    };
    let looked = |n: u64| {
        shown
            .queue
            .rows
            .iter()
            .find(|r| r.pr.id.number == n)
            .and_then(|r| r.looked.clone())
            .map(|l| (l.head, l.at_ms))
    };
    assert_eq!(looked(1), Some(("abc".to_owned(), 7)));
    assert_eq!(looked(2), None);
    STATE_DIR.with(|s| *s.borrow_mut() = None);
}

/// NEX-258: the seen hunks a diff sends are saved in the local state, and
/// the diff of that PR opened again gets them; another PR gets none.
#[tokio::test(start_paused = true)]
async fn seen_hunks_are_saved_and_come_back_with_the_diff() {
    fresh_clock();
    let state_dir = Dir::new("seen-hunks-state");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(state_dir.0.clone()));
    let (mut run, _state, _dir) = open_session("seen-hunks").await;
    run.send(Command::SeenHunks {
        id: pr_id(1),
        head: "abc".into(),
        shown: vec![3, 7, 9],
        hunks: vec![7, 3],
    })
    .await;
    run.send(Command::OpenDiff(pr_id(1))).await;
    let seen = async |run: &mut Run| match run.until(|u| matches!(u, Update::DiffSeen { .. })).await
    {
        Update::DiffSeen { id, hunks } => (id, hunks),
        _ => unreachable!(),
    };
    assert_eq!(seen(&mut run).await, (pr_id(1), vec![3, 7]));
    let file = crate::seen::file(&state_dir.0, &owner().account);
    assert!(crate::seen::load(&file).contains_key(&pr_id(1).to_string()));
    run.send(Command::OpenDiff(pr_id(2))).await;
    assert_eq!(seen(&mut run).await, (pr_id(2), vec![]));
    STATE_DIR.with(|s| *s.borrow_mut() = None);
}

/// NEX-64: with no connection, `:next` shows the stored queue and says
/// why it cannot sync; it does not claim to sync.
#[tokio::test(start_paused = true)]
async fn next_without_a_connection_says_why_it_cannot_sync() {
    fresh_clock();
    let dir = Dir::new("next-offline");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (connect, _) = connects(vec![err(Error::Auth {
        message: "gh is not logged in to github.com".into(),
        remediation: "Run `gh auth login`.".into(),
    })]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    run.send(Command::Next { sync: false }).await;
    let mut seen = Vec::new();
    for _ in 0..2 {
        let Update::Next {
            syncing, problem, ..
        } = run.until(|u| matches!(u, Update::Next { .. })).await
        else {
            unreachable!()
        };
        seen.push((syncing, problem));
    }
    assert_eq!(
        seen,
        [
            (false, None),
            (false, Some("cannot sync: not connected to the host".into()))
        ]
    );
}

/// NEX-81: `ci failures` reads each failed Actions job's log. A log that
/// fails is told on its job; a rate limit stops the whole command.
#[tokio::test(start_paused = true)]
async fn failures_read_each_failed_job_and_stop_at_a_rate_limit() {
    fresh_clock();
    let dir = Dir::new("failures");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let mut detail = detail_of(1, "FAILURE");
    detail.checks[0].workflow = Some("CI".into());
    detail.checks[0].event = Some("pull_request".into());
    let mut lint = detail.checks[0].clone();
    lint.key = "run:2".into();
    lint.name = "lint".into();
    detail.checks.push(lint);
    detail.checks_total = 2;
    let log = "2026-09-30T10:00:00.1Z error: the build broke here\n\
               2026-09-30T10:00:00.2Z ##[error]Process completed with exit code 1.\n";
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Ok(detail.clone()));
    state.job_logs.lock().unwrap().extend([
        Ok(crate::ci::JobLog {
            bytes: log.as_bytes().to_vec(),
            total: log.len() as u64,
            start: 0,
        }),
        Err(Error::Host {
            host: "github.com".into(),
            message: "HTTP 410".into(),
        }),
    ]);
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let fake = Fake(state.clone());
    let report = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
        .await
        .unwrap();
    assert_eq!(report.jobs.len(), 2);
    let read = report.jobs[0].excerpt.as_ref().unwrap();
    assert!(read.windows[0].text.contains("the build broke here"));
    assert!(matches!(&report.jobs[1].read.log, Some(Err(f)) if f.code == crate::ErrorCode::Host));
    assert!(report.checks_complete);

    state.by_number.lock().unwrap().push_back(Ok(detail));
    state
        .job_logs
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        }));
    let err = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
        .await
        .unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::RateLimited);
}

/// NEX-386: `ci failures` and the failed job's origin. The PR's base
/// tip still runs the job, and it failed 2 commits below. The PR pushed
/// 3 versions: v1 was green (stored when ngt read the PR then), v2's run
/// was cancelled (read now, as no run is stored), v3 is the head.
mod origin {
    use super::*;
    use crate::landed::RollupContext;
    use crate::origin::{BaseState, BranchTip, Finished};
    use crate::xray::versions::{CiState as VCi, CommitFacts, EventKind, Facts, TimelineEvent};
    use crate::xray::{Commit, CommitList};

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn ci_job(conclusion: Option<&str>) -> RollupContext {
        RollupContext::Run {
            app_id: None,
            id: 1,
            name: "test".into(),
            conclusion: conclusion.map(Into::into),
            app: Some("GitHub Actions".into()),
            workflow: Some("CI".into()),
            event: Some("push".into()),
        }
    }

    /// PR 1 at `head`, its job `CI / test` ended with `conclusion`.
    fn at(head: char, conclusion: &str) -> PrDetailRecord {
        let mut d = detail_of(1, conclusion);
        d.checks[0].workflow = Some("CI".into());
        d.checks[0].event = Some("pull_request".into());
        // One run per head, as on GitHub; within `check_history`'s 30 days.
        d.checks[0].key = format!("run:{head}");
        d.checks[0].started_at_ms = Some(clock() - 2_000);
        d.checks[0].completed_at_ms = Some(clock() - 1_000);
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: Some("main".into()),
            head_ref: None,
            my_review: Some(None),
            review_decision: None,
            ci_state: None,
            head_sha: Some(oid(head)),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d
    }

    fn force_push(id: &str, at_ms: i64, before: char, after: char) -> TimelineEvent {
        TimelineEvent {
            id: id.into(),
            kind: EventKind::HeadForcePush,
            at_ms,
            actor: Some("lena".into()),
            before: Some(oid(before)),
            before_headline: None,
            before_ci: Some(VCi::Success),
            after: Some(oid(after)),
            after_ci: None,
            from_ref: None,
            to_ref: None,
            automatic: false,
        }
    }

    /// The commits of PR 1 at `head`: one commit after two force pushes.
    fn commits(head: char) -> CommitList {
        let events = vec![
            force_push("HRFPE_1", 200, '1', '2'),
            force_push("HRFPE_2", 300, '2', head),
        ];
        CommitList {
            head_oid: oid(head),
            commits: vec![Commit {
                oid: oid(head),
                headline: "fix".into(),
                author_name: None,
                author_login: None,
                authored_at_ms: None,
                committed_at_ms: 1,
                additions: 1,
                deletions: 1,
                changed_files: Some(1),
                facts: Some(CommitFacts {
                    ci: Some(VCi::Failure),
                    parent_count: 1,
                    first_parent: Some(oid('0')),
                }),
            }],
            total: 1,
            fetched_at_ms: clock(),
            versions: Some(Facts {
                base_oid: oid('0'),
                base_ref: None,
                opened_at_ms: 100,
                events_listed: 2,
                events_total: 2,
                events,
                reviews: vec![],
                reviews_listed: 0,
                reviews_total: 0,
            }),
        }
    }

    fn log() -> Result<crate::ci::JobLog> {
        let text = "2026-11-14T10:00:00.1Z ##[error]Process completed with exit code 1.\n";
        Ok(crate::ci::JobLog {
            bytes: text.as_bytes().to_vec(),
            total: text.len() as u64,
            start: 0,
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_job_gets_its_base_state_and_its_push_range() {
        fresh_clock();
        let dir = Dir::new("failures-origin");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        // When ngt read the PR at v1, its job passed.
        cache
            .record_pr_detail(clock(), at('1', "SUCCESS"))
            .await
            .unwrap();
        let state = Arc::new(State::default());
        state
            .by_number
            .lock()
            .unwrap()
            .push_back(Ok(at('3', "FAILURE")));
        state.job_logs.lock().unwrap().push_back(log());
        state
            .branch_tips
            .lock()
            .unwrap()
            .push_back(Ok(Some(BranchTip {
                oid: oid('b'),
                committed_at_ms: Some(clock()),
                parents: vec![oid('p'), oid('q')],
                contexts: vec![ci_job(None)],
                complete: true,
            })));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(commits('3')));
        state.rollup_contexts.lock().unwrap().extend([
            // Below the base tip: still running, then failed.
            Ok(vec![
                (oid('p'), vec![ci_job(None)]),
                (oid('q'), vec![ci_job(Some("FAILURE"))]),
            ]),
            // v2's head: cancelled.
            Ok(vec![(oid('2'), vec![ci_job(Some("CANCELLED"))])]),
        ]);
        let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
        let fake = Fake(state.clone());
        let report = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
            .await
            .unwrap();
        assert!(report.commits_read);
        assert_eq!(*state.tips_asked.lock().unwrap(), ["main"]);
        assert_eq!(
            *state.contexts_asked.lock().unwrap(),
            [vec![oid('p'), oid('q')], vec![oid('2')]]
        );
        let (base, range) = report.jobs[0].origin.clone().unwrap();
        assert_eq!(base.state, BaseState::Running);
        assert_eq!(base.oid, Some(oid('b')));
        assert!(base.read_at_ms.is_some() && base.error.is_none());
        assert_eq!(
            base.finished,
            Some(Finished {
                state: BaseState::Red,
                oid: oid('q'),
                behind: 2,
            })
        );
        let v = |p: Option<crate::origin::Push>| p.and_then(|p| p.version);
        assert_eq!(v(range.last_green), Some(1));
        assert_eq!(v(range.first_red), Some(3));
        assert_eq!(range.between.len(), 1);
        assert_eq!(range.between[0].head, Some(oid('2')));
        assert!(range.complete && range.error.is_none());

        // The records say it.
        let vis = cache.visibility().await.unwrap();
        let records = crate::agent::failures_records("me@github.com", &report, clock(), &vis);
        let job = records.iter().find(|r| r["type"] == "job").unwrap();
        assert_eq!(job["base_state"], "running");
        assert_eq!(job["base_finished"]["state"], "red");
        assert_eq!(job["push_range"]["last_green"]["version"], 1);
        assert_eq!(job["push_range"]["pushes_between"][0]["version"], 2);
        assert_eq!(job["push_range"]["complete"], true);
    }

    /// NEX-396: CodSpeed (app 257293) and Socket Security (app 156372)
    /// both report a check named `build`. Only CodSpeed's failed on the
    /// PR's head. On the base tip CodSpeed's passed and Socket's failed
    /// later; at v1 (stored) CodSpeed's passed and Socket's failed; v2
    /// (read now) cancelled CodSpeed's and passed Socket's. CodSpeed's
    /// job is green on the base and was last green at v1: the other
    /// app's runs never decide. The app goes through the cache: v1's
    /// runs are read back from `check_history`, the head's checks from
    /// `pr_checks`.
    #[tokio::test(start_paused = true)]
    async fn two_apps_checks_of_one_name_are_two_jobs() {
        const CODSPEED: u64 = 257_293;
        const SOCKET: u64 = 156_372;
        fresh_clock();
        let dir = Dir::new("failures-origin-apps");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        // PR 1 at `head`: CodSpeed's and Socket's `build`.
        let at_apps = |head: char, codspeed: &str, socket: &str| {
            let mut d = at(head, codspeed);
            let mut c = d.checks[0].clone();
            c.workflow = None;
            c.event = None;
            c.name = "build".into();
            c.key = format!("run:{}1", head as u32);
            c.app_id = Some(CODSPEED);
            let mut other = c.clone();
            other.key = format!("run:{}2", head as u32);
            other.app_id = Some(SOCKET);
            other.conclusion = Some(socket.into());
            d.checks = vec![c, other];
            d.checks_total = 2;
            d
        };
        let app_run = |id: u64, app: u64, conclusion: &str| RollupContext::Run {
            id,
            name: "build".into(),
            conclusion: Some(conclusion.into()),
            app: None,
            app_id: Some(app),
            workflow: None,
            event: None,
        };
        cache
            .record_pr_detail(clock(), at_apps('1', "SUCCESS", "FAILURE"))
            .await
            .unwrap();
        let state = Arc::new(State::default());
        state
            .by_number
            .lock()
            .unwrap()
            .push_back(Ok(at_apps('3', "FAILURE", "SUCCESS")));
        state
            .branch_tips
            .lock()
            .unwrap()
            .push_back(Ok(Some(BranchTip {
                oid: oid('b'),
                committed_at_ms: Some(clock()),
                parents: vec![oid('p')],
                contexts: vec![
                    app_run(1, CODSPEED, "SUCCESS"),
                    app_run(2, SOCKET, "FAILURE"),
                ],
                complete: true,
            })));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(commits('3')));
        state.rollup_contexts.lock().unwrap().push_back(Ok(vec![(
            oid('2'),
            vec![
                app_run(3, CODSPEED, "CANCELLED"),
                app_run(4, SOCKET, "SUCCESS"),
            ],
        )]));
        let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
        let fake = Fake(state.clone());
        let report = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
            .await
            .unwrap();
        assert_eq!(report.jobs.len(), 1);
        assert_eq!(*state.contexts_asked.lock().unwrap(), [vec![oid('2')]]);
        let (base, range) = report.jobs[0].origin.clone().unwrap();
        assert_eq!(base.state, BaseState::Green);
        let v = |p: Option<crate::origin::Push>| p.and_then(|p| p.version);
        assert_eq!(v(range.last_green), Some(1));
        assert_eq!(v(range.first_red), Some(3));
        assert_eq!(range.between.len(), 1);
        assert!(range.complete && range.error.is_none());
    }

    /// Each read that fails is told on the job, and the command still
    /// prints its failures. A failed commits read stores nothing: the
    /// list read for v1 stays as it was. A rate limit or a refused token
    /// sends no further request (review of #560): its error is told on
    /// the range too.
    #[tokio::test(start_paused = true)]
    async fn failed_reads_make_the_origin_unknown_and_keep_the_cache() {
        fresh_clock();
        let dir = Dir::new("failures-origin-fail");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), at('1', "SUCCESS"))
            .await
            .unwrap();
        let mut old = commits('1');
        old.versions.as_mut().unwrap().events.clear();
        old.versions.as_mut().unwrap().events_listed = 0;
        old.versions.as_mut().unwrap().events_total = 0;
        assert!(cache.record_pr_commits(pr_id(1), old).await.unwrap());
        let before = cache.xray(pr_id(1)).await.unwrap();
        let fake = Fake(Arc::new(State::default()));
        let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
        let failures = [
            Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            },
            Error::Auth {
                message: "refused".into(),
                remediation: "Run `gh auth login`.".into(),
            },
            Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            },
            Error::Host {
                host: "github.com".into(),
                message: "unexpected answer".into(),
            },
        ];
        for e in failures {
            let code = e.code();
            let again = || match &e {
                Error::RateLimited {
                    host,
                    retry_after_secs,
                } => Error::RateLimited {
                    host: host.clone(),
                    retry_after_secs: *retry_after_secs,
                },
                Error::Auth {
                    message,
                    remediation,
                } => Error::Auth {
                    message: message.clone(),
                    remediation: remediation.clone(),
                },
                Error::Network { host, message } => Error::Network {
                    host: host.clone(),
                    message: message.clone(),
                },
                Error::Host { host, message } => Error::Host {
                    host: host.clone(),
                    message: message.clone(),
                },
                _ => unreachable!(),
            };
            let s = &fake.0;
            s.by_number
                .lock()
                .unwrap()
                .push_back(Ok(at('3', "FAILURE")));
            s.job_logs.lock().unwrap().push_back(log());
            s.branch_tips.lock().unwrap().push_back(Err(again()));
            if !e.stops_all() {
                s.commit_lists.lock().unwrap().push_back(Err(again()));
            }
            let reads = s.commit_list_calls.lock().unwrap().len();
            let report = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
                .await
                .unwrap();
            assert!(!report.commits_read);
            let commits_asked = s.commit_list_calls.lock().unwrap().len() - reads;
            assert_eq!(commits_asked, usize::from(!e.stops_all()), "{code:?}");
            assert!(s.contexts_asked.lock().unwrap().is_empty());
            let (base, range) = report.jobs[0].origin.clone().unwrap();
            assert_eq!(base.state, BaseState::Unknown, "{code:?}");
            assert_eq!(base.oid, None);
            assert_eq!(base.error.map(|f| f.code), Some(code));
            assert_eq!(range.first_red, None);
            assert!(!range.complete);
            assert_eq!(range.error.map(|f| f.code), Some(code));
            assert_eq!(cache.xray(pr_id(1)).await.unwrap(), before, "{code:?}");
        }
        // A rate limit below a running base tip stops the reads too.
        let s = &fake.0;
        s.by_number
            .lock()
            .unwrap()
            .push_back(Ok(at('3', "FAILURE")));
        s.job_logs.lock().unwrap().push_back(log());
        s.branch_tips.lock().unwrap().push_back(Ok(Some(BranchTip {
            oid: oid('b'),
            committed_at_ms: Some(clock()),
            parents: vec![oid('p')],
            contexts: vec![ci_job(None)],
            complete: true,
        })));
        s.rollup_contexts
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }));
        let reads = s.commit_list_calls.lock().unwrap().len();
        let report = crate::agent::read_failures(&fake, &cache, &target, 32 * 1024, clock)
            .await
            .unwrap();
        assert_eq!(s.commit_list_calls.lock().unwrap().len(), reads);
        assert_eq!(*s.contexts_asked.lock().unwrap(), [vec![oid('p')]]);
        let (base, range) = report.jobs[0].origin.clone().unwrap();
        assert_eq!(base.state, BaseState::Running);
        let limited = Some(crate::ErrorCode::RateLimited);
        assert_eq!(base.error.map(|f| f.code), limited);
        assert_eq!(range.error.map(|f| f.code), limited);
        assert_eq!(cache.xray(pr_id(1)).await.unwrap(), before);
    }
}

/// A detail read whose checks `watch pr` can call finished (#692): it
/// names the head, no workflow waits for approval there, and GitHub's
/// merge state says that no rule holds the PR.
fn watched(mut d: PrDetailRecord) -> PrDetailRecord {
    d.pr = waiting_pr(d.pr.number);
    d.waiting = Some(Some(0));
    d.merge = Some(crate::merge::MergeFacts {
        state: Some("CLEAN".into()),
        ..crate::merge::MergeFacts::default()
    });
    d
}

/// #692: `watch pr --until checks` said "reached" when the checks GitHub
/// listed had finished, while workflows waited for approval and required
/// checks had not reported (home-assistant/core#191641: 2 of 2 passed, 4
/// workflows waiting, 3 required checks missing). It now goes on until
/// ngt can say that nothing is left to run, and each state says why not.
#[tokio::test(start_paused = true)]
async fn watch_checks_go_on_until_nothing_is_left_to_run() {
    use crate::merge::{BaseRules, MergeFacts};
    use crate::watch::{Outcome, Plan, Until};
    fresh_clock();
    let dir = Dir::new("watch-not-done");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    // Every listed check passed, in each read.
    let done = watched(detail_of(1, "SUCCESS"));
    let blocked = |complete: bool| MergeFacts {
        state: Some("BLOCKED".into()),
        rules: Some(BaseRules {
            required_checks: vec!["build".into()],
            complete,
            ..BaseRules::default()
        }),
        ..MergeFacts::default()
    };
    let waits = PrDetailRecord {
        waiting: Some(Some(4)),
        ..done.clone()
    };
    let missing = PrDetailRecord {
        merge: Some(blocked(true)),
        ..done.clone()
    };
    let rules_cut = PrDetailRecord {
        merge: Some(blocked(false)),
        ..done.clone()
    };
    let not_computed = PrDetailRecord {
        merge: Some(MergeFacts {
            state: Some("UNKNOWN".into()),
            ..MergeFacts::default()
        }),
        ..done.clone()
    };
    let more_checks = PrDetailRecord {
        checks_total: 2,
        ..done.clone()
    };
    // Under rules that block, a check GitHub listed and ngt did not read
    // can be the required one.
    let more_checks_blocked = PrDetailRecord {
        checks_total: 2,
        ..missing.clone()
    };
    // The required check is listed and runs.
    let mut required_runs = PrDetailRecord {
        merge: Some(MergeFacts {
            rules: Some(BaseRules {
                required_checks: vec!["test".into()],
                complete: true,
                ..BaseRules::default()
            }),
            ..blocked(true)
        }),
        ..done.clone()
    };
    required_runs.checks[0].status = Some("IN_PROGRESS".into());
    required_runs.checks[0].conclusion = None;
    let not_counted = PrDetailRecord {
        waiting: Some(None),
        ..done.clone()
    };
    state.by_number.lock().unwrap().extend([
        Ok(waits),
        Ok(missing),
        Ok(rules_cut),
        Ok(not_computed),
        Ok(more_checks),
        Ok(more_checks_blocked),
        Ok(required_runs),
        Ok(not_counted),
        Ok(done),
    ]);
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let plan = Plan {
        until: Until::Checks,
        interval_ms: 30_000,
        timeout_ms: 1_500_000,
    };
    let mut lines = Vec::new();
    let outcome = crate::watch::run(
        ok(&state, &cache, "me@github.com")().unwrap(),
        || std::future::ready(Err(Error::Internal("connected again".into()))),
        &target,
        plan,
        clock,
        |v| lines.push(v),
    )
    .await;
    assert_eq!(outcome.unwrap(), Outcome::Reached);
    let states: Vec<_> = lines.iter().filter(|l| l["type"] == "state").collect();
    let said: Vec<_> = states
        .iter()
        .map(|l| {
            (
                l["checks"]["not_done"].clone(),
                l["checks"]["waiting"].clone(),
            )
        })
        .collect();
    let json = |codes: &[&str], waiting: Option<u64>| {
        (serde_json::json!(codes), serde_json::json!(waiting))
    };
    assert_eq!(
        said,
        [
            json(&["workflows_waiting_approval"], Some(4)),
            json(&["required_checks_missing"], Some(0)),
            // Rules not read whole, then a merge state GitHub has not
            // computed: the same reason (the verdict differs).
            json(&["required_checks_not_known"], Some(0)),
            json(&["required_checks_not_known"], Some(0)),
            json(&["checks_not_all_read"], Some(0)),
            json(
                &["checks_not_all_read", "required_checks_not_known"],
                Some(0)
            ),
            json(&["running", "required_checks_pending"], Some(0)),
            json(&["workflows_waiting_not_known"], None),
            json(&[], Some(0)),
        ],
        "{lines:#?}"
    );
    // Every other read listed 1 check, passed and none running: the
    // rule before #692 called each of them finished.
    for (i, l) in states.iter().enumerate() {
        let running = u64::from(i == 6);
        assert_eq!(l["checks"]["passed"], 1 - running, "{l}");
        assert_eq!(l["checks"]["running"], running, "{l}");
    }
    let end = lines.last().unwrap();
    assert_eq!(end["outcome"], "reached");
    assert_eq!(end["polls"], 9, "it went on through every read");
}

/// NEX-81: `watch pr` prints a state only when it changes, rides out a
/// network hiccup, and ends when the checks finish.
#[tokio::test(start_paused = true)]
async fn watch_prints_changes_and_ends_when_its_state_comes() {
    use crate::watch::{Outcome, Plan, Until};
    fresh_clock();
    let dir = Dir::new("watch");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let mut running = watched(detail_of(1, "SUCCESS"));
    running.checks[0].status = Some("IN_PROGRESS".into());
    running.checks[0].conclusion = None;
    let done = watched(detail_of(1, "SUCCESS"));
    let hiccup = || {
        Err(Error::Network {
            host: "github.com".into(),
            message: "reset".into(),
        })
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let plan = |until| Plan {
        until,
        interval_ms: 30_000,
        timeout_ms: 1_500_000,
    };
    let watch = |until| {
        let (state, cache, target) = (state.clone(), cache.clone(), &target);
        async move {
            let mut lines = Vec::new();
            let r = crate::watch::run(
                ok(&state, &cache, "me@github.com")().unwrap(),
                || std::future::ready(Err(Error::Internal("connected again".into()))),
                target,
                plan(until),
                clock,
                |v| lines.push(v),
            )
            .await;
            (r, lines)
        }
    };

    state.by_number.lock().unwrap().extend([
        Ok(running.clone()),
        hiccup(),
        Ok(running.clone()),
        Ok(done.clone()),
    ]);
    let (outcome, lines) = watch(Until::Checks).await;
    assert_eq!(outcome.unwrap(), Outcome::Reached);
    let types: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        ["meta", "state", "state", "end"],
        "no line for no change"
    );
    assert_eq!(lines[1]["checks"]["running"], 1);
    assert_eq!(lines[2]["checks"]["running"], 0);
    assert_eq!(lines[3]["outcome"], "reached");
    assert_eq!(lines[3]["polls"], 3);

    // Nothing changes: the timeout ends it. Reads at 0 s, 30 s, … and the
    // last one at the deadline: 25 min at 30 s is 51 reads.
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..60).map(|_| Ok(running.clone())));
    let (outcome, lines) = watch(Until::Checks).await;
    assert_eq!(outcome.unwrap(), Outcome::Timeout);
    assert_eq!(lines.len(), 3, "meta, one state, end");
    assert_eq!(lines[2]["polls"], 51);
    assert_eq!(lines[2]["elapsed_ms"], 1_500_000);
    state.by_number.lock().unwrap().clear();

    // Three network failures in a row stop it; a rate limit at once.
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(running.clone()), hiccup(), hiccup(), hiccup()]);
    let (outcome, lines) = watch(Until::Checks).await;
    assert_eq!(outcome.unwrap_err().code(), crate::ErrorCode::Network);
    assert!(
        lines.iter().all(|l| l["type"] != "end"),
        "a cut stream has no end"
    );
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        })]);
    let (outcome, _) = watch(Until::Checks).await;
    assert_eq!(outcome.unwrap_err().code(), crate::ErrorCode::RateLimited);

    // A merged PR ends a watch for a failure: exit 9. Last: merged is final.
    let mut merged = done.clone();
    merged.pr.state = ngt_proto::PrState::Merged;
    state
        .by_number
        .lock()
        .unwrap()
        .extend([Ok(running.clone()), Ok(merged)]);
    let (outcome, lines) = watch(Until::Failure).await;
    assert_eq!(outcome.unwrap(), Outcome::PrMerged);
    assert_eq!(lines.last().unwrap()["outcome"], "pr_merged");
}

/// NEX-45: a review write from the command line. A dry run and a stale
/// plan send nothing; the dry run's plan ID sends the write once; a thread
/// the PR does not hold is refused before the host is asked.
#[tokio::test(start_paused = true)]
async fn a_cli_write_is_sent_only_with_its_dry_runs_plan() {
    use crate::review::{WriteContext, WriteKind};
    use crate::writes::{Outcome, Request};
    fresh_clock();
    let dir = Dir::new("cli-writes");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let mut detail = detail_of(1, "SUCCESS");
    detail.threads = vec![crate::cache::ThreadRecord {
        node_id: "PRRT_1".into(),
        path: "src/lib.rs".into(),
        line: Some(9),
        original_line: Some(9),
        start_line: None,
        diff_side: Some("RIGHT".into()),
        is_resolved: false,
        is_outdated: false,
        comments_total: 0,
        comments: vec![],
        viewer_can_resolve: Some(true),
        viewer_can_unresolve: Some(false),
    }];
    detail.threads_total = 1;
    let context = |head: &str| WriteContext {
        head_oid: head.repeat(40),
        viewer_is_author: false,
        is_draft: false,
        pending: None,
        reviewers: vec![],
        ..WriteContext::default()
    };
    let answer = |state: &State, head: &str| {
        state
            .by_number
            .lock()
            .unwrap()
            .extend((0..4).map(|_| Ok(detail.clone())));
        state.contexts.lock().unwrap().push_back(Ok(context(head)));
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let fake = Fake(state.clone());
    let reply = Request {
        kind: WriteKind::Reply,
        thread: Some("PRRT_1".into()),
        login: None,
        body: Some("Fixed in the next push.".into()),
    };
    let run = |confirm: Option<String>| {
        let (fake, cache, target, reply) = (&fake, &cache, &target, &reply);
        async move { crate::writes::run(fake, cache, target, reply, confirm.as_deref(), clock).await }
    };

    answer(&state, "a");
    let dry = run(None).await.unwrap();
    assert_eq!(dry.outcome, None);
    assert_eq!(dry.exit_status(), 6);
    assert!(
        dry.plan_id.starts_with("p1.aaaaaaaaaaaa."),
        "{}",
        dry.plan_id
    );
    assert!(state.writes.lock().unwrap().is_empty(), "a dry run sends");
    // The dry run names the thread's place, as the TUI's dialog does
    // (NEX-203): the PR alone does not say which thread.
    assert_eq!(dry.lines[1], "thread at src/lib.rs:9", "{:?}", dry.lines);

    // The head moved: nothing is sent.
    answer(&state, "b");
    let err = run(Some(dry.plan_id.clone())).await.unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::PlanStale);
    assert!(
        state.writes.lock().unwrap().is_empty(),
        "a stale plan sends"
    );

    answer(&state, "a");
    let sent = run(Some(dry.plan_id.clone())).await.unwrap();
    assert_eq!(sent.outcome, Some(Outcome::Sent));
    assert_eq!(sent.exit_status(), 0);
    assert_eq!(*state.writes.lock().unwrap(), [WriteKind::Reply]);

    // A lost answer is unknown, not an error and not "sent".
    answer(&state, "a");
    state
        .write_results
        .lock()
        .unwrap()
        .push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
    let lost = run(Some(dry.plan_id.clone())).await.unwrap();
    assert!(matches!(lost.outcome, Some(Outcome::Unknown(_))));
    assert_eq!(lost.exit_status(), 1);

    // Another PR's thread: refused before the host is asked.
    state.contexts.lock().unwrap().clear();
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| Ok(detail.clone())));
    let other = Request {
        thread: Some("PRRT_9".into()),
        ..reply.clone()
    };
    let err = crate::writes::run(&fake, &cache, &target, &other, None, clock)
        .await
        .unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::NotFound);
    assert_eq!(state.writes.lock().unwrap().len(), 2);
}

/// A stored review thread with GitHub's two permissions (NEX-199).
fn thread_with(
    id: &str,
    resolved: bool,
    can_resolve: Option<bool>,
    can_unresolve: Option<bool>,
) -> crate::cache::ThreadRecord {
    crate::cache::ThreadRecord {
        node_id: id.into(),
        path: "src/lib.rs".into(),
        line: Some(9),
        original_line: Some(9),
        start_line: None,
        diff_side: Some("RIGHT".into()),
        is_resolved: resolved,
        is_outdated: false,
        comments_total: 0,
        comments: vec![],
        viewer_can_resolve: can_resolve,
        viewer_can_unresolve: can_unresolve,
    }
}

/// The threads of NEX-199, as GitHub gave their permissions live: a
/// resolved one may only be unresolved, an open one only resolved, and
/// one where GitHub refuses both.
fn threads_both_ways() -> Vec<crate::cache::ThreadRecord> {
    vec![
        thread_with("PRRT_done", true, Some(false), Some(true)),
        thread_with("PRRT_open", false, Some(true), Some(false)),
        thread_with("PRRT_locked", true, Some(false), Some(false)),
        thread_with("PRRT_shut", false, Some(false), Some(false)),
    ]
}

/// NEX-199: `pr unresolve` on a resolved thread is planned and sent (it
/// was refused: core read `viewerCanResolve`, which GitHub sets to false
/// on every resolved thread). `pr resolve` on an open thread still goes;
/// where GitHub says no, nothing is sent and the host is not asked.
#[tokio::test(start_paused = true)]
async fn a_cli_thread_write_checks_the_permission_of_its_direction() {
    use crate::review::{WriteContext, WriteKind};
    use crate::writes::{Outcome, Request};
    fresh_clock();
    let dir = Dir::new("cli-unresolve");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let mut detail = detail_of(1, "SUCCESS");
    detail.threads = threads_both_ways();
    detail.threads_total = 4;
    let answer = |with_context: bool| {
        state
            .by_number
            .lock()
            .unwrap()
            .extend((0..4).map(|_| Ok(detail.clone())));
        if with_context {
            state.contexts.lock().unwrap().push_back(Ok(WriteContext {
                head_oid: "a".repeat(40),
                ..WriteContext::default()
            }));
        }
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let fake = Fake(state.clone());
    let req = |kind, thread: &str| Request {
        kind,
        thread: Some(thread.into()),
        login: None,
        body: None,
    };
    let run = |req: Request, confirm: Option<String>| {
        let (fake, cache, target) = (&fake, &cache, &target);
        async move { crate::writes::run(fake, cache, target, &req, confirm.as_deref(), clock).await }
    };

    for (kind, thread) in [
        (WriteKind::Unresolve, "PRRT_done"),
        (WriteKind::Resolve, "PRRT_open"),
    ] {
        answer(true);
        let dry = run(req(kind, thread), None).await.unwrap();
        assert_eq!(dry.outcome, None, "{kind:?}");
        answer(true);
        let sent = run(req(kind, thread), Some(dry.plan_id)).await.unwrap();
        assert_eq!(sent.outcome, Some(Outcome::Sent), "{kind:?}");
    }
    assert_eq!(
        *state.writes.lock().unwrap(),
        [WriteKind::Unresolve, WriteKind::Resolve]
    );

    state.contexts.lock().unwrap().clear();
    for (kind, thread, why) in [
        (
            WriteKind::Unresolve,
            "PRRT_locked",
            "GitHub does not let you unresolve this thread",
        ),
        (
            WriteKind::Resolve,
            "PRRT_shut",
            "GitHub does not let you resolve this thread",
        ),
        (
            WriteKind::Resolve,
            "PRRT_done",
            "the thread is already resolved",
        ),
        (
            WriteKind::Unresolve,
            "PRRT_open",
            "the thread is not resolved",
        ),
    ] {
        answer(false);
        let err = run(req(kind, thread), None).await.unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage, "{thread}");
        assert_eq!(err.to_string(), format!("{why}; nothing was sent"));
    }
    assert_eq!(state.writes.lock().unwrap().len(), 2, "a refusal sends");
}

/// NEX-167: `pr merge` from the command line. Only a ready merge line
/// plans a merge; the plan names the head and the way, so a change of
/// either sends nothing; read-only mode refuses it.
#[tokio::test(start_paused = true)]
async fn a_cli_merge_goes_only_when_ready_and_as_planned() {
    use crate::merge::MergeFacts;
    use crate::review::{MergeContext, MergeHow, MergeMethod, WriteContext, WriteKind};
    use crate::writes::{Outcome, Request};
    fresh_clock();
    let dir = Dir::new("cli-merge");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let detail = |merge_state: &str| {
        let mut d = detail_of(1, "SUCCESS");
        d.pr = waiting_pr(1);
        // A detail read always reads the stack: here, none (NEX-192).
        d.pr.details.as_mut().unwrap().stack = Some(None);
        d.merge = Some(MergeFacts {
            state: Some(merge_state.into()),
            mergeable: Some("MERGEABLE".into()),
            ..MergeFacts::default()
        });
        d
    };
    let context = |head: &str, queue: bool| WriteContext {
        head_oid: head.repeat(40),
        state: Some(PrState::Open),
        merge: Some(MergeContext {
            queue,
            default_method: Some(MergeMethod::Squash),
            allowed: vec![MergeMethod::Merge, MergeMethod::Squash],
            ..MergeContext::default()
        }),
        ..WriteContext::default()
    };
    let answer = |d: PrDetailRecord, ctx: WriteContext| {
        let mut by_number = state.by_number.lock().unwrap();
        by_number.clear();
        by_number.extend((0..4).map(|_| Ok(d.clone())));
        let mut contexts = state.contexts.lock().unwrap();
        contexts.clear();
        contexts.push_back(Ok(ctx));
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let fake = Fake(state.clone());
    let merge = Request {
        kind: WriteKind::Merge,
        thread: None,
        login: None,
        body: None,
    };
    let run = |confirm: Option<String>| {
        let (fake, cache, target, merge) = (&fake, &cache, &target, &merge);
        async move { crate::writes::run(fake, cache, target, merge, confirm.as_deref(), clock).await }
    };

    // Blocked: refused with the merge line's words, nothing planned.
    answer(detail("BLOCKED"), context("a", false));
    let err = run(None).await.unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::Usage);
    assert!(err.to_string().contains("blocked"), "{err}");

    answer(detail("CLEAN"), context("a", false));
    let dry = run(None).await.unwrap();
    assert_eq!(dry.outcome, None);
    assert_eq!(dry.merge, Some(MergeHow::Now(MergeMethod::Squash)));

    // The way changed (the base got a merge queue): the plan is stale.
    answer(detail("CLEAN"), context("a", true));
    let err = run(Some(dry.plan_id.clone())).await.unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::PlanStale);
    // The head moved since the PR was read: refused.
    answer(detail("CLEAN"), context("b", false));
    let err = run(Some(dry.plan_id.clone())).await.unwrap_err();
    assert!(err.to_string().contains("another head"), "{err}");
    assert!(state.writes.lock().unwrap().is_empty(), "nothing was sent");

    // Read-only mode refuses it before the host sees it.
    answer(detail("CLEAN"), context("a", false));
    let locked = crate::provider::Guarded::new(Fake(state.clone()), true);
    let err = crate::writes::run(&locked, &cache, &target, &merge, Some(&dry.plan_id), clock)
        .await
        .unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::ReadOnly);
    assert!(state.writes.lock().unwrap().is_empty(), "read-only sent");

    answer(detail("CLEAN"), context("a", false));
    let sent = run(Some(dry.plan_id.clone())).await.unwrap();
    assert_eq!(sent.outcome, Some(Outcome::Sent));
    assert_eq!(*state.writes.lock().unwrap(), [WriteKind::Merge]);
}

/// NEX-132: with alerts on, `:next`'s searches sync on their own every
/// 10 minutes, and only the searches. The first read is the baseline; CI
/// that fails on my PR on a later read alerts while the user is away.
#[tokio::test(start_paused = true)]
async fn a_newly_failing_pr_of_mine_alerts_when_away() {
    fresh_clock();
    ALERTS.with(|a| *a.borrow_mut() = vec![crate::alert::Kind::CiFailedOnMine]);
    let (mut run, state, _dir) = open_session("alert-ci").await;
    ALERTS.with(|a| a.borrow_mut().clear());
    run.send(Command::Focus(false)).await;
    let asked = |state: &State| {
        state
            .queries
            .lock()
            .unwrap()
            .iter()
            .filter(|q| q.contains("author:@me"))
            .count()
    };
    // The baseline read, after the section: nothing new yet.
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while asked(&state) == 0 {
        assert!(tokio::time::Instant::now() < end, "no read for alerts");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    run.until(|u| matches!(u, Update::Next { .. })).await;
    assert!(
        !run.seen.iter().any(|u| matches!(u, Update::Alert { .. })),
        "the first read only sets the baseline"
    );
    let mut failing = pr(2);
    failing.details = Some(PrDetails {
        stack: None,
        read_by_viewer: None,
        base_ref: None,
        head_ref: None,
        my_review: None,
        review_decision: None,
        ci_state: Some(CiState::Failure),
        head_sha: Some("a".repeat(40)),
        ci_known: true,
        head_at_ms: None,
        review_known: true,
        opinions: None,
        size: None,
        mergeable: None,
    });
    *state.fallback.lock().unwrap() = Some(vec![pr(1), failing]);
    let Update::Alert { text } = run.until(|u| matches!(u, Update::Alert { .. })).await else {
        unreachable!()
    };
    assert!(text.starts_with("ngt: CI failed on "), "{text}");
    assert!(text.ends_with("#2"), "{text}");
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        0,
        "alerts read only the searches"
    );
}

/// NEX-134: `r` in `:next` while the alert sync runs is not lost: a sync
/// with details follows it.
#[tokio::test(start_paused = true)]
async fn a_next_sync_asked_during_the_alert_sync_follows_it() {
    fresh_clock();
    ALERTS.with(|a| *a.borrow_mut() = vec![crate::alert::Kind::CiFailedOnMine]);
    let (run, state, _dir) = open_session("alert-then-next").await;
    ALERTS.with(|a| a.borrow_mut().clear());
    let (release, held) = oneshot::channel();
    *state.gate.lock().unwrap() = Some(held);
    // The alert round's first search waits at the gate.
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while state.queries.lock().unwrap().len() < 2 {
        assert!(tokio::time::Instant::now() < end, "no alert round");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    run.send(Command::Next { sync: true }).await;
    let _ = release.send(());
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while state.by_number_calls.lock().unwrap().is_empty() {
        assert!(tokio::time::Instant::now() < end, "no details were read");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// NEX-134: a rate limit holds the alert rounds as it holds the sections.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_holds_the_alert_rounds() {
    fresh_clock();
    ALERTS.with(|a| *a.borrow_mut() = vec![crate::alert::Kind::CiFailedOnMine]);
    let (run, state, _dir) = open_session("alert-held").await;
    ALERTS.with(|a| a.borrow_mut().clear());
    run.send(Command::Focus(false)).await;
    state
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 3600,
        }));
    let before = state.queries.lock().unwrap().len();
    for _ in 0..35 {
        tokio::time::sleep(MIN).await;
    }
    let after = state.queries.lock().unwrap().len();
    assert_eq!(after - before, 1, "one search, then the hold");
}

/// NEX-134: alert rounds keep `:next`'s searches young but read no
/// details: opening `:next` then still syncs with details.
#[tokio::test(start_paused = true)]
async fn next_reads_details_after_alert_rounds() {
    fresh_clock();
    ALERTS.with(|a| *a.borrow_mut() = vec![crate::alert::Kind::CiFailedOnMine]);
    let (mut run, state, _dir) = open_session("alert-then-open").await;
    ALERTS.with(|a| a.borrow_mut().clear());
    run.until(|u| matches!(u, Update::Next { .. })).await;
    assert!(
        state.by_number_calls.lock().unwrap().is_empty(),
        "the round read no details"
    );
    run.send(Command::Next { sync: false }).await;
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while state.by_number_calls.lock().unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < end,
            "opening :next read no details"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// NEX-173: each open PR's changed files.

/// An open PR on `main` at `head`: its files are due until read.
fn filed_pr(number: u64, head: char) -> PrRecord {
    let mut p = waiting_pr(number);
    let d = p.details.as_mut().unwrap();
    d.head_sha = Some(head.to_string().repeat(40));
    d.base_ref = Some("main".into());
    p
}

fn file_list(head: char, paths: &[&str], total: u64) -> crate::files::FileList {
    crate::files::FileList {
        head_oid: head.to_string().repeat(40),
        base_ref: "main".into(),
        files: paths
            .iter()
            .map(|p| crate::files::ChangedFile {
                path: (*p).into(),
                additions: 1,
                deletions: 1,
                change: Some(crate::files::ChangeType::Modified),
            })
            .collect(),
        total,
        fetched_at_ms: 0,
    }
}

/// A sync reads the files of the section's open PRs whose head has no
/// list, in the background lane, newest first; the next sync with the
/// same heads reads none. A failed read keeps every stored list and
/// says why; the sync itself stands.
#[tokio::test(start_paused = true)]
async fn a_sync_reads_the_files_of_prs_with_a_new_head() {
    local(async {
        fresh_clock();
        let dir = Dir::new("file-lists-sync");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let state = Arc::new(State::default());
        {
            let mut answers = state.answers.lock().unwrap();
            answers.push_back(found(vec![filed_pr(1, 'a'), filed_pr(2, 'b')]));
            answers.push_back(found(vec![filed_pr(1, 'a'), filed_pr(2, 'b')]));
            answers.push_back(found(vec![filed_pr(1, 'c'), filed_pr(2, 'b')]));
        }
        {
            let mut files = state.files.lock().unwrap();
            files.push_back(Ok(vec![
                ("PR_2".into(), file_list('b', &["src/a.rs"], 1)),
                ("PR_1".into(), file_list('a', &["src/a.rs", "README.md"], 2)),
            ]));
            files.push_back(Err(Error::Internal("the files read failed".into())));
        }
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(None, connect);
        run.sync_done().await;
        assert_eq!(
            *state.file_calls.lock().unwrap(),
            [vec!["PR_2".to_owned(), "PR_1".to_owned()]]
        );
        assert_eq!(
            state.lanes_of("pr_files"),
            [crate::provider::Lane::Background]
        );
        let one = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
        assert_eq!(one.files.as_ref().unwrap().files.len(), 2);
        let overlap = one.overlap.unwrap();
        assert_eq!(overlap.with.len(), 1, "both change src/a.rs");

        // Same heads: nothing to read.
        run.send(Command::Refresh).await;
        run.until(|u| matches!(u, Update::Syncing(true))).await;
        run.sync_done().await;
        assert_eq!(state.file_calls.lock().unwrap().len(), 1);

        // A new head on #1: its read fails; #2's list stays, #1's is not
        // known for its new head, and the map says why.
        tokio::time::sleep(schedule::MANUAL_GAP).await;
        run.send(Command::Refresh).await;
        run.until(|u| matches!(u, Update::Syncing(true))).await;
        run.sync_done().await;
        assert_eq!(
            state.file_calls.lock().unwrap().last().unwrap(),
            &vec!["PR_1".to_owned()]
        );
        assert!(
            cache
                .get_pr(pr_id(1))
                .await
                .unwrap()
                .unwrap()
                .files
                .is_none()
        );
        assert!(
            cache
                .get_pr(pr_id(2))
                .await
                .unwrap()
                .unwrap()
                .files
                .is_some()
        );
        let map = cache.overlap(None, clock()).await.unwrap();
        assert_eq!(map.problems.len(), 1);
        assert!(map.problems[0].contains("the files read failed"));
        let last = last_section(&run.seen);
        assert!(last.sync.as_ref().unwrap().last_error.is_none());
        run.quit().await;
    })
    .await;
}

/// Opening a PR whose file list is not stored reads it whole in the
/// background lane, through the Viewed reader, then shows the PR with
/// it. A failed read says so.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_reads_its_whole_file_list() {
    local(async {
        fresh_clock();
        let dir = Dir::new("file-lists-open");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![filed_pr(1, 'a'), filed_pr(2, 'b')], SEC).await;
        let state = Arc::new(State::default());
        state.answers.lock().unwrap().push_back(found(vec![]));
        state.auto_details.store(true, Ordering::SeqCst);
        state
            .viewed
            .lock()
            .unwrap()
            .push_back(Ok(crate::diff::ViewedFiles {
                head_oid: "a".repeat(40),
                files: vec![],
                complete: false,
                fetched_at_ms: 0,
            }));
        state
            .viewed_lists
            .lock()
            .unwrap()
            .push_back(Some(file_list('a', &["x.rs"], 1)));
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        run.send(Command::Open(pr_id(1))).await;
        let shown = run
            .until(|u| matches!(u, Update::Pr(p) if p.files.is_some()))
            .await;
        let Update::Pr(shown) = shown else {
            unreachable!()
        };
        assert_eq!(shown.files.as_ref().unwrap().files[0].path, "x.rs");
        assert_eq!(
            state.lanes_of("viewed_files"),
            [crate::provider::Lane::Background]
        );
        // Stored now: opening it again reads nothing.
        run.send(Command::Open(pr_id(1))).await;
        run.until(|u| matches!(u, Update::Pr(_))).await;
        // #2 has no list; its read fails (no answer queued).
        run.send(Command::Open(pr_id(2))).await;
        let failed = run.until(|u| matches!(u, Update::FilesFailed { .. })).await;
        assert!(matches!(failed, Update::FilesFailed { id, .. } if id == pr_id(2)));
        assert_eq!(state.viewed_calls.load(Ordering::SeqCst), 2);
        assert!(
            cache
                .get_pr(pr_id(2))
                .await
                .unwrap()
                .unwrap()
                .files
                .is_none()
        );
        run.quit().await;
    })
    .await;
}

/// NEX-33: `:xray pr`. The stored tree first, then the commits read in
/// the user lane; a commit's files when the user unfolds it.
mod xray {
    use super::*;
    use crate::provider::Lane;
    use crate::xray::{Commit, CommitFile, CommitFiles, CommitList};

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn list(cs: &[char]) -> CommitList {
        CommitList {
            head_oid: oid(*cs.last().unwrap()),
            commits: cs
                .iter()
                .map(|c| Commit {
                    oid: oid(*c),
                    headline: format!("commit {c}"),
                    author_name: None,
                    author_login: None,
                    authored_at_ms: None,
                    committed_at_ms: 1,
                    additions: 1,
                    deletions: 1,
                    changed_files: Some(1),
                    facts: None,
                })
                .collect(),
            total: cs.len() as u64,
            fetched_at_ms: clock(),
            versions: None,
        }
    }

    fn files(path: &str) -> CommitFiles {
        CommitFiles {
            files: vec![CommitFile {
                path: path.into(),
                previous_path: None,
                status: crate::diff::FileStatus::Added,
                lines: Some(crate::xray::LineCounts {
                    additions: 1,
                    deletions: 0,
                }),
                patch: None,
            }],
            complete: true,
            fetched_at_ms: clock(),
            patches: false,
        }
    }

    fn with_head(head: &str) -> PrDetailRecord {
        let mut d = detail_of(1, "SUCCESS");
        d.pr.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: Some(None),
            review_decision: None,
            ci_state: None,
            head_sha: Some(head.into()),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        d
    }

    /// The commit whose files an `Xray` answers, and whether a read of
    /// the commits runs.
    fn answer(u: &Update) -> Option<(Option<String>, bool)> {
        match u {
            Update::Xray {
                files_of, reading, ..
            } => Some((files_of.clone(), *reading)),
            _ => None,
        }
    }

    fn tree(u: &Update) -> Option<(Option<String>, bool, usize)> {
        match u {
            Update::Xray {
                stored, reading, ..
            } => Some((
                stored.commits.as_ref().map(|l| l.head_oid.clone()),
                *reading,
                stored.files.len(),
            )),
            _ => None,
        }
    }

    /// The stored tree comes at once, saying a read runs; the read is in
    /// the user lane and its list comes next.
    #[tokio::test(start_paused = true)]
    async fn the_stored_tree_comes_then_the_commits() {
        fresh_clock();
        let (mut run, state, _dir) = open_session("xray-open").await;
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'b'])));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let first = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&first), Some((None, true, 0)));
        let second = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&second), Some((Some(oid('b')), false, 0)));
        assert_eq!(*state.commit_list_calls.lock().unwrap(), ["PR_1"]);
        assert_eq!(state.lanes_of("pr_commits"), [Lane::User]);
    }

    /// A list for the PR's head read less than 30 s ago is shown, not
    /// read again; `r` reads it now.
    #[tokio::test(start_paused = true)]
    async fn a_fresh_list_for_the_head_is_not_read_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-fresh").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), with_head(&oid('b')))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&shown), Some((Some(oid('b')), false, 0)));
        run.sync_done().await;
        assert!(state.commit_list_calls.lock().unwrap().is_empty());

        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'c'])));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: true,
        })
        .await;
        let read = run
            .until(|u| tree(u).is_some_and(|(_, r, _)| !r) && tree(u).unwrap().0 == Some(oid('c')))
            .await;
        assert!(tree(&read).is_some());
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
    }

    /// A failed read says why; the stored list stays.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_keeps_the_stored_list() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-failed").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a']))
            .await
            .unwrap();
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: true,
        })
        .await;
        let u = run.until(|u| matches!(u, Update::XrayFailed { .. })).await;
        assert!(
            matches!(&u, Update::XrayFailed { oid: None, message, .. } if message.contains("rate")),
            "{u:?}"
        );
        let stored = cache.xray(pr_id(1)).await.unwrap();
        assert_eq!(stored.commits.unwrap().head_oid, oid('a'));
    }

    /// Unfolded commits read their files one at a time, in the user lane,
    /// in the order asked; the same commit twice is read once. A failure
    /// names its commit.
    #[tokio::test(start_paused = true)]
    async fn commit_files_are_read_one_at_a_time() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-files").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b', 'c']))
            .await
            .unwrap();
        state.commit_files.lock().unwrap().extend([
            Ok(files("a.rs")),
            Ok(files("b.rs")),
            Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }),
        ]);
        for c in ['a', 'b', 'a', 'c'] {
            run.send(Command::CommitFiles {
                id: pr_id(1),
                oid: oid(c),
            })
            .await;
        }
        run.until(|u| tree(u).is_some_and(|(_, _, n)| n == 2)).await;
        let u = run.until(|u| matches!(u, Update::XrayFailed { .. })).await;
        assert!(
            matches!(&u, Update::XrayFailed { oid: Some(o), .. } if *o == oid('c')),
            "{u:?}"
        );
        let calls: Vec<String> = state
            .commit_file_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(repo, o)| format!("{repo}@{}", &o[..1]))
            .collect();
        assert_eq!(calls, ["org/app@a", "org/app@b", "org/app@c"]);
        assert_eq!(state.lanes_of("commit_files"), [Lane::User; 3]);
        assert_eq!(cache.xray(pr_id(1)).await.unwrap().files.len(), 2);
    }

    /// NEX-258 (commit steps): a commit's diff comes with the PR's
    /// commits and its place; its files and patches come from the host
    /// once, in the user lane, then from the cache. A failed read says
    /// why, for the commit it asked.
    #[tokio::test(start_paused = true)]
    async fn a_commit_diff_reads_its_patches_once() {
        fresh_clock();
        let (mut run, state, dir) = open_session("commit-diff").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let mut with = files("a.rs");
        with.patches = true;
        with.files[0].patch = Some("@@ -0,0 +1 @@\n+one".into());
        state.commit_files.lock().unwrap().extend([
            Ok(with),
            Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }),
        ]);
        let answer = async |run: &mut Run| {
            run.until(|u| {
                matches!(
                    u,
                    Update::CommitDiff { .. } | Update::CommitDiffFailed { .. }
                )
            })
            .await
        };
        for _ in 0..2 {
            run.send(Command::CommitDiff {
                id: pr_id(1),
                oid: Some(oid('b')),
            })
            .await;
            let Update::CommitDiff {
                steps, at, diff, ..
            } = answer(&mut run).await
            else {
                panic!("a commit diff")
            };
            assert_eq!((steps.len(), at), (2, 1));
            assert_eq!(diff.diff.head_oid, oid('b'));
            assert_eq!(
                diff.diff.files[0].patch.as_deref(),
                Some("@@ -0,0 +1 @@\n+one")
            );
        }
        assert_eq!(
            state.commit_file_calls.lock().unwrap().len(),
            1,
            "then the cache"
        );
        assert_eq!(state.lanes_of("commit_files"), [Lane::User]);
        run.send(Command::CommitDiff {
            id: pr_id(1),
            oid: Some(oid('a')),
        })
        .await;
        let u = answer(&mut run).await;
        assert!(
            matches!(&u, Update::CommitDiffFailed { oid: Some(o), .. } if *o == oid('a')),
            "{u:?}"
        );
    }

    /// The tree is open and a fresh detail names a new head: the commits
    /// are read again for it.
    #[tokio::test(start_paused = true)]
    async fn a_new_head_reads_the_commits_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-new-head").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        // Older than 30 s: opening reads the detail again.
        cache
            .record_pr_detail(clock() - 60_000, with_head(&oid('b')))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(with_head(&oid('c'))));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'b', 'c'])));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&shown), Some((Some(oid('b')), false, 0)));
        let again = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&again), Some((Some(oid('c')), false, 0)));
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
        // The open read the detail for the user: the follow-up is theirs.
        assert_eq!(state.lanes_of("pr_commits"), [Lane::User]);
    }

    /// j178/prek#3014 (NEX-382): its head a730b9c, and the commit list
    /// GitHub gave before (`main`) and after the retarget to `hook-impl`
    /// (crates/github's fixtures, NEX-239): 11 commits, then 10. Only the
    /// oids, the headlines and the base are taken; `at`: when it was
    /// read.
    const PREK_HEAD: &str = "a730b9cdddb6cfc0121f784d54e139d969462ee8";
    const PREK_MAIN: &str = "42eefe828ad131dea050450d56d378deacaad340";
    const PREK_HOOK_IMPL: &str = "3c855955d2c6718cd8545f4a310a15bde278457a";

    fn prek(on_main: bool, at: i64) -> CommitList {
        let text = if on_main {
            include_str!("../../../github/tests/fixtures/pr_commits_prek_3014_main.json")
        } else {
            include_str!("../../../github/tests/fixtures/pr_commits_prek_3014_hook_impl.json")
        };
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let node = &v["data"]["node"];
        let commits: Vec<Commit> = node["commits"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| Commit {
                oid: n["commit"]["oid"].as_str().unwrap().into(),
                headline: n["commit"]["messageHeadline"].as_str().unwrap().into(),
                author_name: None,
                author_login: None,
                authored_at_ms: None,
                committed_at_ms: 1,
                additions: 1,
                deletions: 1,
                changed_files: Some(1),
                facts: None,
            })
            .collect();
        CommitList {
            head_oid: node["headRefOid"].as_str().unwrap().into(),
            total: node["commits"]["totalCount"].as_u64().unwrap(),
            commits,
            fetched_at_ms: at,
            versions: Some(crate::xray::versions::Facts {
                base_oid: node["baseRefOid"].as_str().unwrap().into(),
                base_ref: None,
                opened_at_ms: 1,
                events: Vec::new(),
                events_listed: 0,
                events_total: 0,
                reviews: Vec::new(),
                reviews_listed: 0,
                reviews_total: 0,
            }),
        }
    }

    fn prek_detail(base: &str) -> PrDetailRecord {
        let mut d = with_head(PREK_HEAD);
        d.base_oid = Some(base.into());
        d
    }

    /// The base and size of the stored list a tree update carries.
    fn base_of(u: &Update) -> Option<(Option<String>, usize)> {
        match u {
            Update::Xray { stored, .. } => Some((
                stored
                    .commits
                    .as_ref()
                    .and_then(|l| l.base_oid().map(str::to_owned)),
                stored.commits.as_ref().map_or(0, |l| l.commits.len()),
            )),
            _ => None,
        }
    }

    /// NEX-382: the tree is open with a fresh list (under 30 s, so the
    /// open reads no commits), and a fresh detail names the same head but
    /// a new base (a retarget with no push): the commits are read again.
    /// The list for `main` held 3c85595, which left the PR.
    #[tokio::test(start_paused = true)]
    async fn a_new_base_reads_the_commits_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-new-base").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock() - 60_000, prek_detail(PREK_MAIN))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(true, clock() - 10_000))
            .await
            .unwrap();
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(prek_detail(PREK_HOOK_IMPL)));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(prek(false, clock())));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| base_of(u).is_some()).await;
        assert_eq!(base_of(&shown), Some((Some(PREK_MAIN.into()), 11)));
        let again = run.until(|u| base_of(u).is_some()).await;
        assert_eq!(base_of(&again), Some((Some(PREK_HOOK_IMPL.into()), 10)));
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
        assert_eq!(state.lanes_of("pr_commits"), [Lane::User]);
        let stored = cache.xray(pr_id(1)).await.unwrap().commits.unwrap();
        assert!(stored.position(PREK_HOOK_IMPL).is_none(), "it left the PR");
    }

    /// NEX-382: a read the new base started that fails says why and keeps
    /// the stored list, which stays for the old base.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_for_a_new_base_keeps_the_stored_list() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-new-base-failed").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock() - 60_000, prek_detail(PREK_MAIN))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(true, clock() - 10_000))
            .await
            .unwrap();
        let before = cache.xray(pr_id(1)).await.unwrap().commits;
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(prek_detail(PREK_HOOK_IMPL)));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Err(Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 60,
            }));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let u = run.until(|u| matches!(u, Update::XrayFailed { .. })).await;
        assert!(
            matches!(&u, Update::XrayFailed { oid: None, message, .. } if message.contains("rate")),
            "{u:?}"
        );
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
        let after = cache.xray(pr_id(1)).await.unwrap().commits;
        assert_eq!(after, before);
        let detail = cache
            .get_pr(pr_id(1))
            .await
            .unwrap()
            .unwrap()
            .detail
            .unwrap();
        assert_eq!(
            after.unwrap().against(Some(PREK_HEAD), detail.seen_base()),
            Some(crate::xray::Differs::OlderBase)
        );
    }

    /// NEX-382: opening the tree on a fresh list (under 30 s) for an older
    /// base reads it again, as for an older head.
    #[tokio::test(start_paused = true)]
    async fn opening_on_a_list_for_an_older_base_reads_it_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-open-old-base").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), prek_detail(PREK_HOOK_IMPL))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(true, clock() - 10_000))
            .await
            .unwrap();
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(prek(false, clock())));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let first = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&first).map(|t| t.1), Some(true), "a read runs");
        let read = run.until(|u| base_of(u).is_some()).await;
        assert_eq!(base_of(&read), Some((Some(PREK_HOOK_IMPL.into()), 10)));
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
    }

    /// NEX-382: a commit step on a list for an older base reads the
    /// commits again first: the steps are the PR's 10, not the 11 of
    /// `main`.
    #[tokio::test(start_paused = true)]
    async fn a_commit_step_on_a_list_for_an_older_base_reads_it_again() {
        fresh_clock();
        let (mut run, state, dir) = open_session("commit-diff-old-base").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock(), prek_detail(PREK_HOOK_IMPL))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(true, clock() - 10_000))
            .await
            .unwrap();
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(prek(false, clock())));
        state
            .commit_files
            .lock()
            .unwrap()
            .push_back(Ok(files("a.rs")));
        run.send(Command::CommitDiff {
            id: pr_id(1),
            oid: Some(PREK_HEAD.into()),
        })
        .await;
        let u = run
            .until(|u| {
                matches!(
                    u,
                    Update::CommitDiff { .. } | Update::CommitDiffFailed { .. }
                )
            })
            .await;
        let Update::CommitDiff { steps, at, .. } = u else {
            panic!("a commit diff: {u:?}")
        };
        assert_eq!((steps.len(), at), (10, 9));
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
    }

    /// NEX-382 review: a fresh detail that names the base the list was
    /// read for starts no commit read.
    #[tokio::test(start_paused = true)]
    async fn an_unchanged_base_starts_no_commit_read() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-same-base").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock() - 60_000, prek_detail(PREK_HOOK_IMPL))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(false, clock() - 10_000))
            .await
            .unwrap();
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(prek_detail(PREK_HOOK_IMPL)));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| base_of(u).is_some()).await;
        assert_eq!(base_of(&shown), Some((Some(PREK_HOOK_IMPL.into()), 10)));
        run.until(|u| {
            matches!(u, Update::Pr(p) if p.detail.as_ref().is_some_and(|d| d.fetched_at_ms > clock() - 60_000))
        })
        .await;
        run.sync_done().await;
        assert!(
            state.details.lock().unwrap().is_empty(),
            "the detail was read"
        );
        assert!(state.commit_list_calls.lock().unwrap().is_empty());
    }

    /// NEX-382 review: a list read after the detail for another base is
    /// the newer word (the detail's next read tells): a commit step uses
    /// it and reads no commits again.
    #[tokio::test(start_paused = true)]
    async fn a_commit_step_keeps_a_list_read_after_the_detail() {
        fresh_clock();
        let (mut run, state, dir) = open_session("commit-diff-newer-base").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock() - 10_000, prek_detail(PREK_MAIN))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), prek(false, clock()))
            .await
            .unwrap();
        state
            .commit_files
            .lock()
            .unwrap()
            .push_back(Ok(files("a.rs")));
        run.send(Command::CommitDiff {
            id: pr_id(1),
            oid: Some(PREK_HEAD.into()),
        })
        .await;
        let u = run
            .until(|u| {
                matches!(
                    u,
                    Update::CommitDiff { .. } | Update::CommitDiffFailed { .. }
                )
            })
            .await;
        let Update::CommitDiff { steps, at, .. } = u else {
            panic!("a commit diff: {u:?}")
        };
        assert_eq!((steps.len(), at), (10, 9));
        assert!(state.commit_list_calls.lock().unwrap().is_empty());
    }

    /// A cache failure after a fresh detail must reach the open tree.
    #[tokio::test(start_paused = true)]
    async fn a_followup_cache_failure_reaches_the_tree() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-followup-cache-failure").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_detail(clock() - 60_000, with_head(&oid('b')))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let (release, gate) = oneshot::channel();
        *state.detail_gate.lock().unwrap() = Some(gate);
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(with_head(&oid('c'))));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&shown), Some((Some(oid('b')), false, 0)));
        let conn = rusqlite::Connection::open(cache.path()).unwrap();
        conn.execute_batch("ALTER TABLE pr_commit_lists RENAME TO pr_commit_lists_gone")
            .unwrap();
        release.send(()).unwrap();
        let answer = run
            .until(|u| matches!(u, Update::XrayFailed { .. } | Update::DetailFailed { .. }))
            .await;
        conn.execute_batch("ALTER TABLE pr_commit_lists_gone RENAME TO pr_commit_lists")
            .unwrap();
        assert!(
            matches!(answer, Update::XrayFailed { oid: None, ref message, .. } if message.contains("cache")),
            "{answer:?}"
        );
        assert!(state.commit_list_calls.lock().unwrap().is_empty());
    }

    /// A commit's files that arrive while the commits are read again say
    /// so: the view keeps "reading", and only the commits' answer ends it.
    #[tokio::test(start_paused = true)]
    async fn a_files_answer_names_its_commit_and_the_running_read() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-answers").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let (open, gate) = oneshot::channel();
        *state.commit_list_gate.lock().unwrap() = Some(gate);
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'b'])));
        state
            .commit_files
            .lock()
            .unwrap()
            .push_back(Ok(files("a.rs")));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: true,
        })
        .await;
        let first = run.until(|u| answer(u).is_some()).await;
        assert_eq!(answer(&first), Some((None, true)));
        run.send(Command::CommitFiles {
            id: pr_id(1),
            oid: oid('a'),
        })
        .await;
        let files_in = run.until(|u| answer(u).is_some()).await;
        assert_eq!(answer(&files_in), Some((Some(oid('a')), true)));
        let _ = open.send(());
        let done = run.until(|u| answer(u).is_some()).await;
        assert_eq!(answer(&done), Some((None, false)));
    }

    /// The tree is open and a scheduled refresh of the PR (not the user's)
    /// names a new head: its commits are read in the background lane.
    /// Once the tree left, a new head reads nothing.
    #[tokio::test(start_paused = true)]
    async fn a_background_refresh_reads_commits_in_the_background() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-background").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        // Fresh: opening reads neither the detail nor the commits.
        cache
            .record_pr_detail(clock(), with_head(&oid('b')))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(with_head(&oid('c'))));
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'b', 'c'])));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let shown = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&shown), Some((Some(oid('b')), false, 0)));
        // The scheduled refresh comes, then the read it starts.
        let again = run.until(|u| tree(u).is_some()).await;
        assert_eq!(tree(&again), Some((Some(oid('c')), false, 0)));
        assert_eq!(state.lanes_of("pr_commits"), [Lane::Background]);

        run.send(Command::XrayLeft(pr_id(1))).await;
        state
            .details
            .lock()
            .unwrap()
            .push_back(Ok(with_head(&oid('d'))));
        run.until(|u| matches!(u, Update::Pr(p) if p.summary.details.as_ref().and_then(|d| d.head_sha.clone()) == Some(oid('d'))))
            .await;
        // Another refresh after it: a read the first started would be done.
        run.until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
    }

    /// Commit files queued while the host is lost (a refused token) are
    /// each answered: the view never waits for them for good.
    #[tokio::test(start_paused = true)]
    async fn queued_files_hear_why_when_the_host_is_gone() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-files-lost").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let (open, gate) = oneshot::channel();
        *state.commit_files_gate.lock().unwrap() = Some(gate);
        state
            .commit_files
            .lock()
            .unwrap()
            .push_back(Ok(files("a.rs")));
        for c in ['a', 'b'] {
            run.send(Command::CommitFiles {
                id: pr_id(1),
                oid: oid(c),
            })
            .await;
        }
        // The next sync's token is refused: the session drops its host.
        state.answers.lock().unwrap().push_back(Err(Error::Auth {
            message: "refused".into(),
            remediation: "log in".into(),
        }));
        run.send(Command::Refresh).await;
        run.sync_done().await;
        let _ = open.send(());
        let u = run
            .until(|u| matches!(u, Update::XrayFailed { oid: Some(o), .. } if *o == oid('b')))
            .await;
        assert!(
            matches!(&u, Update::XrayFailed { message, .. } if message.contains("not connected")),
            "{u:?}"
        );
    }

    /// NEX-228: a read of another PR's commits runs while PR 1's tree
    /// opens with a fresh list. PR 1's tree reads nothing, so it must not
    /// say "reading": the other read's answer never reaches it.
    #[tokio::test(start_paused = true)]
    async fn another_prs_read_never_marks_this_tree_reading() {
        fresh_clock();
        let dir = Dir::new("xray-other-read");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1), pr(2)], 10 * MIN).await;
        cache
            .record_pr_detail(clock(), with_head(&oid('b')))
            .await
            .unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.sync_done().await;
        // PR 2 has no stored list: its read starts and waits.
        let (release, gate) = oneshot::channel();
        *state.commit_list_gate.lock().unwrap() = Some(gate);
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['c'])));
        run.send(Command::Xray {
            id: pr_id(2),
            refresh: false,
        })
        .await;
        let two = run
            .until(|u| matches!(u, Update::Xray { id, .. } if *id == pr_id(2)))
            .await;
        assert_eq!(tree(&two), Some((None, true, 0)));
        run.send(Command::XrayLeft(pr_id(2))).await;
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: false,
        })
        .await;
        let one = run
            .until(|u| matches!(u, Update::Xray { id, .. } if *id == pr_id(1)))
            .await;
        assert_eq!(
            tree(&one),
            Some((Some(oid('b')), false, 0)),
            "PR 1 reads nothing"
        );
        let _ = release.send(());
        let done = run.until(|u| matches!(u, Update::Xray { .. })).await;
        assert!(
            matches!(&done, Update::Xray { id, reading: false, .. } if *id == pr_id(2)),
            "{done:?}"
        );
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
    }

    /// NEX-228: commit files queued for a tree the user left are not read:
    /// nobody waits for them. The read that runs ends as it is.
    #[tokio::test(start_paused = true)]
    async fn leaving_the_tree_drops_its_queued_files() {
        fresh_clock();
        let (mut run, state, dir) = open_session("xray-left-files").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_pr_commits(pr_id(1), list(&['a', 'b']))
            .await
            .unwrap();
        let (release, gate) = oneshot::channel();
        *state.commit_files_gate.lock().unwrap() = Some(gate);
        state
            .commit_files
            .lock()
            .unwrap()
            .extend([Ok(files("a.rs")), Ok(files("b.rs"))]);
        for c in ['a', 'b'] {
            run.send(Command::CommitFiles {
                id: pr_id(1),
                oid: oid(c),
            })
            .await;
        }
        run.send(Command::XrayLeft(pr_id(1))).await;
        let _ = release.send(());
        run.until(|u| tree(u).is_some_and(|(_, _, n)| n == 1)).await;
        // A later step: a queued read would have started before it.
        run.send(Command::Refresh).await;
        run.sync_done().await;
        let calls: Vec<String> = state
            .commit_file_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, o)| o[..1].to_owned())
            .collect();
        assert_eq!(calls, ["a"]);
    }

    /// NEX-228: PR 2's tree reads its commits; then PR 1's tree starts a
    /// read, which replaces it. PR 2's tree hears that nothing reads now,
    /// or it says "reading" until `r`.
    #[tokio::test(start_paused = true)]
    async fn a_replaced_read_tells_its_tree() {
        fresh_clock();
        let dir = Dir::new("xray-replaced-read");
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1), pr(2)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1), pr(2)]);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
        run.sync_done().await;
        let (_release, gate) = oneshot::channel::<()>();
        *state.commit_list_gate.lock().unwrap() = Some(gate);
        let (started, wait_started) = oneshot::channel();
        *state.commit_list_started.lock().unwrap() = Some(started);
        run.send(Command::Xray {
            id: pr_id(2),
            refresh: false,
        })
        .await;
        let two = run
            .until(|u| matches!(u, Update::Xray { id, .. } if *id == pr_id(2)))
            .await;
        assert_eq!(tree(&two), Some((None, true, 0)));
        // PR 2's read starts and waits at the gate, before it takes an
        // answer. The signal is sent by the fake provider itself, so this
        // does not depend on how often the scheduler yields this task.
        run.provider_started(wait_started).await;
        assert_eq!(state.commit_list_calls.lock().unwrap().len(), 1);
        state
            .commit_lists
            .lock()
            .unwrap()
            .push_back(Ok(list(&['a', 'b'])));
        run.send(Command::Xray {
            id: pr_id(1),
            refresh: true,
        })
        .await;
        let mut told = false;
        loop {
            let u = run.until(|u| matches!(u, Update::Xray { .. })).await;
            match &u {
                Update::Xray { id, reading, .. } if *id == pr_id(2) => {
                    assert!(!reading, "{u:?}");
                    told = true;
                }
                Update::Xray { reading: false, .. } => break,
                _ => {}
            }
        }
        assert!(told, "PR 2's tree heard nothing");
    }
}

/// NEX-233: two versions compared.
mod compare {
    use super::*;
    use crate::provider::Lane;
    use crate::xray::compare::{Compare, CompareFile, How, Lines};
    use crate::xray::version_diff::Fetched;

    fn o(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// A rewritten history of `n` files, none counted: each file's blobs
    /// are `1`/`2` followed by its place.
    fn rewritten(n: usize) -> Compare {
        let blob = |side: char, i: usize| format!("{side}{i:039}");
        Compare {
            a: o('a'),
            b: o('b'),
            base_oid: o('f'),
            a_base: Some(o('0')),
            b_base: Some(o('0')),
            how: How::Rewritten,
            files: (0..n)
                .map(|i| CompareFile {
                    path: format!("f{i}.rs"),
                    previous_path: None,
                    status: crate::diff::FileStatus::Modified,
                    dir: false,
                    a_blob: Some(blob('1', i)),
                    b_blob: Some(blob('2', i)),
                    lines: Lines::NotCounted,
                    from_base: None,
                })
                .collect(),
            complete: true,
            fetched_at_ms: clock(),
            own_complete: None,
        }
    }

    /// The text of every blob a counting step asks for, in the order it
    /// asks: one line at the older head, two at the newer.
    fn texts(c: &Compare) -> Vec<Fetched> {
        c.files
            .iter()
            .flat_map(|_| {
                [
                    Fetched::Blob(crate::diff::Blob::Text("x\n".into())),
                    Fetched::Blob(crate::diff::Blob::Text("x\ny\n".into())),
                ]
            })
            .collect()
    }

    fn shown(u: &Update) -> Option<(Option<usize>, bool, bool)> {
        match u {
            Update::Compare {
                compare,
                reading,
                counting,
                ..
            } => Some((
                compare.as_ref().map(|c| c.to_count().len()),
                *reading,
                *counting,
            )),
            _ => None,
        }
    }

    fn ask() -> Command {
        Command::Compare {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            refresh: false,
        }
    }

    /// A compare not stored is read in the user lane, then its lines are
    /// counted from blobs in the background lane, five files a step,
    /// until every file is counted.
    #[tokio::test(start_paused = true)]
    async fn a_compare_is_read_for_the_user_then_counted_in_the_background() {
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-read").await;
        let c = rewritten(7);
        state.compares.lock().unwrap().push_back(Ok(c.clone()));
        let all = texts(&c);
        state
            .blobs_at
            .lock()
            .unwrap()
            .extend([Ok(all[..10].to_vec()), Ok(all[10..].to_vec())]);
        run.send(ask()).await;
        let first = run.until(|u| shown(u).is_some()).await;
        assert_eq!(shown(&first), Some((None, true, false)), "reading");
        let read = run
            .until(|u| matches!(shown(u), Some((Some(_), _, _))))
            .await;
        assert_eq!(shown(&read), Some((Some(7), false, true)), "counting");
        let step = run.until(|u| shown(u).is_some()).await;
        assert_eq!(shown(&step), Some((Some(2), false, true)));
        let done = run.until(|u| shown(u).is_some()).await;
        assert_eq!(shown(&done), Some((Some(0), false, false)));
        assert_eq!(state.lanes_of("compare_versions"), [Lane::User]);
        assert_eq!(state.lanes_of("blobs_at"), [Lane::Background; 2]);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.totals(),
            Some(crate::xray::compare::Totals {
                additions: 7,
                deletions: 0,
                not_counted: 0,
                was: None,
            })
        );
        let ask = state.compare_calls.lock().unwrap()[0].clone();
        assert_eq!(
            (ask.a, ask.b, ask.pr_node_id.is_empty()),
            (o('a'), o('b'), false)
        );
    }

    /// NEX-314: a push's old head that GitHub collected. The compare
    /// says so in plain words, with no "try again", and stores nothing;
    /// the compare stored for other heads stays as it was. Another
    /// failure is said as it is.
    #[tokio::test(start_paused = true)]
    async fn a_gone_old_head_is_said_and_stores_nothing() {
        use crate::xray::compare::{NEW_HEAD_GONE_TEXT, OLD_HEAD_GONE, OLD_HEAD_GONE_TEXT};
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-gone").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut kept = rewritten(2);
        kept.a = o('c');
        cache
            .record_version_compare(pr_id(1), kept.clone())
            .await
            .unwrap();
        let stored = async || {
            (
                cache
                    .version_compare(pr_id(1), o('a'), o('b'))
                    .await
                    .unwrap(),
                cache
                    .version_compare(pr_id(1), o('c'), o('b'))
                    .await
                    .unwrap(),
            )
        };
        let before = stored().await;
        assert_eq!(before.0, None);
        let failed = |u: &Update| match u {
            Update::CompareFailed {
                message, counting, ..
            } => Some((message.clone(), *counting)),
            _ => None,
        };
        for (error, said) in [
            (
                Error::NotFound {
                    what: OLD_HEAD_GONE.into(),
                },
                OLD_HEAD_GONE_TEXT,
            ),
            (
                Error::NotFound {
                    what: crate::xray::compare::HEAD_GONE.into(),
                },
                NEW_HEAD_GONE_TEXT,
            ),
        ] {
            state.compares.lock().unwrap().push_back(Err(error));
            run.send(Command::Compare {
                id: pr_id(1),
                a: o('a'),
                b: o('b'),
                refresh: true,
            })
            .await;
            let u = run.until(|u| failed(u).is_some()).await;
            assert_eq!(failed(&u), Some((said.to_owned(), false)));
            assert_eq!(stored().await, before, "the cache is unchanged");
        }
        state
            .compares
            .lock()
            .unwrap()
            .push_back(Err(Error::Network {
                host: "github.com".into(),
                message: "timed out".into(),
            }));
        run.send(Command::Compare {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            refresh: true,
        })
        .await;
        let u = run.until(|u| failed(u).is_some()).await;
        let (message, _) = failed(&u).unwrap();
        assert!(message.contains("timed out"), "{message}");
        assert_eq!(stored().await, before);
        assert_eq!(state.lanes_of("compare_versions"), [Lane::User; 3]);
    }

    /// A stored compare shows at once, with no read; leaving it stops its
    /// counting: a step that was running stores nothing.
    #[tokio::test(start_paused = true)]
    async fn leaving_the_compare_stops_its_counting() {
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-leave").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(7);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let (open, gate) = oneshot::channel();
        *state.blobs_gate.lock().unwrap() = Some(gate);
        state
            .blobs_at
            .lock()
            .unwrap()
            .push_back(Ok(texts(&c)[..10].to_vec()));
        run.send(ask()).await;
        let first = run.until(|u| shown(u).is_some()).await;
        assert_eq!(shown(&first), Some((Some(7), false, true)));
        while state.blobs_at_calls.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        run.send(Command::CompareLeft(pr_id(1))).await;
        // The session takes the command before the gate opens.
        tokio::time::sleep(Duration::from_millis(10)).await;
        let _ = open.send(());
        tokio::time::sleep(Duration::from_secs(5)).await;
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.to_count().len(), 7, "nothing counted after leaving");
        assert!(state.compare_calls.lock().unwrap().is_empty(), "no read");
    }

    /// The counting state an `Update::Compare` says: files too slow, and
    /// whether the budget stopped it.
    fn stopped(u: &Update) -> Option<(Vec<usize>, bool, bool)> {
        match u {
            Update::Compare {
                counting,
                slow,
                budget_reached,
                ..
            } => Some((slow.clone(), *budget_reached, *counting)),
            _ => None,
        }
    }

    /// A blob GitHub cut counts 512 KB against the 20 MB budget (review
    /// of #277): 40 cut blobs reach it, and the files left say so.
    #[tokio::test(start_paused = true)]
    async fn cut_blobs_count_against_the_budget() {
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-budget").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(30);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let cut: Vec<Fetched> = texts(&c)
            .into_iter()
            .map(|_| Fetched::Blob(crate::diff::Blob::TooLarge))
            .collect();
        for step in cut.chunks(10).take(4) {
            state.blobs_at.lock().unwrap().push_back(Ok(step.to_vec()));
        }
        run.send(ask()).await;
        let end = run
            .until(|u| stopped(u).is_some_and(|(_, _, counting)| !counting))
            .await;
        assert_eq!(stopped(&end), Some((Vec::new(), true, false)));
        assert_eq!(state.blobs_at_calls.lock().unwrap().len(), 4);
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.to_count().len(), 10, "ten files left");
    }

    /// Text GitHub sends changed (another encoding, NEX-244 review)
    /// still came over the wire: it counts its length against the 20 MB
    /// budget, so 40 such blobs of 512 KB reach it.
    #[tokio::test(start_paused = true)]
    async fn not_utf8_blobs_count_against_the_budget() {
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-budget-not-utf8").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(30);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let changed: Vec<Fetched> = texts(&c)
            .into_iter()
            .map(|_| Fetched::NotUtf8 { bytes: 512 * 1024 })
            .collect();
        for step in changed.chunks(10).take(4) {
            state.blobs_at.lock().unwrap().push_back(Ok(step.to_vec()));
        }
        run.send(ask()).await;
        let end = run
            .until(|u| stopped(u).is_some_and(|(_, _, counting)| !counting))
            .await;
        assert_eq!(stopped(&end), Some((Vec::new(), true, false)));
        assert_eq!(state.blobs_at_calls.lock().unwrap().len(), 4);
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.to_count().len(), 10, "ten files left");
        assert_eq!(stored.files[0].lines, Lines::NotUtf8);
    }

    /// A pair too slow to count is said for this run and never stored:
    /// the next open counts it again (review of #277).
    #[tokio::test(start_paused = true)]
    async fn a_pair_too_slow_to_count_is_not_stored() {
        fresh_clock();
        let (mut run, state, dir) = open_session("compare-slow").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(1);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let long = |ch: char| {
            (0..30_000)
                .map(|i| format!("{ch}{i}\n"))
                .collect::<String>()
        };
        let slow = vec![
            Fetched::Blob(crate::diff::Blob::Text(long('a'))),
            Fetched::Blob(crate::diff::Blob::Text(long('b'))),
        ];
        state.blobs_at.lock().unwrap().push_back(Ok(slow.clone()));
        run.send(ask()).await;
        let end = run
            .until(|u| stopped(u).is_some_and(|(_, _, counting)| !counting))
            .await;
        assert_eq!(stopped(&end), Some((vec![0], false, false)));
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.files[0].lines, Lines::NotCounted, "not stored");
        // Open again: it is counted again.
        state.blobs_at.lock().unwrap().push_back(Ok(texts(&c)));
        run.send(ask()).await;
        run.until(|u| matches!(shown(u), Some((Some(0), false, false))))
            .await;
        assert_eq!(state.blobs_at_calls.lock().unwrap().len(), 2);
    }

    /// What a whole compare's diff says of each file: its path, and its
    /// counts once read, else its note (`waiting` when not read yet).
    type Told = Vec<(String, Result<(u64, u64), String>)>;

    fn whole(u: &Update) -> Option<&crate::xray::compare_diff::WholeDiff> {
        match u {
            Update::CompareDiff { whole, a, b, .. } if *a == o('a') && *b == o('b') => Some(whole),
            _ => None,
        }
    }

    fn told(w: &crate::xray::compare_diff::WholeDiff) -> Told {
        let d = &w.rows;
        (0..d.files().len())
            .map(|i| {
                let f = &d.files()[i];
                let first = crate::xray::compare_diff::rows_start(d, i).unwrap();
                let said = match (&w.files[i], d.rows.get(first)) {
                    (s, _) if s.waiting => Err("waiting".to_owned()),
                    (s, _) if s.kind.is_some() && f.patch.is_some() => {
                        Ok((f.additions, f.deletions))
                    }
                    (_, Some(crate::diff::rows::Row::Note(n))) => Err(n.clone()),
                    _ => Err("no note".to_owned()),
                };
                (f.path.clone(), said)
            })
            .collect()
    }

    fn ask_whole(n: usize, first: usize) -> Command {
        Command::CompareDiff {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            paths: (0..n).map(|i| format!("f{i}.rs")).collect(),
            first,
        }
    }

    /// One file's two blobs: one line at the older head, `n` at the newer.
    fn grown(n: usize) -> Result<Vec<Fetched>> {
        use crate::diff::Blob;
        let new: String = (0..n).map(|i| format!("x{i}\n")).collect();
        Ok(vec![
            Fetched::Blob(Blob::Text("x0\n".into())),
            Fetched::Blob(Blob::Text(new)),
        ])
    }

    /// The paths of the blobs each `blobs_at` call asked for.
    fn asked_paths(state: &State) -> Vec<Vec<String>> {
        state
            .blobs_at_calls
            .lock()
            .unwrap()
            .iter()
            .map(|at| at.iter().map(|b| b.path.clone()).collect())
            .collect()
    }

    /// NEX-347: Enter on a file reads the whole compare, the chosen file
    /// first and for the user: it shows at once, every other file says
    /// it is not read yet. Then the files after it, then those before
    /// it, in the background lane, their blobs in one read (NEX-365).
    /// Each file keeps its own counts; the files stay in the compare's
    /// order. Nothing is stored.
    #[tokio::test(start_paused = true)]
    async fn a_whole_compare_reads_the_chosen_file_first() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(3);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let ahead = [grown(3).unwrap(), grown(4).unwrap()].concat();
        state.blobs_at.lock().unwrap().extend([grown(2), Ok(ahead)]);
        run.send(ask_whole(3, 1)).await;
        let got = run.until(|u| whole(u).is_some()).await;
        let w = whole(&got).unwrap();
        assert!(w.reading);
        let waiting = || Err("waiting".to_owned());
        assert_eq!(
            told(w),
            [
                ("f0.rs".into(), waiting()),
                ("f1.rs".into(), Ok((1, 0))),
                ("f2.rs".into(), waiting()),
            ]
        );
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        assert_eq!(
            told(w),
            [
                ("f0.rs".into(), Ok((3, 0))),
                ("f1.rs".into(), Ok((1, 0))),
                ("f2.rs".into(), Ok((2, 0))),
            ]
        );
        assert_eq!(w.error, None);
        assert!(!w.budget_reached);
        assert_eq!(
            asked_paths(&state),
            [vec!["f1.rs"; 2], vec!["f2.rs", "f2.rs", "f0.rs", "f0.rs"]]
        );
        assert_eq!(state.lanes_of("blobs_at"), [Lane::User, Lane::Background]);
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored, c);
    }

    /// A host failure stops the read: the files left say why, the diff
    /// says it stopped, and the files read stay. A file's own reason
    /// (its text is gone) is its note alone; the others still read.
    /// NEX-365: a read ahead answered for fewer blobs than asked (a
    /// partial batch): the files read stay, and the rest read file by
    /// file, each by its own rules. Nothing is stored.
    #[tokio::test(start_paused = true)]
    async fn a_failed_read_stops_and_says_so() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-failed").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(3);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        state.blobs_at.lock().unwrap().extend([
            grown(2),
            // The read ahead of f1.rs and f2.rs: one blob of four.
            Ok(vec![Fetched::Blob(crate::diff::Blob::Text("x\n".into()))]),
            Ok(vec![
                Fetched::Blob(crate::diff::Blob::Text("x\n".into())),
                Fetched::Missing,
            ]),
        ]);
        run.send(ask_whole(3, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        let said = told(w);
        assert_eq!(said[0], ("f0.rs".into(), Ok((1, 0))));
        assert!(
            matches!(&said[1].1, Err(n) if n.contains("text at the newer version")),
            "{said:?}"
        );
        assert!(
            matches!(&said[2].1, Err(n) if n.starts_with("not read: ") && n.contains("no blobs_at answer") && n.ends_with("r tries again")),
            "{said:?}"
        );
        assert!(
            w.error
                .as_deref()
                .is_some_and(|e| e.contains("no blobs_at answer"))
        );
        assert_eq!(
            asked_paths(&state),
            [
                vec!["f0.rs"; 2],
                vec!["f1.rs", "f1.rs", "f2.rs", "f2.rs"],
                vec!["f1.rs"; 2],
                vec!["f2.rs"; 2],
            ]
        );
        let stored = cache
            .version_compare(pr_id(1), o('a'), o('b'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored, c);
    }

    /// NEX-365: after the chosen file, the blobs of the files after it,
    /// then of those before it, are read twenty at a time, in order:
    /// each file gets its own blobs (file `i` grows to `i + 2` lines).
    /// Each read takes a second: each sends its own diff, so the view
    /// shows the files as they come.
    #[tokio::test(start_paused = true)]
    async fn many_files_read_their_blobs_in_batches() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-batches").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(25))
            .await
            .unwrap();
        let order: Vec<usize> = (20..25).chain(0..20).collect();
        let answer = |files: &[usize]| -> Result<Vec<Fetched>> {
            Ok(files.iter().flat_map(|&i| grown(i + 2).unwrap()).collect())
        };
        state.blobs_at.lock().unwrap().extend([
            answer(&order[..1]),
            answer(&order[1..11]),
            answer(&order[11..21]),
            answer(&order[21..]),
        ]);
        *state.serial.lock().unwrap() = Some(Duration::from_secs(1));
        run.send(ask_whole(25, 20)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let read: Vec<usize> = run
            .seen
            .iter()
            .filter_map(whole)
            .map(|w| w.files.iter().filter(|f| f.kind.is_some()).count())
            .collect();
        assert_eq!(read, [1, 11, 21, 25]);
        let w = whole(&last).unwrap();
        let want: Told = (0..25)
            .map(|i| (format!("f{i}.rs"), Ok(((i + 1) as u64, 0))))
            .collect();
        assert_eq!(told(w), want);
        let asked: Vec<Vec<String>> = [&order[..1], &order[1..11], &order[11..21], &order[21..]]
            .iter()
            .map(|files| {
                files
                    .iter()
                    .flat_map(|i| [format!("f{i}.rs"), format!("f{i}.rs")])
                    .collect()
            })
            .collect();
        assert_eq!(asked_paths(&state), asked);
    }

    /// NEX-370: the user moves to a file not read yet. The read in
    /// flight ends first; then that file is read next, for the user,
    /// with the files after it, then those before it. No blob is read
    /// twice, and each file gets its own blobs.
    #[tokio::test(start_paused = true)]
    async fn the_file_the_user_moves_to_is_read_next() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-moved").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(25))
            .await
            .unwrap();
        let order: Vec<usize> = [0]
            .into_iter()
            .chain(1..11)
            .chain([22, 23, 24])
            .chain(11..22)
            .collect();
        let batches = [&order[..1], &order[1..11], &order[11..21], &order[21..]];
        let answer = |files: &[usize]| -> Result<Vec<Fetched>> {
            Ok(files.iter().flat_map(|&i| grown(i + 2).unwrap()).collect())
        };
        state
            .blobs_at
            .lock()
            .unwrap()
            .extend(batches.iter().map(|b| answer(b)));
        *state.serial.lock().unwrap() = Some(Duration::from_secs(1));
        run.send(ask_whole(25, 0)).await;
        run.until(|u| whole(u).is_some()).await;
        // The read ahead of f1.rs to f10.rs is in flight.
        run.send(Command::CompareDiffAt {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            file: 22,
        })
        .await;
        let moved = run
            .until(|u| whole(u).is_some_and(|w| w.files[22].kind.is_some()))
            .await;
        let read: Vec<usize> = whole(&moved)
            .unwrap()
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.kind.is_some())
            .map(|(i, _)| i)
            .collect();
        let mut want = order[..21].to_vec();
        want.sort_unstable();
        assert_eq!(read, want);
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        let all: Told = (0..25)
            .map(|i| (format!("f{i}.rs"), Ok(((i + 1) as u64, 0))))
            .collect();
        assert_eq!(told(w), all);
        let asked: Vec<Vec<String>> = batches
            .iter()
            .map(|files| {
                files
                    .iter()
                    .flat_map(|i| [format!("f{i}.rs"), format!("f{i}.rs")])
                    .collect()
            })
            .collect();
        assert_eq!(asked_paths(&state), asked);
        assert_eq!(
            state.lanes_of("blobs_at"),
            [Lane::User, Lane::Background, Lane::User, Lane::Background]
        );
    }

    /// NEX-370: a move to a file read already (or read ahead), or to a
    /// file of another compare, changes nothing: the read goes on in its
    /// order.
    #[tokio::test(start_paused = true)]
    async fn a_move_to_a_file_read_or_of_another_compare_changes_nothing() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-moved-read").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(25))
            .await
            .unwrap();
        let order: Vec<usize> = (0..25).collect();
        let batches = [&order[..1], &order[1..11], &order[11..21], &order[21..]];
        let answer = |files: &[usize]| -> Result<Vec<Fetched>> {
            Ok(files.iter().flat_map(|&i| grown(i + 2).unwrap()).collect())
        };
        state
            .blobs_at
            .lock()
            .unwrap()
            .extend(batches.iter().map(|b| answer(b)));
        *state.serial.lock().unwrap() = Some(Duration::from_secs(1));
        run.send(ask_whole(25, 0)).await;
        run.until(|u| whole(u).is_some()).await;
        // f5.rs is in the read ahead in flight.
        run.send(Command::CompareDiffAt {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            file: 5,
        })
        .await;
        run.until(|u| whole(u).is_some_and(|w| w.files[5].kind.is_some()))
            .await;
        run.send(Command::CompareDiffAt {
            id: pr_id(1),
            a: o('a'),
            b: o('c'),
            file: 22,
        })
        .await;
        run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let asked: Vec<Vec<String>> = batches
            .iter()
            .map(|files| {
                files
                    .iter()
                    .flat_map(|i| [format!("f{i}.rs"), format!("f{i}.rs")])
                    .collect()
            })
            .collect();
        assert_eq!(asked_paths(&state), asked);
        assert_eq!(
            state.lanes_of("blobs_at"),
            [
                Lane::User,
                Lane::Background,
                Lane::Background,
                Lane::Background
            ]
        );
    }

    /// NEX-365: after a new base, each file's four blobs (both merge
    /// bases and both heads) only colour its patch of patches. The read
    /// ahead brings those of f1.rs and f2.rs in one call, and the files
    /// read them from there: no file reads its own.
    #[tokio::test(start_paused = true)]
    async fn a_read_ahead_after_a_new_base_brings_each_files_colour_texts() {
        use crate::diff::Blob;
        use crate::xray::compare::{OwnChange, OwnFile};
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-rebase").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut c = rewritten(3);
        c.how = How::NewBase;
        c.b_base = Some(o('9'));
        for f in &mut c.files {
            f.from_base = Some(false);
        }
        cache.record_version_compare(pr_id(1), c).await.unwrap();
        let own = |line: &str| OwnChange {
            files: (0..3)
                .map(|i| OwnFile {
                    path: format!("f{i}.rs"),
                    previous_path: None,
                    status: crate::diff::FileStatus::Modified,
                    blob: None,
                    lines: Lines::Counted {
                        additions: 1,
                        deletions: 1,
                    },
                    patch: Some(format!("@@ -1 +1 @@\n-a\n+{line}")),
                })
                .collect(),
            complete: true,
        };
        state
            .owns
            .lock()
            .unwrap()
            .extend([Ok(own("b")), Ok(own("c"))]);
        let texts = |n: usize| -> Vec<Fetched> {
            (0..n)
                .map(|_| Fetched::Blob(Blob::Text("fn a() {}\n".into())))
                .collect()
        };
        state
            .blobs_at
            .lock()
            .unwrap()
            .extend([Ok(texts(4)), Ok(texts(8))]);
        run.send(ask_whole(3, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        assert_eq!(w.error, None);
        for (i, f) in w.files.iter().enumerate() {
            assert_eq!(
                f.kind,
                Some(crate::xray::version_diff::Kind::Changes {
                    own: Some(crate::xray::compare::Own {
                        now: crate::xray::compare::Size {
                            additions: 1,
                            deletions: 1
                        },
                        was: crate::xray::compare::Size {
                            additions: 1,
                            deletions: 1
                        },
                    })
                }),
                "file {i}"
            );
            assert_eq!(f.colour_error, None, "file {i}");
        }
        let calls = state.blobs_at_calls.lock().unwrap();
        let sizes: Vec<usize> = calls.iter().map(Vec::len).collect();
        assert_eq!(sizes, [4, 8], "{calls:?}");
        let ahead: Vec<(&str, &str)> = calls[1]
            .iter()
            .map(|b| (b.path.as_str(), b.commit.as_str()))
            .collect();
        let (a, b, ma, mb) = (o('a'), o('b'), o('0'), o('9'));
        assert_eq!(
            ahead,
            [
                ("f1.rs", ma.as_str()),
                ("f1.rs", a.as_str()),
                ("f1.rs", mb.as_str()),
                ("f1.rs", b.as_str()),
                ("f2.rs", ma.as_str()),
                ("f2.rs", a.as_str()),
                ("f2.rs", mb.as_str()),
                ("f2.rs", b.as_str()),
            ]
        );
    }

    /// NEX-365: blobs the cache holds are not read again, in a read
    /// ahead too: f1.rs's newer blob and f2.rs's older one are stored,
    /// so the read ahead asks for the other two only.
    #[tokio::test(start_paused = true)]
    async fn a_read_ahead_skips_the_blobs_the_cache_holds() {
        use crate::diff::{Blob, FileDiff, FileStatus, PrDiff};
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-stored").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let c = rewritten(3);
        cache
            .record_version_compare(pr_id(1), c.clone())
            .await
            .unwrap();
        let named = |path: &str, oid: &str| FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: Some("@@ -1 +1,2 @@\n x\n+y".into()),
            blob_oid: Some(oid.into()),
        };
        let (f1_new, f2_old) = (
            c.files[1].b_blob.clone().unwrap(),
            c.files[2].a_blob.clone().unwrap(),
        );
        cache
            .record_pr_diff(
                pr_id(1),
                clock(),
                PrDiff {
                    head_oid: o('b'),
                    base_oid: o('f'),
                    base_ref: None,
                    files: vec![named("f1.rs", &f1_new), named("f2.rs", &f2_old)],
                    files_total: 2,
                    fetched_at_ms: 0,
                    blob_oids_known: true,
                },
            )
            .await
            .unwrap();
        let text = |n: usize| Blob::Text((0..n).map(|i| format!("x{i}\n")).collect());
        cache
            .record_blobs(
                clock(),
                vec![(f1_new.clone(), text(3)), (f2_old.clone(), text(1))],
            )
            .await
            .unwrap();
        state.blobs_at.lock().unwrap().extend([
            grown(2),
            Ok(vec![Fetched::Blob(text(1)), Fetched::Blob(text(5))]),
        ]);
        run.send(ask_whole(3, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        assert_eq!(
            told(whole(&last).unwrap()),
            [
                ("f0.rs".into(), Ok((1, 0))),
                ("f1.rs".into(), Ok((2, 0))),
                ("f2.rs".into(), Ok((4, 0))),
            ]
        );
        let calls = state.blobs_at_calls.lock().unwrap();
        let ahead: Vec<Option<String>> = calls[1].iter().map(|b| b.oid.clone()).collect();
        assert_eq!(
            ahead,
            [c.files[1].a_blob.clone(), c.files[2].b_blob.clone()]
        );
        assert_eq!(calls.len(), 2);
    }

    /// NEX-365: no read starts past the budget, but the files whose
    /// blobs a read ahead brought are read: the read ahead of f1.rs to
    /// f10.rs passes the budget, f11.rs says it is past it.
    #[tokio::test(start_paused = true)]
    async fn a_read_ahead_past_the_budget_still_shows_its_files() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-ahead-budget").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(12))
            .await
            .unwrap();
        let tenth = crate::xray::compare::COUNT_BUDGET_BYTES / 10;
        state
            .blobs_at
            .lock()
            .unwrap()
            .extend([grown(2), Ok(vec![Fetched::NotUtf8 { bytes: tenth }; 20])]);
        run.send(ask_whole(12, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        assert!(w.budget_reached);
        let said = told(w);
        assert_eq!(said[0], ("f0.rs".into(), Ok((1, 0))));
        for (_, note) in &said[1..11] {
            assert!(
                matches!(note, Err(n) if n.contains("not UTF-8")),
                "{said:?}"
            );
        }
        assert_eq!(said[11].1, Err(crate::xray::compare_diff::past_budget()));
        assert_eq!(state.blobs_at_calls.lock().unwrap().len(), 2);
    }

    /// The budget of blob text counting has (20 MB) holds for the whole
    /// diff: the files past it say so and are not read.
    #[tokio::test(start_paused = true)]
    async fn the_files_past_the_budget_are_not_read() {
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-budget").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(3))
            .await
            .unwrap();
        let half = crate::xray::compare::COUNT_BUDGET_BYTES / 2;
        state.blobs_at.lock().unwrap().push_back(Ok(vec![
            Fetched::NotUtf8 { bytes: half },
            Fetched::NotUtf8 { bytes: half },
        ]));
        run.send(ask_whole(3, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        let w = whole(&last).unwrap();
        assert!(w.budget_reached);
        let said = told(w);
        assert!(
            matches!(&said[0].1, Err(n) if n.contains("not UTF-8")),
            "{said:?}"
        );
        for (_, note) in &said[1..] {
            assert_eq!(note, &Err(crate::xray::compare_diff::past_budget()));
        }
        assert_eq!(state.blobs_at_calls.lock().unwrap().len(), 1);
    }

    /// After a plain push GitHub's compare of the two heads is read once
    /// for every file: each file shows its patch and counts, and only the
    /// newer blob is read.
    #[tokio::test(start_paused = true)]
    async fn a_push_reads_githubs_compare_once() {
        use crate::xray::compare::{OwnChange, OwnFile};
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-compare-push").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let mut c = rewritten(2);
        c.how = How::Pushed;
        cache.record_version_compare(pr_id(1), c).await.unwrap();
        let own = |path: &str, patch: &str, additions| OwnFile {
            path: path.into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            blob: None,
            lines: Lines::Counted {
                additions,
                deletions: 1,
            },
            patch: Some(patch.into()),
        };
        state.owns.lock().unwrap().push_back(Ok(OwnChange {
            files: vec![
                own("f0.rs", "@@ -1 +1,2 @@\n-a\n+b\n+c", 2),
                own("f1.rs", "@@ -1 +1 @@\n-a\n+b", 1),
            ],
            complete: true,
        }));
        let blob = || {
            Ok(vec![Fetched::Blob(crate::diff::Blob::Text(
                "b\nc\n".into(),
            ))])
        };
        state.blobs_at.lock().unwrap().extend([blob(), blob()]);
        run.send(ask_whole(2, 0)).await;
        let last = run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        assert_eq!(
            told(whole(&last).unwrap()),
            [("f0.rs".into(), Ok((2, 1))), ("f1.rs".into(), Ok((1, 1)))]
        );
        assert_eq!(*state.own_calls.lock().unwrap(), [(o('a'), o('b'))]);
        let calls = state.blobs_at_calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .all(|at| at.len() == 1 && at[0].commit == o('b')),
            "{calls:?}"
        );
    }

    fn colours_for(u: &Update) -> Option<(String, bool)> {
        match u {
            Update::CompareColours { colours, .. } => {
                Some((colours.path.clone(), colours.colours.painted.is_some()))
            }
            _ => None,
        }
    }

    /// The colours follow the rows, as their own answers. A newer whole
    /// diff drops the colours of the one before, those queued too, and
    /// `DiffLeft` stops the read and its colours.
    #[tokio::test(start_paused = true)]
    async fn colours_follow_the_rows_and_a_newer_diff_drops_old_colours() {
        use crate::diff::Blob;
        fresh_clock();
        let (mut run, state, dir) = open_session("whole-colours").await;
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        cache
            .record_version_compare(pr_id(1), rewritten(3))
            .await
            .unwrap();
        // f0.rs and f1.rs are big: their colours take a while on the
        // blocking pool, so f2.rs's wait in the queue.
        let big: String = (0..1_000)
            .map(|i| format!("fn f{i}() -> u32 {{ let x = {i}; x * 2 }} // a comment\n"))
            .collect();
        let bigger = format!("{big}fn end() {{}}\n");
        let large = || {
            Ok(vec![
                Fetched::Blob(Blob::Text(big.clone())),
                Fetched::Blob(Blob::Text(bigger.clone())),
            ])
        };
        let small = || {
            Ok(vec![
                Fetched::Blob(Blob::Text("fn a() {}\n".into())),
                Fetched::Blob(Blob::Text("fn b() {}\n".into())),
            ])
        };
        let ahead = [large().unwrap(), small().unwrap()].concat();
        state.blobs_at.lock().unwrap().extend([large(), Ok(ahead)]);
        run.send(ask_whole(3, 0)).await;
        run.until(|u| whole(u).is_some_and(|w| !w.reading)).await;
        // The newer read's blobs take a second: the older colours would
        // arrive meanwhile, were they not dropped.
        *state.serial.lock().unwrap() = Some(Duration::from_secs(1));
        state.blobs_at.lock().unwrap().push_back(small());
        run.send(Command::CompareDiff {
            id: pr_id(1),
            a: o('a'),
            b: o('b'),
            paths: vec!["f1.rs".into()],
            first: 0,
        })
        .await;
        let got = run.until(|u| colours_for(u).is_some()).await;
        assert_eq!(
            colours_for(&got),
            Some(("f1.rs".into(), true)),
            "only the newer diff's colours"
        );
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        assert!(
            !run.seen
                .iter()
                .any(|u| matches!(colours_for(u), Some((p, _)) if p != "f1.rs")),
            "the older diff's colours never came: {:?}",
            run.seen.iter().filter_map(colours_for).collect::<Vec<_>>()
        );
        // Left: nothing more comes for it.
        let ahead = [small().unwrap(), small().unwrap()].concat();
        state.blobs_at.lock().unwrap().extend([small(), Ok(ahead)]);
        run.send(ask_whole(3, 0)).await;
        run.until(|u| whole(u).is_some()).await;
        run.send(Command::DiffLeft(pr_id(1))).await;
        run.drain();
        let before = run.seen.len();
        tokio::time::sleep(Duration::from_secs(5)).await;
        run.drain();
        assert!(
            run.seen[before..]
                .iter()
                .all(|u| whole(u).is_none() && colours_for(u).is_none()),
            "{:?}",
            &run.seen[before..]
        );
    }
}

#[tokio::test(start_paused = true)]
async fn first_run_warms_one_page_without_claiming_a_full_sync() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (visible, other) = two_sections();
    let third = Section::new("Third", "is:open label:third").unwrap();
    let fourth = Section::new("Fourth", "is:open label:fourth").unwrap();
    SECTIONS.with(|s| s.borrow_mut().extend([third.clone(), fourth.clone()]));
    let dir = Dir::new("first-run-warm");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=30).map(pr).collect());
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    loop {
        let view = cache.section(other.key.clone(), LIST_LIMIT).await.unwrap();
        if view.prs.len() == 10 {
            assert!(
                view.sync.is_none(),
                "a warm page claims no full sync or total"
            );
            break;
        }
        tokio::task::yield_now().await;
    }
    loop {
        if cache
            .section(third.key.clone(), LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .len()
            == 10
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        *state.queries.lock().unwrap(),
        [
            visible.search_query(),
            other.search_query(),
            third.search_query()
        ]
    );
    assert!(
        cache
            .section(fourth.key, LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .is_empty()
    );
    run.send(Command::Show(1)).await;
    let Update::Section(first) = run
        .until(|u| matches!(u,Update::Section(v) if v.key==other.key))
        .await
    else {
        unreachable!()
    };
    assert_eq!(first.prs.len(), 10, "cached rows show before the host read");
    run.sync_done().await;
    let done = cache.section(other.key, LIST_LIMIT).await.unwrap();
    assert_eq!(done.prs.len(), 30);
    assert_eq!(done.sync.unwrap().complete, Some(true));
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn warming_waits_for_verified_account_and_keeps_other_accounts_unchanged() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (_, other) = two_sections();
    let dir = Dir::new("first-run-warm-account");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    seed(&alice, vec![pr(1)], MIN).await;
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((2..=31).map(pr).collect());
    let (go, gate) = oneshot::channel();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let make = Arc::new(Mutex::new(Some(ok(&state, &bob, "bob@github.com"))));
    let mut run = Run::start_with(
        Some((alice.clone(), "alice@github.com".into())),
        move || {
            let wait = gate.lock().unwrap().take();
            let make = make.lock().unwrap().take();
            async move {
                if let Some(wait) = wait {
                    let _ = wait.await;
                }
                make.unwrap()()
            }
        },
    );
    run.until(|u| matches!(u, Update::Reading(r) if r.connecting))
        .await;
    assert!(state.queries.lock().unwrap().is_empty());
    assert!(
        alice
            .section(other.key.clone(), LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .is_empty()
    );
    go.send(()).unwrap();
    run.sync_done().await;
    loop {
        if bob
            .section(other.key.clone(), LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .len()
            == 10
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        alice
            .section(other.key, LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .is_empty()
    );
    assert_eq!(
        alice
            .section(Section::review_queue().key, LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .len(),
        1
    );
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn a_warm_rate_limit_is_stored_and_stops_remaining_warm_pages() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (_, other) = two_sections();
    let third = Section::new("Third", "is:open label:third").unwrap();
    SECTIONS.with(|s| s.borrow_mut().push(third.clone()));
    let dir = Dir::new("first-run-warm-limit");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    state.answers.lock().unwrap().extend([
        found(vec![pr(1)]),
        Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        }),
    ]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    loop {
        let view = cache.section(other.key.clone(), LIST_LIMIT).await.unwrap();
        if let Some(sync) = view.sync {
            assert!(sync.last_synced_at_ms.is_none());
            assert!(sync.last_error.is_some());
            assert!(sync.next_allowed_at_ms.is_some());
            break;
        }
        tokio::task::yield_now().await;
    }
    run.send(Command::Active).await;
    // Cache work gives the worker time to consume the warm result.
    for _ in 0..3 {
        let _ = cache.section(third.key.clone(), LIST_LIMIT).await.unwrap();
    }
    assert_eq!(state.queries.lock().unwrap().len(), 2);
    assert!(
        cache
            .section(third.key, LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .is_empty()
    );
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn warming_honours_budget_and_focus_before_reading_a_page() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (_, other) = two_sections();
    let dir = Dir::new("first-run-warm-budget");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some((1..=30).map(pr).collect());
    *state.budget.lock().unwrap() = Some(crate::provider::Budget {
        limit: 5000,
        remaining: 0,
        reset_ms: clock() + 90_000,
    });
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    tokio::time::sleep(SEC).await;
    assert_eq!(
        state.queries.lock().unwrap().len(),
        1,
        "the reserve stops warming"
    );
    run.send(Command::Focus(false)).await;
    tokio::time::sleep(95 * SEC).await;
    assert_eq!(
        state.queries.lock().unwrap().len(),
        1,
        "focus stops warming after budget resets"
    );
    run.send(Command::Focus(true)).await;
    loop {
        if cache
            .section(other.key.clone(), LIST_LIMIT)
            .await
            .unwrap()
            .prs
            .len()
            == 10
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn warming_skips_a_section_already_known_to_be_empty() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (_, other) = two_sections();
    let dir = Dir::new("first-run-warm-empty");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&cache, &other, Vec::new(), MIN).await;
    let before = cache.section(other.key.clone(), LIST_LIMIT).await.unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(None, connect);
    run.sync_done().await;
    tokio::time::sleep(SEC).await;
    assert_eq!(state.queries.lock().unwrap().len(), 1);
    assert_eq!(cache.section(other.key, LIST_LIMIT).await.unwrap(), before);
    run.quit().await;
}

/// The selected preview reads first. Remaining wanted rows use bounded
/// batches; each complete success is stored even if another row fails.
#[tokio::test(start_paused = true)]
async fn prefetch_batches_neighbours_after_the_selected_row() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-batches", 5).await;
    run.send(Command::Prefetch(
        (1..=5).map(|n| PrefetchWant::Id(pr_id(n))).collect(),
    ))
    .await;
    detail_calls_reach(&state, 5, Duration::from_secs(5)).await;
    assert_eq!(
        *state.detail_batches.lock().unwrap(),
        [vec!["PR_1"], vec!["PR_2", "PR_3", "PR_4"], vec!["PR_5"]]
    );
    run.send(Command::Open(pr_id(4))).await;
    run.until(|u| matches!(u, Update::Pr(v) if v.detail.is_some()))
        .await;
    assert_eq!(state.detail_calls.lock().unwrap().len(), 5);
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn prefetch_keeps_good_neighbours_when_one_detail_is_missing() {
    fresh_clock();
    let (mut run, state, dir) = prefetch_session("prefetch-batch-missing", 4).await;
    state.details.lock().unwrap().extend([
        Ok(detail_of(1, "SUCCESS")),
        Err(Error::NotFound {
            what: "a removed PR".into(),
        }),
        Ok(detail_of(3, "FAILURE")),
        Ok(detail_of(4, "SUCCESS")),
    ]);
    run.send(Command::Prefetch(
        (1..=4).map(|n| PrefetchWant::Id(pr_id(n))).collect(),
    ))
    .await;
    detail_calls_reach(&state, 4, Duration::from_secs(5)).await;
    run.send(Command::Open(pr_id(3))).await;
    let shown = run
        .until(|u| matches!(u,Update::Pr(v) if v.detail.is_some()))
        .await;
    assert_eq!(conclusion(&shown).as_deref(), Some("FAILURE"));
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    assert!(
        cache
            .get_pr(pr_id(2))
            .await
            .unwrap()
            .unwrap()
            .detail
            .is_none()
    );
    assert!(
        cache
            .get_pr(pr_id(4))
            .await
            .unwrap()
            .unwrap()
            .detail
            .is_some()
    );
    assert_eq!(state.detail_calls.lock().unwrap().len(), 4);
    run.quit().await;
}

/// NEX-352: `RepoPaths` reads the repo's stored paths from the cache on
/// screen and answers with the repo it was asked for, as typed, so the
/// bar drops an answer for a repo it no longer completes.
#[tokio::test(start_paused = true)]
async fn repo_paths_answer_with_the_repo_asked_for() {
    fresh_clock();
    let dir = Dir::new("repo-paths");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    cache
        .record_pr_files(vec![(
            "PR_1".into(),
            file_list('a', &["src/b.rs", "a.rs"], 2),
        )])
        .await
        .unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let db = cache.path().to_owned();
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache, "me@github.com".into())), connect);
    run.sync_done().await;
    run.send(Command::RepoPaths {
        repo: "Org/App".into(),
    })
    .await;
    let Update::RepoPaths(paths) = run.until(|u| matches!(u, Update::RepoPaths(_))).await else {
        unreachable!()
    };
    assert_eq!(paths.repo, "Org/App");
    assert_eq!(paths.paths, ["a.rs", "src/b.rs"]);
    assert!(!paths.cut);
    assert!(!paths.failed);

    // NEX-393: a failed read says so, so the bar does not wait for
    // paths that never come.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("ALTER TABLE merged_pr_files RENAME TO merged_pr_files_gone")
        .unwrap();
    run.send(Command::RepoPaths {
        repo: "org/app".into(),
    })
    .await;
    let Update::RepoPaths(paths) = run.until(|u| matches!(u, Update::RepoPaths(_))).await else {
        unreachable!()
    };
    conn.execute_batch("ALTER TABLE merged_pr_files_gone RENAME TO merged_pr_files")
        .unwrap();
    assert_eq!(paths.repo, "org/app");
    assert!(paths.failed);
    assert!(paths.paths.is_empty());

    // NEX-393: a repo the cache does not hold says so: a typo shows.
    run.send(Command::RepoPaths {
        repo: "org/apq".into(),
    })
    .await;
    let Update::RepoPaths(paths) = run.until(|u| matches!(u, Update::RepoPaths(_))).await else {
        unreachable!()
    };
    assert_eq!(paths.repo, "org/apq");
    assert!(!paths.known && !paths.failed);
}

/// NEX-393: with no cache open (a failed sign-in), `RepoPaths` still
/// gets an answer: no cache holds the repo. Else the bar says it reads
/// the paths for good.
#[tokio::test(start_paused = true)]
async fn repo_paths_answer_with_no_cache() {
    fresh_clock();
    let (connect, _) = connects(vec![err(Error::Auth {
        message: "gh is not logged in to github.com".into(),
        remediation: "Run `gh auth login`.".into(),
    })]);
    let mut run = Run::start(None, connect);
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    run.send(Command::RepoPaths {
        repo: "org/app".into(),
    })
    .await;
    let Update::RepoPaths(paths) = run.until(|u| matches!(u, Update::RepoPaths(_))).await else {
        unreachable!()
    };
    assert_eq!(paths.repo, "org/app");
    assert!(!paths.known && !paths.failed && paths.paths.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_shared_rate_hold_stops_warming_never_visited_sections() {
    fresh_clock();
    WARM.with(|w| w.set(true));
    let (visible, other) = two_sections();
    let dir = Dir::new("warm-unvisited-held");
    let writer = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&writer, &visible, vec![], SEC).await;
    writer.hold_events(clock() + 60_000).await.unwrap();
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    assert!(
        cache
            .section(other.key.clone(), 1)
            .await
            .unwrap()
            .sync
            .is_none()
    );
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Reading(r) if r.connecting))
        .await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.connecting))
        .await;
    tokio::time::sleep(SEC).await;
    assert!(
        state.queries.lock().unwrap().is_empty(),
        "a stored account hold stops warm searches"
    );
    assert!(cache.section(other.key, 1).await.unwrap().prs.is_empty());
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn a_shared_rate_hold_stops_a_never_visited_section_until_expiry() {
    fresh_clock();
    let (visible, other) = two_sections();
    let dir = Dir::new("visit-unvisited-held");
    let writer = Cache::open(&dir.0, &owner()).unwrap();
    seed_in(&writer, &visible, vec![], SEC).await;
    writer
        .hold_sections(visible.key, clock() + 60_000)
        .await
        .unwrap();
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.until(|u| matches!(u, Update::Reading(r) if r.connecting))
        .await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.connecting))
        .await;
    run.send(Command::Show(1)).await;
    run.until(|u| matches!(u, Update::Section(v) if v.key == other.key))
        .await;
    run.send(Command::Refresh).await;
    tokio::time::sleep(SEC).await;
    assert!(
        state.queries.lock().unwrap().is_empty(),
        "even manual sync must wait"
    );
    assert!(
        cache
            .section(other.key.clone(), 1)
            .await
            .unwrap()
            .sync
            .is_none()
    );
    tokio::time::sleep(61 * SEC).await;
    run.until(|u| matches!(u, Update::Section(v) if v.key == other.key && !v.prs.is_empty()))
        .await;
    assert!(
        state
            .queries
            .lock()
            .unwrap()
            .iter()
            .all(|q| *q == other.search_query())
    );
    run.quit().await;
}

/// Two complete red details whose list and detail facts agree. Keep the
/// search fake on those same facts so a section read cannot change them.
async fn stable_preview_session(name: &str) -> (Run, Arc<State>, Dir, i64) {
    let (run, state, dir) = prefetch_session(name, 2).await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let rows: Vec<_> = (1..=2)
        .map(|n| {
            let mut p = waiting_pr(n);
            p.details.as_mut().unwrap().ci_state = Some(CiState::Failure);
            p
        })
        .collect();
    *state.fallback.lock().unwrap() = Some(rows.clone());
    let read_at = clock();
    for row in &rows {
        let mut d = detail_of(row.number, "FAILURE");
        d.pr = row.clone();
        d.checks[0].name = "old failure".into();
        cache.record_pr_detail(read_at, d).await.unwrap();
    }
    let mut changed = detail_of(1, "FAILURE");
    changed.pr = rows[0].clone();
    changed.checks[0].name = "another failure".into();
    state.details.lock().unwrap().push_back(Ok(changed));
    (run, state, dir, read_at)
}

#[tokio::test(start_paused = true)]
async fn the_selected_preview_refreshes_checks_without_a_rollup_change() {
    selected_preview_refreshes_checks(false).await;
}

#[tokio::test(start_paused = true)]
async fn a_selected_preview_by_number_refreshes_checks_without_a_rollup_change() {
    selected_preview_refreshes_checks(true).await;
}

async fn selected_preview_refreshes_checks(by_number_preview: bool) {
    fresh_clock();
    let name = if by_number_preview {
        "preview-number-stable-rollup"
    } else {
        "preview-stable-rollup"
    };
    let (mut run, state, dir, read_at) = stable_preview_session(name).await;
    let (preview, wants) = if by_number_preview {
        (
            Command::PreviewNumber(numbered(1)),
            vec![by_number("ORG/app", 1), by_number("org/app", 2)],
        )
    } else {
        (Command::Preview(pr_id(1)), by_id([pr_id(1), pr_id(2)]))
    };
    let shows = |u: &Update, name: &str| {
        let p = match u {
            Update::Preview { pr: Some(p), .. } | Update::PreviewNumber { view: Some(p), .. } => p,
            _ => return false,
        };
        p.detail.as_ref().is_some_and(|d| d.checks[0].name == name)
    };
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    // Another process has a long section walk. Its claim must not delay
    // the preview, and a section sync must not mask the preview deadline.
    cache
        .claim_sync(
            Section::review_queue().key,
            clock(),
            clock() + ms_of(10 * MIN),
            true,
        )
        .await
        .unwrap();
    run.send(Command::Prefetch(wants)).await;
    tokio::time::sleep(20 * SEC).await;
    run.send(preview).await;
    run.until(|u| shows(u, "old failure")).await;
    tokio::time::sleep(9 * SEC).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "fresh detail is not fetched again"
    );
    detail_calls_reach(&state, 1, 2 * SEC).await;
    run.until(|u| shows(u, "another failure")).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_1"],
        "only the selected preview ages out"
    );
    assert_eq!(
        cache
            .get_pr_preview(pr_id(2))
            .await
            .unwrap()
            .unwrap()
            .detail
            .unwrap()
            .fetched_at_ms,
        read_at
    );
    assert!(state.by_number_calls.lock().unwrap().is_empty());
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn an_aged_number_preview_reads_alone_before_changed_neighbours() {
    fresh_clock();
    let (mut run, state, dir, _) = stable_preview_session("preview-number-priority").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache
        .claim_sync(
            Section::review_queue().key,
            clock(),
            clock() + ms_of(10 * MIN),
            true,
        )
        .await
        .unwrap();
    run.send(Command::Focus(false)).await;
    run.send(Command::PreviewNumber(numbered(1))).await;
    run.until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    run.send(Command::Prefetch(vec![
        by_number("org/app", 1),
        by_number("org/app", 2),
    ]))
    .await;
    tokio::time::sleep(31 * SEC).await;
    let mut neighbour = state.fallback.lock().unwrap().as_ref().unwrap()[1].clone();
    neighbour.updated_at_ms += 1;
    let mut detail = detail_of(2, "FAILURE");
    detail.pr = neighbour.clone();
    state.details.lock().unwrap().push_back(Ok(detail));
    cache
        .record_section_page(Section::review_queue().key, clock(), vec![neighbour])
        .await
        .unwrap();
    assert!(state.detail_calls.lock().unwrap().is_empty());
    run.send(Command::Focus(true)).await;
    detail_calls_reach(&state, 2, 2 * SEC).await;
    assert_eq!(
        *state.detail_batches.lock().unwrap(),
        [vec!["PR_1"], vec!["PR_2"]],
        "the selected wish must keep its number form after ID resolution"
    );
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn selected_preview_refresh_obeys_account_hold_budget_and_focus() {
    fresh_clock();
    let (mut run, state, dir, _) = stable_preview_session("preview-shared-hold").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache.hold_events(clock() + 60_000).await.unwrap();
    run.send(Command::Preview(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Preview { .. })).await;
    run.send(Command::Prefetch(by_id([pr_id(1)]))).await;
    tokio::time::sleep(31 * SEC).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "the account hold stops preview refresh"
    );
    *state.budget.lock().unwrap() = Some(crate::provider::Budget {
        limit: 5000,
        remaining: 0,
        reset_ms: clock() + 60_000,
    });
    tokio::time::sleep(30 * SEC).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "the budget reserve stops preview refresh"
    );
    run.send(Command::Focus(false)).await;
    tokio::time::sleep(35 * SEC).await;
    assert!(
        state.detail_calls.lock().unwrap().is_empty(),
        "focus stops preview refresh after the hold and budget reset"
    );
    run.send(Command::Focus(true)).await;
    detail_calls_reach(&state, 1, 2 * SEC).await;
    run.until(|u| matches!(u, Update::Preview { pr: Some(p), .. } if p.detail.as_ref().is_some_and(|d| d.checks[0].name == "another failure"))).await;
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1"]);
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_selected_preview_refresh_keeps_the_stored_detail() {
    selected_preview_failure_is_reported_and_recovers(false).await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_number_preview_refresh_is_reported_and_recovers() {
    selected_preview_failure_is_reported_and_recovers(true).await;
}

async fn selected_preview_failure_is_reported_and_recovers(number: bool) {
    fresh_clock();
    let name = if number {
        "preview-refresh-failure-number"
    } else {
        "preview-refresh-failure"
    };
    let (mut run, state, dir, read_at) = stable_preview_session(name).await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache
        .claim_sync(
            Section::review_queue().key,
            clock(),
            clock() + ms_of(10 * MIN),
            true,
        )
        .await
        .unwrap();
    let recovery = state.details.lock().unwrap().pop_front().unwrap();
    *state.details.lock().unwrap() = VecDeque::from([
        Err(Error::Network {
            host: "github.com".into(),
            message: "offline".into(),
        }),
        recovery,
    ]);
    let want = if number {
        by_number("org/app", 1)
    } else {
        PrefetchWant::Id(pr_id(1))
    };
    run.send(if number {
        Command::PreviewNumber(numbered(1))
    } else {
        Command::Preview(pr_id(1))
    })
    .await;
    run.until(|u| matches!(u, Update::Preview { .. } | Update::PreviewNumber { .. }))
        .await;
    run.send(Command::Prefetch(vec![want.clone()])).await;
    let failed = tokio::time::timeout(
        32 * SEC,
        run.until(|u| matches!(u, Update::PreviewRefresh { error: Some(_), .. })),
    )
    .await
    .expect("selected refresh must report its failure");
    assert!(
        matches!(failed, Update::PreviewRefresh { want: w, error: Some(message) } if w == want && message.contains("offline"))
    );
    tokio::time::sleep(10 * SEC).await;
    let detail = cache
        .get_pr_preview(pr_id(1))
        .await
        .unwrap()
        .unwrap()
        .detail
        .unwrap();
    assert_eq!(detail.checks[0].name, "old failure");
    assert_eq!(
        detail.fetched_at_ms, read_at,
        "failure never advances the stored read time"
    );
    assert_eq!(
        state.detail_calls.lock().unwrap().len(),
        1,
        "failure keeps the retry backoff"
    );
    let recovered = tokio::time::timeout(
        61 * SEC,
        run.until(|u| matches!(u, Update::PreviewRefresh { error: None, .. })),
    )
    .await
    .expect("selected refresh must report recovery");
    assert!(matches!(recovered, Update::PreviewRefresh { want: w, .. } if w == want));
    run.until(|u| match u {
        Update::Preview { pr: Some(p), .. } | Update::PreviewNumber { view: Some(p), .. } => p
            .detail
            .as_ref()
            .is_some_and(|d| d.checks[0].name == "another failure"),
        _ => false,
    })
    .await;
    run.quit().await;
}

/// A prefetch lookup waits behind real cache work. Commands still run,
/// and replacing its selection cannot start a host read for the old row.
#[tokio::test]
async fn prefetch_lookup_does_not_hold_commands_or_fetch_an_old_selection() {
    for numbered_wish in [false, true] {
        fresh_clock();
        let dir = Dir::new(if numbered_wish {
            "prefetch-dispatch-number-reader"
        } else {
            "prefetch-dispatch-reader"
        });
        let wish = |n| {
            if numbered_wish {
                vec![by_number("org/app", n)]
            } else {
                by_id([pr_id(n)])
            }
        };
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        let prs = vec![pr(1), pr(2)];
        seed(&cache, prs.clone(), 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(prs);
        state.auto_details.store(true, Ordering::SeqCst);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        let (release, gate) = std::sync::mpsc::channel();
        let (started, ready) = oneshot::channel();
        let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
        ready.await.unwrap();
        run.send(Command::Prefetch(wish(1))).await;
        tokio::time::sleep(PREFETCH_DWELL + Duration::from_millis(100)).await;
        run.send(Command::Prefetch(wish(2))).await;
        run.send(Command::Doctor(crate::grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        }))
        .await;
        let handled =
            tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
        release.send(()).unwrap();
        reader.await.unwrap().unwrap();
        assert!(
            handled.is_ok(),
            "the prefetch lookup held command dispatch: {:?}",
            kinds(&run.seen)
        );
        detail_calls_reach(&state, 1, 5 * SEC).await;
        assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_2"]);
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        assert!(
            cache
                .get_pr_preview(pr_id(1))
                .await
                .unwrap()
                .unwrap()
                .detail
                .is_none()
        );
        run.quit().await;
    }
}

#[tokio::test]
async fn prefetch_lookup_rechecks_focus_and_budget_before_starting_a_read() {
    for reserve in [false, true] {
        fresh_clock();
        let dir = Dir::new(if reserve {
            "prefetch-lookup-reserve"
        } else {
            "prefetch-lookup-away"
        });
        let cache = Cache::open(&dir.0, &owner()).unwrap();
        seed(&cache, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        state.auto_details.store(true, Ordering::SeqCst);
        let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
        let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
        run.sync_done().await;
        run.until(|u| matches!(u, Update::EventsChanged)).await;
        run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
            .await;
        let (release, gate) = std::sync::mpsc::channel();
        let (started, ready) = oneshot::channel();
        let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
        ready.await.unwrap();
        run.send(Command::Prefetch(by_id([pr_id(1)]))).await;
        tokio::time::sleep(PREFETCH_DWELL + Duration::from_millis(100)).await;
        if reserve {
            *state.budget.lock().unwrap() = Some(crate::provider::Budget {
                remaining: 0,
                limit: 5000,
                reset_ms: clock() + 120_000,
            });
        } else {
            run.send(Command::Focus(false)).await;
        }
        run.send(Command::Doctor(crate::grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        }))
        .await;
        let handled =
            tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
        release.send(()).unwrap();
        reader.await.unwrap().unwrap();
        assert!(
            handled.is_ok(),
            "commands wait for the lookup: {:?}",
            kinds(&run.seen)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(
            state.detail_calls.lock().unwrap().is_empty(),
            "a lookup started a read after its background permission changed"
        );
        *state.budget.lock().unwrap() = None;
        run.send(Command::Focus(true)).await;
        detail_calls_reach(&state, 1, 5 * SEC).await;
        assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1"]);
        run.quit().await;
    }
}

/// The pane can start its own read while a number lookup waits. The
/// queued plan must not start a second read of that same PR.
#[tokio::test]
async fn prefetch_lookup_rechecks_a_competing_preview_read_by_number() {
    fresh_clock();
    let dir = Dir::new("prefetch-lookup-preview-number");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    state.auto_details.store(true, Ordering::SeqCst);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    run.until(|u| matches!(u, Update::EventsChanged)).await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
        .await;
    let (release, gate) = std::sync::mpsc::channel();
    let (started, ready) = oneshot::channel();
    let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
    ready.await.unwrap();
    let (host_release, host_gate) = oneshot::channel();
    *state.by_number_gate.lock().unwrap() = Some(host_gate);
    state
        .by_number
        .lock()
        .unwrap()
        .push_back(Ok(detail_of(5, "SUCCESS")));
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    tokio::time::sleep(PREFETCH_DWELL + Duration::from_millis(100)).await;
    run.send(Command::FetchPreview(numbered(5))).await;
    // The pane's read asks the reader for a stored rate limit first
    // (NEX-371): it waits behind the plan.
    tokio::time::sleep(Duration::from_millis(100)).await;
    release.send(()).unwrap();
    reader.await.unwrap().unwrap();
    by_number_calls_reach(&state, 1, 5 * SEC).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        state.lanes_of("pr_by_number"),
        [crate::provider::Lane::User],
        "a queued plan must recheck the pane's own read"
    );
    host_release.send(()).unwrap();
    let u = run
        .until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(previewed_number(&u), Some((5, Some(5))));
    run.quit().await;
}

/// NEX-400: one unavailable number must not hold the rows behind it.
#[tokio::test(start_paused = true)]
async fn an_unavailable_prefetch_number_does_not_hold_nearby_rows() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("prefetch-unavailable-number", 2).await;
    state.by_number.lock().unwrap().extend([
        Err(Error::NotFound {
            what: "the pull request".into(),
        }),
        Ok(detail_of(5, "SUCCESS")),
    ]);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("org/app", 1),
    ]))
    .await;
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    detail_calls_reach(&state, 1, Duration::from_secs(5)).await;
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1"]);
    run.send(Command::Prefetch(vec![
        by_number("ORG/APP", 5),
        by_number("org/app", 2),
    ]))
    .await;
    detail_calls_reach(&state, 2, Duration::from_secs(5)).await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "repo case does not bypass the retry delay"
    );
    // Still wanted: not read again, also after a minute (NEX-400).
    tokio::time::sleep(Duration::from_secs(65)).await;
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 1, "read again");
    // The view leaves #5, then wants it again: it is read again.
    run.send(Command::Prefetch(vec![by_number("org/app", 2)]))
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    by_number_calls_reach(&state, 2, Duration::from_secs(5)).await;
    run.send(Command::PreviewNumber(numbered(5))).await;
    run.until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_1", "PR_2"]);
    run.quit().await;
}

/// NEX-400 follow-up: a dead PR wanted by number is read once while the
/// view wants it, not once a minute: over ten minutes of syncs the
/// session reads #5 once, then #6. An organization that keeps one PR
/// from the token (SAML SSO, OAuth app restrictions) is a dead PR here
/// too: the token works, and the rows behind it are read.
#[tokio::test(start_paused = true)]
async fn a_dead_pr_wanted_by_number_is_read_once() {
    fresh_clock();
    let denied = || Error::Auth {
        message: "an organization on github.com requires SAML single sign-on for this token".into(),
        remediation: "Run `gh auth refresh`, then authorize the organization in the browser."
            .into(),
    };
    for (name, error) in [
        (
            "missing",
            Error::NotFound {
                what: "Could not resolve to a PullRequest with the number of 5.".into(),
            },
        ),
        ("denied", denied()),
    ] {
        let (mut run, state, _dir) = open_session(&format!("prefetch-dead-{name}")).await;
        state
            .by_number
            .lock()
            .unwrap()
            .extend([Err(error), Ok(detail_of(6, "SUCCESS"))]);
        run.send(Command::Prefetch(vec![
            by_number("org/app", 5),
            by_number("org/app", 6),
        ]))
        .await;
        for _ in 0..20 {
            run.sync_done().await;
        }
        let calls: Vec<u64> = state
            .by_number_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, n)| *n)
            .collect();
        assert_eq!(calls, [5, 6], "{name}");
        run.quit().await;
    }
}

/// NEX-400 (review of #590): a stored PR its organization keeps from the
/// token, read by ID in a batch with a good one. The good PR is stored,
/// the denied one is read once, and the queue never pauses for it.
#[tokio::test(start_paused = true)]
async fn a_denied_pr_wanted_by_id_is_read_once_and_its_batch_goes_on() {
    fresh_clock();
    let (mut run, state, dir) = prefetch_session("prefetch-denied-id", 3).await;
    // PR 1 is current: the wish's first row needs no read, so PRs 2 and 3
    // are read in one batch.
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache
        .record_pr_detail(clock(), detail_of(1, "SUCCESS"))
        .await
        .unwrap();
    state
        .details
        .lock()
        .unwrap()
        .push_back(Err(Error::org_denial(
            "on github.com requires SAML single sign-on for this token",
            "Run `gh auth refresh`, then authorize the organization in the browser.".into(),
        )));
    run.send(Command::Prefetch(by_id([pr_id(1), pr_id(2), pr_id(3)])))
        .await;
    for _ in 0..20 {
        run.sync_done().await;
    }
    assert_eq!(*state.detail_nodes.lock().unwrap(), ["PR_2", "PR_3"]);
    assert!(
        cache
            .get_pr(pr_id(3))
            .await
            .unwrap()
            .unwrap()
            .detail
            .is_some(),
        "the good PR of the batch is stored"
    );
    run.quit().await;
}

/// NEX-400 (review of #590): a host error that may pass (GraphQL
/// "Something went wrong", a stopped query) does not stop the row for
/// the whole view: it is read again after 1 min, then 5 min more. An
/// HTTP 4xx is the PR's own: read once.
#[tokio::test(start_paused = true)]
async fn a_host_error_of_one_pr_is_read_again_after_a_growing_wait() {
    fresh_clock();
    let host = |message: &str| Error::Host {
        host: "github.com".into(),
        message: message.into(),
    };
    let (mut run, state, _dir) = open_session("prefetch-host-error").await;
    let wrong = || host("Something went wrong while executing your query.");
    state.by_number.lock().unwrap().extend([
        Err(wrong()),
        Ok(detail_of(6, "SUCCESS")),
        Err(wrong()),
        Err(wrong()),
        Err(wrong()),
    ]);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("org/app", 6),
    ]))
    .await;
    let start = clock();
    by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
    by_number_calls_reach(&state, 2, Duration::from_secs(5)).await;
    let first = clock();
    by_number_calls_reach(&state, 3, Duration::from_secs(150)).await;
    let second = clock();
    assert!(second - first >= 59_000, "{} ms", second - first);
    by_number_calls_reach(&state, 4, Duration::from_secs(400)).await;
    assert!(clock() - second >= 299_000, "{} ms", clock() - second);
    while clock() - start < 10 * 60_000 {
        run.sync_done().await;
    }
    let calls: Vec<u64> = state
        .by_number_calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, n)| *n)
        .collect();
    assert_eq!(calls, [5, 6, 5, 5], "the third wait is 30 min");
    run.quit().await;

    // HTTP 4xx: the PR's own, read once.
    let (mut run, state, _dir) = open_session("prefetch-host-4xx").await;
    state.by_number.lock().unwrap().extend([
        Err(host("HTTP 422: the PR cannot be read")),
        Ok(detail_of(6, "SUCCESS")),
    ]);
    run.send(Command::Prefetch(vec![
        by_number("org/app", 5),
        by_number("org/app", 6),
    ]))
    .await;
    for _ in 0..20 {
        run.sync_done().await;
    }
    let calls: Vec<u64> = state
        .by_number_calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, n)| *n)
        .collect();
    assert_eq!(calls, [5, 6]);
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn shared_prefetch_failures_still_pause_nearby_reads() {
    fresh_clock();
    for (name, error) in [
        (
            "network",
            Error::Network {
                host: "github.com".into(),
                message: "connection reset".into(),
            },
        ),
        (
            "server",
            Error::Host {
                host: "github.com".into(),
                message: "HTTP 503: unavailable".into(),
            },
        ),
        (
            "auth",
            Error::Auth {
                message: "token refused".into(),
                remediation: "log in".into(),
            },
        ),
        (
            "rate",
            Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 120,
            },
        ),
    ] {
        let (run, state, _dir) = prefetch_session(&format!("prefetch-unavailable-{name}"), 1).await;
        state.by_number.lock().unwrap().push_back(Err(error));
        run.send(Command::Prefetch(vec![
            by_number("org/app", 5),
            by_number("org/app", 1),
        ]))
        .await;
        by_number_calls_reach(&state, 1, Duration::from_secs(5)).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(state.detail_calls.lock().unwrap().is_empty(), "{name}");
        assert_eq!(state.by_number_calls.lock().unwrap().len(), 1, "{name}");
        run.quit().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_unavailable_prefetch_id_does_not_hold_nearby_rows() {
    fresh_clock();
    let (run, state, dir) = prefetch_session("prefetch-unavailable-id", 3).await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let before = cache.get_pr_preview(pr_id(1)).await.unwrap().unwrap();
    state
        .details
        .lock()
        .unwrap()
        .push_back(Err(Error::NotFound {
            what: "the pull request".into(),
        }));
    run.send(Command::Prefetch(by_id([pr_id(1), pr_id(2), pr_id(3)])))
        .await;
    detail_calls_reach(&state, 3, Duration::from_secs(5)).await;
    assert_eq!(
        *state.detail_nodes.lock().unwrap(),
        ["PR_1", "PR_2", "PR_3"]
    );
    assert_eq!(
        cache.get_pr_preview(pr_id(1)).await.unwrap().unwrap(),
        before
    );
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn a_nearby_prefetch_failure_does_not_warn_the_selected_preview() {
    fresh_clock();
    let (mut run, state, _dir) = prefetch_session("preview-nearby-error", 2).await;
    state
        .details
        .lock()
        .unwrap()
        .push_back(Err(Error::NotFound {
            what: "the pull request".into(),
        }));
    run.send(Command::Preview(pr_id(1))).await;
    run.until(|u| matches!(u, Update::Preview { .. })).await;
    run.send(Command::Prefetch(by_id([pr_id(2)]))).await;
    detail_calls_reach(&state, 1, 5 * SEC).await;
    tokio::time::sleep(SEC).await;
    run.drain();
    assert!(
        !run.seen
            .iter()
            .any(|u| matches!(u, Update::PreviewRefresh { .. })),
        "a neighbour is not the selected preview"
    );
    run.quit().await;
}

#[tokio::test]
async fn a_ci_board_cache_read_does_not_hold_commands() {
    view_read_does_not_hold_commands(true).await;
}

#[tokio::test]
async fn a_landing_runs_cache_read_does_not_hold_commands() {
    view_read_does_not_hold_commands(false).await;
}

async fn view_read_does_not_hold_commands(board: bool) {
    fresh_clock();
    let dir = Dir::new(if board {
        "board-pending-reader"
    } else {
        "runs-pending-reader"
    });
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    run.until(|u| matches!(u, Update::EventsChanged)).await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
        .await;
    let (release, gate) = std::sync::mpsc::channel();
    let (started, ready) = oneshot::channel();
    let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
    ready.await.unwrap();
    let before = run.seen.len();
    for oid in ["old", "selected"] {
        run.send(if board {
            Command::CiBoard
        } else {
            Command::LandingRuns {
                repo: "org/app".into(),
                oid: oid.into(),
            }
        })
        .await;
    }
    run.send(Command::Doctor(crate::grammar::DoctorArgs {
        online: false,
        full: false,
        verify: false,
    }))
    .await;
    let handled =
        tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
    release.send(()).unwrap();
    reader.await.unwrap().unwrap();
    assert!(handled.is_ok(), "a cached view read held command dispatch");
    run.until(|u| {
        if board {
            matches!(u, Update::CiBoard(_))
        } else {
            matches!(u, Update::LandingRuns(r) if r.oid == "selected")
        }
    })
    .await;
    assert!(
        !run.seen[before..]
            .iter()
            .any(|u| matches!(u, Update::LandingRuns(r) if r.oid == "old")),
        "an obsolete runs read reached the UI"
    );
    run.quit().await;
}

#[tokio::test]
async fn pending_view_reads_never_deliver_the_old_accounts_result() {
    for board in [true, false] {
        fresh_clock();
        let dir = Dir::new(if board {
            "board-old-account"
        } else {
            "runs-old-account"
        });
        let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
        seed(&alice, vec![pr(1)], 10 * MIN).await;
        let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
        seed(&bob, vec![pr(1)], 10 * MIN).await;
        let state = Arc::new(State::default());
        *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
        let (go, gate) = oneshot::channel::<()>();
        let gate = Arc::new(Mutex::new(Some(gate)));
        let make = Arc::new(Mutex::new(Some(ok(&state, &bob, "bob@github.com"))));
        let connect = move || {
            let (gate, make) = (gate.clone(), make.clone());
            async move {
                let wait = gate.lock().unwrap().take();
                if let Some(wait) = wait {
                    let _ = wait.await;
                }
                let make = make.lock().unwrap().take().unwrap();
                make()
            }
        };
        let mut run = Run::start_with(Some((alice.clone(), "alice@github.com".into())), connect);
        run.until(|u| matches!(u, Update::Reading(r) if r.connecting))
            .await;
        let (release, gate) = std::sync::mpsc::channel();
        let (started, ready) = oneshot::channel();
        let reader = tokio::spawn(async move { alice.hold_reader(started, gate).await });
        ready.await.unwrap();
        let ask = || {
            if board {
                Command::CiBoard
            } else {
                Command::LandingRuns {
                    repo: "org/app".into(),
                    oid: "a".repeat(40),
                }
            }
        };
        run.send(ask()).await;
        run.send(Command::Doctor(crate::grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        }))
        .await;
        let handled =
            tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
        go.send(()).unwrap();
        let switched = tokio::time::timeout(
            SEC,
            run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com")),
        )
        .await;
        release.send(()).unwrap();
        reader.await.unwrap().unwrap();
        assert!(
            handled.is_ok() && switched.is_ok(),
            "the old cache prevented the account switch"
        );
        let is_view = |u: &Update| {
            if board {
                matches!(u, Update::CiBoard(_) | Update::CiBoardFailed(_))
            } else {
                matches!(u, Update::LandingRuns(_) | Update::LandingRunsFailed { .. })
            }
        };
        assert!(
            tokio::time::timeout(SEC, run.until(is_view)).await.is_err(),
            "old account data reached the new account"
        );
        run.send(ask()).await;
        let current = run.until(is_view).await;
        assert!(
            matches!(current, Update::CiBoard(_) | Update::LandingRuns(_)),
            "the new account can read its view"
        );
        run.quit().await;
    }
}

#[tokio::test]
async fn a_pending_ci_board_never_delivers_an_old_scope() {
    fresh_clock();
    let dir = Dir::new("board-old-scope");
    STATE_DIR.with(|s| *s.borrow_mut() = Some(dir.0.clone()));
    let prefs_file = crate::prefs::file(&dir.0, &owner().account);
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    run.until(|u| matches!(u, Update::EventsChanged)).await;
    run.until(|u| matches!(u, Update::Reading(r) if !r.feeds))
        .await;
    let (release, gate) = std::sync::mpsc::channel();
    let (started, ready) = oneshot::channel();
    let reader = tokio::spawn(async move { cache.hold_reader(started, gate).await });
    ready.await.unwrap();
    run.send(Command::CiBoard).await;
    run.send(Command::Doctor(crate::grammar::DoctorArgs {
        online: false,
        full: false,
        verify: false,
    }))
    .await;
    let handled =
        tokio::time::timeout(SEC, run.until(|u| matches!(u, Update::DoctorFailed(_)))).await;
    run.send(Command::Scope(Some(crate::scope::Saved::Typed(
        "repo:other/repo".into(),
    ))))
    .await;
    // Scope has no reply. Its saved choice proves the command changed
    // the scope before we release the old read.
    let changed = tokio::time::timeout(5 * SEC, async {
        loop {
            let path = prefs_file.clone();
            let saved = tokio::task::spawn_blocking(move || crate::prefs::load(&path))
                .await
                .unwrap();
            if saved.scope == Some(crate::scope::Saved::Typed("repo:other/repo".into())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    release.send(()).unwrap();
    reader.await.unwrap().unwrap();
    assert!(handled.is_ok() && changed.is_ok());
    assert!(
        tokio::time::timeout(
            SEC,
            run.until(|u| matches!(u, Update::CiBoard(_) | Update::CiBoardFailed(_)))
        )
        .await
        .is_err(),
        "old scope reached the UI"
    );
    run.send(Command::CiBoard).await;
    run.until(|u| matches!(u, Update::CiBoard(_))).await;
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn an_account_switch_forgets_old_prefetch_wishes() {
    fresh_clock();
    let dir = Dir::new("prefetch-forget-account-wishes");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    seed(&alice, vec![pr(1)], 10 * MIN).await;
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    seed(&bob, vec![pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![pr(1)]);
    state.answers.lock().unwrap().extend([
        found(vec![pr(1)]),
        Err(Error::Auth {
            message: "revoked".into(),
            remediation: "log in".into(),
        }),
        found(vec![pr(1)]),
    ]);
    state.by_number.lock().unwrap().extend([
        Err(Error::NotFound {
            what: "the pull request".into(),
        }),
        Ok(detail_of(5, "SUCCESS")),
    ]);
    let (connect, _) = connects(vec![
        ok(&state, &alice, "alice@github.com"),
        ok(&state, &bob, "bob@github.com"),
    ]);
    let mut run = Run::start(Some((alice.clone(), "alice@github.com".into())), connect);
    run.sync_done().await;
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    by_number_calls_reach(&state, 1, 5 * SEC).await;
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
        .await;
    run.sync_done().await;
    tokio::time::sleep(65 * SEC).await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        1,
        "the old account's wish used the new token"
    );
    assert!(bob.get_pr_preview(pr_id(5)).await.unwrap().is_none());
    run.send(Command::PreviewNumber(numbered(5))).await;
    run.until(|u| matches!(u, Update::PreviewNumber { .. }))
        .await;
    run.send(Command::Prefetch(vec![by_number("org/app", 5)]))
        .await;
    run.until(|u| matches!(u, Update::PreviewNumber { view: Some(_), .. }))
        .await;
    assert_eq!(
        state.by_number_calls.lock().unwrap().len(),
        2,
        "a new wish can read"
    );
    assert!(alice.get_pr_preview(pr_id(5)).await.unwrap().is_none());
    run.quit().await;
}

#[tokio::test(start_paused = true)]
async fn prefetch_rate_limits_are_shared_with_other_cache_handles() {
    for number in [false, true] {
        fresh_clock();
        let (run, state, dir) = prefetch_session(
            if number {
                "prefetch-number-shared-limit"
            } else {
                "prefetch-id-shared-limit"
            },
            1,
        )
        .await;
        let limit = Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 120,
        });
        if number {
            state.by_number.lock().unwrap().push_back(limit);
        } else {
            state.details.lock().unwrap().push_back(limit);
        }
        let observer = Cache::open(&dir.0, &owner()).unwrap();
        run.send(Command::Prefetch(if number {
            vec![by_number("org/app", 5)]
        } else {
            by_id([pr_id(1)])
        }))
        .await;
        if number {
            by_number_calls_reach(&state, 1, 5 * SEC).await;
        } else {
            detail_calls_reach(&state, 1, 5 * SEC).await;
        }
        let end = tokio::time::Instant::now() + SEC;
        loop {
            if let Some(error) = crate::events::rate_limit_held(&observer, clock)
                .await
                .unwrap()
            {
                assert!(matches!(
                    error,
                    Error::RateLimited {
                        retry_after_secs: 100..=120,
                        ..
                    }
                ));
                break;
            }
            assert!(
                tokio::time::Instant::now() < end,
                "prefetch did not store the account rate limit"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        run.quit().await;
    }
}

/// NEX-387: opening a PR reads its base drift after the detail, in the
/// background, and shows the PR again with it. A background refresh of
/// the detail does not read it again; `r` does. A failed read shows as
/// not known, and the background tries again only after `DRIFT_RETRY`.
#[tokio::test(start_paused = true)]
async fn an_open_pr_reads_its_base_drift_after_the_detail() {
    use crate::drift::{Drift, MergeBase};
    fresh_clock();
    let (mut run, state, _dir) = open_session("drift").await;
    let detail = || {
        let mut d = detail_of(1, "SUCCESS");
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        d.pr = p;
        Ok(d)
    };
    let base = MergeBase {
        default_branch: "main".into(),
        tip_oid: "d".repeat(40),
        tip_at_ms: Some(1),
        merge_base_oid: "b".repeat(40),
        merge_base_at_ms: Some(1),
        host_commits: 4,
    };
    for _ in 0..4 {
        state.details.lock().unwrap().push_back(detail());
    }
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Ok(Some(base.clone())));
    run.send(Command::Open(pr_id(1))).await;
    let read = run
        .until(|u| matches!(u, Update::Pr(p) if matches!(p.drift, Some(Drift::Read(_)))))
        .await;
    let Update::Pr(p) = read else { unreachable!() };
    let Some(Drift::Read(m)) = &p.drift else {
        unreachable!()
    };
    // The merge base is older than the window: no PR search follows.
    assert_eq!((m.commits, m.first_parent), (4, false));
    let asked = || state.drift_asked.lock().unwrap().clone();
    assert_eq!(asked(), [("main".to_owned(), "a".repeat(40))]);
    // The detail's own refresh in the background: no new drift read.
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(asked().len(), 1);
    // `r` reads it again; this time it fails.
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 0,
        }));
    run.send(Command::Refresh).await;
    let failed = run
        .until(|u| {
            matches!(u, Update::Pr(p) if matches!(&p.drift, Some(Drift::Read(m)) if m.failed.is_some()))
        })
        .await;
    let Update::Pr(p) = failed else {
        unreachable!()
    };
    let Some(Drift::Read(m)) = &p.drift else {
        unreachable!()
    };
    assert_eq!(
        m.failed.as_ref().map(|f| f.code.as_str()),
        Some("rate_limited")
    );
    assert_eq!(m.commits, 4, "the facts read before stay");
    assert_eq!(asked().len(), 2);
}

/// Review of #580: a rate limit met by the drift read binds the account,
/// as for every other read: the session waits (an open reads no drift
/// while it holds), and the wait is stored, so the sections and other
/// processes wait too.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_on_the_drift_read_holds_the_account() {
    use crate::drift::Drift;
    fresh_clock();
    let (mut run, state, dir) = open_session("drift-limit").await;
    for _ in 0..4 {
        let mut d = detail_of(1, "SUCCESS");
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        d.pr = p;
        state.details.lock().unwrap().push_back(Ok(d));
    }
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    run.send(Command::Open(pr_id(1))).await;
    run.until(|u| {
        matches!(u, Update::Pr(p) if matches!(&p.drift, Some(Drift::NotRead { failed: Some(_) })))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let held = cache
        .schedule_state(Section::review_queue().key)
        .await
        .unwrap()
        .next_allowed_at_ms;
    assert!(held.is_some_and(|t| t >= clock() + 500_000), "{held:?}");
    run.send(Command::Open(pr_id(1))).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(state.drift_asked.lock().unwrap().len(), 1, "held");
}

/// NEX-417: the open PR's drift read waits for a rate limit another
/// process stored, as the diff read ahead does: it asks nothing.
#[tokio::test(start_paused = true)]
async fn the_drift_read_waits_for_a_rate_limit_another_process_stored() {
    fresh_clock();
    let (run, state, dir) = open_session("drift-world-hold").await;
    for _ in 0..4 {
        let mut d = detail_of(1, "SUCCESS");
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        d.pr = p;
        state.details.lock().unwrap().push_back(Ok(d));
    }
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Ok(Some(crate::drift::MergeBase {
            default_branch: "main".into(),
            tip_oid: "d".repeat(40),
            tip_at_ms: Some(1),
            merge_base_oid: "b".repeat(40),
            merge_base_at_ms: Some(1),
            host_commits: 4,
        })));
    let other = Cache::open(&dir.0, &owner()).unwrap();
    other.hold_events(clock() + 600_000).await.unwrap();
    run.send(Command::Open(pr_id(1))).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(state.drift_asked.lock().unwrap().is_empty(), "held");
}

/// NEX-410: only `pr status --sync` reads base drift. `:next`'s sync
/// and a review write read the PR with no compare. `pr status --sync`
/// reads the PR's whole file list when a cut one is stored (the PR
/// view's rule), then the drift once; again within `drift::FRESH_MS` it
/// asks nothing. A rate limit the drift read meets is stored for the
/// account, and the next read asks nothing while it holds.
#[tokio::test(start_paused = true)]
async fn only_pr_status_sync_reads_base_drift() {
    use crate::review::{WriteContext, WriteKind};
    fresh_clock();
    let dir = Dir::new("drift-only-status");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let mine = || {
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        p
    };
    let detail = || {
        let mut d = detail_of(1, "SUCCESS");
        d.pr = mine();
        Ok(d)
    };
    let asked = || state.drift_asked.lock().unwrap().len();
    // `:next`'s sync with details: one PR to read.
    for prs in [vec![], vec![], vec![mine()]] {
        state.answers.lock().unwrap().push_back(found(prs));
    }
    state.by_number.lock().unwrap().push_back(detail());
    crate::next::sync(&Fake(state.clone()), &cache, &[], clock, true)
        .await
        .unwrap();
    assert_eq!(state.by_number_calls.lock().unwrap().len(), 1);
    assert_eq!(asked(), 0, ":next's sync reads no drift");
    // A review write's dry run reads the PR, and no drift.
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    state.contexts.lock().unwrap().push_back(Ok(WriteContext {
        head_oid: "a".repeat(40),
        ..WriteContext::default()
    }));
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let comment = crate::writes::Request {
        kind: WriteKind::Comment,
        thread: None,
        login: None,
        body: Some("Looks good.".into()),
    };
    crate::writes::run(&Fake(state.clone()), &cache, &target, &comment, None, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 0, "a write reads no drift");
    // A cut file list is stored: `pr status --sync` reads the whole one.
    let file = |p: &str| crate::files::ChangedFile {
        path: p.into(),
        additions: 1,
        deletions: 1,
        change: None,
    };
    let list = |n: usize, total: u64| crate::files::FileList {
        head_oid: "a".repeat(40),
        base_ref: "main".into(),
        files: (0..n).map(|i| file(&format!("f{i}.rs"))).collect(),
        total,
        fetched_at_ms: clock(),
    };
    cache
        .record_pr_files(vec![("PR_1".into(), list(100, 150))])
        .await
        .unwrap();
    state
        .viewed
        .lock()
        .unwrap()
        .push_back(Ok(crate::diff::ViewedFiles {
            head_oid: "a".repeat(40),
            files: Vec::new(),
            complete: true,
            fetched_at_ms: clock(),
        }));
    state
        .viewed_lists
        .lock()
        .unwrap()
        .push_back(Some(list(150, 150)));
    let base = crate::drift::MergeBase {
        default_branch: "main".into(),
        tip_oid: "d".repeat(40),
        tip_at_ms: Some(1),
        merge_base_oid: "b".repeat(40),
        merge_base_at_ms: Some(1),
        host_commits: 4,
    };
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Ok(Some(base.clone())));
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 1);
    assert_eq!(
        state.viewed_calls.load(Ordering::SeqCst),
        1,
        "the whole list"
    );
    let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
    assert_eq!(pr.files.as_ref().map(|f| f.files.len()), Some(150));
    // Fresh: no second read.
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 1, "fresh");
    // Later, a rate limit: stored, and the next read asks nothing.
    tokio::time::sleep(Duration::from_millis(crate::drift::FRESH_MS as u64 + 1_000)).await;
    state
        .drift_bases
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 2);
    assert!(
        cache
            .world_hold()
            .await
            .unwrap()
            .is_some_and(|t| t > clock() + 500_000),
        "the limit is stored"
    );
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    let _ = crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock).await;
    assert_eq!(asked(), 2, "held");
}

/// Review of #582: `pr status --sync` and its limits.
/// - A rate limit on the PR's file list stores the hold and asks
///   nothing more: no compare.
/// - Under a stored hold, the record says the read was held back
///   (`rate_limited`), not "not read".
/// - A fresh read whose merged-PR read failed is read again at once:
///   the 10 minutes hold only a whole read.
#[tokio::test(start_paused = true)]
async fn pr_status_sync_stops_at_a_limit_and_retries_a_partial_read() {
    fresh_clock();
    let dir = Dir::new("drift-limits");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let detail = || {
        let mut d = detail_of(1, "SUCCESS");
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        d.pr = p;
        Ok(d)
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let asked = || state.drift_asked.lock().unwrap().len();
    let status = || {
        let cache = cache.clone();
        async move {
            let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
            crate::agent::pr_status(&pr, clock(), &Default::default())
        }
    };
    // A stored hold: nothing is asked, and the record says why.
    cache.hold_events(clock() + 600_000).await.unwrap();
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    let _ = crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock).await;
    assert_eq!(state.viewed_calls.load(Ordering::SeqCst), 0);
    assert_eq!(asked(), 0);
    assert_eq!(status().await["drift_error"], "rate_limited");
    tokio::time::sleep(Duration::from_secs(700)).await;
    // The whole file list meets a rate limit: held, and no compare.
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    state
        .viewed
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 0, "no compare after the limit");
    assert!(
        cache
            .world_hold()
            .await
            .unwrap()
            .is_some_and(|t| t > clock())
    );
    // Held: the record says why it was not read.
    assert_eq!(status().await["drift_error"], "rate_limited");
    // The hold ends. The compare is good, the merged PRs' read fails.
    tokio::time::sleep(Duration::from_secs(700)).await;
    let base = crate::drift::MergeBase {
        default_branch: "main".into(),
        tip_oid: "d".repeat(40),
        tip_at_ms: Some(clock() - 1_000),
        merge_base_oid: "b".repeat(40),
        merge_base_at_ms: Some(clock() - 60_000),
        host_commits: 4,
    };
    state
        .drift_bases
        .lock()
        .unwrap()
        .extend([Ok(Some(base.clone())), Ok(Some(base))]);
    state
        .viewed
        .lock()
        .unwrap()
        .push_back(Ok(crate::diff::ViewedFiles {
            head_oid: "a".repeat(40),
            files: Vec::new(),
            complete: true,
            fetched_at_ms: clock(),
        }));
    state.viewed_lists.lock().unwrap().push_back(None);
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 1);
    let d = status().await["drift"].clone();
    assert!(d["prs_error"].is_string(), "{d}");
    // Within the 10 minutes, the partial read is read again.
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 2, "a partial read is read again");
}

/// NEX-417: a whole drift read the TUI stored while the PR's own files
/// were not read is fresh, but `pr status --sync` still reads the file
/// list (the PR view's rule): else it says `prs_touching: null` for up
/// to `drift::FRESH_MS`. It asks for no second compare: which PRs touch
/// the files is worked out when the cache is read (review of #595).
#[tokio::test(start_paused = true)]
async fn pr_status_sync_reads_the_own_files_under_a_fresh_drift_read() {
    fresh_clock();
    let dir = Dir::new("drift-fresh-no-files");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let state = Arc::new(State::default());
    let detail = || {
        let mut d = detail_of(1, "SUCCESS");
        let mut p = waiting_pr(1);
        p.details.as_mut().unwrap().base_ref = Some("main".into());
        d.pr = p;
        Ok(d)
    };
    let target = crate::grammar::PrTarget::parse("org/app#1").unwrap();
    let asked = || state.drift_asked.lock().unwrap().len();
    let base = crate::drift::MergeBase {
        default_branch: "main".into(),
        tip_oid: "d".repeat(40),
        tip_at_ms: Some(1),
        merge_base_oid: "b".repeat(40),
        merge_base_at_ms: Some(1),
        // No commit since the merge base: a whole read with no PR.
        host_commits: 0,
    };
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    // The TUI's read: the drift alone, no file list.
    state.drift_bases.lock().unwrap().push_back(Ok(Some(base)));
    let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
    let drift_target = crate::drift::Target::of(&pr.summary).unwrap();
    crate::drift::read(&Fake(state.clone()), &cache, &drift_target, clock)
        .await
        .unwrap();
    assert_eq!(asked(), 1);
    let status = || {
        let cache = cache.clone();
        async move {
            let pr = cache.get_pr(pr_id(1)).await.unwrap().unwrap();
            crate::agent::pr_status(&pr, clock(), &Default::default())
        }
    };
    assert!(status().await["drift"]["prs_touching"].is_null());
    // `pr status --sync` within `drift::FRESH_MS`.
    state
        .viewed
        .lock()
        .unwrap()
        .push_back(Ok(crate::diff::ViewedFiles {
            head_oid: "a".repeat(40),
            files: Vec::new(),
            complete: true,
            fetched_at_ms: clock(),
        }));
    state
        .viewed_lists
        .lock()
        .unwrap()
        .push_back(Some(crate::files::FileList {
            head_oid: "a".repeat(40),
            base_ref: "main".into(),
            files: vec![crate::files::ChangedFile {
                path: "src/lib.rs".into(),
                additions: 1,
                deletions: 1,
                change: None,
            }],
            total: 1,
            fetched_at_ms: clock(),
        }));
    state
        .by_number
        .lock()
        .unwrap()
        .extend((0..4).map(|_| detail()));
    crate::agent::fetch_pr_status(&Fake(state.clone()), &cache, &target, clock)
        .await
        .unwrap();
    assert_eq!(state.viewed_calls.load(Ordering::SeqCst), 1, "the files");
    assert_eq!(asked(), 1, "no second compare");
    assert_eq!(status().await["drift"]["prs_touching"], 0);
}

/// A whole issue search that found `issues` (NEX-422).
fn issues_found(issues: Vec<crate::issues::IssueRecord>) -> crate::issues::IssueSearch {
    crate::issues::IssueSearch {
        total: issues.len() as u64,
        issues,
        complete: true,
        hidden: None,
        read_all: true,
    }
}

/// An open issue of `org/app`, its closing PRs read: none.
fn issue(number: u64) -> crate::issues::IssueRecord {
    crate::issues::IssueRecord {
        repo: RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "org/app".into(),
            is_private: false,
        },
        number,
        node_id: format!("I_{number}"),
        title: format!("issue {number}"),
        body: None,
        state: ngt_proto::IssueState::Open,
        state_reason: None,
        state_reason_known: true,
        issue_type: Some(None),
        fields: Some(crate::issues::IssueFields::default()),
        author_login: Some("me".into()),
        author_kind: ngt_proto::AuthorKind::User,
        author_association: "OWNER".into(),
        labels: Vec::new(),
        labels_total: 0,
        assignees: Vec::new(),
        assignees_total: 0,
        comments_total: Some(0),
        thumbs_up: Some(0),
        sub_issues: None,
        dependencies: None,
        parent: Some(None),
        duplicate_of: Some(None),
        created_at_ms: 1_000,
        updated_at_ms: 2_000 + number as i64,
        host_updated_at: "2026-11-16T00:00:00Z".into(),
        closed_at_ms: None,
        fixes: Some(crate::issues::Fixes {
            total: 0,
            prs: Vec::new(),
        }),
        closer: None,
    }
}

/// NEX-423: the issue view sends its issue as stored and the last
/// visit, then reads the detail and the links from the host in the
/// user's lane and sends it again; it reads again each focused poll
/// while on screen, never after it left. A failed read keeps the stored
/// page and says why.
#[tokio::test(start_paused = true)]
async fn the_issue_view_reads_its_issue_and_keeps_it_on_a_failure() {
    use crate::issues::{IssueComment, IssueDetailRecord, IssueRelated, Related, SubIssues};
    fresh_clock();
    let (mut run, state, dir) = open_session("issue-view").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let mut row = issue(5);
    row.sub_issues = Some(SubIssues {
        total: 1,
        completed: 0,
    });
    cache
        .record_issue_tab(crate::issues::TabFetch {
            tab_key: "t".into(),
            started_ms: clock(),
            finished_ms: clock(),
            search: issues_found(vec![row.clone()]),
        })
        .await
        .unwrap();
    let id = row.id(&ngt_proto::Host::github_com());
    let detail = IssueDetailRecord {
        issue: row.clone(),
        comments: vec![IssueComment {
            node_id: "C_1".into(),
            author_login: Some("lena".into()),
            author_kind: ngt_proto::AuthorKind::User,
            author_association: "MEMBER".into(),
            body: "seen it".into(),
            created_at_ms: 1_500,
            updated_at_ms: 1_500,
            is_minimized: false,
            minimized_reason: None,
        }],
        comments_total: 1,
        older: false,
        timeline: crate::issues::Timeline::default(),
        transferred_from: Vec::new(),
    };
    state
        .issue_details
        .lock()
        .unwrap()
        .push_back(Ok(detail.clone()));
    state
        .issue_related
        .lock()
        .unwrap()
        .push_back(Ok(IssueRelated {
            sub_issues: Related {
                total: 1,
                issues: vec![issue(6)],
            },
            blocked_by: None,
            parent: None,
        }));
    let page = |u: &Update| match u {
        Update::IssuePage { page: Some(p), .. } => Some(p.clone()),
        _ => None,
    };
    let target = crate::grammar::IssueTarget::Id(id.clone());
    run.send(Command::OpenIssue {
        target: target.clone(),
        refresh: false,
    })
    .await;
    let first = run.until(|u| page(u).is_some()).await;
    assert!(page(&first).unwrap().detail.is_none(), "as stored first");
    let Update::IssueOpened { opened, left, .. } =
        run.until(|u| matches!(u, Update::IssueOpened { .. })).await
    else {
        unreachable!()
    };
    assert_eq!((opened, left), (None, 0), "a first visit");
    run.until(|u| matches!(u, Update::IssueRead { reading: true, .. }))
        .await;
    let reading_at = run.seen.len();
    let read = run
        .until(|u| page(u).is_some_and(|p| p.detail.is_some()))
        .await;
    let read = page(&read).unwrap();
    assert_eq!(read.detail.as_ref().unwrap().comments.len(), 1);
    assert_eq!(
        read.related.as_ref().map(|r| r.sub_issues.issues.len()),
        Some(1)
    );
    let Update::IssueRead { failed, .. } = run
        .until(|u| matches!(u, Update::IssueRead { reading: false, .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(failed, None);
    assert_eq!(
        state.lanes_of("issue_detail"),
        [crate::provider::Lane::User],
        "the user waits for it"
    );
    // Review of #611: the queue again after the read stored the issue,
    // so a decision staged now keeps its newest update.
    assert!(
        run.seen[reading_at..]
            .iter()
            .any(|u| matches!(u, Update::TriageQueue(_))),
        "the queue after the read"
    );

    // `r` while the host fails: the stored page stays, with why.
    state
        .issue_details
        .lock()
        .unwrap()
        .push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
    run.send(Command::OpenIssue {
        target: target.clone(),
        refresh: true,
    })
    .await;
    let Update::IssueRead { failed, .. } = run
        .until(|u| matches!(u, Update::IssueRead { reading: false, .. }))
        .await
    else {
        unreachable!()
    };
    assert!(failed.is_some_and(|f| f.contains("timed out")));
    let kept = run.seen.iter().rev().find_map(page).unwrap();
    assert_eq!(kept.detail, read.detail, "the stored detail stays");

    // The poll reads it again while it is on screen, in the background.
    // Its links fail: the stored detail is new, the view says which part
    // failed.
    state
        .issue_details
        .lock()
        .unwrap()
        .push_back(Ok(detail.clone()));
    tokio::time::advance(Duration::from_secs(40)).await;
    let Update::IssueRead { failed, .. } = run
        .until(|u| {
            matches!(
                u,
                Update::IssueRead {
                    reading: false,
                    failed: Some(_),
                    ..
                }
            )
        })
        .await
    else {
        unreachable!()
    };
    assert!(failed.is_some_and(|f| f.starts_with("sub-issues and blockers not read")));
    assert_eq!(state.lanes_of("issue_detail").len(), 3);
    assert_eq!(
        state.lanes_of("issue_detail")[2],
        crate::provider::Lane::Background
    );

    // Left: no read after it. The view saves its visit, then leaves.
    run.send(Command::LeftIssue {
        id: id.clone(),
        data_ms: 1,
    })
    .await;
    run.send(Command::IssueLeft {
        target: target.clone(),
    })
    .await;
    // The session takes both before the clock moves, as in the app.
    run.send(Command::IssuePreview(id.clone())).await;
    run.until(|u| matches!(u, Update::IssuePreview { .. }))
        .await;
    let left_at = run.seen.len();
    tokio::time::advance(Duration::from_secs(120)).await;
    // Two round trips: a read due now would have started, and said so.
    for _ in 0..2 {
        run.send(Command::IssuePreview(id.clone())).await;
        run.until(|u| matches!(u, Update::IssuePreview { .. }))
            .await;
    }
    assert!(
        !run.seen[left_at..]
            .iter()
            .any(|u| matches!(u, Update::IssueRead { reading: true, .. })),
        "no read starts after it left"
    );
    assert_eq!(
        state.lanes_of("issue_detail").len(),
        3,
        "none after it left"
    );

    // A ref the cache does not hold: as not stored, then read by number.
    let mut nine = detail.clone();
    nine.issue = issue(9);
    state.issue_details.lock().unwrap().push_back(Ok(nine));
    let by_ref = crate::grammar::IssueTarget::Ref {
        host: None,
        full_name: "org/app".into(),
        number: 9,
    };
    run.send(Command::OpenIssue {
        target: by_ref.clone(),
        refresh: false,
    })
    .await;
    let first = run
        .until(|u| matches!(u, Update::IssuePage { target, .. } if *target == by_ref))
        .await;
    assert!(matches!(first, Update::IssuePage { page: None, .. }));
    let stored = run
        .until(|u| matches!(u, Update::IssuePage { target, page: Some(_) } if *target == by_ref))
        .await;
    let Update::IssuePage { page: Some(p), .. } = stored else {
        unreachable!()
    };
    assert_eq!(p.issue.record.number, 9);
    run.until(|u| matches!(u, Update::IssueOpened { target, .. } if *target == by_ref))
        .await;
    assert_eq!(state.lanes_of("issue_by_number").len(), 1);

    // Review of #611: a ref the cache never held, whose read failed, so
    // the view drew no detail and saved no visit. Its leave alone stops
    // the poll.
    state
        .issue_details
        .lock()
        .unwrap()
        .push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
    let gone = crate::grammar::IssueTarget::Ref {
        host: None,
        full_name: "org/app".into(),
        number: 12,
    };
    run.send(Command::OpenIssue {
        target: gone.clone(),
        refresh: false,
    })
    .await;
    run.until(
        |u| matches!(u, Update::IssueRead { target, reading: false, failed: Some(_) } if *target == gone),
    )
    .await;
    assert_eq!(state.lanes_of("issue_by_number").len(), 2);
    run.send(Command::IssueLeft {
        target: gone.clone(),
    })
    .await;
    run.send(Command::IssuePreview(id.clone())).await;
    run.until(|u| matches!(u, Update::IssuePreview { .. }))
        .await;
    let left_at = run.seen.len();
    tokio::time::advance(Duration::from_secs(120)).await;
    for _ in 0..2 {
        run.send(Command::IssuePreview(id.clone())).await;
        run.until(|u| matches!(u, Update::IssuePreview { .. }))
            .await;
    }
    assert!(
        !run.seen[left_at..]
            .iter()
            .any(|u| matches!(u, Update::IssueRead { reading: true, .. })),
        "no read of the ref starts after it left"
    );
    assert_eq!(state.lanes_of("issue_by_number").len(), 2);
}

/// Review of #611: with other decisions staged from the Triage tab, a
/// decision in the issue view prepares its issue alone: one read of the
/// host, a batch of one; the others stay staged, never read. `w` in the
/// tab still reads every staged issue.
#[tokio::test(start_paused = true)]
async fn the_issue_views_prepare_reads_its_issue_alone() {
    fresh_clock();
    let (mut run, state, dir) = open_session("issue-view-prepare").await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let rows: Vec<_> = [5, 6, 7].into_iter().map(issue).collect();
    cache
        .record_issue_tab(crate::issues::TabFetch {
            tab_key: "t".into(),
            started_ms: clock(),
            finished_ms: clock(),
            search: issues_found(rows.clone()),
        })
        .await
        .unwrap();
    let ids: Vec<_> = rows
        .iter()
        .map(|r| r.id(&ngt_proto::Host::github_com()))
        .collect();
    for (id, r) in ids.iter().zip(&rows) {
        cache
            .stage_triage(
                id.clone(),
                r.host_updated_at.clone(),
                vec![crate::triage::Write::Lock],
                1,
            )
            .await
            .unwrap();
    }
    run.send(Command::TriagePrepare {
        only: Some(ids[1].clone()),
    })
    .await;
    let Update::TriagePrepared(batch) = run
        .until(|u| matches!(u, Update::TriagePrepared(_) | Update::TriageRefused(_)))
        .await
    else {
        panic!("refused")
    };
    let prepared: Vec<_> = batch.issues.iter().map(|i| i.id.clone()).collect();
    assert_eq!(prepared, [ids[1].clone()]);
    assert_eq!(state.lanes_of("issue_write_context").len(), 1, "one read");
    let staged: Vec<_> = cache
        .triage_staged()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.issue)
        .collect();
    assert_eq!(staged, ids, "every decision stays staged");
    // The tab's `w`: every staged issue.
    run.send(Command::TriagePrepare { only: None }).await;
    let Update::TriagePrepared(batch) = run
        .until(|u| matches!(u, Update::TriagePrepared(b) if b.issues.len() != 1))
        .await
    else {
        unreachable!()
    };
    assert_eq!(batch.issues.len(), 3);
    assert_eq!(state.lanes_of("issue_write_context").len(), 4);
}

/// The issue numbers of an `IssueTab` update for `key`, and its sync.
fn issue_tab(u: &Update, key: &str) -> Option<(Vec<u64>, Option<crate::cache::SyncStatus>)> {
    match u {
        Update::IssueTab { key: k, view } if k == key => Some((
            view.issues.iter().map(|i| i.record.number).collect(),
            view.sync.clone(),
        )),
        _ => None,
    }
}

/// NEX-422: the tab the user waits for shows page by page: a first page
/// of 10, each page stored and sent while the tab is on screen, the count
/// unknown until the whole read is stored. A page of a tab the view no
/// longer shows sends nothing. Background reads are stored once. A walk
/// that fails keeps the pages it stored, as no sync.
#[tokio::test(start_paused = true)]
async fn an_issue_tab_shows_page_by_page() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("issue-pages").await;
    let tabs = crate::issues::Tab::defaults();
    let (assigned, reported) = (tabs[0].key.clone(), tabs[1].key.clone());
    *state.page_gap.lock().unwrap() = Duration::from_secs(2);
    let forty: Vec<_> = (1..=40).map(issue).collect();
    state
        .issue_answers
        .lock()
        .unwrap()
        .extend([Ok(issues_found(forty.clone()))]);
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    let rows = |u: &Update, key: &str| issue_tab(u, key).map(|(n, s)| (n.len(), s));
    let first = run
        .until(|u| rows(u, &assigned).is_some_and(|(n, _)| n > 0))
        .await;
    let (n, sync) = rows(&first, &assigned).unwrap();
    assert_eq!(n, 10, "the first page");
    assert_eq!(sync.and_then(|s| s.last_synced_at_ms), None);
    let second = run
        .until(|u| rows(u, &assigned).is_some_and(|(n, _)| n > 10))
        .await;
    assert_eq!(rows(&second, &assigned).unwrap().0, 35);
    let synced = run
        .until(|u| {
            rows(u, &assigned)
                .is_some_and(|(_, s)| s.is_some_and(|s| s.last_synced_at_ms.is_some()))
        })
        .await;
    assert_eq!(rows(&synced, &assigned).unwrap().0, 40);
    // The other tabs, read in the background, are stored once.
    run.until(|u| {
        matches!(u, Update::IssueTabSizes(s)
            if s.iter().filter(|z| z.key != crate::triage::TAB_KEY)
                .all(|z| z.sync.as_ref().is_some_and(|s| s.last_synced_at_ms.is_some())))
    })
    .await;
    assert_eq!(
        state.issue_first_pages.lock().unwrap().clone(),
        [Some(10), None, None]
    );

    // `r` on tab 1; after its first page the view shows tab 0: tab 1's
    // later pages send nothing.
    state
        .issue_answers
        .lock()
        .unwrap()
        .extend([Ok(issues_found(forty.clone()))]);
    run.send(Command::IssueTab { tab: 1, sync: true }).await;
    run.until(|u| rows(u, &reported).is_some_and(|(n, _)| n == 10))
        .await;
    let from = run.seen.len();
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| matches!(u, Update::IssueSyncing(None))).await;
    assert!(
        run.seen[from..]
            .iter()
            .all(|u| issue_tab(u, &reported).is_none()),
        "a page of a tab off screen sends nothing"
    );

    // A walk that fails after its first page keeps it, as no sync.
    run.send(Command::IssueTab {
        tab: 2,
        sync: false,
    })
    .await;
    let mentioned = tabs[2].key.clone();
    run.until(|u| issue_tab(u, &mentioned).is_some()).await;
    *state.issue_pages_before_error.lock().unwrap() = (41..=50).map(issue).collect();
    state
        .issue_answers
        .lock()
        .unwrap()
        .push_back(Err(Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        }));
    run.send(Command::IssueTab { tab: 2, sync: true }).await;
    let failed = run
        .until(|u| {
            issue_tab(u, &mentioned).is_some_and(|(_, s)| s.is_some_and(|s| s.last_error.is_some()))
        })
        .await;
    let (numbers, sync) = issue_tab(&failed, &mentioned).unwrap();
    assert_eq!(numbers.len(), 10, "the stored page stays");
    let sync = sync.unwrap();
    assert!(
        sync.last_synced_at_ms.is_some(),
        "the last good read's time"
    );
    run.quit().await;
}

/// Second review of NEX-422: the account changes while the old account's
/// tab walks. None of its later pages reach the new account's screen (the
/// default tabs have the same keys in both accounts), and the new
/// account's tab syncs at once: the old walk stops.
#[tokio::test(start_paused = true)]
async fn an_account_switch_stops_the_old_walk_and_hides_its_pages() {
    fresh_clock();
    let dir = Dir::new("issue-switch");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    let state = Arc::new(State::default());
    // Alice's sync, then a refused token: the session reads the token
    // again and gets bob's.
    let revoked = Err(Error::Auth {
        message: "the token was revoked".into(),
        remediation: "Run `gh auth login` again.".into(),
    });
    state
        .answers
        .lock()
        .unwrap()
        .extend([found(vec![pr(1)]), revoked, found(vec![pr(1)])]);
    // Alice's tab: pages of 10, 25 and 25, 20 s apart. Bob's: 3 issues.
    *state.page_gap.lock().unwrap() = Duration::from_secs(20);
    state.issue_answers.lock().unwrap().extend([
        Ok(issues_found((1..=60).map(issue).collect())),
        Ok(issues_found((101..=103).map(issue).collect())),
    ]);
    let (connect, _) = connects(vec![
        ok(&state, &alice, "alice@github.com"),
        ok(&state, &bob, "bob@github.com"),
    ]);
    let mut run = Run::start(Some((alice.clone(), "alice@github.com".into())), connect);
    run.sync_done().await;
    let assigned = crate::issues::Tab::defaults()[0].key.clone();
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| issue_tab(u, &assigned).is_some_and(|(n, _)| n.len() == 10))
        .await;
    let first_page = clock();
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
        .await;
    let from = run.seen.len();
    let synced = run
        .until(|u| {
            issue_tab(u, &assigned)
                .is_some_and(|(_, s)| s.is_some_and(|s| s.last_synced_at_ms.is_some()))
        })
        .await;
    let waited = clock() - first_page;
    // Alice's walk would have ended by now.
    tokio::time::sleep(Duration::from_secs(60)).await;
    run.drain();
    let alices: Vec<_> = run.seen[from..]
        .iter()
        .filter_map(|u| issue_tab(u, &assigned))
        .filter(|(n, _)| n.iter().any(|n| *n <= 60))
        .collect();
    assert!(
        alices.is_empty(),
        "alice's rows on bob's screen: {alices:?}"
    );
    assert_eq!(issue_tab(&synced, &assigned).unwrap().0, [103, 102, 101]);
    assert!(
        waited < 40_000,
        "bob's tab waited {waited} ms for alice's walk"
    );
    run.quit().await;
}

/// NEX-422 follow-up (L-A): an account change drops the old account's
/// walk and gives back its claim on the tab's slot, as quitting gives
/// back a section's (NEX-96). Back on that account before the claim
/// would end (27 s), the tab on screen syncs at once: it does not meet
/// its own dropped walk's claim and wait for the next poll.
#[tokio::test(start_paused = true)]
async fn back_on_an_account_its_dropped_walk_holds_no_claim() {
    fresh_clock();
    let dir = Dir::new("issue-switch-back");
    let alice = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    let bob = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    let state = Arc::new(State::default());
    let revoked = || {
        Err(Error::Auth {
            message: "the token was revoked".into(),
            remediation: "Run `gh auth login` again.".into(),
        })
    };
    // Alice's `r` and bob's next sync meet a refused token: the session
    // reads the token again and gets the next account's.
    state.answers.lock().unwrap().extend([
        found(vec![pr(1)]),
        revoked(),
        revoked(),
        found(vec![pr(1)]),
    ]);
    // Alice's first walk: pages 20 s apart. Then bob's tab; later reads
    // find nothing.
    *state.page_gap.lock().unwrap() = Duration::from_secs(20);
    state.issue_answers.lock().unwrap().extend([
        Ok(issues_found((1..=60).map(issue).collect())),
        Ok(issues_found((101..=103).map(issue).collect())),
    ]);
    let (connect, _) = connects(vec![
        ok(&state, &alice, "alice@github.com"),
        ok(&state, &bob, "bob@github.com"),
        ok(&state, &alice, "alice@github.com"),
    ]);
    let mut run = Run::start(Some((alice.clone(), "alice@github.com".into())), connect);
    run.sync_done().await;
    let assigned = crate::issues::Tab::defaults()[0].key.clone();
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| issue_tab(u, &assigned).is_some_and(|(n, _)| n.len() == 10))
        .await;
    let walked = clock();
    run.send(Command::Refresh).await;
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "bob@github.com"))
        .await;
    run.until(|u| issue_tab(u, &assigned).is_some_and(|(n, _)| n == [103, 102, 101]))
        .await;
    // Bob's scheduled sync is refused too. An `r` at that very moment
    // counts as that sync, so wait for its end first.
    run.until(|u| matches!(u, Update::Blocked { .. })).await;
    // `r` syncs at most once per 5 s.
    tokio::time::sleep(schedule::MANUAL_GAP).await;
    run.send(Command::Refresh).await;
    run.until(|u| matches!(u, Update::Account { label, .. } if label == "alice@github.com"))
        .await;
    let back = clock();
    assert!(back - walked < 20_000, "alice's claim would have run out");
    // Her claim would hold the tab until 27 s after the walk started.
    let synced = tokio::time::timeout(
        Duration::from_secs(5),
        run.until(|u| {
            issue_tab(u, &assigned).is_some_and(|(_, s)| {
                s.is_some_and(|s| s.last_synced_at_ms.is_some_and(|at| at >= back))
            })
        }),
    )
    .await;
    assert!(
        synced.is_ok(),
        "alice's tab waited for her dropped walk's claim"
    );
    run.quit().await;
}

/// NEX-422 follow-up (L-A): quitting while a tab walks gives back the
/// walk's claim, as a section's (NEX-96); only that claim: one another
/// process (or `r`) took since stays.
#[tokio::test(start_paused = true)]
async fn quitting_mid_walk_gives_back_only_the_walks_claim() {
    fresh_clock();
    let (mut run, state, dir) = open_session("issue-quit-walk").await;
    let tab = crate::issues::Tab::defaults()[0].clone();
    *state.page_gap.lock().unwrap() = Duration::from_secs(20);
    state
        .issue_answers
        .lock()
        .unwrap()
        .push_back(Ok(issues_found((1..=60).map(issue).collect())));
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| issue_tab(u, &tab.key).is_some_and(|(n, _)| n.len() == 10))
        .await;
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    // A claim without `r` takes only a free slot.
    let free = |until: i64| {
        let (cache, scope) = (cache.clone(), tab.scope());
        async move {
            cache
                .claim_scope(scope, clock(), until, false)
                .await
                .unwrap()
        }
    };
    assert!(!free(clock() + 1_000).await, "the walk holds the tab");
    run.quit().await;
    let now = clock();
    assert!(free(now + 50_000).await, "the walk's claim is given back");
    // Another claim stays.
    cache
        .release_scope(tab.scope(), now + 49_000)
        .await
        .unwrap();
    assert!(!free(now + 60_000).await, "another claim was given back");
}

/// Second review of NEX-422: `r` syncs the tab also when the cache cannot
/// say when the tab last synced. A stored state the read refuses (an
/// error code with no message) fails both of the tab's reads.
#[tokio::test(start_paused = true)]
async fn r_syncs_a_tab_whose_state_cannot_be_read() {
    fresh_clock();
    let (mut run, state, dir) = open_session("issue-r-unread").await;
    let tab = crate::issues::Tab::defaults()[0].clone();
    let path = Cache::open(&dir.0, &owner()).unwrap().path().to_owned();
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "INSERT INTO sync_state (scope, last_attempt_at_ms, last_error_code)
             VALUES (?1, 1, 'network')",
            [tab.scope()],
        )
        .unwrap();
    run.send(Command::IssueTab { tab: 0, sync: true }).await;
    run.until(|u| matches!(u, Update::IssueTabFailed { key, .. } if *key == tab.key))
        .await;
    run.until(|u| matches!(u, Update::IssueSyncing(Some(key)) if *key == tab.key))
        .await;
    assert!(
        state.issue_queries.lock().unwrap().is_empty(),
        "the sync's own read of the state fails before the host"
    );
    run.quit().await;
}

/// Second review of NEX-422: a background walk of a tab the user then
/// looks at stores and shows its later pages as they come, not only at
/// its end.
#[tokio::test(start_paused = true)]
async fn a_background_walk_the_user_watches_shows_its_pages() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("issue-watched-walk").await;
    let tabs = crate::issues::Tab::defaults();
    let reported = tabs[1].key.clone();
    *state.page_gap.lock().unwrap() = Duration::from_secs(20);
    // Tab 0 on screen; tabs 1 and 2 sync after it, in the background:
    // tab 1 in pages of 25, 20 s apart.
    state.issue_answers.lock().unwrap().extend([
        Ok(issues_found(Vec::new())),
        Ok(issues_found((1..=60).map(issue).collect())),
    ]);
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| matches!(u, Update::IssueSyncing(Some(key)) if *key == reported))
        .await;
    run.send(Command::IssueTab {
        tab: 1,
        sync: false,
    })
    .await;
    let shown = run
        .until(|u| issue_tab(u, &reported).is_some_and(|(n, _)| !n.is_empty()))
        .await;
    let (numbers, sync) = issue_tab(&shown, &reported).unwrap();
    assert!(numbers.len() < 60, "a page: {}", numbers.len());
    assert_eq!(sync.and_then(|s| s.last_synced_at_ms), None);
    run.until(|u| {
        issue_tab(u, &reported)
            .is_some_and(|(n, s)| n.len() == 60 && s.is_some_and(|s| s.last_synced_at_ms.is_some()))
    })
    .await;
    run.quit().await;
}

/// Review of NEX-422: the tab on screen is the user's own read, so the
/// GraphQL budget's reserve does not hold it (the other tabs wait); and
/// its poll comes a poll after its last good read, not a poll after the
/// view last showed it: switching tabs never moves the poll on.
#[tokio::test(start_paused = true)]
async fn the_tab_on_screen_skips_the_budget_and_keeps_its_poll() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("issue-tab-budget").await;
    *state.budget.lock().unwrap() = Some(crate::provider::Budget {
        remaining: 10,
        limit: 5_000,
        reset_ms: clock() + 30 * 60_000,
    });
    let tabs = crate::issues::Tab::defaults();
    let assigned = tabs[0].key.clone();
    let asked = |state: &State| {
        state
            .issue_queries
            .lock()
            .unwrap()
            .iter()
            .filter(|q| q.contains("assignee:@me"))
            .count()
    };
    let start = clock();
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| issue_tab(u, &assigned).is_some_and(|(_, s)| s.is_some()))
        .await;
    assert_eq!(asked(&state), 1);
    assert!(
        clock() - start < 10_000,
        "the budget does not hold the tab on screen until its window ends"
    );
    // A lot of budget again; the other tabs are read on their next ask.
    *state.budget.lock().unwrap() = None;
    // 20 s later the view shows tab 1, then tab 0 again: the poll stays
    // a poll (27 to 33 s) after tab 0's read.
    tokio::time::sleep(Duration::from_secs(20)).await;
    for tab in [1, 0] {
        run.send(Command::IssueTab { tab, sync: false }).await;
    }
    tokio::time::sleep(Duration::from_secs(20)).await;
    run.drain();
    assert_eq!(asked(&state), 2, "the poll came 40 s after the read");
    run.quit().await;
}

/// Review of NEX-422: the PR view's Fixes line takes the PR's own
/// closing links for its last update as the whole answer when they hold
/// every link (an issue tab's read of the same link can be older, from
/// before the PR's body changed), and a new read of the open PR sends it
/// again.
#[tokio::test(start_paused = true)]
async fn the_fixes_line_follows_the_prs_own_links() {
    fresh_clock();
    // A PR with list facts: its stored links show with them.
    let dir = Dir::new("pr-fixes");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    seed(&cache, vec![waiting_pr(1)], 10 * MIN).await;
    let state = Arc::new(State::default());
    *state.fallback.lock().unwrap() = Some(vec![waiting_pr(1)]);
    state.auto_details.store(true, Ordering::SeqCst);
    let (connect, _) = connects(vec![ok(&state, &cache, "me@github.com")]);
    let mut run = Run::start(Some((cache.clone(), "me@github.com".into())), connect);
    run.sync_done().await;
    // An issue tab read #20 as closed by PR #1.
    let mut fixed = issue(20);
    fixed.fixes = Some(crate::issues::Fixes {
        total: 1,
        prs: vec![crate::issues::FixPr {
            title: None,
            node_id: "PR_1".into(),
            repo: crate::issues::IssueLinkRepo {
                db_id: 7,
                full_name: "org/app".into(),
            },
            number: 1,
            state: PrState::Open,
            is_draft: false,
            created_at_ms: 1,
            merged_at_ms: None,
            merge_oid: None,
            review_decision: None,
            review_known: false,
            ci_state: None,
            ci_known: false,
            author_login: None,
            author_kind: ngt_proto::AuthorKind::Unknown,
        }],
    });
    cache
        .record_issue_tab(crate::issues::TabFetch {
            tab_key: "is:issue mine".into(),
            started_ms: clock(),
            finished_ms: clock(),
            search: issues_found(vec![fixed]),
        })
        .await
        .unwrap();
    let fixes = |u: &Update| match u {
        Update::PrFixes { id, issues } if *id == pr_id(1) => {
            Some(issues.iter().map(|i| i.number).collect::<Vec<_>>())
        }
        _ => None,
    };
    run.send(Command::Open(pr_id(1))).await;
    let first = run.until(|u| fixes(u).is_some()).await;
    assert_eq!(fixes(&first), Some(vec![20]), "no links of its own");
    // The PR's links for its update now name #21 alone: the next read of
    // the open PR sends the line again, with #21 and without #20.
    let updated = cache
        .get_pr(pr_id(1))
        .await
        .unwrap()
        .unwrap()
        .summary
        .updated_at_ms;
    let links = crate::provider::IssueLinks {
        node_id: "PR_1".into(),
        links: crate::links::Links {
            issues: vec![crate::links::Issue {
                repo: "org/app".into(),
                number: 21,
                prs: Vec::new(),
                more: false,
            }],
            more_issues: false,
        },
    };
    cache
        .record_links(clock(), vec![(links, updated)])
        .await
        .unwrap();
    let next = run.until(|u| fixes(u).is_some_and(|n| n != [20])).await;
    assert_eq!(fixes(&next), Some(vec![21]));
    run.quit().await;
}

/// NEX-422: the issues view's tab syncs when the view shows it, the
/// other tabs once after it, the tab on screen again on the focused
/// poll; a failed `r` keeps every row and says why with the data's age;
/// a rate limit holds the next `r`; and nothing syncs once the view left.
#[tokio::test(start_paused = true)]
async fn issue_tabs_sync_while_the_view_shows_them() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("issue-tabs").await;
    let tabs = crate::issues::Tab::defaults();
    let assigned = tabs[0].key.clone();
    // The first read, then the other two tabs' (nothing found), then the
    // focused poll's.
    state.issue_answers.lock().unwrap().extend([
        Ok(issues_found(vec![issue(11), issue(12)])),
        Ok(issues_found(Vec::new())),
        Ok(issues_found(Vec::new())),
        Ok(issues_found(vec![issue(11), issue(12)])),
    ]);
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    // The stored tab first: never synced, no rows.
    let first = run.until(|u| issue_tab(u, &assigned).is_some()).await;
    assert_eq!(issue_tab(&first, &assigned), Some((Vec::new(), None)));
    // Its first page shows before the walk ends, as no sync yet
    // (NEX-422); then its rows as stored with their sync.
    let page = run
        .until(|u| issue_tab(u, &assigned).is_some_and(|(n, _)| !n.is_empty()))
        .await;
    let (numbers, sync) = issue_tab(&page, &assigned).unwrap();
    assert_eq!(numbers, [12, 11]);
    assert_eq!(sync.and_then(|s| s.last_synced_at_ms), None, "a page");
    let synced = run
        .until(|u| {
            issue_tab(u, &assigned)
                .is_some_and(|(_, s)| s.is_some_and(|s| s.last_synced_at_ms.is_some()))
        })
        .await;
    let (numbers, sync) = issue_tab(&synced, &assigned).unwrap();
    assert_eq!(numbers, [12, 11]);
    let good_at = sync.unwrap().last_synced_at_ms.expect("a good read");
    // The other two tabs sync once, so every tab counts its issues.
    run.until(|u| {
        matches!(u, Update::IssueTabSizes(s)
            if s.iter().filter(|z| z.key != crate::triage::TAB_KEY)
                .all(|z| z.sync.as_ref().is_some_and(|s| s.last_synced_at_ms.is_some())))
    })
    .await;
    assert_eq!(state.issue_queries.lock().unwrap().len(), 3);
    // The view shows the tab again while its data is fresh (a Back to
    // it): nothing syncs now, and the poll still comes.
    run.send(Command::IssueTab {
        tab: 0,
        sync: false,
    })
    .await;
    run.until(|u| issue_tab(u, &assigned).is_some()).await;
    assert_eq!(state.issue_queries.lock().unwrap().len(), 3);
    // The focused poll reads the tab on screen again, on its own.
    run.until(|u| matches!(u, Update::IssueSyncing(Some(k)) if *k == assigned))
        .await;
    run.until(|u| matches!(u, Update::IssueSyncing(None))).await;
    assert_eq!(state.issue_queries.lock().unwrap().len(), 4);
    // The tab on screen at the open is in the user lane: the user waits
    // for it, and a background read must not hold it (NEX-154); the other
    // tabs and the poll go in the background lane.
    let lanes: Vec<crate::provider::Lane> = state
        .lanes
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| *m == "search_issues")
        .map(|(_, l)| *l)
        .collect();
    use crate::provider::Lane::{Background, User};
    assert_eq!(lanes, [User, Background, Background, Background]);
    // `r` fails with a rate limit: the rows stay, with the error and the
    // last good read's age.
    state
        .issue_answers
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    let from = run.seen.len();
    run.send(Command::IssueTab { tab: 0, sync: true }).await;
    run.until(|u| matches!(u, Update::IssueSyncing(Some(_))))
        .await;
    run.until(|u| matches!(u, Update::IssueSyncing(None))).await;
    // The failed sync itself sends the tab, before it ends.
    let failed = run.seen[from..]
        .iter()
        .rev()
        .find_map(|u| issue_tab(u, &assigned))
        .expect("the tab after its failed sync");
    let (numbers, sync) = failed;
    let sync = sync.unwrap();
    assert_eq!(numbers, [12, 11], "a failed read keeps every row");
    assert!(sync.last_synced_at_ms.unwrap() >= good_at);
    assert!(sync.last_attempt_at_ms >= sync.last_synced_at_ms.unwrap());
    assert!(sync.next_allowed_at_ms.unwrap() > clock(), "held");
    let asked = state.issue_queries.lock().unwrap().len();
    // The hold binds `r` too, and the account's sections.
    run.send(Command::IssueTab { tab: 0, sync: true }).await;
    run.until(|u| issue_tab(u, &assigned).is_some()).await;
    run.until(|u| matches!(u, Update::IssueSyncing(None))).await;
    assert_eq!(state.issue_queries.lock().unwrap().len(), asked);
    // The view leaves: nothing syncs on its own any more.
    run.send(Command::IssuesLeft).await;
    tokio::time::sleep(Duration::from_secs(3_600)).await;
    run.drain();
    assert_eq!(state.issue_queries.lock().unwrap().len(), asked);
    run.quit().await;
}

/// A rate limit another process stores is in `cache` until `clock() + ms`.
async fn held_elsewhere(dir: &Dir, ms: i64) {
    let other = Cache::open(&dir.0, &owner()).unwrap();
    other.hold_events(clock() + ms).await.unwrap();
}

/// A read failed with the words for a rate limit of about `secs` left.
fn says_held(message: &str) -> bool {
    message.starts_with("rate limited by github.com; retry in ")
}

/// NEX-371: while a rate limit another process stored holds the account,
/// opening a PR shows it as stored, says why it is not read, and sends
/// nothing: not its detail, not its file list, not its diff. `r` does the
/// same. When the limit ends, the detail is read with no key, in the lane
/// the user's open asked for.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_waits_for_a_rate_limit_another_process_stored() {
    fresh_clock();
    let (mut run, state, dir) = open_session("open-world-hold").await;
    // A known head and base: the open wants its file list too.
    let mut d = detail_of(1, "SUCCESS");
    d.pr = waiting_pr(1);
    d.pr.details.as_mut().unwrap().base_ref = Some("main".into());
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    cache
        .record_pr_detail(clock() - 60_000, d.clone())
        .await
        .unwrap();
    held_elsewhere(&dir, 60_000).await;
    let asked = state.lanes.lock().unwrap().len();
    for command in [Command::Open(pr_id(1)), Command::Refresh] {
        run.send(command).await;
        let failed = run
            .until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        let Update::DetailFailed { id, code, message } = failed else {
            unreachable!()
        };
        assert_eq!((id, code), (pr_id(1), "rate_limited"));
        assert!(says_held(&message), "{message}");
        assert!(
            run.seen
                .iter()
                .any(|u| matches!(u, Update::Pr(p) if p.detail.is_some())),
            "the stored detail shows"
        );
        tokio::time::sleep(10 * SEC).await;
        assert_eq!(state.lanes.lock().unwrap().len(), asked, "nothing is sent");
    }
    for _ in 0..4 {
        state.details.lock().unwrap().push_back(Ok(d.clone()));
    }
    // 20 s of the 60 are over: 35 s later the limit holds, 10 s after
    // that it ended.
    tokio::time::sleep(35 * SEC).await;
    assert!(state.lanes_of("pr_detail").is_empty(), "still held");
    tokio::time::sleep(10 * SEC).await;
    assert_eq!(
        state.lanes_of("pr_detail").first(),
        Some(&crate::provider::Lane::User)
    );
}

/// NEX-371: this process met the limit itself (a section sync here). An
/// open of a PR and `r` say why, too, and send nothing.
#[tokio::test(start_paused = true)]
async fn opening_a_pr_says_the_rate_limit_this_process_met() {
    fresh_clock();
    let (mut run, state, _dir) = open_session("open-own-hold").await;
    state
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 600,
        }));
    tokio::time::sleep(10 * SEC).await;
    run.send(Command::Refresh).await;
    run.sync_done().await;
    let asked = state.lanes.lock().unwrap().len();
    for command in [Command::Open(pr_id(1)), Command::Refresh] {
        run.send(command).await;
        let failed = run
            .until(|u| matches!(u, Update::DetailFailed { .. }))
            .await;
        assert!(
            matches!(&failed, Update::DetailFailed { message, .. } if says_held(message)),
            "{failed:?}"
        );
        tokio::time::sleep(10 * SEC).await;
    }
    assert!(state.lanes_of("pr_detail").is_empty());
    assert_eq!(state.lanes.lock().unwrap().len(), asked, "nothing is sent");
}
