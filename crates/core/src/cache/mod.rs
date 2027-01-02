//! The local cache: one SQLite file per account (ADR 0010).
//!
//! Two threads, each with its own connection (ADR 0029, NEX-187): one
//! writes, one only reads. Callers send closures and await the reply, so
//! writes never race, a read never waits behind a write (WAL), and the
//! render thread never touches the disk.
//! Spec: `docs/specs/cache-schema.md`.

pub(crate) mod history;
pub mod inspect;
mod issue_cli;
mod issues;
mod read;
mod schema;
mod shipped;
mod triage;
mod write;

#[cfg(test)]
mod seed;
#[cfg(test)]
mod tests;

pub use issues::{
    ClosedIssue, IssuePage, IssuePreview, IssueTabSize, IssueTabView, RelatedRows, StoredIssue,
    StoredIssueDetail, StoredRelated,
};
pub use issues::{SaidNow, StateRead};
pub use read::{
    CheckMedian, DriftKind, MEDIAN_FROM, PrDetailView, PrDetailsView, PrHandle, PrPreview,
    PrSummary, PrView, PrefetchPlan, PrefetchRead, PrefetchWant, ScheduleState, SectionSize,
    SectionView, SyncError, SyncStatus, WithSummary,
};
pub use read::{NamedRepo, Window};
pub use read::{bodies_code, threads_code};
pub use triage::{Looked, QueueAsk, repo_key as triage_key};
pub use write::{
    CHECK_HISTORY_DAYS, CheckKind, CheckRecord, CommentRecord, CommitMessage, Conversation,
    ConversationComment, FetchResult, Label, Opinionated, PendingReviewRecord, PrCommits,
    PrDetailRecord, PrDetails, PrRecord, RepoRecord, ReviewRecord, ReviewWaitRead, ReviewWord,
    ReviewWords, SETTLES_MS, SectionFetch, Size, ThreadRecord, WaitingDue,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use gic_proto::{AccountId, PrId};
use rusqlite::{Connection, OptionalExtension};

use crate::{Error, Result, paths};

/// A job gets the connection, or why the cache refused it.
type Job = Box<dyn FnOnce(Result<&mut Connection>) + Send>;

/// Marks a cache job's caller as gone when it drops (`Cache::read`).
struct Left(Arc<AtomicBool>);

impl Drop for Left {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Who the cache belongs to and what the token can see. A change of scopes
/// clears the cache: the same account can see different data with another
/// token (SAML SSO authorization).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub account: AccountId,
    pub login: String,
    /// Normalized token scopes, for example `read:org,repo`.
    pub scopes: String,
}

/// Handle to an open cache. Cheap to clone; the thread ends with the last clone.
///
/// A handle belongs to the owner and schema it opened the cache for. When
/// another process rebuilds the file for another owner, token scopes or
/// version, the handle refuses every later job with
/// [`Error::CacheReplaced`] (NEX-125): rows read with the old token must
/// never reach the new owner's cache.
#[derive(Clone)]
pub struct Cache {
    /// Jobs for the writer thread: every `call`.
    tx: mpsc::Sender<Job>,
    /// Jobs for the reader thread: every `read` (NEX-187).
    reads: mpsc::Sender<Job>,
    path: PathBuf,
    account: AccountId,
    /// The owner's login (NEX-261): who "my review" is.
    login: String,
    built_for: Arc<str>,
    replaced: Arc<AtomicBool>,
    /// This handle's open emptied the file and built it again (NEX-431).
    rebuilt: Option<Rebuilt>,
    /// Heads that the last approval check of this process left without an
    /// answer, by PR node ID: the head, and when (#658).
    unanswered: Arc<std::sync::Mutex<std::collections::HashMap<String, (String, i64)>>>,
    /// Heads this process checked at or after `WaitingDue::settles_at_ms`,
    /// by PR node ID (#713).
    settled: Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    /// `keep_issue_tabs`.
    kept_tabs: Arc<std::sync::OnceLock<Vec<String>>>,
    /// The account's history file (ADR 0037), when the process keeps it
    /// (`keep_history`): a landed sync and the daily prune write to it.
    history: Arc<std::sync::OnceLock<crate::history_file::HistoryFile>>,
    /// The end of a rate limit whose write waits (NEX-188); 0: none. This
    /// process's reads see it at once (`world_hold`), the others once it
    /// is stored.
    waiting_hold: Arc<std::sync::atomic::AtomicI64>,
    /// The writer thread, which closes the file after the reader:
    /// `close` waits for it (#965).
    #[cfg(test)]
    writer: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>,
    /// `hold_write`.
    #[cfg(test)]
    held_write: Arc<std::sync::Mutex<Option<HeldWrite>>>,
}

/// The next write by this method waits on the writer thread: told when
/// it is asked, until the gate opens.
#[cfg(test)]
type HeldWrite = (
    &'static str,
    tokio::sync::oneshot::Sender<()>,
    mpsc::Receiver<()>,
);

/// The longest a view waits for the history file in all, over every repo
/// it reads (ADR 0037). Its read never waits for a lock, so this bounds
/// only a slow disk: then the view shows the cache's answer, and says the
/// file was not read.
const HISTORY_READ_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// One repo's read of the history file: `history_file::kept_first_attempts`
/// (a test gives a slow one).
type KeptRead = fn(&Path, &AccountId, u64, i64) -> Result<Option<crate::main_ci_time::Kept>>;

/// Give each too-few answer in `expected` the history file's answer by the
/// same rule, when the file has enough (ADR 0037,
/// `main_ci_time::Expected::of_history`). The repos are read once each,
/// one after another, on one thread of tokio's blocking pool with a
/// connection of their own, never on the cache's threads. The caller
/// waits `HISTORY_READ_WAIT` in all: a repo not read by then, or a file
/// that cannot be read, leaves the cache's answer, marked
/// `history_not_read`.
async fn main_ci_from_history(
    path: &Path,
    account: &AccountId,
    expected: Vec<&mut crate::main_ci_time::Expected>,
    now_ms: i64,
    read: KeptRead,
) {
    use crate::main_ci_time::Expected;
    let mut repos: Vec<u64> = expected
        .iter()
        .filter_map(|e| match e {
            Expected::TooFew(few) => Some(few.repo_db_id),
            _ => None,
        })
        .collect();
    if repos.is_empty() {
        return;
    }
    repos.sort_unstable();
    repos.dedup();
    let asked = repos.len();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (path, account) = (path.to_owned(), account.clone());
    // Not awaited: after the wait, the thread stops at its next repo.
    tokio::task::spawn_blocking(move || {
        for repo in repos {
            if tx
                .send((repo, read(&path, &account, repo, now_ms)))
                .is_err()
            {
                break;
            }
        }
    });
    let deadline = tokio::time::Instant::now() + HISTORY_READ_WAIT;
    // `None` inside: no file.
    let mut answers = std::collections::HashMap::new();
    let mut got = 0;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some((repo, answer))) => {
                got += 1;
                match answer {
                    Ok(found) => {
                        answers.insert(repo, found);
                    }
                    Err(e) => {
                        tracing::warn!("cannot read the history file: {}", e.log_text());
                    }
                }
            }
            Ok(None) => {
                if got < asked {
                    tracing::warn!("the history file's read stopped");
                }
                break;
            }
            Err(_) => {
                tracing::warn!("the history file did not answer in time");
                break;
            }
        }
    }
    for e in expected {
        let Expected::TooFew(few) = &mut *e else {
            continue;
        };
        let from_history = match answers.get(&few.repo_db_id) {
            None => {
                few.history_not_read = true;
                continue;
            }
            Some(None) => continue,
            Some(Some(kept)) => Expected::of_history(kept, few.starts_ms),
        };
        if !matches!(from_history, Expected::TooFew(_)) {
            *e = from_history;
        }
    }
}

impl Cache {
    /// The file for `account` under `cache_root` (`Dirs::cache`).
    pub fn file_path(cache_root: &Path, account: &AccountId) -> PathBuf {
        cache_root
            .join(crate::paths::host_name(&account.host))
            .join(account.user_db_id.to_string())
            .join("cache.db")
    }

    /// Open or create the cache. A cache of another version, owner or
    /// scopes is emptied in place and built again. Blocks on disk I/O: call
    /// it from a worker.
    pub fn open(cache_root: &Path, owner: &Owner) -> Result<Self> {
        Self::open_with(cache_root, owner, Rebuild::Allowed)
    }

    /// Open the cache only if it exists and this build can use it as it
    /// is, for commands that read and fetch nothing (NEX-108): they could
    /// not fill a rebuilt cache again, so another version's cache stays as
    /// it is. An older cache is still migrated, which keeps its rows.
    pub fn open_existing(cache_root: &Path, owner: &Owner) -> Result<Self> {
        Self::open_with(cache_root, owner, Rebuild::Refused)
    }

    /// `open` (`Rebuild::Allowed`) or `open_existing` (`Rebuild::Refused`).
    /// The session opens with `Refused` after another gic rebuilt the cache
    /// (NEX-129): rebuilding it back would delete the other gic's rows, and
    /// two gic windows would delete each other's in turn.
    pub fn open_with(cache_root: &Path, owner: &Owner, rebuild: Rebuild) -> Result<Self> {
        let path = Self::file_path(cache_root, &owner.account);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (tx, rx) = mpsc::channel::<Job>();
        let thread_path = path.clone();
        let thread_owner = owner.clone();
        let replaced = Arc::new(AtomicBool::new(false));
        let thread_replaced = replaced.clone();
        // The reader holds it shared for each job; the writer takes it
        // whole to empty the WAL (`write::empty_wal`, NEX-83): a checkpoint
        // cannot truncate the WAL while a read holds a snapshot. Fair
        // (first come, first served, #416): with std's lock, the reader
        // took it back between jobs, and reads one after another kept the
        // writer, and every write queued behind it, out for seconds.
        let gate = Arc::new(WalGate::new(()));
        let writer_gate = gate.clone();
        // The writer closes last (NEX-187): the last close folds the WAL
        // into the file. Without this order the WAL stayed after the cache
        // closed (`open_existing_never_creates_or_rebuilds`).
        let (reader_tx, reader_rx) = mpsc::sync_channel::<std::thread::JoinHandle<()>>(1);
        #[cfg_attr(not(test), allow(unused_variables))]
        let writer = std::thread::Builder::new()
            .name("gic-cache".into())
            .spawn(move || {
                write::WAL_GATE.with(|g| *g.borrow_mut() = Some(writer_gate));
                let opened = open_connection(&thread_path, &thread_owner, rebuild)
                    .and_then(|opened| built_for(&opened.0).map(|built| (opened, built)));
                match opened {
                    Ok(((mut conn, rebuilt), built)) => {
                        let _ = ready_tx.send(Ok((built.clone(), rebuilt)));
                        while let Ok(job) = rx.recv() {
                            match still_ours(&conn, &built, &thread_replaced) {
                                Ok(()) => job(Ok(&mut conn)),
                                Err(e) => job(Err(e)),
                            }
                        }
                        if let Ok(reader) = reader_rx.recv() {
                            let _ = reader.join();
                        }
                        drop(conn);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| Error::io("cannot start the cache thread", e))?;
        let (built, rebuilt) = ready_rx
            .recv()
            .map_err(|_| Error::Internal("cache thread stopped while opening".into()))??;
        // The reader opens only now: the writer has built, migrated and
        // checked the file.
        let (reads, read_rx) = mpsc::channel::<Job>();
        let (read_ready_tx, read_ready_rx) = mpsc::sync_channel(1);
        let read_path = path.clone();
        let read_built = built.clone();
        let read_replaced = replaced.clone();
        let reader = std::thread::Builder::new()
            .name("gic-cache-read".into())
            .spawn(move || match connect_reader(&read_path) {
                Ok(mut conn) => {
                    let _ = read_ready_tx.send(Ok(()));
                    while let Ok(job) = read_rx.recv() {
                        // A plain thread, outside the runtime: it may block.
                        let _shared = gate.blocking_read();
                        match still_ours(&conn, &read_built, &read_replaced) {
                            Ok(()) => job(Ok(&mut conn)),
                            Err(e) => job(Err(e)),
                        }
                    }
                }
                Err(e) => {
                    let _ = read_ready_tx.send(Err(e));
                }
            })
            .map_err(|e| Error::io("cannot start the cache reader thread", e))?;
        let _ = reader_tx.send(reader);
        read_ready_rx
            .recv()
            .map_err(|_| Error::Internal("cache reader stopped while opening".into()))??;
        Ok(Self {
            tx,
            reads,
            path,
            account: owner.account.clone(),
            login: owner.login.clone(),
            built_for: built.into(),
            replaced,
            rebuilt,
            unanswered: Arc::default(),
            settled: Arc::default(),
            kept_tabs: Arc::default(),
            history: Arc::default(),
            waiting_hold: Arc::default(),
            #[cfg(test)]
            writer: Arc::new(std::sync::Mutex::new(Some(writer))),
            #[cfg(test)]
            held_write: Arc::default(),
        })
    }

    /// Drop this handle, the last of its clones, and wait until its
    /// threads have closed the file (#965). A dropped handle closes it
    /// later, on its own threads. Two handles on one file that close at
    /// the same moment can both leave the WAL: SQLite folds and deletes it
    /// only on a close that gets an exclusive lock, and it tries once.
    /// Close such handles one after the other with this.
    #[cfg(test)]
    pub(crate) fn close(self) {
        let writer = self.writer.clone();
        drop(self);
        assert_eq!(
            Arc::strong_count(&writer),
            1,
            "another clone of the cache is still open"
        );
        let thread = writer.lock().unwrap().take();
        if let Some(thread) = thread {
            thread.join().expect("the cache thread panicked");
        }
    }

    /// Keep the account's history file under `state_dir` (ADR 0037): from
    /// now on each landed sync stored through this handle, or a clone,
    /// writes its landings there, on the history file's own thread. It
    /// starts that thread and opens nothing. A second call does nothing.
    pub fn keep_history(&self, state_dir: &Path) -> Result<()> {
        if self.history.get().is_some() {
            return Ok(());
        }
        let history =
            crate::history_file::HistoryFile::start(state_dir, &self.account, self.path.clone())?;
        let _ = self.history.set(history);
        Ok(())
    }

    /// The history file this handle writes to, if it keeps one.
    pub fn history(&self) -> Option<&crate::history_file::HistoryFile> {
        self.history.get()
    }

    /// Why this handle's open emptied the cache and built it again, if it
    /// did (NEX-431). A handle opened after that, or a migration, says
    /// `None`.
    pub fn rebuilt(&self) -> Option<Rebuilt> {
        self.rebuilt
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    /// The owner's login, as the cache was opened for it.
    pub fn login(&self) -> &str {
        &self.login
    }

    /// The owner, scopes and schema version this handle opened the cache
    /// for. A rebuild changes it; a resync, which renews `cache_id`, does
    /// not. Two handles with the same path and value share one cache.
    pub fn built_for(&self) -> &str {
        &self.built_for
    }

    /// Another process rebuilt the file since this handle opened it: every
    /// job fails now. Open the cache again (NEX-125).
    pub fn replaced(&self) -> bool {
        self.replaced.load(Ordering::Relaxed)
    }

    /// Run `f` on the cache thread and wait for its result. The thread runs
    /// it even when the caller stops waiting: a write finishes as a whole.
    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        self.run(f, false).await
    }

    /// `call` for a job that only reads, on the reader thread (NEX-187):
    /// it never waits behind a write, and sees what the last write that
    /// finished committed. Its connection refuses writes. The thread skips
    /// the job when its caller stopped waiting before it started
    /// (NEX-145): a newer search replaces an older one, and the old one
    /// must not run after a long read. A job that runs is never
    /// interrupted.
    async fn read<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        self.run(f, true).await
    }

    /// `call` for a job whose commit must outlast a power loss: GitHub or
    /// the user acts on it at once, and nothing can read it again (#645).
    async fn durable<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        self.call(move |conn| triage::durable(conn, f)).await
    }

    /// Hold the reader for a session test until its explicit gate opens.
    #[cfg(test)]
    pub(crate) async fn hold_reader(
        &self,
        started: tokio::sync::oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
    ) -> Result<()> {
        self.read(move |_| {
            let _ = started.send(());
            let _ = release.recv();
            Ok(())
        })
        .await
    }

    /// Hold the next write by `method` (a method of this type) and every
    /// write after it, as a long write before it would, until the sender
    /// of `release` sends or goes (NEX-188). `asked`: the session asked
    /// for that write.
    #[cfg(test)]
    pub(crate) fn hold_write(
        &self,
        method: &'static str,
        asked: tokio::sync::oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
    ) {
        *self.held_write.lock().unwrap() = Some((method, asked, release));
    }

    /// The gate of the write whose job is named `job`, if a test holds it.
    #[cfg(test)]
    fn gate_of(&self, job: &str) -> Option<mpsc::Receiver<()>> {
        let (_, asked, release) = self
            .held_write
            .lock()
            .unwrap()
            .take_if(|(method, ..)| job.contains(&format!("::{method}::")))?;
        let _ = asked.send(());
        Some(release)
    }

    async fn run<T, F>(&self, f: F, skip_if_left: bool) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let (reply, answer) = tokio::sync::oneshot::channel();
        // Set when this future is dropped. Not `reply.is_closed()`: in
        // core's test build a blocking task holds the receiver.
        let left = Left(Arc::new(AtomicBool::new(false)));
        let job_left = left.0.clone();
        let queue = if skip_if_left { &self.reads } else { &self.tx };
        #[cfg(test)]
        let gate = self.gate_of(std::any::type_name::<F>());
        queue
            .send(Box::new(move |conn: Result<&mut Connection>| {
                #[cfg(test)]
                if let Some(gate) = gate {
                    let _ = gate.recv();
                }
                if skip_if_left && job_left.load(Ordering::Relaxed) {
                    return;
                }
                let _ = reply.send(conn.and_then(f));
            }))
            .map_err(|_| Error::Internal("cache thread stopped".into()))?;
        let dropped = || Error::Internal("cache thread dropped a request".into());
        // Core's tests run the session on tokio's paused clock, which jumps
        // to the next timer whenever the runtime is idle, also while this
        // thread works. A blocking wait holds the clock still, as real time
        // would. Then the caller yields once, which makes it likely, not
        // certain, that a test an update woke runs before the session's
        // next step. Without it the session ran ahead of the test on
        // Windows: the blocking pool answered before the runtime turned to
        // the test (NEX-165). Only core's own test build does this.
        #[cfg(test)]
        let answer = {
            let answer = tokio::task::spawn_blocking(move || answer.blocking_recv()).await;
            tokio::task::yield_now().await;
            answer.map_err(|_| dropped())?
        };
        #[cfg(not(test))]
        let answer = answer.await;
        answer.map_err(|_| dropped())?
    }

    /// Store one search page of a section's first sync (NEX-169). See
    /// [`write::record_section_page`].
    pub async fn record_section_page(
        &self,
        section_key: String,
        started_ms: i64,
        prs: Vec<PrRecord>,
    ) -> Result<bool> {
        let host = self.account.host.clone();
        self.call(move |conn| {
            write::record_section_page(conn, &host, &section_key, started_ms, &prs)
        })
        .await
    }

    /// Store one successful section fetch. See [`write::record_section_fetch`].
    /// The process that syncs also empties the WAL afterwards (NEX-83).
    pub async fn record_section_fetch(&self, fetch: SectionFetch) -> Result<FetchResult> {
        let host = self.account.host.clone();
        self.call(move |conn| {
            let result = write::record_section_fetch(conn, &host, &fetch)?;
            write::empty_wal(conn);
            Ok(result)
        })
        .await
    }

    /// Record a failed fetch of a section. Its data stays, with its age.
    pub async fn record_section_failure(
        &self,
        section_key: String,
        started_ms: i64,
        error: &Error,
        next_allowed_ms: Option<i64>,
    ) -> Result<()> {
        let code = error.code().as_str();
        let message = error.to_string();
        self.call(move |conn| {
            write::record_section_failure(
                conn,
                &section_key,
                started_ms,
                code,
                &message,
                next_allowed_ms,
            )
        })
        .await
    }

    /// Store one search page of an issue tab's sync (NEX-422): its issues
    /// and their membership, nothing of the sync's state. `false`: a newer
    /// read of the tab is stored, and the page changed nothing.
    pub async fn record_issue_tab_page(
        &self,
        tab_key: String,
        started_ms: i64,
        issues: Vec<crate::issues::IssueRecord>,
    ) -> Result<bool> {
        let host = self.account.host.clone();
        self.call(move |conn| issues::record_tab_page(conn, &host, &tab_key, started_ms, &issues))
            .await
    }

    /// Store the Triage tab's facts of a batch of repos (rule 78).
    pub async fn record_triage_repos(
        &self,
        repos: Vec<crate::triage::TriageRepo>,
        started_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| triage::record_repos(conn, &repos, started_ms))
            .await
    }

    /// Replace the stored census of Shipped with `census`, in one
    /// transaction (NEX-440, rule 101).
    pub async fn record_census(&self, census: crate::shipped::Census) -> Result<()> {
        self.call(move |conn| shipped::record_census(conn, &census))
            .await
    }

    /// The stored census of Shipped, each row with where it stands as of
    /// `now_ms`. `None`: no census was stored.
    pub async fn census(&self, now_ms: i64) -> Result<Option<crate::shipped::Stored>> {
        let host = self.account.host.clone();
        self.read(move |conn| shipped::census(conn, &host, now_ms))
            .await
    }

    /// Store one repo's triage read in one transaction (rule 78).
    pub async fn record_triage_read(
        &self,
        repo_db_id: u64,
        started_ms: i64,
        finished_ms: i64,
        read: crate::triage::RepoRead,
    ) -> Result<FetchResult> {
        let host = self.account.host.clone();
        self.call(move |conn| {
            triage::record_read(conn, &host, repo_db_id, started_ms, finished_ms, &read)
        })
        .await
    }

    /// The issue tabs the daily prune keeps (`Tab::kept`, #645), for every
    /// clone of this handle. Not set: it forgets none.
    pub fn keep_issue_tabs(&self, keep: Vec<String>) {
        let _ = self.kept_tabs.set(keep);
    }

    /// Forget the triage reads of repos that are lost or not looked at any
    /// more, past the retention (`triage::forget`, #645). Returns how many
    /// rows left the tab.
    pub async fn forget_triage_repos(&self, now_ms: i64, looked: Looked) -> Result<usize> {
        self.call(move |conn| triage::forget(conn, now_ms, write::RETENTION_MS, &looked))
            .await
    }

    /// Forget a triage repo's rows that no read reached for long
    /// (`triage::forget_unseen`). Returns how many left the tab.
    pub async fn forget_unseen_triage(&self, repo_db_id: u64) -> Result<usize> {
        self.call(move |conn| triage::forget_unseen(conn, repo_db_id, write::RETENTION_MS))
            .await
    }

    /// The Triage tab as stored (NEX-424).
    pub async fn triage_queue(&self, ask: QueueAsk) -> Result<crate::triage::Queue> {
        let host = self.account.host.clone();
        self.read(move |conn| triage::queue(conn, &host, &ask))
            .await
    }

    /// The node IDs of the queue's rows whose state the last read of
    /// their repo did not give (`triage::unseen`, #645).
    pub async fn triage_unseen(&self, ask: QueueAsk) -> Result<Vec<String>> {
        let host = self.account.host.clone();
        self.read(move |conn| triage::unseen(conn, &host, &ask))
            .await
    }

    /// Store what the host says now of issues of one repo, read at
    /// `read_ms` after its read that started at `began_ms`
    /// (`triage::record_states`, #645): a closed or gone one leaves the
    /// tab. Returns how many left.
    pub async fn record_triage_states(
        &self,
        repo_db_id: u64,
        began_ms: i64,
        read_ms: i64,
        states: Vec<(String, crate::triage::StateNow)>,
    ) -> Result<usize> {
        self.call(move |conn| triage::record_states(conn, repo_db_id, began_ms, read_ms, &states))
            .await
    }

    /// Every staged triage decision, in the order decided.
    pub async fn triage_staged(&self) -> Result<Vec<crate::triage::Staged>> {
        let host = self.account.host.clone();
        self.read(move |conn| triage::staged(conn, &host)).await
    }

    /// Stage a triage decision on an issue; returns the one it replaced.
    pub async fn stage_triage(
        &self,
        id: gic_proto::IssueId,
        seen_updated: String,
        writes: Vec<crate::triage::Write>,
        now_ms: i64,
    ) -> Result<Option<crate::triage::Staged>> {
        let item = crate::triage::Stage {
            id,
            seen_updated,
            writes,
            leaves: Vec::new(),
        };
        let mut replaced = self.stage_decisions(vec![item], now_ms).await?;
        Ok(replaced.pop().flatten())
    }

    /// Stage decisions, all or none, in one commit; returns the one each
    /// replaced.
    pub async fn stage_decisions(
        &self,
        items: Vec<crate::triage::Stage>,
        now_ms: i64,
    ) -> Result<Vec<Option<crate::triage::Staged>>> {
        let host = self.account.host.clone();
        self.durable(move |conn| triage::stage(conn, &host, &items, now_ms))
            .await
    }

    /// Take back issues' staged decisions, and restore each one's, all or
    /// none, in one commit.
    pub async fn unstage_triage(
        &self,
        items: Vec<(gic_proto::IssueId, Option<crate::triage::Staged>)>,
    ) -> Result<()> {
        self.durable(move |conn| triage::unstage(conn, &items))
            .await
    }

    /// Claim a staged decision for a send, before its first write
    /// (`triage::claim`): `false` when it is not staged as planned any
    /// more.
    pub async fn claim_triage(
        &self,
        id: gic_proto::IssueId,
        seq: i64,
        decided_at_ms: i64,
    ) -> Result<bool> {
        self.durable(move |conn| triage::claim(conn, &id, seq, decided_at_ms))
            .await
    }

    /// The send of a claimed decision ended (`triage::release`).
    pub async fn release_triage(
        &self,
        id: gic_proto::IssueId,
        seq: i64,
        applied: bool,
    ) -> Result<()> {
        self.durable(move |conn| triage::release(conn, &id, seq, applied))
            .await
    }

    /// Snooze an issue of the Triage tab until a time, or end its snooze.
    pub async fn snooze_triage(
        &self,
        id: gic_proto::IssueId,
        until: Option<(i64, String)>,
        now_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| triage::snooze(conn, &id, until, now_ms))
            .await
    }

    /// gic sent a "needs info" decision on an issue.
    pub async fn record_triage_ask(&self, id: gic_proto::IssueId, at_ms: i64) -> Result<()> {
        self.durable(move |conn| triage::asked(conn, &id, at_ms))
            .await
    }

    /// Repos by ID with their node IDs and names, those the cache holds.
    pub async fn repo_nodes(&self, ids: Vec<u64>) -> Result<Vec<(u64, String, String)>> {
        self.read(move |conn| triage::repo_nodes(conn, &ids)).await
    }

    /// One repo's stored triage facts.
    pub async fn triage_repo(
        &self,
        id: u64,
        config: crate::triage::TriageConfig,
    ) -> Result<Option<crate::triage::TriageRepo>> {
        self.read(move |conn| triage::triage_repo(conn, id, &config))
            .await
    }

    /// Stored issues of the issue's repo with a similar title.
    pub async fn similar_issues(
        &self,
        id: gic_proto::IssueId,
        title: String,
    ) -> Result<Vec<crate::triage::Similar>> {
        let host = self.account.host.clone();
        self.read(move |conn| triage::similar(conn, &host, &id, &title))
            .await
    }

    /// Store one whole read of an issue tab in one transaction (rule 74).
    pub async fn record_issue_tab(&self, fetch: crate::issues::TabFetch) -> Result<FetchResult> {
        let host = self.account.host.clone();
        self.call(move |conn| issues::record_tab(conn, &host, &fetch))
            .await
    }

    /// A failed read of an issue tab: the rows stay; the error and the
    /// next allowed try are stored.
    pub async fn record_issue_tab_failure(
        &self,
        tab_key: String,
        started_ms: i64,
        error: &Error,
        next_allowed_ms: Option<i64>,
    ) -> Result<()> {
        let code = error.code().as_str();
        let message = error.to_string();
        self.call(move |conn| {
            issues::record_tab_failure(conn, &tab_key, started_ms, code, &message, next_allowed_ms)
        })
        .await
    }

    /// Hold an issue tab and every other tab and section until `until_ms`
    /// or later: a rate limit binds the account.
    pub async fn hold_issue_tab(&self, tab_key: String, until_ms: i64) -> Result<()> {
        self.call(move |conn| issues::hold_tab(conn, &tab_key, until_ms))
            .await
    }

    /// Claim the next automatic sync of a `sync_state` scope until
    /// `until_ms`: an issue tab's (`issues:<key>`). See
    /// [`write::claim_scope`].
    pub async fn claim_scope(
        &self,
        scope: String,
        now_ms: i64,
        until_ms: i64,
        force: bool,
    ) -> Result<bool> {
        self.call(move |conn| write::claim_scope(conn, &scope, now_ms, until_ms, force))
            .await
    }

    /// Give back a claim of `claim_scope` made until `until_ms`, if it is
    /// still that one (NEX-96): a newer claim, by another process or by
    /// `r`, stays.
    pub async fn release_scope(&self, scope: String, until_ms: i64) -> Result<()> {
        self.call(move |conn| write::release_scope(conn, &scope, until_ms))
            .await
    }

    /// An issue tab's sync status; `None`: never tried.
    pub async fn issue_tab_status(&self, tab_key: String) -> Result<Option<SyncStatus>> {
        self.read(move |conn| read::sync_status_of(conn, &issues::tab_scope(&tab_key)))
            .await
    }

    /// An issue tab as stored, at most `limit` issues, newest update first.
    pub async fn issue_tab(&self, tab_key: String, limit: usize) -> Result<IssueTabView> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::tab(conn, &host, &tab_key, limit))
            .await
    }

    /// An issue tab as the list shows it (NEX-422): at most `limit`
    /// issues, newest update first, without their bodies, each with
    /// whether its fix shipped.
    pub async fn issue_rows(&self, tab_key: String, limit: usize) -> Result<IssueTabView> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::tab_rows(conn, &host, &tab_key, limit))
            .await
    }

    /// Each issue tab's stored size, in the order of `keys` (NEX-422).
    pub async fn issue_tab_sizes(&self, keys: Vec<String>) -> Result<Vec<IssueTabSize>> {
        self.read(move |conn| issues::tab_sizes(conn, &keys)).await
    }

    /// What the issues view's preview shows of issue `id` (NEX-422);
    /// `None`: not in the cache.
    pub async fn issue_preview(&self, id: gic_proto::IssueId) -> Result<Option<IssuePreview>> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::preview(conn, &host, &id))
            .await
    }

    /// What the issue view shows of issue `id` (NEX-423), parsed here,
    /// off the UI loop; `None`: not in the cache. `triage`: the config
    /// that may name the repo's intake label.
    pub async fn issue_page(
        &self,
        id: gic_proto::IssueId,
        triage: crate::triage::TriageConfig,
    ) -> Result<Option<IssuePage>> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::page(conn, &host, &id, &triage))
            .await
    }

    /// Store one read of what issue `id` names (NEX-423): its sub-issues,
    /// blockers and parent, from a read that started at `started_ms`.
    pub async fn record_issue_related(
        &self,
        started_ms: i64,
        id: gic_proto::IssueId,
        related: crate::issues::IssueRelated,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| issues::record_related(conn, &host, started_ms, &id, &related))
            .await
    }

    /// The issues PR `pr` closes, as stored (NEX-422): `links` are the
    /// PR's own stored closing links for its last update.
    pub async fn issues_closed_by(
        &self,
        pr: gic_proto::PrId,
        links: Option<crate::links::Links>,
    ) -> Result<Vec<ClosedIssue>> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::closed_by(conn, &host, &pr, links.as_ref()))
            .await
    }

    /// One stored issue by its stable ID, a moved one too.
    pub async fn issue(&self, id: gic_proto::IssueId) -> Result<Option<StoredIssue>> {
        let host = self.account.host.clone();
        self.read(move |conn| issues::issue(conn, &host, &id)).await
    }

    /// One issue's last detail read; `None`: not read yet.
    pub async fn issue_detail(&self, id: gic_proto::IssueId) -> Result<Option<StoredIssueDetail>> {
        self.read(move |conn| issues::detail(conn, &id)).await
    }

    /// Store one issue detail read that started at `started_ms`. `asked`:
    /// the issue the read asked for; its row is marked moved only when the
    /// answer is another issue that names a transfer from its repo.
    pub async fn record_issue_detail(
        &self,
        started_ms: i64,
        detail: crate::issues::IssueDetailRecord,
        asked: Option<gic_proto::IssueId>,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| {
            issues::record_detail(conn, &host, started_ms, &detail, asked.as_ref())
        })
        .await
    }

    /// Store one PR detail fetch that started at `started_ms`.
    pub async fn record_pr_detail(&self, started_ms: i64, detail: PrDetailRecord) -> Result<()> {
        let host = self.account.host.clone();
        let me = self.login.clone();
        self.call(move |conn| write::record_pr_detail(conn, &host, started_ms, &detail, &me))
            .await
    }

    /// Store the waiting workflows read after a sync (NEX-89).
    pub async fn record_waiting(
        &self,
        started_ms: i64,
        reads: Vec<crate::provider::Waiting>,
    ) -> Result<()> {
        self.call(move |conn| write::record_waiting_reads(conn, started_ms, &reads))
            .await
    }

    fn unanswered(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, (String, i64)>> {
        self.unanswered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn settled(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, String>> {
        self.settled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The host did not answer for these heads in a read that started at
    /// `now_ms`, or did.
    pub fn note_answers(&self, asked: &[WaitingDue], answered: &[String], now_ms: i64) {
        let mut left = self.unanswered();
        let mut settled = self.settled();
        for d in asked {
            if answered.contains(&d.node_id) {
                left.remove(&d.node_id);
                if now_ms >= d.settles_at_ms {
                    settled.insert(d.node_id.clone(), d.head_sha.clone());
                }
            } else {
                left.insert(d.node_id.clone(), (d.head_sha.clone(), now_ms));
            }
        }
    }

    /// When this process last asked for the head and got no answer.
    pub fn unanswered_at(&self, d: &WaitingDue) -> Option<i64> {
        self.unanswered()
            .get(&d.node_id)
            .filter(|(head, _)| *head == d.head_sha)
            .map(|(_, at)| *at)
    }

    /// See [`write::record_waiting_uncounted`]: node IDs, each with the
    /// head it was asked for.
    pub async fn record_waiting_uncounted(
        &self,
        started_ms: i64,
        heads: Vec<(String, String)>,
    ) -> Result<()> {
        self.call(move |conn| write::record_waiting_uncounted(conn, started_ms, &heads))
            .await
    }

    /// Open members of a section whose review requests are due
    /// (NEX-261), with the `updated_at_ms` each read is for. See
    /// [`read::asks_due`].
    pub async fn asks_due(
        &self,
        section_key: String,
        limit: usize,
        now_ms: i64,
        stale_ms: i64,
    ) -> Result<Vec<(String, i64)>> {
        self.read(move |conn| read::asks_due(conn, &section_key, limit, now_ms, stale_ms))
            .await
    }

    /// Store when my review was asked (the owner's), from `reads` taken
    /// at `started_ms`, each with the `updated_at_ms` it was due for
    /// (NEX-261). `teams`: the teams the owner is in (NEX-273); `None`:
    /// not known.
    /// [`read::since_due`].
    pub async fn since_due(
        &self,
        section_key: String,
        limit: usize,
        now_ms: i64,
    ) -> Result<Vec<(String, i64)>> {
        self.read(move |conn| read::since_due(conn, &section_key, limit, now_ms))
            .await
    }

    /// [`read::links_due`].
    pub async fn links_due(
        &self,
        section_key: String,
        limit: usize,
        now_ms: i64,
        fresh_ms: i64,
    ) -> Result<Vec<(String, i64)>> {
        self.read(move |conn| read::links_due(conn, &section_key, limit, now_ms, fresh_ms))
            .await
    }

    /// Store the issues some PRs close, read at `started_ms`, each with
    /// the `updated_at_ms` it was due for (NEX-261).
    pub async fn record_links(
        &self,
        started_ms: i64,
        reads: Vec<(crate::provider::IssueLinks, i64)>,
    ) -> Result<()> {
        self.call(move |conn| write::record_links(conn, started_ms, &reads))
            .await
    }

    /// Why the last read of the section's issue links failed (NEX-261);
    /// `None`: it did not.
    pub async fn record_links_error(
        &self,
        section_key: String,
        error: Option<String>,
    ) -> Result<()> {
        self.call(move |conn| write::record_links_error(conn, &section_key, error.as_deref()))
            .await
    }

    /// Store what changed since my latest review of some PRs, read at
    /// `started_ms`, each with the `updated_at_ms` it was due for
    /// (NEX-261).
    pub async fn record_since(
        &self,
        started_ms: i64,
        reads: Vec<(crate::provider::SinceMyReview, i64)>,
    ) -> Result<()> {
        self.call(move |conn| write::record_since(conn, started_ms, &reads))
            .await
    }

    pub async fn record_asks(
        &self,
        started_ms: i64,
        teams: Option<Vec<String>>,
        reads: Vec<(crate::provider::ReviewAsks, i64)>,
    ) -> Result<()> {
        let login = self.login.clone();
        self.call(move |conn| {
            write::record_asks(conn, started_ms, &login, teams.as_deref(), &reads)
        })
        .await
    }

    /// Node IDs of a section's members that the fetch started at
    /// `started_ms` did not see (NEX-100), the most recently seen first,
    /// at most `limit`.
    pub async fn unseen_members(
        &self,
        section_key: String,
        started_ms: i64,
        limit: usize,
    ) -> Result<Vec<String>> {
        self.read(move |conn| read::unseen_members(conn, &section_key, started_ms, limit))
            .await
    }

    /// Take PRs that left a section for sure (closed, merged or gone) out
    /// of it (NEX-100). Only members that no fetch saw since `started_ms`,
    /// and only while no newer fetch of the section succeeded (rule 6).
    /// `states` are the states that read gave, which started at
    /// `read_ms`, and `asked` when each PR it asked for is due again: both
    /// are stored in the same transaction (#661, rule 88). Returns how
    /// many left.
    pub async fn drop_members(
        &self,
        section_key: String,
        node_ids: Vec<String>,
        started_ms: i64,
        states: Vec<(String, gic_proto::PrState)>,
        asked: Vec<(String, i64)>,
        read_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| {
            let (key, ids) = (&section_key, &node_ids);
            write::drop_members(conn, key, ids, started_ms, &states, &asked, read_ms)
        })
        .await
    }

    /// Node IDs of the open and closed PRs that no section holds and
    /// whose state is due (#661, rule 88), the longest due first, at most
    /// `limit`.
    pub async fn left_states_due(&self, now_ms: i64, limit: usize) -> Result<Vec<String>> {
        self.read(move |conn| read::left_states_due(conn, now_ms, limit))
            .await
    }

    /// `left_states_due`, with the pass claimed until `until_ms`. None:
    /// no PR is due, or another process holds the pass.
    pub async fn claim_left_states(
        &self,
        now_ms: i64,
        until_ms: i64,
        limit: usize,
    ) -> Result<Vec<String>> {
        self.call(move |conn| write::claim_left_states(conn, now_ms, until_ms, limit))
            .await
    }

    /// Store the states of PRs read alone, in one read that started at
    /// `read_ms` (#661, rule 88): the state and its read time only. A
    /// newer fetch keeps its state, and a merged PR stays merged.
    /// `asked`: every PR the read asked for, with when it is due again; a
    /// PR with no answer keeps what is stored. Returns how many states
    /// changed.
    pub async fn record_left_states(
        &self,
        asked: Vec<(String, i64)>,
        states: Vec<(String, gic_proto::PrState)>,
        read_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| write::record_left_states(conn, &asked, &states, read_ms))
            .await
    }

    /// A section's PRs whose waiting workflows are due (NEX-89), those
    /// whose shown CI needs the read first, at most `limit`. A head that
    /// this process checked late enough is not due again because of a later
    /// update of its PR, such as a comment (#713).
    pub async fn waiting_due(
        &self,
        section_key: String,
        limit: usize,
        now_ms: i64,
    ) -> Result<Vec<WaitingDue>> {
        let host = self.account().host.clone();
        let mut due = self
            .read(move |conn| read::waiting_due(conn, &host, &section_key, limit, now_ms))
            .await?;
        let settled = self.settled();
        due.retain(|d| !d.early || settled.get(&d.node_id) != Some(&d.head_sha));
        Ok(due)
    }

    /// The repos of my world: every repo with a PR in a section (NEX-48).
    pub async fn world_repos(&self, since_ms: i64) -> Result<Vec<u64>> {
        self.read(move |conn| read::world_repos(conn, since_ms))
            .await
    }

    /// The repos of my world with their names (NEX-321).
    pub async fn world_named(&self, since_ms: i64) -> Result<Vec<(u64, Option<String>)>> {
        self.read(move |conn| read::world_named(conn, since_ms))
            .await
    }

    /// Of the config's repos, those whose events were never read
    /// (NEX-337).
    pub async fn unsynced_names(&self, names: Vec<String>) -> Result<u64> {
        self.read(move |conn| read::unsynced_names(conn, &names))
            .await
    }

    /// Repos of my world that never had an event sync (NEX-162).
    pub async fn unsynced_world(&self, since_ms: i64) -> Result<u64> {
        self.read(move |conn| read::unsynced_world(conn, since_ms))
            .await
    }

    /// The start of the newest event read that succeeded (NEX-353).
    pub async fn last_event_success(&self) -> Result<Option<i64>> {
        self.read(|conn| read::last_event_success(conn)).await
    }

    /// The repos of `world` whose last event or landing read failed, by
    /// any process (#670).
    pub async fn failing_repos(&self, world: Vec<u64>) -> Result<usize> {
        self.read(move |conn| read::failing_repos(conn, &world))
            .await
    }

    /// How a section's last sync ended, by any process, without its rows
    /// (#670). `None`: never tried.
    pub async fn section_status(&self, section_key: String) -> Result<Option<SyncStatus>> {
        self.read(move |conn| read::sync_status(conn, &section_key))
            .await
    }

    /// The start of the newest event read, good or failed (#670): when a
    /// process last asked the host for my world.
    pub async fn last_event_attempt(&self) -> Result<Option<i64>> {
        self.read(|conn| read::last_event_attempt(conn)).await
    }

    /// The repos with a PR in a section (NEX-106).
    pub async fn section_repos(&self) -> Result<Vec<u64>> {
        self.read(|conn| read::section_repos(conn)).await
    }

    /// Record that these repos are in my world now. Never pass a repo that
    /// is only in the world by its stay: it would renew its own stay.
    pub async fn mark_world(&self, repos: Vec<u64>, now_ms: i64) -> Result<()> {
        self.call(move |conn| write::mark_world(conn, &repos, now_ms))
            .await
    }

    /// Store what one world sync learned of the `[changes] repos`
    /// (NEX-312). See [`write::record_config_lookups`].
    pub async fn record_config_lookups(
        &self,
        config: Vec<String>,
        found: Vec<String>,
        not_found: Vec<(String, i64)>,
    ) -> Result<()> {
        self.call(move |conn| write::record_config_lookups(conn, &config, &found, &not_found))
            .await
    }

    /// The `[changes] repos` GitHub did not find, with when gic looked
    /// (NEX-312).
    pub async fn config_not_found(&self) -> Result<Vec<(String, i64)>> {
        self.read(|conn| read::config_not_found(conn)).await
    }

    /// A cached repo's ID by `owner/repo`.
    pub async fn repo_id(&self, full_name: String) -> Result<Option<u64>> {
        self.read(move |conn| read::repo_id(conn, &full_name)).await
    }

    /// A cached repo by a name it has or had (ADR 0006).
    pub async fn named_repo(&self, full_name: String) -> Result<Option<read::NamedRepo>> {
        self.read(move |conn| read::named_repo(conn, &full_name))
            .await
    }

    /// Replace one repo's events and landings with the ones in the cache
    /// file `fresh`, in one transaction (NEX-92). Returns the events and
    /// landed commits now stored for the repo.
    pub async fn swap_repo_history(
        &self,
        fresh: PathBuf,
        repo_db_id: u64,
    ) -> Result<(usize, usize)> {
        self.call(move |conn| write::swap_repo_history(conn, &fresh, repo_db_id))
            .await
    }

    /// The owner this cache was built for: its account, login and scopes.
    pub async fn owner(&self) -> Result<Owner> {
        let account = self.account.clone();
        self.read(move |conn| {
            let meta = |key: &str| -> Result<String> {
                conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
                    .map_err(|e| Error::cache("read the owner", e))
            };
            Ok(Owner {
                account,
                login: meta("login")?,
                scopes: meta("scopes")?,
            })
        })
        .await
    }

    /// Every stored repo's visibility, for the trust labels of agent
    /// records (NEX-82). One read; a cache holds a few hundred repos.
    pub async fn visibility(&self) -> Result<crate::records::Visibility> {
        self.read(move |conn| {
            let mut stmt = conn
                .prepare("SELECT repo_db_id, full_name, is_private FROM repos")
                .map_err(|e| Error::cache("read repo visibility", e))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?.unsigned_abs(),
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                })
                .map_err(|e| Error::cache("read repo visibility", e))?;
            let mut vis = crate::records::Visibility::default();
            for row in rows {
                let (id, name, private) =
                    row.map_err(|e| Error::cache("read repo visibility", e))?;
                vis.by_id.insert(id, private);
                vis.by_name.insert(name, private);
            }
            Ok(vis)
        })
        .await
    }

    /// The finished check runs stored for these heads of a repo, from
    /// `check_history` (NEX-386).
    pub async fn check_runs(
        &self,
        repo_db_id: u64,
        heads: Vec<String>,
    ) -> Result<Vec<crate::origin::StoredRun>> {
        self.read(move |conn| read::check_runs(conn, repo_db_id, &heads))
            .await
    }

    /// A stored repo, as a provider would give it.
    pub async fn repo_record(&self, repo_db_id: u64) -> Result<Option<RepoRecord>> {
        self.read(move |conn| {
            conn.query_row(
                "SELECT repo_db_id, node_id, full_name, is_private FROM repos WHERE repo_db_id = ?1",
                [write::to_i64(repo_db_id, "repo ID")?],
                |r| {
                    Ok(RepoRecord {
                        db_id: r.get::<_, i64>(0)?.unsigned_abs(),
                        node_id: r.get(1)?,
                        full_name: r.get(2)?,
                        is_private: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::cache("read a repo", e))
        })
        .await
    }

    pub async fn record_repo(&self, repo: RepoRecord, started_ms: i64) -> Result<()> {
        self.call(move |conn| write::record_repo(conn, &repo, started_ms))
            .await
    }

    /// Store a `[changes] repos` entry a lookup found, already in my
    /// world (NEX-353): the prune keeps it. And the name it was `asked`
    /// for by, which still finds it after a rename.
    pub async fn record_config_repo(
        &self,
        asked: String,
        repo: RepoRecord,
        started_ms: i64,
        now_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| write::record_config_repo(conn, &asked, &repo, started_ms, now_ms))
            .await
    }

    /// Store a repo's name and visibility as the host says them now.
    pub async fn record_repo_now(
        &self,
        repo_db_id: u64,
        now: crate::landed::RepoNow,
        started_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| write::record_repo_now(conn, repo_db_id, now, started_ms))
            .await
    }

    /// Store that the host answers `asked` with this repo, which has
    /// another name now.
    pub async fn record_old_name(
        &self,
        asked: String,
        repo_db_id: u64,
        started_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| write::record_name(conn, &asked, repo_db_id, started_ms))
            .await
    }

    /// A feed of stored events from `since_ms` (NEX-49).
    pub async fn event_feed(
        &self,
        filter: crate::events::Filter,
        window: read::Window,
        world: Vec<u64>,
    ) -> Result<crate::events::Feed> {
        self.read(move |conn| {
            let limit = filter
                .limit
                .clamp(crate::events::FEED_LIMIT, crate::events::MAX_FEED_LIMIT);
            read::event_feed(conn, &filter, window, &world, limit)
        })
        .await
    }

    /// One page of events for an agent, in insertion order after `after`
    /// (NEX-62).
    pub async fn event_page(
        &self,
        filter: crate::events::Filter,
        since_ms: Option<i64>,
        after: Option<i64>,
        world: Vec<u64>,
        limit: usize,
    ) -> Result<crate::events::EventPage> {
        self.event_page_where(filter, since_ms, after, world, limit, None)
            .await
    }

    /// `event_page` with only the rows that pass `pick` (NEX-414).
    pub async fn event_page_where(
        &self,
        filter: crate::events::Filter,
        since_ms: Option<i64>,
        after: Option<i64>,
        world: Vec<u64>,
        limit: usize,
        pick: Option<crate::events::Pick>,
    ) -> Result<crate::events::EventPage> {
        self.read(move |conn| {
            read::event_page(conn, &filter, since_ms, after, &world, limit, pick.as_ref())
        })
        .await
    }

    /// Where one repo's stored events stand.
    pub async fn event_state(&self, repo_db_id: u64) -> Result<crate::events::EventState> {
        self.read(move |conn| read::event_state(conn, repo_db_id))
            .await
    }

    /// Store one repo's event sync, and drop events past the retention.
    pub async fn record_repo_events(
        &self,
        events: crate::events::RepoEvents,
        started_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| write::record_repo_events(conn, &events, started_ms))
            .await
    }

    /// Store a read of one repo's older events (NEX-162). Returns false,
    /// and keeps the stored history state, when that state changed since
    /// the read started.
    pub async fn record_older_events(
        &self,
        older: crate::events::OlderEvents,
        started_ms: i64,
    ) -> Result<bool> {
        self.call(move |conn| write::record_older_events(conn, &older, started_ms))
            .await
    }

    /// Move this process's event-sync claim made until `until_ms` to
    /// `at_ms`, if it is still that one (NEX-162). Returns whether it
    /// moved.
    pub async fn move_events_claim(&self, until_ms: i64, at_ms: i64) -> Result<bool> {
        self.call(move |conn| write::move_scope(conn, "events", until_ms, at_ms))
            .await
    }

    /// Store the newest page of a repo's sync at once (NEX-169).
    /// See [`write::record_events_early`].
    pub async fn record_events_early(
        &self,
        repo_db_id: u64,
        events: Vec<crate::events::EventRecord>,
        started_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| write::record_events_early(conn, repo_db_id, &events, started_ms))
            .await
    }

    /// A failed event sync of one repo; its stored events stay.
    pub async fn record_events_failure(
        &self,
        repo_db_id: u64,
        started_ms: i64,
        error: String,
    ) -> Result<()> {
        self.call(move |conn| write::record_events_failure(conn, repo_db_id, started_ms, &error))
            .await
    }

    /// Where one repo's landed data stands (NEX-50).
    pub async fn landed_work(
        &self,
        repo_db_id: u64,
        from_ms: i64,
        now_ms: i64,
    ) -> Result<crate::landed::LandedWork> {
        self.read(move |conn| read::landed_work(conn, repo_db_id, from_ms, now_ms))
            .await
    }

    /// Store one repo's landed sync. Returns the commit, size and run rows
    /// written.
    pub async fn record_landed(
        &self,
        landed: crate::landed::RepoLanded,
        started_ms: i64,
        now_ms: i64,
    ) -> Result<usize> {
        let repo_db_id = landed.repo_db_id;
        let written = self
            .call(move |conn| {
                let whole = crate::landed::Part::Whole;
                write::record_landed(conn, &landed, whole, started_ms, now_ms)
            })
            .await?;
        // After the commit: the history file reads what was stored, on
        // its own thread. Nothing waits for it (ADR 0037).
        if let Some(history) = self.history.get() {
            history.landed(repo_db_id, now_ms);
        }
        Ok(written)
    }

    /// Store a new repo's landings alone (`Landings::early`), before what
    /// belongs to them is read. The repo is not synced by this, and the
    /// history file waits for the whole read.
    pub(crate) async fn record_early_landings(
        &self,
        landed: crate::landed::RepoLanded,
        started_ms: i64,
        now_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| {
            let part = crate::landed::Part::Landings;
            write::record_landed(conn, &landed, part, started_ms, now_ms)
        })
        .await
    }

    /// A repo's node ID and its pushes to a branch from `from_ms` on whose
    /// PR is to be read, newest first, at most `limit` (founder report
    /// 2026-11-06).
    pub async fn pushes_to_read(
        &self,
        repo_db_id: u64,
        from_ms: i64,
        now_ms: i64,
        limit: usize,
    ) -> Result<(String, Vec<crate::events::PushToRead>)> {
        self.read(move |conn| read::pushes_to_read(conn, repo_db_id, from_ms, now_ms, limit))
            .await
    }

    /// Store what the events sync read of each push's PR, the pushes
    /// that failed alone (a strike each) and the pushes held for others'
    /// failure (no strike). Returns the rows that changed what a feed
    /// shows.
    pub async fn record_push_prs(
        &self,
        repo_db_id: u64,
        reads: Vec<crate::events::PushPr>,
        failed: Vec<String>,
        held: Vec<String>,
        read_at_ms: i64,
    ) -> Result<usize> {
        self.call(move |conn| {
            write::record_push_prs(conn, repo_db_id, &reads, &failed, &held, read_at_ms)
        })
        .await
    }

    /// A failed landed sync of one repo; what it stored stays.
    pub async fn record_landed_failure(
        &self,
        repo_db_id: u64,
        started_ms: i64,
        error: String,
    ) -> Result<()> {
        self.call(move |conn| write::record_landed_failure(conn, repo_db_id, started_ms, &error))
            .await
    }

    /// What landed in my world from `since_ms` on (NEX-50).
    /// `facts`: also the window's facts (`Feed::facts`), which cost a
    /// read of every run in the window and of each branch; `now_ms`
    /// decides whether a branch's CI history may have expired.
    pub async fn landed_feed(
        &self,
        filter: crate::landed::Filter,
        since_ms: i64,
        now_ms: i64,
        world: Vec<u64>,
        facts: bool,
    ) -> Result<crate::landed::Feed> {
        let window = Window {
            since_ms: Some(since_ms),
            after: None,
            marks: Default::default(),
            now_ms,
            people: None,
        };
        self.landed_feed_in(filter, window, world, facts).await
    }

    /// `landed_feed` over a window (NEX-380): `since_ms` (`None`: all of
    /// `landed::REACH`), only the landings mapped after `after`, and each
    /// repo's mark, whose later landings are new.
    pub async fn landed_feed_in(
        &self,
        filter: crate::landed::Filter,
        window: Window,
        world: Vec<u64>,
        facts: bool,
    ) -> Result<crate::landed::Feed> {
        self.read(move |conn| {
            let limit = filter
                .limit
                .clamp(crate::landed::FEED_LIMIT, crate::landed::MAX_FEED_LIMIT);
            read::landed_feed(conn, &filter, &window, &world, limit, facts)
        })
        .await
    }

    /// The stored runs of one landing (NEX-290). A landing the cache
    /// does not hold answers with no runs and an unknown CI.
    pub async fn landing_runs(
        &self,
        repo: String,
        oid: String,
    ) -> Result<crate::landed::LandingRuns> {
        self.read(move |conn| read::landing_runs(conn, repo, oid))
            .await
    }

    /// What is stored about commit `oid` of a repo: the PRs whose merge
    /// commit it is, what its landing links and where it stands (NEX-234
    /// part 2).
    pub async fn stored_commit(
        &self,
        repo_db_id: u64,
        oid: String,
    ) -> Result<crate::xray::line::StoredCommit> {
        self.read(move |conn| read::stored_commit(conn, repo_db_id, &oid))
            .await
    }

    /// The attempt of a run the cache holds, and whether it ended.
    pub async fn run_attempt(&self, repo: String, run_id: u64) -> Result<Option<(u32, bool)>> {
        self.read(move |conn| read::run_attempt(conn, &repo, run_id))
            .await
    }

    /// Store the failed jobs of one attempt of a run (NEX-304), if that is
    /// the attempt stored, it ended, and each job did. `jobs`: all of its
    /// jobs, from a read that started when the attempt had ended.
    pub async fn record_run_jobs(
        &self,
        repo: String,
        run_id: u64,
        attempt: u32,
        jobs: std::sync::Arc<Vec<crate::rerun::JobInfo>>,
    ) -> Result<bool> {
        self.call(move |conn| write::record_run_jobs(conn, &repo, run_id, attempt, &jobs))
            .await
    }

    /// Claim the shared event sync until `until_ms` (ADR 0015's claim, for
    /// the scope `events`). `force`: the user asked (`r`), as for a
    /// section's `claim_sync` (NEX-172).
    pub async fn claim_events(&self, now_ms: i64, until_ms: i64, force: bool) -> Result<bool> {
        self.call(move |conn| write::claim_scope(conn, "events", now_ms, until_ms, force))
            .await
    }

    /// Give back the event-sync claim made until `until_ms`, if it is
    /// still that one (NEX-96).
    pub async fn release_events(&self, until_ms: i64) -> Result<()> {
        self.call(move |conn| write::release_scope(conn, "events", until_ms))
            .await
    }

    /// Move this process's claim of a section's sync, made until `held_ms`,
    /// to `until_ms`, if it is still that one (NEX-149): renewed while the
    /// sync runs, set back when it ends. Returns whether it moved.
    pub async fn move_sync_claim(
        &self,
        section_key: String,
        held_ms: i64,
        until_ms: i64,
    ) -> Result<bool> {
        self.call(move |conn| {
            write::move_scope(conn, &write::section_scope(&section_key), held_ms, until_ms)
        })
        .await
    }

    /// Give back a section's sync claim made until `until_ms`, if it is
    /// still that one (NEX-96).
    pub async fn release_sync(&self, section_key: String, until_ms: i64) -> Result<()> {
        self.call(move |conn| {
            write::release_scope(conn, &write::section_scope(&section_key), until_ms)
        })
        .await
    }

    /// Store a PR's diff, replacing the old one (NEX-29).
    /// `started_ms` is when the fetch started: it orders the writes, as
    /// for every other fetch (NEX-53).
    pub async fn record_pr_diff(
        &self,
        id: PrId,
        started_ms: i64,
        diff: crate::diff::PrDiff,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| write::record_pr_diff(conn, &host, &id, started_ms, &diff))
            .await
    }

    /// A PR's stored diff, or `None` if never fetched.
    pub async fn get_pr_diff(&self, id: PrId) -> Result<Option<crate::diff::PrDiff>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::get_pr_diff(conn, &host, &id))
            .await
    }

    /// Who reviewed merged PRs that touched the PR's files, from stored
    /// history (#676). No host read.
    pub async fn path_history(&self, id: PrId) -> Result<crate::review::PathHistory> {
        let host = self.account.host.clone();
        self.read(move |conn| read::path_history(conn, &host, &id))
            .await
    }

    /// Store the viewer's Viewed marks on a PR's files (NEX-156).
    /// `started_ms` orders the writes. A cut read of the stored head
    /// keeps the marks it did not read (#931).
    pub async fn record_pr_viewed(
        &self,
        id: PrId,
        started_ms: i64,
        viewed: crate::diff::ViewedFiles,
    ) -> Result<()> {
        self.record_pr_viewed_and_files(id, started_ms, viewed, None, Vec::new())
            .await
    }

    /// Store the Viewed marks and the file list of one read in one
    /// transaction (#931): a reader sees both or neither. `sent`: the
    /// paths whose marks the user just sent. A cut read that does not
    /// give one of them leaves its mark unknown, not the mark from
    /// before the send.
    pub async fn record_pr_viewed_and_files(
        &self,
        id: PrId,
        started_ms: i64,
        viewed: crate::diff::ViewedFiles,
        files: Option<crate::files::FileList>,
        sent: Vec<String>,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| {
            write::record_pr_viewed(conn, &host, &id, started_ms, &viewed, files.as_ref(), &sent)
        })
        .await
    }

    /// A PR's stored Viewed marks, or `None` if never read (NEX-156).
    pub async fn get_pr_viewed(&self, id: PrId) -> Result<Option<crate::diff::ViewedFiles>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::get_pr_viewed(conn, &host, &id))
            .await
    }

    /// Store PRs' changed files by node ID, each replacing the PR's
    /// stored list unless that one is newer or longer for the same head
    /// (NEX-173). Returns how many were stored.
    pub async fn record_pr_files(
        &self,
        lists: Vec<(String, crate::files::FileList)>,
    ) -> Result<usize> {
        self.call(move |conn| write::record_pr_files(conn, &lists))
            .await
    }

    /// Store a PR's commit list (NEX-33), unless the stored one is newer,
    /// or longer for the same head. Returns whether it was stored.
    pub async fn record_pr_commits(&self, id: PrId, list: crate::xray::CommitList) -> Result<bool> {
        let host = self.account.host.clone();
        self.call(move |conn| write::record_pr_commits(conn, &host, &id, &list))
            .await
    }

    /// Store one commit's files (NEX-33). See [`write::record_commit_files`].
    pub async fn record_commit_files(
        &self,
        repo_db_id: u64,
        oid: String,
        files: crate::xray::CommitFiles,
    ) -> Result<bool> {
        self.call(move |conn| write::record_commit_files(conn, repo_db_id, &oid, &files))
            .await
    }

    /// Store a compare of two versions of a PR (NEX-233). See
    /// [`write::record_version_compare`].
    pub async fn record_version_compare(
        &self,
        id: PrId,
        compare: crate::xray::compare::Compare,
    ) -> Result<bool> {
        let host = self.account.host.clone();
        self.call(move |conn| write::record_version_compare(conn, &host, &id, &compare))
            .await
    }

    /// Store line counts of a stored compare's files (NEX-233). See
    /// [`write::record_compare_counts`].
    pub async fn record_compare_counts(
        &self,
        id: PrId,
        a: String,
        b: String,
        files: Vec<(
            usize,
            crate::xray::compare::CompareFile,
            crate::xray::compare::Lines,
        )>,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| write::record_compare_counts(conn, &host, &id, &a, &b, &files))
            .await
    }

    /// A stored compare of two versions of a PR (NEX-233), by their heads.
    pub async fn version_compare(
        &self,
        id: PrId,
        a: String,
        b: String,
    ) -> Result<Option<crate::xray::compare::Compare>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::version_compare(conn, &host, &id, &a, &b))
            .await
    }

    /// One commit's files with their patches (NEX-258); `None` when its
    /// list was not stored with them. See [`read::commit_patches`].
    pub async fn commit_patches(
        &self,
        repo_db_id: u64,
        oid: String,
    ) -> Result<Option<crate::xray::CommitFiles>> {
        self.read(move |conn| read::commit_patches(conn, repo_db_id, &oid))
            .await
    }

    /// A PR's stored commit list and its commits' files (NEX-33).
    pub async fn xray(&self, id: PrId) -> Result<crate::xray::Stored> {
        let host = self.account.host.clone();
        self.read(move |conn| read::xray(conn, &host, &id)).await
    }

    /// What `:xray path` read about a repo and a path (NEX-234). See
    /// [`write::record_path_facts`]. Returns whether it was stored.
    pub async fn record_path_facts(
        &self,
        path: String,
        facts: crate::xray::path::Facts,
        started_ms: i64,
    ) -> Result<bool> {
        self.call(move |conn| write::record_path_facts(conn, &path, &facts, started_ms))
            .await
    }

    /// One slice of merged PRs read whole (NEX-234). See
    /// [`write::record_merged_slice`].
    pub async fn record_merged_slice(
        &self,
        repo_db_id: u64,
        slice: crate::xray::path::Slice,
    ) -> Result<bool> {
        self.call(move |conn| write::record_merged_slice(conn, repo_db_id, &slice))
            .await
    }

    /// A whole read of a repo's merged PRs for the review wait (#891).
    /// See [`write::record_review_waits`].
    pub async fn record_review_waits(&self, repo_db_id: u64, read: ReviewWaitRead) -> Result<bool> {
        self.call(move |conn| write::record_review_waits(conn, repo_db_id, &read))
            .await
    }

    /// A review wait read that failed or was partial (#891). See
    /// [`write::record_review_waits_failed`].
    pub async fn record_review_waits_failed(
        &self,
        repo_db_id: u64,
        branch: String,
        code: &'static str,
        read_ms: i64,
    ) -> Result<bool> {
        self.call(move |conn| {
            write::record_review_waits_failed(conn, repo_db_id, &branch, code, read_ms)
        })
        .await
    }

    /// How long the repo's merged PRs into `branch` waited for a first
    /// review (#891), as stored: the read `get_pr` makes for a PR that
    /// waits for review.
    pub async fn review_wait(
        &self,
        repo_db_id: u64,
        branch: String,
    ) -> Result<crate::review_wait::Wait> {
        self.read(move |conn| read::review_wait(conn, repo_db_id, &branch))
            .await
    }

    /// When the repo's last review wait read started (#891). `None`:
    /// never.
    pub async fn review_wait_read_ms(&self, repo_db_id: u64) -> Result<Option<i64>> {
        self.read(move |conn| read::review_wait_read_ms(conn, repo_db_id))
            .await
    }

    /// A merged PR that Landed does not hold, as the read of its first
    /// release asks for it (#42). `None`: Landed holds it, it did not
    /// merge, or its merge commit or time is not known.
    pub async fn first_release_target(
        &self,
        id: PrId,
    ) -> Result<Option<crate::first_release::Target>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::first_release_target(conn, &host, &id))
            .await
    }

    /// The first release of a merged PR (#42). See
    /// [`write::record_first_release`].
    pub async fn record_first_release(
        &self,
        id: PrId,
        merge_oid: String,
        first: crate::first_release::FirstRelease,
    ) -> Result<()> {
        self.call(move |conn| write::record_first_release(conn, &id, &merge_oid, &first))
            .await
    }

    /// A PR's base drift read (NEX-387). See [`write::record_drift`].
    pub async fn record_drift(&self, id: PrId, facts: crate::drift::Facts) -> Result<bool> {
        self.call(move |conn| write::record_drift(conn, &id, &facts))
            .await
    }

    /// A failed base drift read (NEX-387). See
    /// [`write::record_drift_failed`].
    pub async fn record_drift_failed(
        &self,
        id: PrId,
        code: &str,
        at_ms: i64,
        head: &str,
        base: &str,
    ) -> Result<bool> {
        let (code, head, base) = (code.to_owned(), head.to_owned(), base.to_owned());
        self.call(move |conn| write::record_drift_failed(conn, &id, &code, at_ms, (&head, &base)))
            .await
    }

    /// A failed read of the merged PRs after a good compare (NEX-410).
    /// See [`write::record_drift_prs_failed`].
    pub async fn record_drift_prs_failed(&self, id: PrId, code: &str, at_ms: i64) -> Result<bool> {
        let code = code.to_owned();
        self.call(move |conn| write::record_drift_prs_failed(conn, &id, &code, at_ms))
            .await
    }

    /// The merge times stored whole for a repo's `branch` (NEX-234).
    pub async fn merged_window(
        &self,
        repo_db_id: u64,
        branch: String,
    ) -> Result<Option<crate::xray::path::Window>> {
        self.read(move |conn| {
            conn.query_row(
                "SELECT from_ms, to_ms, fetched_at_ms FROM merged_windows
                 WHERE repo_db_id = ?1 AND branch = ?2",
                rusqlite::params![write::to_i64(repo_db_id, "repo ID")?, branch],
                |r| {
                    Ok(crate::xray::path::Window {
                        from_ms: r.get(0)?,
                        to_ms: r.get(1)?,
                        fetched_at_ms: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::cache("read the merged window", e))
        })
        .await
    }

    /// `:xray path` as stored now (NEX-234).
    pub async fn xray_path(
        &self,
        ask: crate::xray::path::Ask,
        now_ms: i64,
    ) -> Result<crate::xray::path::View> {
        let host = self.account.host.clone();
        self.read(move |conn| {
            let from = now_ms - ask.since_ms;
            let stored = read::path_stored(conn, &host, &ask.repo, &ask.path, from)?;
            Ok(crate::xray::path::build(&ask, &stored, now_ms))
        })
        .await
    }

    /// Why a section's last file-list read failed; `None` after a good
    /// read (NEX-173).
    pub async fn record_files_error(
        &self,
        section_key: String,
        error: Option<String>,
    ) -> Result<()> {
        self.call(move |conn| write::record_files_error(conn, &section_key, error.as_deref()))
            .await
    }

    /// Open PRs of a section whose file list is due, at most `limit`, by
    /// node ID (NEX-173).
    pub async fn files_due(&self, section_key: String, limit: usize) -> Result<Vec<String>> {
        self.read(move |conn| read::files_due(conn, &section_key, limit))
            .await
    }

    /// The overlap map of my world's open PRs, or of one repo's (NEX-173).
    pub async fn overlap(&self, repo: Option<u64>, now_ms: i64) -> Result<crate::overlap::Map> {
        let host = self.account.host.clone();
        self.read(move |conn| read::overlap_map(conn, &host, repo, None, now_ms))
            .await
    }

    /// The overlap map of the repos `scope` holds (NEX-321).
    pub async fn overlap_in(
        &self,
        scope: std::sync::Arc<crate::scope::Scope>,
        now_ms: i64,
    ) -> Result<crate::overlap::Map> {
        let host = self.account.host.clone();
        self.read(move |conn| read::overlap_map(conn, &host, None, Some(&scope), now_ms))
            .await
    }

    /// Store blobs read for syntax colour (NEX-72).
    pub async fn record_blobs(
        &self,
        started_ms: i64,
        blobs: Vec<(String, crate::diff::Blob)>,
    ) -> Result<()> {
        self.call(move |conn| write::record_blobs(conn, started_ms, &blobs))
            .await
    }

    /// Repos of `ids` whose CI retention was not read since `checked_before_ms`,
    /// at most `limit`, with their `owner/name` (NEX-75).
    pub async fn retention_due(
        &self,
        ids: Vec<u64>,
        checked_before_ms: i64,
        limit: usize,
    ) -> Result<Vec<(u64, String)>> {
        self.read(move |conn| read::retention_due(conn, &ids, checked_before_ms, limit))
            .await
    }

    /// A repo's CI retention as read at `checked_ms`.
    pub async fn record_retention(
        &self,
        repo_db_id: u64,
        retention: crate::ci::Retention,
        checked_ms: i64,
    ) -> Result<()> {
        self.call(move |conn| write::record_retention(conn, repo_db_id, retention, checked_ms))
            .await
    }

    /// Stored blobs among `oids`.
    pub async fn get_blobs(&self, oids: Vec<String>) -> Result<Vec<(String, crate::diff::Blob)>> {
        self.read(move |conn| read::get_blobs(conn, &oids)).await
    }

    /// Store what changed since the viewer's review of one PR (NEX-38).
    pub async fn record_since_review(
        &self,
        id: PrId,
        started_ms: i64,
        changes: crate::review::SinceReview,
    ) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| write::record_since_review(conn, &host, &id, started_ms, &changes))
            .await
    }

    /// The section's schedule and the account rate hold, from one snapshot.
    /// A section with no row still inherits the account hold.
    pub async fn schedule_state(&self, section_key: String) -> Result<ScheduleState> {
        self.read(move |conn| read::schedule_state(conn, &section_key))
            .await
    }

    /// This cache's random ID, made when it was created (NEX-66).
    pub async fn cache_id(&self) -> Result<String> {
        self.read(|conn| {
            conn.query_row("SELECT value FROM meta WHERE key = 'cache_id'", [], |r| {
                r.get(0)
            })
            .map_err(|e| Error::cache("read the cache ID", e))
        })
        .await
    }

    /// Why a section's last waiting-workflow read failed; `None` after a
    /// good read (NEX-104).
    pub async fn record_waiting_error(
        &self,
        section_key: String,
        error: Option<String>,
    ) -> Result<()> {
        self.call(move |conn| write::record_waiting_error(conn, &section_key, error.as_deref()))
            .await
    }

    /// Why the last read of the section's changes since my reviews
    /// failed (NEX-261); `None`: it did not.
    pub async fn record_since_error(
        &self,
        section_key: String,
        error: Option<String>,
    ) -> Result<()> {
        self.call(move |conn| write::record_since_error(conn, &section_key, error.as_deref()))
            .await
    }

    /// Why the last read of the section's review request times failed
    /// (NEX-261); `None`: it did not.
    pub async fn record_asks_error(
        &self,
        section_key: String,
        error: Option<String>,
    ) -> Result<()> {
        self.call(move |conn| write::record_asks_error(conn, &section_key, error.as_deref()))
            .await
    }

    /// Hold every section's next try until `until_ms` or later (NEX-52).
    pub async fn hold_sections(&self, section_key: String, until_ms: i64) -> Result<()> {
        let write = self.call(move |conn| write::hold_sections(conn, &section_key, until_ms));
        self.holding(until_ms, write).await
    }

    /// Run `write`, which stores a rate limit until `until_ms`, and hold
    /// this process's reads from now on, not from its commit (NEX-188):
    /// the write can wait behind a long one. One that fails holds them
    /// until the limit ends.
    async fn holding(&self, until_ms: i64, write: impl Future<Output = Result<()>>) -> Result<()> {
        self.waiting_hold.fetch_max(until_ms, Ordering::Relaxed);
        write.await?;
        // A longer one that still waits stays.
        let _ =
            self.waiting_hold
                .compare_exchange(until_ms, 0, Ordering::Relaxed, Ordering::Relaxed);
        Ok(())
    }

    /// Hold the world sync and every section until `until_ms` or later
    /// (NEX-183): a rate limit the world sync met, for every process.
    pub async fn hold_events(&self, until_ms: i64) -> Result<()> {
        let write = self.call(move |conn| write::hold_events(conn, until_ms));
        self.holding(until_ms, write).await
    }

    /// The latest rate-limit wait that holds the world sync (NEX-183):
    /// stored (see [`read::world_hold`]), or met by this process and not
    /// stored yet.
    pub async fn world_hold(&self) -> Result<Option<i64>> {
        // Before the read: a write that ends between the two is in it.
        let waiting = self.waiting_hold.load(Ordering::Relaxed);
        let stored = self.read(|conn| read::world_hold(conn)).await?;
        Ok(stored.max((waiting != 0).then_some(waiting)))
    }

    /// Claim the next automatic sync until `until_ms`. See
    /// [`write::claim_sync`].
    pub async fn claim_sync(
        &self,
        section_key: String,
        now_ms: i64,
        until_ms: i64,
        force: bool,
    ) -> Result<bool> {
        self.call(move |conn| write::claim_sync(conn, &section_key, now_ms, until_ms, force))
            .await
    }

    /// A section's PRs (newest update first) together with its freshness.
    pub async fn section(&self, section_key: String, limit: usize) -> Result<SectionView> {
        let host = self.account.host.clone();
        self.read(move |conn| read::section(conn, &host, &section_key, limit))
            .await
    }

    /// Each section's size for its tab (NEX-405). See
    /// [`read::section_sizes`].
    pub async fn section_sizes(&self, keys: Vec<String>, limit: usize) -> Result<Vec<SectionSize>> {
        self.read(move |conn| read::section_sizes(conn, &keys, limit))
            .await
    }

    /// The paths the cache holds for a repo, for `:xray path` completion
    /// (NEX-352): [`read::repo_paths`].
    pub async fn repo_paths(
        &self,
        repo: String,
        keep: usize,
    ) -> Result<Option<(Vec<String>, bool)>> {
        self.read(move |conn| read::repo_paths(conn, &repo, keep))
            .await
    }

    /// What the `:` bar completes values from (NEX-159). See
    /// [`read::completion_values`].
    pub async fn completion_values(&self, now_ms: i64) -> Result<crate::complete::Values> {
        self.read(move |conn| read::completion_values(conn, now_ms))
            .await
    }

    /// The `:ci` board of my PRs and of `world`'s default branches. See
    /// [`read::ci_board`].
    pub async fn ci_board(
        &self,
        world: Vec<u64>,
        scope: Option<std::sync::Arc<crate::scope::Scope>>,
        limit: usize,
        now_ms: i64,
    ) -> Result<crate::ci::CiBoard> {
        let host = self.account.host.clone();
        self.read(move |conn| read::ci_board(conn, &host, &world, scope.as_deref(), limit, now_ms))
            .await
    }

    /// `world`'s default branches now: those red, and what each says. See
    /// [`read::mains`].
    pub async fn mains(&self, world: Vec<u64>, now_ms: i64) -> Result<crate::ci::AllMains> {
        self.read(move |conn| read::mains(conn, &world, now_ms))
            .await
    }

    /// Local search over every cached PR (NEX-32), as of the wall clock.
    /// See [`read::search`].
    pub async fn search(&self, input: String, limit: usize) -> Result<crate::search::Found> {
        self.search_at(input, limit, crate::time::now_ms(), None)
            .await
    }

    /// Local search; `since:` counts back from `now_ms` (NEX-159). A
    /// qualifier with a value it does not take is `Error::Usage`. Under
    /// `scope`, the TUI's (NEX-325), only its repos' rows.
    pub async fn search_at(
        &self,
        input: String,
        limit: usize,
        now_ms: i64,
        scope: Option<std::sync::Arc<crate::scope::Scope>>,
    ) -> Result<crate::search::Found> {
        let host = self.account.host.clone();
        self.read(move |conn| read::search(conn, &host, &input, limit, now_ms, scope.as_deref()))
            .await
    }

    /// How old what a search reads is. See [`read::search_age`].
    pub async fn search_age(
        &self,
        sections: Vec<String>,
        world: Vec<u64>,
    ) -> Result<crate::search::Age> {
        self.read(move |conn| read::search_age(conn, &sections, &world))
            .await
    }

    /// What `:next` is derived from, without the rows' standings. See
    /// [`read::next_inputs`].
    pub async fn next_inputs(&self, limit: usize) -> Result<crate::next::Inputs> {
        self.next_inputs_at(limit, None).await
    }

    /// What `:next` is derived from, with each PR's standing as of
    /// `now_ms` (#883): the session's read, on the cache's reader, never
    /// in a frame. From stored facts only; it asks the host nothing. See
    /// [`read::next_inputs`].
    pub async fn next_inputs_with_standings(
        &self,
        limit: usize,
        now_ms: i64,
    ) -> Result<crate::next::Inputs> {
        self.next_inputs_at(limit, Some(now_ms)).await
    }

    /// What `:next`'s sync reads details by (#963): the rows of my PRs
    /// and of others' PRs I reviewed, and the details of the reviewed
    /// ones (`next::replies_to_read`). Nothing else: no rows that ask my
    /// review, no other details, no standings, links or issues. See
    /// [`read::NextRead::SyncDetails`].
    /// Crate-only (review of #964): a partial `Inputs` must never reach
    /// a view, where missing rows would read as none.
    pub(crate) async fn next_sync_inputs(&self, limit: usize) -> Result<crate::next::Inputs> {
        self.next_read(limit, read::NextRead::SyncDetails).await
    }

    /// YOUR ISSUES' inputs alone (#963): what the sync's issue reads use.
    /// See [`read::next_issues`].
    pub async fn next_issues(&self, limit: usize) -> Result<crate::next::issues::IssueInputs> {
        let host = self.account.host.clone();
        self.read(move |conn| read::next_issues(conn, &host, limit))
            .await
    }

    async fn next_inputs_at(
        &self,
        limit: usize,
        standings_at: Option<i64>,
    ) -> Result<crate::next::Inputs> {
        self.next_read(limit, read::NextRead::All(standings_at))
            .await
    }

    async fn next_read(&self, limit: usize, what: read::NextRead) -> Result<crate::next::Inputs> {
        let host = self.account.host.clone();
        let me = self.login.clone();
        let mut inputs = self
            .read(move |conn| read::next_inputs(conn, &host, limit, what))
            .await?;
        inputs.me = Some(me);
        Ok(inputs)
    }

    /// How many PRs the reader read the stored details of for `:next`
    /// (`read::next_details`), all reads so far: one per PR, also when a
    /// read takes many in one statement (#963).
    #[cfg(test)]
    pub(crate) async fn next_detail_reads(&self) -> Result<i32> {
        self.read(|_| Ok(read::NEXT_DETAIL_KEYS.with(std::cell::Cell::get)))
            .await
    }

    /// The log's pass (NEX-438, ADR 0036): each new fact of what is
    /// followed stored as an event, on the write path, after the writes
    /// before it. See [`write::follow_pass`].
    pub async fn follow_pass(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
    ) -> Result<crate::follow_log::Pass> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.call(move |conn| write::follow_pass(conn, &host, &login, &choices, now_ms))
            .await
    }

    /// Up to which event of the log no process took the news for an alert.
    /// See [`write::log_news_to`].
    pub async fn log_news_to(&self) -> Result<Option<i64>> {
        self.call(|conn| write::log_news_to(conn)).await
    }

    /// The log's news for an alert up to event `upto`, each once over
    /// every process and restart. See [`write::take_log_news`].
    pub async fn take_log_news(&self, upto: i64) -> Result<Vec<crate::follow_log::News>> {
        self.call(move |conn| write::take_log_news(conn, upto))
            .await
    }

    /// The followed PRs whose detail the world sync reads again: those
    /// that no list reads (#928), then listed ones with auto-merge on and
    /// an old detail (#948), claimed for that read: at most `per_sync`, and
    /// `per_hour` in an hour over every process. Each with its node ID.
    /// See [`write::claim_follow_details`].
    pub async fn claim_follow_details(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
        per_sync: usize,
        per_hour: usize,
    ) -> Result<Vec<(PrId, String)>> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.call(move |conn| {
            write::claim_follow_details(conn, &host, &login, &choices, now_ms, per_sync, per_hour)
        })
        .await
    }

    /// The followed open PRs whose list row is newer than their stored
    /// detail (#670). See [`read::follow_details_behind`].
    pub async fn follow_details_behind(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
    ) -> Result<Vec<crate::followed::Behind>> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.read(move |conn| read::follow_details_behind(conn, &host, &login, &choices, now_ms))
            .await
    }

    /// The followed issues whose closing PRs the world sync reads again
    /// (#900), claimed for that read: at most `per_sync`, and `per_hour`
    /// in an hour over every process. Which issues have not ended is read
    /// on the reader thread (it computes their fixes' standings); the
    /// cache thread only claims, and asks again in its transaction. See
    /// [`write::claim_follow_issues`].
    pub async fn claim_follow_issues(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
        per_sync: usize,
        per_hour: usize,
    ) -> Result<Vec<gic_proto::IssueId>> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        let ids = self
            .read(move |conn| {
                write::follow_issues_to_claim(
                    conn, &host, &login, &choices, now_ms, per_sync, per_hour,
                )
            })
            .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let host = self.account.host.clone();
        self.call(move |conn| {
            write::claim_follow_issues(conn, &host, &ids, now_ms, per_sync, per_hour)
        })
        .await
    }

    /// A page of the change log for a reader (`gic next --following`):
    /// news only, after `after` or seen since `since_ms`, at most `limit`.
    /// See [`read::change_log`].
    pub async fn change_log(
        &self,
        after: Option<i64>,
        since_ms: i64,
        limit: usize,
    ) -> Result<crate::follow_log::LogPage> {
        self.read(move |conn| read::change_log(conn, after, since_ms, limit))
            .await
    }

    /// What is followed, with where each stands as of `now_ms` (NEX-438).
    /// See [`read::followed`].
    pub async fn followed(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
    ) -> Result<crate::followed::FollowedView> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        let mut view = self
            .read(move |conn| read::followed(conn, &host, &login, &choices, now_ms))
            .await?;
        let expected = view
            .rows
            .iter_mut()
            .filter_map(|row| match &mut row.waits {
                Some(crate::followed::Waits::MainCi { expected, .. }) => Some(&mut **expected),
                _ => None,
            })
            .collect();
        self.main_ci_with_history(expected, now_ms).await;
        Ok(view)
    }

    /// What is followed, for `gic status` (NEX-440): rows without their
    /// `waits`, and when `:next`'s search for my PRs last read. See
    /// [`read::followed_for_status`].
    pub async fn followed_for_status(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
    ) -> Result<(crate::followed::FollowedView, Option<i64>)> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.read(move |conn| read::followed_for_status(conn, &host, &login, &choices, now_ms))
            .await
    }

    /// Whether `*` on PR `id` mutes it, as of `now_ms` (#865): mine, and
    /// followed by itself by the rule of [`Cache::followed`]. `None`: no
    /// stored fact says who wrote it (#897). See [`read::mine_to_follow`].
    pub async fn mine_to_follow(&self, id: PrId, now_ms: i64) -> Result<Option<bool>> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.read(move |conn| read::mine_to_follow(conn, &host, &login, &id, now_ms))
            .await
    }

    /// The repos of what is followed and has not ended (NEX-438,
    /// `follow.md`, section 2): a followed repo stays in my world until
    /// the change ends. A muted change keeps none. An issue keeps its own
    /// repo and its fix's. Only stored repos: a world sync reads a repo by
    /// its stored name. See [`read::followed_repos`].
    pub async fn followed_repos(
        &self,
        choices: crate::follows::Choices,
        now_ms: i64,
    ) -> Result<Vec<u64>> {
        let host = self.account.host.clone();
        let login = self.login.clone();
        self.read(move |conn| read::followed_repos(conn, &host, &login, &choices, now_ms))
            .await
    }

    /// One PR by stable ID, or `None` if it is not cached. Main CI's
    /// usual time is the cache's: a read that shows it passes the view to
    /// [`Cache::with_main_ci_history`].
    pub async fn get_pr(&self, id: PrId) -> Result<Option<PrView>> {
        let host = self.account.host.clone();
        // Its standing is as of the read (NEX-438).
        let now_ms = crate::time::now_ms();
        self.read(move |conn| read::get_pr(conn, &host, &id, now_ms))
            .await
    }

    /// `view` with main CI's usual time from the history file when the
    /// cache's window holds too few (ADR 0037). Only the reads that show
    /// the number call it: the PR view's, `pr status` and `agent context`;
    /// Following reads it itself. The other readers of a PR never wait for
    /// the file.
    pub async fn with_main_ci_history(&self, mut view: PrView) -> PrView {
        if let Some(expected) = view.main_ci_time.as_mut() {
            self.main_ci_with_history(vec![expected], crate::time::now_ms())
                .await;
        }
        view
    }

    /// `main_ci_from_history` on this account's history file, when the
    /// handle keeps one.
    async fn main_ci_with_history(
        &self,
        expected: Vec<&mut crate::main_ci_time::Expected>,
        now_ms: i64,
    ) {
        let Some(history) = self.history.get() else {
            return;
        };
        main_ci_from_history(
            history.path(),
            &self.account,
            expected,
            now_ms,
            crate::history_file::kept_first_attempts,
        )
        .await;
    }

    /// One stored summary, without its body or full-view data.
    pub async fn get_pr_summary(&self, id: PrId) -> Result<Option<PrSummary>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::get_pr_summary(conn, &host, &id))
            .await
    }

    /// How many times the reader ran each PR read so far, by name
    /// (`get_pr`, `get_pr_summary`, `pr_handle`, `pr_since_review`,
    /// `pr_file_count`, `pr_drift_kind`, `pr_waits_for_review`; #932).
    #[cfg(test)]
    pub(crate) async fn pr_reads(&self) -> Result<std::collections::BTreeMap<&'static str, i32>> {
        self.read(|_| Ok(read::PR_READS.with(|m| m.borrow().clone())))
            .await
    }

    /// What the reads of a PR's commits, files and blobs need to name it
    /// (#932), in one statement. `None` as [`Cache::get_pr`].
    pub async fn pr_handle(&self, id: PrId) -> Result<Option<PrHandle>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::pr_handle(conn, &host, &id))
            .await
    }

    /// A PR's summary and its stored changes since my review (#932):
    /// `PrView::since_review`, without the whole view.
    pub async fn pr_since_review(
        &self,
        id: PrId,
    ) -> Result<WithSummary<Option<crate::review::SinceReview>>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::pr_since_review(conn, &host, &id))
            .await
    }

    /// A PR's summary, and the length and total of its stored file list
    /// for its head and base (#932): `PrView::files` without the files.
    pub async fn pr_file_count(&self, id: PrId) -> Result<WithSummary<Option<(u64, u64)>>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::pr_file_count(conn, &host, &id))
            .await
    }

    /// A PR's summary and what its stored base drift is (#932):
    /// `PrView::drift` without the counts.
    pub async fn pr_drift_kind(&self, id: PrId) -> Result<WithSummary<Option<DriftKind>>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::pr_drift_kind(conn, &host, &id))
            .await
    }

    /// A PR's summary and whether it waits for a review (#932): whether
    /// [`Cache::get_pr`] fills `PrView::review_wait`, as of the same
    /// clock.
    pub async fn pr_waits_for_review(&self, id: PrId) -> Result<WithSummary<bool>> {
        let host = self.account.host.clone();
        // As `get_pr`: its standing is as of the read.
        let now_ms = crate::time::now_ms();
        self.read(move |conn| read::pr_waits_for_review(conn, &host, &id, now_ms))
            .await
    }

    /// Only the stored facts used by the preview, in one read snapshot.
    pub async fn get_pr_preview(&self, id: PrId) -> Result<Option<PrPreview>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::get_pr_preview(conn, &host, &id))
            .await
    }

    /// Preview facts by repo and number, scoped to this account.
    pub async fn get_pr_preview_by_number(
        &self,
        full_name: String,
        number: u64,
    ) -> Result<Option<PrPreview>> {
        let host = self.account.host.clone();
        self.read(
            move |conn| match read::find_pr(conn, &host, &full_name, number)? {
                Some(id) => read::get_pr_preview(conn, &host, &id),
                None => Ok(None),
            },
        )
        .await
    }

    /// The first of `wants` whose stored detail is missing or older than
    /// its list row, or wanted by number and not stored at all, and how
    /// to read it: the prefetch's next PR (NEX-94, NEX-381). PRs in `skip`
    /// are passed over: another fetch reads them.
    pub async fn prefetch_pick(
        &self,
        wants: Vec<PrefetchWant>,
        skip: Vec<PrId>,
    ) -> Result<Option<(PrefetchWant, PrefetchRead)>> {
        let host = self.account.host.clone();
        self.read(move |conn| {
            read::prefetch_pick(conn, &host, &wants, &skip).map(|rows| rows.into_iter().next())
        })
        .await
    }

    /// At most three missing or old details, in wanted order, or one PR
    /// to read by number (NEX-381): it ends a batch. One narrow cache
    /// read; duplicate and foreign-host IDs, and those in `skip`, are
    /// passed over.
    pub async fn prefetch_picks(
        &self,
        wants: Vec<PrefetchWant>,
        skip: Vec<PrId>,
    ) -> Result<Vec<(PrefetchWant, PrefetchRead)>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::prefetch_pick(conn, &host, &wants, &skip))
            .await
    }

    /// Missing or changed details, and the selected row's full-detail time.
    /// The caller applies its age policy only to that selected row.
    pub async fn prefetch_plan(
        &self,
        wants: Vec<PrefetchWant>,
        skip: Vec<PrId>,
        selected: Option<PrefetchWant>,
    ) -> Result<PrefetchPlan> {
        let host = self.account.host.clone();
        self.read(move |conn| read::prefetch_plan(conn, &host, &wants, &skip, selected.as_ref()))
            .await
    }

    /// Those of `ids` whose detail `:next` reads again now (#1018): see
    /// [`read::details_due`].
    pub async fn details_due(
        &self,
        ids: Vec<PrId>,
        now_ms: i64,
    ) -> Result<std::collections::HashSet<PrId>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::details_due(conn, &host, ids, now_ms))
            .await
    }

    /// A cached PR's stable ID by `owner/repo` and number.
    pub async fn find_pr(&self, full_name: String, number: u64) -> Result<Option<PrId>> {
        let host = self.account.host.clone();
        self.read(move |conn| read::find_pr(conn, &host, &full_name, number))
            .await
    }

    /// One PR by `owner/repo` and number, or `None` if it is not cached:
    /// the preview of a landed or activity row. One read job, so a
    /// newer selection can skip it while it waits.
    pub async fn get_pr_by_number(&self, full_name: String, number: u64) -> Result<Option<PrView>> {
        let host = self.account.host.clone();
        let now_ms = crate::time::now_ms();
        self.read(
            move |conn| match read::find_pr(conn, &host, &full_name, number)? {
                Some(id) => read::get_pr(conn, &host, &id, now_ms),
                None => Ok(None),
            },
        )
        .await
    }

    /// Record that the user opened a PR; retention keeps it longer.
    pub async fn mark_opened(&self, id: PrId, now_ms: i64) -> Result<()> {
        let host = self.account.host.clone();
        self.call(move |conn| write::mark_opened(conn, &host, &id, now_ms))
            .await
    }

    /// Forget sections that are not in `sections` (the configured keys)
    /// and issue tabs that are not kept (`keep_issue_tabs`), then delete
    /// PRs (and issues) that are in no section (tab) and were not fetched
    /// or opened within the retention window (NEX-36), except those the
    /// change log holds as followed (#867). Returns the number deleted.
    pub async fn prune(&self, now_ms: i64, sections: Vec<String>) -> Result<usize> {
        let tabs = self.kept_tabs.get().cloned().unwrap_or_default();
        self.call(move |conn| write::prune(conn, now_ms, &sections, &tabs))
            .await
    }

    /// `prune`, at most once a day across processes (NEX-53). The
    /// history file, when kept, takes every repo's landings first (ADR
    /// 0037): the prune deletes landings older than the cache keeps. Its
    /// failure is logged and does not stop the prune.
    pub async fn prune_if_due(&self, now_ms: i64, sections: Vec<String>) -> Result<Option<usize>> {
        if !self.before_prune(write::LAST_PRUNE, now_ms).await? {
            return Ok(None);
        }
        let tabs = self.kept_tabs.get().cloned().unwrap_or_default();
        self.call(move |conn| write::prune_if_due(conn, now_ms, &sections, &tabs))
            .await
    }

    /// Remove the old events at most once a day, after a world sync: a run
    /// that syncs no section prunes nothing else (#1017).
    pub async fn prune_events_if_due(&self, now_ms: i64) -> Result<Option<usize>> {
        if !self.before_prune(write::LAST_EVENT_PRUNE, now_ms).await? {
            return Ok(None);
        }
        self.call(move |conn| write::prune_events_if_due(conn, now_ms))
            .await
    }

    /// Whether the prune `key` names is due. If so, the history file, when
    /// kept, is written first.
    async fn before_prune(&self, key: &'static str, now_ms: i64) -> Result<bool> {
        let due = (self.read(move |conn| write::prune_due(conn, key, now_ms))).await?;
        if due && let Some(history) = self.history.get() {
            match history.write_all(now_ms).await {
                Ok(rows) => tracing::info!(rows, "wrote the history file before the prune"),
                Err(e) => tracing::warn!(
                    "cannot write the history file before the prune: {}",
                    e.log_text()
                ),
            }
        }
        Ok(due)
    }
}

/// Whether opening may rebuild a cache this build cannot use as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    Allowed,
    Refused,
}

/// Why an open emptied the cache and built it again (NEX-431).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuilt {
    /// Another cache version: most often a newer gic's, after a downgrade.
    Version,
    /// Another owner: the token's scopes changed.
    Owner,
}

impl Rebuilt {
    /// The header's words at start: the lists are empty until the next
    /// read, and the user must know why.
    pub fn words(self) -> &'static str {
        match self {
            Self::Version => "cache rebuilt for this version; reading GitHub",
            Self::Owner => "cache rebuilt for new scopes; reading GitHub",
        }
    }
}

/// Open, check fit and owner, rebuild if needed and allowed, migrate,
/// record the owner. Says why it rebuilt the file, if it did.
fn open_connection(
    path: &Path,
    owner: &Owner,
    rebuild: Rebuild,
) -> Result<(Connection, Option<Rebuilt>)> {
    if rebuild == Rebuild::Refused && !path.exists() {
        return Err(Error::not_cached(
            "there is no local cache for this account yet",
        ));
    }
    let dir = path.parent().expect("cache path has a parent");
    paths::ensure_private_dir(dir)?;
    #[cfg(test)]
    seed::new_file(path, owner)?;
    open_file(path, owner, rebuild)
}

/// `open_connection` after the checks of the path: what production runs.
fn open_file(
    path: &Path,
    owner: &Owner,
    rebuild: Rebuild,
) -> Result<(Connection, Option<Rebuilt>)> {
    let mut conn = connect(path)?;
    let fit = schema::check_fit(&conn)?;
    let owned = owner_matches(&conn, owner)?;
    let mut rebuilt = None;
    if fit == schema::Fit::Rebuild || !owned {
        // A newer gic's cache is rebuilt too: this build cannot write its
        // newer tables and rules (NEX-53, `docs/specs/cache-schema.md`).
        let why = if owned {
            "another cache version, or a newer gic"
        } else {
            "another account or token scopes"
        };
        if rebuild == Rebuild::Refused {
            return Err(Error::not_cached(format!(
                "the local cache is from {why}: this gic builds it again when it reads GitHub"
            )));
        }
        tracing::warn!(path = %path.display(), "rebuilding the cache: {why}");
        // The owner goes in with the new tables: another process must
        // never see a rebuilt cache without one (NEX-125).
        // The viewer's own decisions stay: no sync brings them back (#645).
        let keep = same_user(&conn, owner)?;
        schema::rebuild(&mut conn, keep, |tx| write_owner(tx, owner))?;
        rebuilt = Some(if owned {
            Rebuilt::Version
        } else {
            Rebuilt::Owner
        });
    }
    // A current cache skips the migration: its foreign key check reads
    // every table (185 ms on a cold 44 MB file, NEX-216).
    let migrated = !schema::is_current(&conn)?;
    if migrated {
        schema::migrate(&mut conn)?;
    }
    write_owner(&conn, owner)?;
    // Statistics only after the fit check: a cache that is refused stays
    // as it was. A new step's index has none yet.
    let grown = grown_tables(&conn)?;
    if migrated || !grown.is_empty() || statistics_due(&conn)? {
        // One transaction: another connection never loads the search
        // indexes' statistics between `optimize` and the forget (NEX-32).
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| Error::cache("begin statistics", e))?;
        tx.execute_batch("PRAGMA optimize = 0x10002;")
            .map_err(|e| Error::cache("optimize", e))?;
        // `optimize` analyzes a table only after it changed about ten
        // times; a grown table is analyzed here, or it stays due (NEX-229).
        for table in &grown {
            tx.execute_batch(&format!("ANALYZE {table};"))
                .map_err(|e| Error::cache("analyze a grown table", e))?;
        }
        forget_index_statistics(&tx)?;
        record_statistics(&tx, &grown)?;
        tx.commit()
            .map_err(|e| Error::cache("commit statistics", e))?;
        // FTS5 keeps its statements prepared with the plans `optimize`
        // gave them; forgotten statistics count only on a new connection
        // (NEX-32).
        drop(conn);
        // SQLite gives its WAL and SHM files the main file's mode (0600);
        // the `database_files_are_private` test guards this.
        return Ok((connect(path)?, rebuilt));
    }
    Ok((conn, rebuilt))
}

/// How old the planner's statistics may get before an open takes them
/// again (NEX-216).
const STATISTICS_MAX_AGE_MS: i64 = 24 * 3_600_000;

/// A number stored in `meta`, if any.
fn meta_number(conn: &Connection, key: &str) -> Result<Option<i64>> {
    let value: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .or_else(schema::none_if_missing)
        .map_err(|e| Error::cache("read statistics marks", e))?;
    Ok(value.and_then(|v| v.parse().ok()))
}

/// Whether this open takes the planner's statistics again, apart from a
/// new schema or a grown table: statistics a day old (or from after a
/// backward clock step), or a file twice the size it had then (a first
/// sync fills an empty cache). Each run analyzes the search indexes
/// again, because `forget_index_statistics` leaves them unanalyzed: 5 to
/// 9 ms on every open, before the first read (NEX-216).
fn statistics_due(conn: &Connection) -> Result<bool> {
    let (Some(at), Some(pages)) = (
        meta_number(conn, "optimized_at_ms")?,
        meta_number(conn, "optimized_pages")?,
    ) else {
        return Ok(true);
    };
    let now = crate::time::now_ms();
    Ok(now - at >= STATISTICS_MAX_AGE_MS
        || at > now + crate::time::CLOCK_STEP_MS
        || used_pages(conn)? >= 2 * pages.max(1))
}

/// Tables that grow apart from the rest of the file. PRs can fill most
/// of it, so events or landed commits can grow 30 times without doubling
/// the pages: statistics taken when one repo had events made landed 30
/// days 26 → 64 ms and the CI board 13 → 34 ms (NEX-223).
const GROWING: &[&str] = &["pull_requests", "events", "landed_commits"];

/// The tables of `GROWING` that took in more rows since gic last analyzed
/// them than their statistics count: they may hold more than twice as
/// many. Each holds rowids that only grow, so the inserts are the rowids
/// above the largest one at that analysis (the mark in `meta`). Never the
/// rowid range: a PR that stays open keeps its low rowid while others
/// come and go, and the range grows with the row count flat (NEX-229).
/// A table with no statistics plans as well as with full ones (NEX-223):
/// it is not due.
fn grown_tables(conn: &Connection) -> Result<Vec<&'static str>> {
    let fail = |e| Error::cache("compare statistics", e);
    let has_stats: bool = conn
        .query_row(
            "SELECT count(*) > 0 FROM sqlite_schema WHERE name = 'sqlite_stat1'",
            [],
            |r| r.get(0),
        )
        .map_err(fail)?;
    if !has_stats {
        return Ok(Vec::new());
    }
    let mut grown = Vec::new();
    for table in GROWING {
        // The first number of a row's `stat` is the table's row count.
        let known: Option<i64> = conn
            .query_row(
                "SELECT max(CAST(stat AS INTEGER)) FROM sqlite_stat1 WHERE tbl = ?1",
                [table],
                |r| r.get(0),
            )
            .map_err(fail)?;
        let Some(known) = known.filter(|n| *n > 0) else {
            continue;
        };
        // A cache from before NEX-229 has no mark: analyze it once.
        let Some(mark) = meta_number(conn, &rowid_key(table))? else {
            grown.push(*table);
            continue;
        };
        if max_rowid(conn, table)? - mark > known {
            grown.push(*table);
        }
    }
    Ok(grown)
}

/// The `meta` key of a `GROWING` table's largest rowid when gic last
/// analyzed it.
fn rowid_key(table: &str) -> String {
    format!("optimized_rowid_{table}")
}

/// A table's largest rowid (one index lookup), 0 when empty.
fn max_rowid(conn: &Connection, table: &str) -> Result<i64> {
    conn.query_row(
        &format!("SELECT coalesce(max(rowid), 0) FROM {table}"),
        [],
        |r| r.get(0),
    )
    .map_err(|e| Error::cache("compare statistics", e))
}

/// Note when and at what size the statistics were taken. A table's mark
/// moves only when this run analyzed it (`analyzed`), or when it has
/// none yet. A daily run where `optimize` analyzes nothing must not move
/// it: a table that grows a little each day would never be due. When
/// `optimize` analyzes a table itself (ten times the rows), the old mark
/// only makes the next analysis come sooner.
fn record_statistics(conn: &Connection, analyzed: &[&str]) -> Result<()> {
    let mut marks = vec![
        ("optimized_at_ms".to_owned(), crate::time::now_ms()),
        ("optimized_pages".to_owned(), used_pages(conn)?),
    ];
    for table in GROWING {
        let key = rowid_key(table);
        if analyzed.contains(table) || meta_number(conn, &key)?.is_none() {
            marks.push((key, max_rowid(conn, table)?));
        }
    }
    for (key, value) in marks {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value.to_string()],
        )
        .map_err(|e| Error::cache("record statistics", e))?;
    }
    Ok(())
}

/// Pages that hold data. A rebuild empties the file in place (NEX-108)
/// and nothing shrinks it: counted whole, a rebuilt 44 MB file never
/// doubles, and its statistics from empty tables waited a day (NEX-223).
fn used_pages(conn: &Connection) -> Result<i64> {
    conn.query_row(
        "SELECT page_count - freelist_count FROM pragma_page_count, pragma_freelist_count",
        [],
        |r| r.get(0),
    )
    .map_err(|e| Error::cache("read page count", e))
}

/// Keep the search indexes' own tables out of the planner's statistics.
/// FTS5 looks up its pages with SQL; statistics taken while an index was
/// nearly empty (a new cache: 2 rows) make every write of that session
/// slow, and slower as the index grows: 3,000 PRs took 11 s instead of
/// 2 s (NEX-32). Without statistics the planner uses the keys. Takes
/// effect on the next connection.
fn forget_index_statistics(conn: &Connection) -> Result<()> {
    let fail = |e| Error::cache("forget search index statistics", e);
    let mut sql = String::new();
    for table in ["sqlite_stat1", "sqlite_stat4"] {
        let exists: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_schema WHERE name = ?1",
                [table],
                |r| r.get(0),
            )
            .map_err(fail)?;
        if exists {
            let shadows = schema::SEARCH_INDEXES
                .iter()
                .map(|i| format!("tbl GLOB '{i}_*'"))
                .collect::<Vec<_>>()
                .join(" OR ");
            sql.push_str(&format!("DELETE FROM {table} WHERE {shadows};"));
        }
    }
    if !sql.is_empty() {
        // `ANALYZE sqlite_schema` loads the statistics again.
        conn.execute_batch(&format!("{sql} ANALYZE sqlite_schema;"))
            .map_err(fail)?;
    }
    Ok(())
}

/// The gate between the reader's jobs and emptying the WAL (NEX-83,
/// #416): fair, so a writer that waits gets it after the read that runs.
pub(super) type WalGate = tokio::sync::RwLock<()>;

/// The size the WAL shrinks back to after a checkpoint (NEX-83). Without
/// it the file stays at its largest size: 5 MB beside a 2.3 MB cache after
/// a few big syncs (live check, 2026-09-28).
pub const WAL_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

/// How long a write waits for another process's lock (#781). One list of
/// 900 changed PRs holds it for 3 s, and for 20 s on a loaded machine.
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A wait longer than this is in the log.
const BUSY_SAID: std::time::Duration = std::time::Duration::from_secs(5);

/// How long one look for the lock waits for the next. SQLite's own wait
/// (`busy_timeout`) looks every 100 ms: between the pages of a burst the
/// lock is free for 4 to 25 ms, so it missed each gap and met them all.
const BUSY_LOOK: std::time::Duration = std::time::Duration::from_millis(2);

thread_local! {
    /// When this thread's wait for the lock began, and whether the log has it.
    static BUSY_SINCE: std::cell::Cell<Option<(std::time::Instant, bool)>> =
        const { std::cell::Cell::new(None) };
}

/// SQLite found the lock taken, `looks` times before in this wait: look
/// again (`true`), until `BUSY_WAIT` is over.
fn look_again(looks: i32) -> bool {
    let now = std::time::Instant::now();
    let (since, said) = BUSY_SINCE
        .get()
        .filter(|_| looks > 0)
        .unwrap_or((now, false));
    let waited = now - since;
    let say = !said && waited >= BUSY_SAID;
    if say {
        tracing::warn!(
            waited_ms = waited.as_millis() as u64,
            "waiting for another gic that writes to the cache"
        );
    }
    BUSY_SINCE.set(Some((since, said || say)));
    if waited >= BUSY_WAIT {
        return false;
    }
    std::thread::sleep(BUSY_LOOK);
    true
}

/// Wait for another process's lock (`look_again`).
pub(super) fn wait_when_busy(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.busy_handler(Some(look_again))
}

/// Switch a file to WAL mode, which it then keeps. The first switch needs
/// the whole file, and SQLite fails it at once when another process has the
/// file open: it does not call the busy handler for it. Commands that start
/// at the same time on a new computer all make the cache. It tries again for
/// `wait`.
pub(crate) fn use_wal(conn: &Connection, wait: std::time::Duration) -> rusqlite::Result<()> {
    let start = std::time::Instant::now();
    loop {
        let done = conn.execute_batch("PRAGMA journal_mode = WAL;");
        match &done {
            Err(e)
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && start.elapsed() < wait =>
            {
                std::thread::sleep(BUSY_LOOK);
            }
            _ => return done,
        }
    }
}

/// Every commit but `triage::durable`'s: a sync can read it again.
/// `fullfsync` first: where the second fails, the first still holds.
const USUAL_DURABILITY: &str = "PRAGMA fullfsync = OFF; PRAGMA synchronous = NORMAL;";

/// A checkpoint moves what a durable commit stored into the file, and then
/// the WAL is restarted, truncated or deleted (#645): on macOS the drive
/// must write both out before that. On every connection that can
/// checkpoint, also by closing last.
const DURABLE_CHECKPOINTS: &str = "PRAGMA checkpoint_fullfsync = ON;";

fn connect(path: &Path) -> Result<Connection> {
    create_private_file(path)?;
    let mut conn = Connection::open(path).map_err(|e| Error::cache("open", e))?;
    wait_when_busy(&mut conn).map_err(|e| Error::cache("set the busy wait", e))?;
    use_wal(&conn, BUSY_WAIT).map_err(|e| Error::cache("switch to WAL mode", e))?;
    // `secure_delete`: a deleted row's text is overwritten, not left in
    // free pages; the cache holds private-repo text (NEX-83).
    conn.execute_batch(&format!(
        "{USUAL_DURABILITY}
         {DURABLE_CHECKPOINTS}
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA journal_size_limit = {WAL_LIMIT_BYTES};
         PRAGMA secure_delete = ON;"
    ))
    .map_err(|e| Error::cache("set pragmas", e))?;
    Ok(conn)
}

/// The reader's page cache, in KiB (#722). SQLite's default is 2 MB. On a
/// 48 MB cache (`an_old_busy_cache_reads_fast`, quiet machine, best of
/// 20, two rounds) 16 MB made most reads 4 to 17 % faster (activity of
/// one day 12.1 → 10.1 ms, CI board 36 → 32 ms) and the process 19 MB
/// larger; 64 MB gave little more for 47 MB. Only the reader: it does the
/// large window reads, and each connection has its own page cache.
const READER_CACHE_KIB: u32 = 16_000;

/// The reader's connection (NEX-187): it refuses writes (`query_only`), so
/// a read job that writes fails instead of racing the writer. In WAL mode
/// it reads the last committed state and never blocks the writer.
fn connect_reader(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path).map_err(|e| Error::cache("open the reader", e))?;
    wait_when_busy(&mut conn).map_err(|e| Error::cache("set the busy wait", e))?;
    conn.execute_batch(&format!(
        "PRAGMA query_only = ON;
         {DURABLE_CHECKPOINTS}
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -{READER_CACHE_KIB};"
    ))
    .map_err(|e| Error::cache("set reader pragmas", e))?;
    Ok(conn)
}

/// Create the file with mode 0600 before SQLite opens it, so SQLite's own
/// files inherit the mode. An existing file is set to 0600.
pub(crate) fn create_private_file(path: &Path) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| Error::io(format!("cannot create {}", path.display()), e))?;
    make_private(path)
}

fn make_private(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|e| Error::io(format!("cannot read {}", path.display()), e))?
            .permissions()
            .mode();
        if mode & 0o777 != 0o600 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| Error::io(format!("cannot protect {}", path.display()), e))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// What a cache was built for: its owner, token scopes and schema
/// version, the things that make `open` rebuild it. One short read.
const BUILT_FOR: &str = "SELECT coalesce((SELECT group_concat(key || '=' || value, ' ')
         FROM (SELECT key, value FROM meta
               WHERE key IN ('host', 'user_db_id', 'scopes', 'cache_version')
               ORDER BY key)), '')
     || ' steps=' || (SELECT user_version FROM pragma_user_version)";

fn built_for(conn: &Connection) -> Result<String> {
    conn.prepare_cached(BUILT_FOR)
        .and_then(|mut q| q.query_row([], |r| r.get(0)))
        .map_err(|e| Error::cache("read what the cache was built for", e))
}

/// Whether the file still holds the cache this connection opened. Another
/// process rebuilds a cache in place, for another owner, token scopes or
/// version; this connection would then read and write the new owner's
/// tables (NEX-125). Once replaced, always replaced.
fn still_ours(conn: &Connection, built: &str, replaced: &AtomicBool) -> Result<()> {
    if !replaced.load(Ordering::Relaxed) {
        if built_for(conn)? == built {
            return Ok(());
        }
        tracing::warn!("another process rebuilt the cache; this handle stops");
        replaced.store(true, Ordering::Relaxed);
    }
    Err(Error::CacheReplaced)
}

fn owner_matches(conn: &Connection, owner: &Owner) -> Result<bool> {
    if !has_meta(conn)? {
        return Ok(true); // a new, empty file
    }
    Ok(same_user(conn, owner)?
        && meta_value(conn, "scopes")?.as_deref() == Some(owner.scopes.as_str()))
}

/// Whether the cache holds rows of this host and user, with any scopes.
fn same_user(conn: &Connection, owner: &Owner) -> Result<bool> {
    Ok(has_meta(conn)?
        && meta_value(conn, "host")?.as_deref() == Some(owner.account.host.domain())
        && meta_value(conn, "user_db_id")?.as_deref()
            == Some(owner.account.user_db_id.to_string().as_str()))
}

fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .or_else(schema::none_if_missing)
        .map_err(|e| Error::cache("read owner", e))
}

fn has_meta(conn: &Connection) -> Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = 'meta'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| Error::cache("inspect schema", e))
}

/// Write the owner's keys that differ. An open of a current cache then
/// takes no write lock: it never waits behind another process's write
/// (NEX-216).
fn write_owner(conn: &Connection, owner: &Owner) -> Result<()> {
    let user_db_id = owner.account.user_db_id.to_string();
    for (key, value) in [
        ("host", owner.account.host.domain()),
        ("user_db_id", user_db_id.as_str()),
        ("login", owner.login.as_str()),
        ("scopes", owner.scopes.as_str()),
    ] {
        let stored: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .or_else(schema::none_if_missing)
            .map_err(|e| Error::cache("read owner", e))?;
        if stored.as_deref() == Some(value) {
            continue;
        }
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )
        .map_err(|e| Error::cache("write owner", e))?;
    }
    Ok(())
}
