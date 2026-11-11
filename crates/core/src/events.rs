//! The event store (NEX-48): what happened in the repos of my world —
//! pushes, force pushes, merges, branch creation and deletion — from
//! GitHub's repository activity (`GET /repositories/{id}/activity`).
//!
//! Research: `docs/research/engineering/19-change-flow-and-correlation.md`.
//! - The activity feed is the only source for the time of a normal push.
//!   Newest first, cursor pages of 100, ETags: a 304 costs no rate limit
//!   (checked 2026-09-26).
//! - Events never change: they are stored once, keyed on the host's ID.
//! - A sync reads pages until it reaches an event it already holds. If it
//!   stops at the page cap first, the store says where its history is
//!   complete from, instead of pretending to be complete.
//! - The pages past the cap are read in later syncs, from the stored
//!   cursor of the next older page, until the history reaches `HISTORY`
//!   (NEX-162). The cursor holds a time and an event ID, so it stays valid
//!   (checked 2026-10-05). Filters were checked too: `ref=<branch>` gives
//!   the same events as the full list on that ref, and microsoft/vscode's
//!   30 days of `main` take 17 pages against about 107 for every ref. The
//!   full list is read all the same: the activity feed shows every ref,
//!   and one history serves both feeds.
//! - Events older than `RETENTION` are removed (founder: 90 days).

use std::time::Duration;

/// Events are kept this long (founder, 2026-09-25).
pub const RETENTION: Duration = Duration::from_secs(90 * 24 * 3600);

/// A sync reads this far back past the newest stored event, for events
/// that GitHub indexes after their time (NEX-60).
pub const OVERLAP: Duration = Duration::from_secs(10 * 60);

/// A repo stays in my world this long after its last PR leaves my
/// sections (NEX-60): its merge is when its events matter most.
pub const STAY: Duration = Duration::from_secs(14 * 24 * 3600);

/// Pages read in one sync of one repo, at most (100 events each).
pub const MAX_PAGES: usize = 10;

/// Each repo's history is read back this far (NEX-162): what `:landed`
/// shows at most.
pub const HISTORY: Duration = crate::landed::REACH;

/// Older pages read for one repo in one sync, at most (NEX-162).
pub const HISTORY_PAGES: usize = 20;

/// While a repo's history is still being read, the next sync of my world
/// comes after this, not after the usual interval (NEX-162).
pub const HISTORY_GAP: Duration = Duration::from_secs(60);

/// One event, as the host reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    /// `activity:<host id>`: stable, never reused.
    pub key: String,
    pub repo_db_id: u64,
    /// `push`, `force_push`, `pr_merge`, `merge_queue_merge`,
    /// `branch_creation`, `branch_deletion`; kept verbatim, also when new.
    pub kind: String,
    /// The full ref, for example `refs/heads/main`.
    pub git_ref: String,
    /// Commits before and after, verbatim (all zeros for none).
    pub before_oid: Option<String>,
    pub after_oid: Option<String>,
    pub actor_login: Option<String>,
    pub actor_db_id: Option<u64>,
    /// The host's timestamp, verbatim.
    pub occurred_at: String,
    pub occurred_at_ms: i64,
}

/// A push to a branch whose PR ngt reads (founder report 2026-11-06):
/// the event, its pushed commit, and its branch without `refs/heads/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushToRead {
    pub event_key: String,
    pub oid: String,
    pub branch: String,
}

/// What the host said of a push's PR when ngt read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushPr {
    pub event_key: String,
    /// The one PR from the pushed branch that holds the commit. `None`:
    /// no such PR, more than one, or the host does not know the commit.
    pub pr: Option<PrRead>,
}

/// A PR as one read found it: its head then, and its size at that head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRead {
    pub number: u64,
    pub head_oid: String,
    /// `None`: the host gave no size.
    pub size: Option<crate::cache::Size>,
}

/// What one read of the pushes' PRs gave (review of #430). What was read
/// stays, also when a later batch fails.
#[derive(Debug, Default)]
pub struct PushPrs {
    /// One answer per push that was read.
    pub reads: Vec<PushPr>,
    /// Pushes that failed alone, in a query of their own, for a reason
    /// the same query meets again: a strike each (`FAILED_AGAIN`).
    pub failed: Vec<String>,
    /// Pushes not read for no fault of their own: in a query that failed
    /// with others, or left when the read gave up. Held an hour, with no
    /// strike (second review of #430).
    pub held: Vec<String>,
    /// The last error met. A rate limit or a refused token ended the
    /// read: the sync stores what was read, then stops. A transient one
    /// (`Error::is_transient`) ended it too: the sync reads no more
    /// pushes, and goes on.
    pub error: Option<crate::Error>,
}

/// The most pushes one repo's sync reads the PR of: 2 queries of 50,
/// 1 point each, as `landed::SIZES_PER_SYNC`. Older pushes get theirs
/// over the next syncs, newest first.
pub const PUSHES_PER_SYNC: usize = crate::landed::SIZES_PER_SYNC;

/// Pushes read with no PR are read again together, once an hour per
/// repo, while they are younger than `NO_PR_FOR`: a PR is often opened
/// after its first push. The host gives no PR for a commit of a
/// squash-merged or closed PR, so an older push is not asked again,
/// unless a later read on its branch finds a PR.
pub const NO_PR_AGAIN: Duration = Duration::from_secs(3600);
pub const NO_PR_FOR: Duration = Duration::from_secs(24 * 3600);

/// A push whose read failed is read again after 1 hour, then after
/// 6 hours, then never (review of #430): one bad push must not cost a
/// query each sync. Only a push that fails alone takes a strike. A PR
/// first found on its branch reads it again.
pub const FAILED_AGAIN: [Duration; 2] = [Duration::from_secs(3600), Duration::from_secs(6 * 3600)];

/// A push held for others' failure waits this long, apart from its
/// strikes: a hold neither adds a strike nor restarts a strike's wait
/// (second review of #430).
pub const HELD_FOR: Duration = Duration::from_secs(3600);

/// Refs GitHub's merge queue makes for its own checks. They have no PR
/// of their own, so their pushes are not read.
pub const MERGE_QUEUE_REFS: &str = "refs/heads/gh-readonly-queue/";

/// One answer of the activity feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityPage {
    /// Nothing new since the ETag.
    NotModified,
    Page {
        /// Newest first.
        events: Vec<EventRecord>,
        /// Cursor of the next, older page.
        next: Option<String>,
        etag: Option<String>,
    },
}

/// What one repo's sync stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoEvents {
    pub repo_db_id: u64,
    /// Newest first. Empty on 304.
    pub events: Vec<EventRecord>,
    /// The first page's ETag, for the next poll.
    pub etag: Option<String>,
    /// The store holds every event from this time on (when known).
    /// `None`: unchanged (a 304, a read that reached the stored history,
    /// or no events at all).
    pub complete_since_ms: Option<i64>,
    pub not_modified: bool,
    /// The cursor of the page after the oldest event read, where a later
    /// sync goes on reading older events (NEX-162). `None`: unchanged;
    /// `Some(None)`: nothing older is to be read.
    pub older_cursor: Option<Option<String>>,
}

/// What one read of a repo's older events got (NEX-162).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OlderEvents {
    pub repo_db_id: u64,
    /// Newest first.
    pub events: Vec<EventRecord>,
    /// The store holds every event from this time on, with these events.
    pub complete_since_ms: i64,
    /// Where the next read goes on; `None` when the history is complete.
    pub cursor: Option<String>,
    /// The stored state this read started from: it is stored only if the
    /// state is still the same.
    pub from_cursor: Option<String>,
    pub from_complete_ms: i64,
}

/// Where a repo's stored events stand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventState {
    pub etag: Option<String>,
    /// The newest stored event, and its time.
    pub newest_key: Option<String>,
    pub newest_at_ms: Option<i64>,
    pub complete_since_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    /// Where the read of older events goes on (NEX-162).
    pub older_cursor: Option<String>,
}

/// Read one repo's new events: stop at the first event already stored,
/// at the retention limit, or at `MAX_PAGES`. `page` fetches one page
/// (`after` = cursor, `etag` only for the first page).
pub async fn read_new<F, Fut>(
    repo_db_id: u64,
    state: &EventState,
    now_ms: i64,
    mut page: F,
) -> crate::Result<RepoEvents>
where
    F: FnMut(Option<String>, Option<String>) -> Fut,
    Fut: std::future::Future<Output = crate::Result<ActivityPage>>,
{
    let oldest_kept = now_ms - RETENTION.as_millis() as i64;
    // Only a good sync's events say where the known part starts. A first
    // sync stores its first page before the walk ends (NEX-169); after a
    // failed or stopped walk that page is no known part: reading only down
    // to it would mark the whole retention complete and leave a gap.
    let overlap_from = state
        .last_success_ms
        .and(state.newest_at_ms)
        .map(|t| t - OVERLAP.as_millis() as i64);
    // Only a store with events can say "unchanged".
    let etag = state.newest_key.as_ref().and(state.etag.clone());
    let mut events: Vec<EventRecord> = Vec::new();
    let mut first_etag = None;
    let mut cursor = None;
    for n in 0..MAX_PAGES {
        let answer = page(cursor.take(), if n == 0 { etag.clone() } else { None }).await?;
        let (batch, next, tag) = match answer {
            ActivityPage::NotModified if n == 0 => {
                return Ok(RepoEvents {
                    repo_db_id,
                    events: Vec::new(),
                    etag: state.etag.clone(),
                    complete_since_ms: None,
                    not_modified: true,
                    older_cursor: None,
                });
            }
            ActivityPage::NotModified => {
                return Err(crate::Error::Internal(
                    "a later activity page answered 304".into(),
                ));
            }
            ActivityPage::Page { events, next, etag } => (events, next, etag),
        };
        if n == 0 {
            first_etag = tag;
        }
        let mut reached_known = false;
        let mut reached_old = false;
        for e in batch {
            if e.occurred_at_ms < oldest_kept {
                reached_old = true;
                break;
            }
            // Past the stored history, with a margin: GitHub may index an
            // event later than its time (NEX-60). Known keys are ignored
            // when stored.
            if overlap_from.is_some_and(|from| e.occurred_at_ms < from) {
                reached_known = true;
                break;
            }
            events.push(e);
        }
        let done = reached_known || reached_old || next.is_none();
        if done {
            // Complete back to the retention limit or the start of the
            // repo's history; at the known part, unchanged: it goes on
            // where it stands when this is stored, which an older-events
            // read may have moved since `state` was read (#417).
            let complete_since_ms = match (reached_known, state.complete_since_ms) {
                (true, Some(_)) => None,
                _ => Some(oldest_kept),
            };
            return Ok(RepoEvents {
                repo_db_id,
                events,
                etag: first_etag,
                complete_since_ms,
                not_modified: false,
                // The known part goes on where it stood.
                older_cursor: (!reached_known).then_some(None),
            });
        }
        cursor = next;
    }
    // The page cap came first: complete only from the oldest event read.
    // A later sync reads on from the next page (NEX-162); after a gap in
    // a known history, that page is the gap's newest end.
    let since = events.last().map(|e| e.occurred_at_ms);
    Ok(RepoEvents {
        repo_db_id,
        events,
        etag: first_etag,
        complete_since_ms: since,
        not_modified: false,
        // No cursor once the history reaches `HISTORY`: nothing older is read.
        older_cursor: Some(
            since
                .filter(|s| *s > now_ms - HISTORY.as_millis() as i64)
                .and(cursor),
        ),
    })
}

/// Whether a repo's stored history ends after `HISTORY` (NEX-162). A repo
/// that never synced has no history to go on from.
pub fn history_due(state: &EventState, now_ms: i64) -> bool {
    state
        .complete_since_ms
        .is_some_and(|c| c > now_ms - HISTORY.as_millis() as i64)
}

/// Read a repo's older events (NEX-162): from the stored cursor, at most
/// `HISTORY_PAGES` pages, until the history reaches `HISTORY`. `None`
/// when there is nothing to read (see `history_due`). A store with no
/// cursor (written before NEX-162) reads from the newest page: the
/// events it holds are skipped.
pub async fn read_older<F, Fut>(
    repo_db_id: u64,
    state: &EventState,
    now_ms: i64,
    mut page: F,
) -> crate::Result<Option<OlderEvents>>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = crate::Result<ActivityPage>>,
{
    let (true, Some(complete)) = (history_due(state, now_ms), state.complete_since_ms) else {
        return Ok(None);
    };
    let reach = now_ms - HISTORY.as_millis() as i64;
    let oldest_kept = now_ms - RETENTION.as_millis() as i64;
    let mut events = Vec::new();
    let mut since = complete;
    let mut cursor = state.older_cursor.clone();
    for _ in 0..HISTORY_PAGES {
        let (batch, next) = match page(cursor.take()).await? {
            ActivityPage::Page { events, next, .. } => (events, next),
            ActivityPage::NotModified => {
                return Err(crate::Error::Internal(
                    "an older activity page answered 304".into(),
                ));
            }
        };
        let mut reached = false;
        for e in batch {
            // Every event after this one is read now.
            since = since.min(e.occurred_at_ms.max(oldest_kept));
            if e.occurred_at_ms < reach {
                reached = true;
            }
            if e.occurred_at_ms >= oldest_kept {
                events.push(e);
            }
        }
        match next {
            // The start of the repo's history: complete to the retention.
            None => {
                since = oldest_kept;
                break;
            }
            Some(_) if reached => break,
            Some(n) => cursor = Some(n),
        }
    }
    Ok(Some(OlderEvents {
        repo_db_id,
        events,
        complete_since_ms: since,
        cursor: cursor.filter(|_| since > reach),
        from_cursor: state.older_cursor.clone(),
        from_complete_ms: complete,
    }))
}

/// How often my world's events are read, by presence (ADR 0015): every
/// 15 seconds while the user is here, 15 minutes while away, not once gone.
/// A conditional 304 costs no primary rate limit, so this is cheap when
/// nothing happens.
pub fn interval(presence: crate::session::schedule::Presence) -> Option<Duration> {
    use crate::session::schedule::Presence;
    match presence {
        Presence::Here => Some(crate::session::schedule::FEED_FOCUSED),
        Presence::Away => Some(Duration::from_secs(15 * 60)),
        Presence::Gone => None,
    }
}

/// What one sync of my world did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorldSync {
    pub repos: usize,
    pub new_events: usize,
    /// Landed commits, PR sizes and runs written (NEX-50).
    pub landed: usize,
    /// Repos whose sync failed, with the error; their stored events stay.
    pub failed: Vec<(u64, String)>,
    /// `[changes] repos` that could not be looked up, with the error
    /// (NEX-52). Nothing of them is read.
    pub unknown_config: Vec<(String, String)>,
    /// Repos whose older events a later sync goes on reading (NEX-162).
    pub history_left: usize,
}

/// Read new events for every repo of my world: the repos of my sections
/// and `extra` (`owner/name` from the config, looked up once). Then read
/// older events of the repos whose history does not reach `HISTORY` yet
/// (NEX-162). A failure of one repo is recorded and the others go on; a
/// rate limit or a refused token stops the run, since every next request
/// would fail too.
pub async fn sync_world<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    clock: crate::session::Clock,
) -> crate::Result<WorldSync> {
    sync_world_with(provider, cache, extra, clock, &|| {}).await
}

/// `sync_world`, and `progress` is called after each repo that stored
/// something, so open feeds can show it before the run ends (NEX-162).
/// A stored rate limit, the world sync's own or a section's, stops it
/// before any request; a rate limit it meets is stored for every process
/// and every section (NEX-183).
pub async fn sync_world_with<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    clock: crate::session::Clock,
    progress: &(dyn Fn() + Sync),
) -> crate::Result<WorldSync> {
    if let Some(e) = held(cache, clock).await? {
        return Err(e);
    }
    let result = world(provider, cache, extra, clock, progress).await;
    if let Err(e) = &result {
        hold(cache, e, clock).await;
    }
    result
}

/// The stored rate limit that holds the world sync now, as the error a
/// request would meet (NEX-183): the world sync's own, or a section's.
/// A wait further ahead than the client's longest is from before a
/// backward clock step (NEX-91).
async fn held(
    cache: &crate::cache::Cache,
    clock: crate::session::Clock,
) -> crate::Result<Option<crate::Error>> {
    let now = clock();
    let latest = now + crate::session::MAX_WAIT_MS + crate::time::CLOCK_STEP_MS;
    Ok(cache
        .world_hold()
        .await?
        .filter(|u| *u > now && *u <= latest)
        .map(|until| crate::Error::RateLimited {
            host: cache.account().host.to_string(),
            retry_after_secs: ((until - now) as u64).div_ceil(1000),
        }))
}

/// Store a rate limit the world sync met, for every process and every
/// section: it binds the account (NEX-52, NEX-183).
async fn hold(cache: &crate::cache::Cache, e: &crate::Error, clock: crate::session::Clock) {
    if let crate::Error::RateLimited {
        retry_after_secs, ..
    } = e
    {
        let until = clock().saturating_add(crate::session::wait_ms(*retry_after_secs));
        if let Err(e) = cache.hold_events(until).await {
            tracing::warn!("cannot store the rate-limit wait: {}", e.log_text());
        }
    }
}

async fn world<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    clock: crate::session::Clock,
    progress: &(dyn Fn() + Sync),
) -> crate::Result<WorldSync> {
    let now = clock();
    let mut repos = cache.world_repos(now - STAY.as_millis() as i64).await?;
    // Only these renew the stay; a repo in the world only by its stay
    // leaves when the stay ends (NEX-106).
    let mut current = cache.section_repos().await?;
    let mut unknown_config = Vec::new();
    // What the lookups learned, stored for later runs (NEX-312): a name
    // found, or one GitHub did not find and when ngt looked.
    let mut found = Vec::new();
    let mut not_found = Vec::new();
    for name in extra {
        let id = match cache.repo_id(name.clone()).await? {
            Some(id) => id,
            None => {
                let started = clock();
                match provider.repo(name).await {
                    Ok(repo) => {
                        let id = repo.db_id;
                        // With its world mark: a prune between the two
                        // would take the repo (NEX-353).
                        cache.record_config_repo(repo, started, now).await?;
                        id
                    }
                    Err(e) if e.stops_all() => return Err(e),
                    Err(e) => {
                        tracing::warn!(code = e.code().as_str(), "a config repo cannot be read");
                        if e.code() == crate::ErrorCode::NotFound {
                            not_found.push((name.clone(), started));
                        }
                        unknown_config.push((name.clone(), e.to_string()));
                        continue;
                    }
                }
            }
        };
        found.push(name.clone());
        if !repos.contains(&id) {
            repos.push(id);
        }
        current.push(id);
    }
    cache
        .record_config_lookups(extra.to_vec(), found, not_found)
        .await?;
    cache.mark_world(current, now).await?;
    let world = repos.clone();
    let mut out = WorldSync {
        repos: repos.len(),
        unknown_config,
        ..WorldSync::default()
    };
    // Something is stored that the feeds were not told yet. They are told
    // as soon as a repo's events or landings are stored (NEX-169),
    // before later reads can hold them up.
    let mut untold = false;
    let tell = |untold: &mut bool| {
        if std::mem::take(untold) {
            progress();
        }
    };
    let mut read = Vec::new();
    let began = std::time::Instant::now();
    for repo in repos {
        let state = cache.event_state(repo).await?;
        let repo_began = std::time::Instant::now();
        tell(&mut untold);
        let started = clock();
        let first = state.last_success_ms.is_none();
        // Show the newest page as it arrives, also on later syncs. Keep
        // the watermark and ETag until the whole walk succeeds.
        let early = std::sync::atomic::AtomicBool::new(true);
        let early_added = std::sync::atomic::AtomicUsize::new(0);
        let got = read_new(repo, &state, started, |after, etag| {
            use std::sync::atomic::Ordering::Relaxed;
            let store = early.swap(false, Relaxed);
            let fetch = provider.repo_activity(repo, after, etag);
            let early_added = &early_added;
            async move {
                let page = fetch.await?;
                if let (true, ActivityPage::Page { events, .. }) = (store, &page) {
                    let kept = started - RETENTION.as_millis() as i64;
                    let events: Vec<EventRecord> = events
                        .iter()
                        .filter(|e| e.occurred_at_ms >= kept)
                        .cloned()
                        .collect();
                    match cache.record_events_early(repo, events, started).await {
                        Ok(n) => {
                            early_added.store(n, Relaxed);
                            if n > 0 {
                                progress();
                            }
                        }
                        // The whole read is stored after the walk.
                        Err(e) => tracing::warn!("cannot store the first page: {}", e.log_text()),
                    }
                }
                Ok(page)
            }
        })
        .await;
        match got {
            Ok(r) => {
                let quiet = r.not_modified;
                let read_ms = repo_began.elapsed().as_millis() as u64;
                let added = cache.record_repo_events(r, started, clock()).await?;
                out.new_events += added + early_added.load(std::sync::atomic::Ordering::Relaxed);
                // A first sync changes the feeds' counts, rows or not. The
                // feeds show the events before the repo's landings.
                untold |= !quiet || added > 0 || first;
                tell(&mut untold);
                let landed = landed_of(provider, cache, repo, clock, &mut out).await?;
                untold |= landed > 0;
                tell(&mut untold);
                tracing::debug!(
                    repo,
                    quiet,
                    events_ms = read_ms,
                    ms = repo_began.elapsed().as_millis() as u64,
                    "repo read"
                );
                read.push(repo);
            }
            Err(e) => {
                out.new_events += early_added.load(std::sync::atomic::Ordering::Relaxed);
                events_failed(cache, repo, started, e, &mut out).await?;
                untold = true;
            }
        }
    }
    // The PRs of pushes, once every repo has its new events and landings
    // (review of #430): a slow read must not hold up the next repo's new
    // events, and a push a landing maps is not read here. The feeds hear
    // of each repo whose reads changed a row. A host that is down ends
    // the pass, not the sync (second review of #430): the next repo's
    // reads would fail too, after the client's tries.
    let new_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    for &repo in &read {
        let pass = push_prs_of(provider, cache, repo, clock).await?;
        untold |= pass.changed > 0;
        tell(&mut untold);
        if pass.host_down {
            break;
        }
    }
    let push_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // Older events, once every repo has its new ones (NEX-162).
    for repo in read {
        let state = cache.event_state(repo).await?;
        let started = clock();
        if !history_due(&state, started) {
            continue;
        }
        tell(&mut untold);
        let got = read_older(repo, &state, started, |after| {
            provider.repo_activity(repo, after, None)
        })
        .await;
        match got {
            Ok(None) => continue,
            Ok(Some(older)) => {
                let left = older.cursor.is_some();
                if cache.record_older_events(older, started).await? && left {
                    out.history_left += 1;
                }
                progress();
                landed_of(provider, cache, repo, clock, &mut out).await?;
            }
            Err(e) => events_failed(cache, repo, started, e, &mut out).await?,
        }
        untold = true;
        tell(&mut untold);
    }
    let older_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // How long each repo keeps CI history (NEX-75): once a day per repo,
    // a few repos per run. A failure leaves it for a later run.
    let due = cache
        .retention_due(world, now - crate::ci::DAY_MS, RETENTION_PER_RUN)
        .await?;
    for (repo, name) in due {
        match provider.ci_retention(&name).await {
            Ok(days) => cache.record_retention(repo, days, clock()).await?,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "CI retention of repo {repo}: {}",
                e.log_text()
            ),
        }
    }
    tracing::debug!(
        new_ms,
        push_ms,
        older_ms,
        retention_ms = began.elapsed().as_millis() as u64,
        "world sync steps"
    );
    Ok(out)
}

/// Map what landed on a repo's default branch (NEX-50), from the events
/// stored. Returns the rows written; a failure is recorded, and stops the
/// run only if every next request would fail too.
async fn landed_of<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo: u64,
    clock: crate::session::Clock,
    out: &mut WorldSync,
) -> crate::Result<usize> {
    let started = clock();
    match crate::landed::sync_repo(provider, cache, repo, started).await {
        Ok(l) => {
            let written = cache.record_landed(l, started, clock()).await?;
            out.landed += written;
            Ok(written)
        }
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "landed of repo {repo}: {}",
                e.log_text()
            );
            cache
                .record_landed_failure(repo, started, e.to_string())
                .await?;
            if e.stops_all() {
                return Err(e);
            }
            out.failed.push((repo, e.to_string()));
            Ok(0)
        }
    }
}

/// What one repo's push PR reads did.
struct PushPass {
    /// Rows that changed what a feed shows.
    changed: usize,
    /// A transient failure ended the read: no next repo is read now.
    host_down: bool,
}

/// Read the PR of each push to a branch in `HISTORY` that is due
/// (founder report 2026-11-06), newest first, at most `PUSHES_PER_SYNC`:
/// the PR list's cache holds only the PRs of my sections. What was read
/// is stored, also when a batch fails. A push that failed alone takes a
/// strike; one held for others' failure waits with none (`FAILED_AGAIN`).
/// A rate limit or a refused token stops the run after that, as the
/// other reads do.
async fn push_prs_of<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo: u64,
    clock: crate::session::Clock,
) -> crate::Result<PushPass> {
    let started = clock();
    let from = started - HISTORY.as_millis() as i64;
    let (node_id, pushes) = cache
        .pushes_to_read(repo, from, started, PUSHES_PER_SYNC)
        .await?;
    if pushes.is_empty() {
        return Ok(PushPass {
            changed: 0,
            host_down: false,
        });
    }
    let (asked, began) = (pushes.len(), std::time::Instant::now());
    let got = match provider.push_prs(&node_id, &pushes).await {
        Ok(got) => got,
        // A rate limit or a refused token is no fault of the pushes: they
        // are asked again when the sync can run.
        Err(e) if e.stops_all() => PushPrs {
            error: Some(e),
            ..PushPrs::default()
        },
        // Nothing was read: no push failed alone.
        Err(e) => PushPrs {
            held: pushes.into_iter().map(|p| p.event_key).collect(),
            error: Some(e),
            ..PushPrs::default()
        },
    };
    tracing::debug!(
        repo,
        asked,
        read = got.reads.len(),
        ms = began.elapsed().as_millis() as u64,
        "push PRs read"
    );
    let host_down = got.error.as_ref().is_some_and(crate::Error::is_transient);
    let stop = match got.error {
        Some(e) if e.stops_all() => Some(e),
        Some(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "PRs of the pushes of repo {repo}: {}",
                e.log_text()
            );
            None
        }
        None => None,
    };
    // The read's time is its start: a push after it may not show.
    let changed = cache
        .record_push_prs(repo, got.reads, got.failed, got.held, started)
        .await?;
    match stop {
        Some(e) => Err(e),
        None => Ok(PushPass { changed, host_down }),
    }
}

/// Record a failed event read of a repo: its stored events and history
/// stay. Stops the run only if every next request would fail too.
async fn events_failed(
    cache: &crate::cache::Cache,
    repo: u64,
    started: i64,
    e: crate::Error,
    out: &mut WorldSync,
) -> crate::Result<()> {
    tracing::warn!(
        code = e.code().as_str(),
        "events of repo {repo}: {}",
        e.log_text()
    );
    cache
        .record_events_failure(repo, started, e.to_string())
        .await?;
    if e.stops_all() {
        return Err(e);
    }
    out.failed.push((repo, e.to_string()));
    Ok(())
}

/// What one repo's resync stored (NEX-92).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resynced {
    pub repo_db_id: u64,
    pub events: usize,
    pub landed: usize,
}

/// Read one repo's events and landings again, as a first sync would, into
/// a scratch cache beside the account's cache; then swap them in, in one
/// transaction (NEX-92). Readers see the old rows until the swap. Events
/// reach back as far as a first sync reads (`MAX_PAGES`); later syncs read
/// the older ones again (NEX-162). A failure changes nothing in the cache.
pub async fn resync_repo<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    clock: crate::session::Clock,
) -> crate::Result<Resynced> {
    let owner = cache.owner().await?;
    let repo = cache
        .repo_record(repo_db_id)
        .await?
        .ok_or_else(|| crate::Error::NotFound {
            what: format!("repo {repo_db_id} in the cache"),
        })?;
    let dir = cache
        .path()
        .parent()
        .ok_or_else(|| crate::Error::Internal("the cache file has no folder".into()))?
        .join(format!("resync-{repo_db_id}"));
    remove_scratch(dir.clone()).await;
    let scratch = {
        let (dir, owner) = (dir.clone(), owner.clone());
        tokio::task::spawn_blocking(move || crate::cache::Cache::open(&dir, &owner))
            .await
            .map_err(|e| crate::Error::stopped("scratch cache", &e))??
    };
    let built = async {
        let started = clock();
        scratch.record_repo(repo, started).await?;
        let state = scratch.event_state(repo_db_id).await?;
        let read = read_new(repo_db_id, &state, started, |after, etag| {
            provider.repo_activity(repo_db_id, after, etag)
        })
        .await?;
        scratch.record_repo_events(read, started, clock()).await?;
        let started = clock();
        let landed = crate::landed::sync_repo(provider, &scratch, repo_db_id, started).await?;
        scratch.record_landed(landed, started, clock()).await?;
        crate::Result::Ok(scratch.path().to_owned())
    }
    .await;
    drop(scratch);
    let swapped = match built {
        Ok(fresh) => cache.swap_repo_history(fresh, repo_db_id).await,
        Err(e) => Err(e),
    };
    remove_scratch(dir).await;
    let (events, landed) = swapped?;
    Ok(Resynced {
        repo_db_id,
        events,
        landed,
    })
}

/// Resync my world (NEX-92): `repo` (`owner/name`) or every repo of my
/// world, one after another; each is its own swap. Returns each repo's
/// name and outcome. A rate limit or a refused token stops the run: every
/// next repo would fail too.
pub async fn resync<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo: Option<&str>,
    clock: crate::session::Clock,
) -> crate::Result<Vec<(String, crate::Result<Resynced>)>> {
    let ids =
        match repo {
            Some(name) => vec![cache.repo_id(name.to_owned()).await?.ok_or_else(|| {
                crate::Error::NotFound {
                    what: format!("{name} in the cache; sync it first"),
                }
            })?],
            None => cache.world_repos(clock() - STAY.as_millis() as i64).await?,
        };
    // A resync reads what a world sync reads: the same stored limit holds
    // it (NEX-183).
    if let Some(e) = held(cache, clock).await? {
        return Err(e);
    }
    let mut out = Vec::new();
    for id in ids {
        let name = cache
            .repo_record(id)
            .await?
            .map_or_else(|| id.to_string(), |r| r.full_name);
        let result = resync_repo(provider, cache, id, clock).await;
        let stop = result.as_ref().is_err_and(crate::Error::stops_all);
        if let Err(e) = &result {
            tracing::warn!(
                code = e.code().as_str(),
                "resync of repo {id}: {}",
                e.log_text()
            );
        }
        if let Err(e) = &result {
            hold(cache, e, clock).await;
        }
        out.push((name, result));
        if stop {
            break;
        }
    }
    Ok(out)
}

/// Remove a scratch cache folder; a missing one is fine.
async fn remove_scratch(dir: std::path::PathBuf) {
    let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
    if let Ok(Err(e)) = removed
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("cannot remove the resync scratch cache: {e}");
    }
}

/// Repos whose CI retention one world sync reads at most.
pub const RETENTION_PER_RUN: usize = 20;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const NOW: i64 = 1_000_000_000_000;

    fn ev(id: u64, age_ms: i64) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 1,
            kind: "push".into(),
            git_ref: "refs/heads/main".into(),
            before_oid: None,
            after_oid: None,
            actor_login: Some("a".into()),
            actor_db_id: Some(1),
            occurred_at: String::new(),
            occurred_at_ms: NOW - age_ms,
        }
    }

    /// Pages served in order; records the cursors and ETags asked for.
    struct Feed {
        pages: RefCell<Vec<ActivityPage>>,
        asked: RefCell<Vec<(Option<String>, Option<String>)>>,
    }

    impl Feed {
        fn new(pages: Vec<ActivityPage>) -> Self {
            Self {
                pages: RefCell::new(pages),
                asked: RefCell::new(Vec::new()),
            }
        }

        async fn page(
            &self,
            after: Option<String>,
            etag: Option<String>,
        ) -> crate::Result<ActivityPage> {
            self.asked.borrow_mut().push((after, etag));
            Ok(self.pages.borrow_mut().remove(0))
        }
    }

    fn page(ids: &[(u64, i64)], next: Option<&str>) -> ActivityPage {
        ActivityPage::Page {
            events: ids.iter().map(|(id, age)| ev(*id, *age)).collect(),
            next: next.map(str::to_owned),
            etag: Some("E".into()),
        }
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn a_first_sync_reads_back_to_the_retention_limit() {
        let day = 24 * 3600 * 1000;
        let feed = Feed::new(vec![
            page(&[(9, 1), (8, 2)], Some("c1")),
            page(&[(7, 3), (6, 95 * day)], Some("c2")),
        ]);
        let got = block_on(read_new(1, &EventState::default(), NOW, |a, e| {
            feed.page(a, e)
        }))
        .unwrap();
        let keys: Vec<&str> = got.events.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["activity:9", "activity:8", "activity:7"]);
        assert_eq!(
            got.complete_since_ms,
            Some(NOW - RETENTION.as_millis() as i64)
        );
        assert_eq!(
            *feed.asked.borrow(),
            [(None, None), (Some("c1".into()), None)]
        );
    }

    #[test]
    fn a_later_sync_reads_past_the_known_event_by_the_overlap() {
        let min = 60_000;
        // Event 9 is the newest stored (20 min ago). Event 10 was indexed
        // late: older than 9, not stored yet (NEX-60). Event 8 is past
        // the 10-minute overlap.
        let feed = Feed::new(vec![page(
            &[
                (12, min),
                (11, 2 * min),
                (9, 20 * min),
                (10, 25 * min),
                (8, 40 * min),
            ],
            Some("c1"),
        )]);
        let state = EventState {
            etag: Some("old".into()),
            newest_key: Some("activity:9".into()),
            newest_at_ms: Some(NOW - 20 * min),
            complete_since_ms: Some(NOW - 50),
            // `newest_key` comes only with a good sync.
            last_success_ms: Some(NOW - 60_000),
            older_cursor: None,
        };
        let got = block_on(read_new(1, &state, NOW, |a, e| feed.page(a, e))).unwrap();
        let keys: Vec<&str> = got.events.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(
            keys,
            ["activity:12", "activity:11", "activity:9", "activity:10"]
        );
        assert_eq!(
            got.complete_since_ms, None,
            "the old history stays complete, wherever it stands then"
        );
        assert_eq!(*feed.asked.borrow(), [(None, Some("old".into()))]);
    }

    #[test]
    fn a_304_changes_nothing() {
        let feed = Feed::new(vec![ActivityPage::NotModified]);
        let state = EventState {
            etag: Some("old".into()),
            newest_key: Some("activity:9".into()),
            newest_at_ms: Some(NOW - 3),
            complete_since_ms: Some(NOW - 50),
            // `newest_key` comes only with a good sync.
            last_success_ms: Some(NOW - 60_000),
            older_cursor: None,
        };
        let got = block_on(read_new(1, &state, NOW, |a, e| feed.page(a, e))).unwrap();
        assert!(got.not_modified && got.events.is_empty());
        assert_eq!(got.complete_since_ms, None);
    }

    /// More new events than the page cap: the history has a gap, and the
    /// store says it is complete only from the oldest event read.
    #[test]
    fn the_page_cap_leaves_a_gap_that_is_said() {
        let pages = (0..MAX_PAGES)
            .map(|p| {
                let id = 10_000 - p as u64;
                page(&[(id, (p as i64 + 1) * 1000)], Some("more"))
            })
            .collect();
        let feed = Feed::new(pages);
        let state = EventState {
            newest_key: Some("activity:1".into()),
            ..EventState::default()
        };
        let got = block_on(read_new(1, &state, NOW, |a, e| feed.page(a, e))).unwrap();
        assert_eq!(got.events.len(), MAX_PAGES);
        assert_eq!(got.complete_since_ms, Some(NOW - MAX_PAGES as i64 * 1000));
        // NEX-162: a later sync reads on from the page after the cap.
        assert_eq!(got.older_cursor, Some(Some("more".into())));
        // A cap past 30 days (a quiet repo, cli/cli: 75 days) leaves
        // nothing to read on.
        let day = 24 * 3600 * 1000;
        let pages = (0..MAX_PAGES)
            .map(|p| page(&[(500 - p as u64, (p as i64 + 1) * 8 * day)], Some("more")))
            .collect();
        let feed = Feed::new(pages);
        let got = block_on(read_new(1, &state, NOW, |a, e| feed.page(a, e))).unwrap();
        assert_eq!(got.older_cursor, Some(None));
    }

    const DAY: i64 = 24 * 3600 * 1000;

    /// Pages of one event each, `step` apart, from `first` on; the cursor
    /// of page `n` is `c<n>`.
    fn older_pages(first: usize, n: usize, step: i64) -> Vec<ActivityPage> {
        (first..first + n)
            .map(|p| {
                let next = format!("c{}", p + 1);
                page(&[(100_000 - p as u64, p as i64 * step)], Some(&next))
            })
            .collect()
    }

    /// NEX-162: older pages are read from the stored cursor, at most
    /// `HISTORY_PAGES` at a time. The history is complete only from the
    /// oldest event read until it reaches `HISTORY`; then the cursor goes.
    #[test]
    fn older_pages_fill_the_history_up_to_the_reach() {
        let step = DAY / 2;
        let mut state = EventState {
            newest_key: Some("activity:1".into()),
            complete_since_ms: Some(NOW - 10 * step),
            older_cursor: Some("c11".into()),
            ..EventState::default()
        };
        let feed = Feed::new(older_pages(11, HISTORY_PAGES, step));
        let got = block_on(read_older(1, &state, NOW, |a| feed.page(a, None)))
            .unwrap()
            .expect("the history is short");
        assert_eq!(got.events.len(), HISTORY_PAGES);
        assert_eq!(got.complete_since_ms, NOW - 30 * step, "15 days");
        assert_eq!(got.cursor.as_deref(), Some("c31"));
        assert_eq!(feed.asked.borrow()[0], (Some("c11".into()), None));
        state.complete_since_ms = Some(got.complete_since_ms);
        state.older_cursor = got.cursor;
        // Day 30 is on page 60, day 30.5 on page 61: the read stops there.
        let feed = Feed::new(older_pages(31, 40, step));
        let got = block_on(read_older(1, &state, NOW, |a| feed.page(a, None)))
            .unwrap()
            .expect("still short");
        assert_eq!(got.cursor.as_deref(), Some("c51"), "not complete yet");
        assert!(got.complete_since_ms > NOW - HISTORY.as_millis() as i64);
        state.complete_since_ms = Some(got.complete_since_ms);
        state.older_cursor = got.cursor;
        let feed = Feed::new(older_pages(51, 20, step));
        let got = block_on(read_older(1, &state, NOW, |a| feed.page(a, None)))
            .unwrap()
            .expect("still short");
        assert_eq!(feed.asked.borrow().len(), 11, "pages 51 to 61");
        assert_eq!(got.cursor, None, "complete");
        assert_eq!(got.complete_since_ms, NOW - 61 * step);
        state.complete_since_ms = Some(got.complete_since_ms);
        state.older_cursor = None;
        let feed = Feed::new(vec![]);
        let got = block_on(read_older(1, &state, NOW, |a| feed.page(a, None))).unwrap();
        assert_eq!(got, None, "nothing more to read");
        assert!(feed.asked.borrow().is_empty());
    }

    /// NEX-162: the start of a repo's history completes it to the
    /// retention; a repo that never synced has nothing to read on from.
    #[test]
    fn the_end_of_the_list_completes_the_history() {
        let state = EventState {
            complete_since_ms: Some(NOW - DAY),
            older_cursor: Some("c1".into()),
            ..EventState::default()
        };
        let feed = Feed::new(vec![page(&[(5, 2 * DAY)], None)]);
        let got = block_on(read_older(1, &state, NOW, |a| feed.page(a, None)))
            .unwrap()
            .unwrap();
        assert_eq!(
            got.complete_since_ms,
            NOW - RETENTION.as_millis() as i64,
            "every event is read"
        );
        assert_eq!(got.cursor, None);
        let feed = Feed::new(vec![]);
        let never = block_on(read_older(1, &EventState::default(), NOW, |a| {
            feed.page(a, None)
        }))
        .unwrap();
        assert_eq!(never, None);
    }
}

/// How far back a feed reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    Ago(Duration),
    /// Since I last looked.
    LastLooked,
}

/// The default window of `:activity`.
pub const DEFAULT_SINCE: Duration = Duration::from_secs(7 * 24 * 3600);

impl Since {
    /// `30m`, `12h`, `7d` or `last`. At most the retention.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text == "last" {
            return Ok(Self::LastLooked);
        }
        let bad = || format!("`{text}` is not a time; use 30m, 12h, 7d or last");
        let unit_at = text.char_indices().next_back().map_or(0, |(at, _)| at);
        let (n, unit) = text.split_at(unit_at);
        let n: u64 = n.parse().map_err(|_| bad())?;
        let secs = match unit {
            "m" => n.checked_mul(60),
            "h" => n.checked_mul(3600),
            "d" => n.checked_mul(24 * 3600),
            _ => None,
        }
        .filter(|s| *s > 0)
        .ok_or_else(bad)?;
        let d = Duration::from_secs(secs);
        if d > RETENTION {
            return Err(format!(
                "`{text}` is longer than the {} days ngt keeps",
                RETENTION.as_secs() / 86_400
            ));
        }
        Ok(Self::Ago(d))
    }
}

/// Which events a feed shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub repo: Option<String>,
    pub actor: Option<String>,
    /// Host kinds; empty: every kind except branch events.
    pub kinds: Vec<String>,
    pub since: Since,
    /// Requested row budget, bounded by `MAX_FEED_LIMIT` at the cache.
    /// Part of the request identity, so a late smaller read is ignored.
    pub limit: usize,
}

/// What `A` opens: every kind but branch events, the default window.
impl Default for Filter {
    fn default() -> Self {
        Self {
            repo: None,
            actor: None,
            kinds: Vec::new(),
            since: Since::Ago(DEFAULT_SINCE),
            limit: FEED_LIMIT,
        }
    }
}

impl Filter {
    /// From the grammar's arguments.
    pub fn from_args(a: &crate::grammar::ActivityArgs) -> Result<Self, String> {
        let since = match &a.since {
            Some(s) => Since::parse(s)?,
            None => Since::Ago(DEFAULT_SINCE),
        };
        Ok(Self {
            repo: a.repo.clone(),
            actor: a.actor.clone(),
            kinds: a
                .types
                .iter()
                .flat_map(|t| t.kinds().iter().map(|k| (*k).to_owned()))
                .collect(),
            since,
            limit: FEED_LIMIT,
        })
    }

    /// Read more cached rows first, then extend the window up to what
    /// the cache keeps (NEX-340: 90 days; syncs read back `HISTORY`, and
    /// the feed says when the window starts before its history). Keep
    /// all scopes.
    pub fn older(&self, total: u64) -> Option<Self> {
        let since = match self.since {
            Since::Ago(d) => Some(d),
            Since::LastLooked => None,
        };
        let (since, limit) = older_window(since, self.limit, total, MAX_FEED_LIMIT, RETENTION)?;
        Some(Self {
            since: since.map_or(Since::LastLooked, Since::Ago),
            limit,
            ..self.clone()
        })
    }
}

/// A bounded next read, shared by Activity and Landed. Filling a cut
/// window comes first: widening it cannot reveal older rows past its cap.
pub(crate) fn older_window(
    since: Option<Duration>,
    limit: usize,
    total: u64,
    max: usize,
    reach: Duration,
) -> Option<(Option<Duration>, usize)> {
    if total > limit as u64 {
        return (limit < max).then(|| (since, limit.saturating_mul(2).min(max)));
    }
    let since = since?;
    [1, 7, 14, 30, 90]
        .into_iter()
        .map(|d| Duration::from_secs(d * 24 * 3600))
        .filter(|d| *d <= reach)
        .find(|d| *d > since)
        .map(|d| (Some(d), limit))
}

/// Kinds hidden unless asked for: frequent, and mostly noise (founder,
/// 2026-09-26).
pub const HIDDEN_KINDS: &[&str] = &["branch_creation", "branch_deletion"];

/// One row of a feed: the event and its repo's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedRow {
    pub event: EventRecord,
    pub repo: String,
    /// The store's insertion order: grows with every stored event.
    pub seq: i64,
    /// Stored after my last look (NEX-60: by insertion, not by the host's
    /// time, so a late event still counts as new).
    pub new: bool,
    /// Its PR (NEX-162): for a landing on a default branch, the PR of its
    /// tip as the landed sync stored it; for another push, the one PR
    /// whose stored head or commits hold its `after`. `None`: not known.
    pub pr: Option<u64>,
    /// The commits a landing put on its default branch, once mapped.
    /// `None` for other events, and for a force push: only its tip is
    /// mapped.
    pub commits: Option<u64>,
    /// The linked PR's line counts, for this event's head or mapped landing.
    /// These describe the whole PR, not the lines changed by this push.
    pub pr_size: Option<crate::cache::Size>,
    /// `pr_size` is the PR's size at a later head than this push's: the
    /// newest size ngt read after the push (founder report 2026-11-06).
    /// `false`: the size at this event's head, or no size.
    pub pr_size_later: bool,
    /// The linked PR's title as stored (NEX-314): a landing's is the
    /// title stored with it at the merge, else the PR list's; any other
    /// row's is the PR list's. Host text. `None`: not stored, or no PR.
    pub pr_title: Option<String>,
    /// The event is a push or force push to its PR's own head branch
    /// (NEX-314): linked by the PR read of its branch, by the branch, or
    /// by a stored head or commit of a PR whose head branch it names.
    /// Never a landing, nor a push to another branch whose commit a PR
    /// holds (a fast-forward of main to a PR's head). Only then are its
    /// two heads two versions of the PR.
    pub pr_branch: bool,
    /// The event is on its repo's default branch, as the landed sync
    /// names it (NEX-314). `false` also when no landed sync named it yet.
    pub on_default: bool,
    /// The linked PR is stored as merged (NEX-314): the PR list read it
    /// merged, or the landed sync listed it among the merged PRs. `false`
    /// also when it is not stored, or no PR.
    pub pr_merged: bool,
}

pub mod by_pr;

/// One repo's mark (NEX-336): I looked at its events stored up to
/// `cursor` (the store's insertion order), at `at_ms`. Its events
/// stored later are new.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mark {
    pub at_ms: i64,
    pub cursor: i64,
}

/// "Since I last looked" (NEX-60, NEX-336): one mark per repo, by repo
/// ID. The cursors mean something only in the cache that gave them
/// (NEX-66).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Looks {
    pub cache_id: String,
    /// A file from before NEX-336 held one look for every repo. It stays
    /// the mark of each repo with no mark of its own, so no mark is lost
    /// or made up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Mark>,
    #[serde(default)]
    pub repos: std::collections::BTreeMap<u64, Mark>,
}

impl Looks {
    /// The repo's mark; `None`: I never looked at it, and nothing in it
    /// is new.
    pub fn mark(&self, repo: u64) -> Option<Mark> {
        self.repos.get(&repo).or(self.base.as_ref()).copied()
    }
}

/// How far back each repo's stored events reach, for a feed's window
/// (NEX-162).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// The repos the feed covers, and those whose events reach back to
    /// the window's start.
    pub repos: u64,
    pub done: u64,
    /// The repo whose events reach back the least far, and from when.
    /// `None` as the time: it has no complete history yet.
    pub behind: Option<(String, Option<i64>)>,
    /// The window starts within `HISTORY`, so syncs read the missing
    /// part. Set by the session, not the cache.
    pub reading: bool,
}

/// A feed and how far it can be trusted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    /// The request this answers: a view takes only its own (NEX-149).
    pub filter: Filter,
    /// Newest first, at most the request's bounded row budget.
    pub rows: Vec<FeedRow>,
    /// Events that match, which can exceed `rows.len()`.
    pub total: u64,
    /// Branch events in the window that the filter hides.
    pub hidden: u64,
    /// Repos with an event sync, and those whose last try failed.
    pub repos: u64,
    pub failing: u64,
    /// Repos of my world that never synced (NEX-144), as in landed.
    pub unsynced: u64,
    /// The stalest repo's last successful sync; `None` if any never synced.
    pub synced_at_ms: Option<i64>,
    /// Every repo's history is complete from here on.
    pub complete_since_ms: Option<i64>,
    /// Each repo's history against the window's start (NEX-162); empty
    /// for "since I last looked".
    pub history: History,
    /// The window's start by host time; `None` when the window is "since
    /// I last looked" (by insertion).
    pub since_ms: Option<i64>,
    /// My looks before this one: a view keeps them for its refreshes.
    pub last_looked: Option<Looks>,
    /// The oldest mark among the repos the feed covers (NEX-336), for
    /// "since you looked": `None` when none of them has one.
    pub looked_at_ms: Option<i64>,
    /// Rows stored after their repo's mark.
    pub new_count: u64,
    /// Per repo, the first event stored after its mark that `--actor` or
    /// `--type` hid (NEX-336): leaving the feed moves the mark only up to
    /// the event before it.
    pub hid: std::collections::BTreeMap<u64, i64>,
    /// The store's insertion cursor at this read, and the cache it belongs
    /// to (NEX-66).
    pub cursor: i64,
    pub cache_id: String,
    /// My last look was for another cache (rebuilt, or new): nothing can
    /// be marked new.
    pub look_lost: bool,
    /// Why the last sync of my world's events stopped or left repos out,
    /// if it did (NEX-52). Filled in by the session, not the cache.
    pub problem: Option<String>,
    /// When this process's last world sync ended well (NEX-338). STALE
    /// counts from it: a healthy sync of many repos takes longer than the
    /// poll, so the stalest repo's read is older than two polls when it
    /// ends. Filled in by the session, not the cache.
    pub sync_ended_ms: Option<i64>,
    /// Events per hour over the last `HEAT_DAYS`, for the heatmap
    /// (NEX-263).
    pub heat: Heat,
    /// Repos of my world the TUI's scope hides (NEX-321): 0 without a
    /// scope, for a repo asked by name, and in the CLI. Set by the session.
    pub outside: u64,
}

impl Feed {
    /// The marks that leaving this feed moves (NEX-336): each repo it
    /// showed, up to the store's cursor at the read. Its events outside
    /// the window or past the row cap count as seen, as before NEX-336.
    /// Never past an event of that repo, stored after its mark, that the
    /// feed hid: by `--actor` or `--type` (`hid`), or by the view's own
    /// filter (`shown` is false for its row). A mark never moves back
    /// (`looked::save`).
    pub fn looked(&self, shown: impl Fn(&FeedRow) -> bool) -> Vec<(u64, i64)> {
        let mut seen = std::collections::BTreeSet::new();
        let mut hid = self.hid.clone();
        for r in &self.rows {
            let repo = r.event.repo_db_id;
            if shown(r) {
                seen.insert(repo);
            } else if r.new {
                let seq = hid.entry(repo).or_insert(r.seq);
                *seq = (*seq).min(r.seq);
            }
        }
        seen.into_iter()
            .map(|repo| {
                let upto = hid
                    .get(&repo)
                    .map_or(self.cursor, |h| self.cursor.min(h - 1));
                (repo, upto)
            })
            .collect()
    }
}

/// Days the activity heatmap covers (NEX-263, round 3 mockup 4).
pub const HEAT_DAYS: i64 = 28;

/// The feed's events per hour over the last `HEAT_DAYS` (NEX-263), under
/// the feed's repo, actor and kinds but its own window: the heatmap is
/// the same four weeks whatever rows the feed shows. An hour not read
/// whole has no count: unknown, never 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heat {
    /// The first hour's start, UTC, a whole hour.
    pub first_ms: i64,
    /// From `first_ms`, each hour's events, or `None` when not read: the
    /// repos were not all read past its end, or the event history is not
    /// complete from its start (as landed's hours, NEX-262).
    pub hours: Vec<Option<u32>>,
}

/// One page of events for an agent (NEX-62), in insertion order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventPage {
    pub rows: Vec<FeedRow>,
    /// More rows match after the last one.
    pub more: bool,
    /// The sequence the next page starts after.
    pub next: i64,
    pub cache_id: String,
    /// The highest sequence the retention removed: a cursor below it may
    /// miss events.
    pub gone: i64,
    /// Repos with an event sync, and those whose last try failed.
    pub repos: u64,
    pub failing: u64,
    /// Repos of my world that never synced (NEX-144), as in landed.
    pub unsynced: u64,
    /// The stalest repo's last successful sync; `None` if any never synced.
    pub synced_at_ms: Option<i64>,
    /// Every repo's history is complete from here on.
    pub complete_since_ms: Option<i64>,
}

/// Rows a feed reads at first.
pub const FEED_LIMIT: usize = 2_000;

/// Rows held after explicit older reads, at most.
pub const MAX_FEED_LIMIT: usize = 5_000;

/// "Since I last looked", per account, in the state directory: local
/// state, not host data, so it survives a rebuilt cache. One mark per
/// repo (NEX-336), as JSON.
pub mod looked {
    use std::path::{Path, PathBuf};

    use ngt_proto::AccountId;

    use super::{Looks, Mark};

    pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
        state_dir
            .join("looked")
            .join(crate::paths::account_name(account))
    }

    /// `None`: never looked, or the file is unreadable or broken
    /// (logged). A file from before NEX-66 (no cache ID) counts as never
    /// looked.
    pub fn load(path: &Path) -> Option<Looks> {
        match std::fs::read_to_string(path) {
            Ok(text) => parse(path, &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                tracing::warn!("cannot read {}: {e}", path.display());
                None
            }
        }
    }

    /// The JSON file, or the one line from before NEX-336
    /// (`<at_ms> <cursor> <cache_id>`): that look was for every repo, so
    /// it becomes the mark of each repo (`Looks::base`).
    fn parse(path: &Path, text: &str) -> Option<Looks> {
        if let Ok(looks) = serde_json::from_str(text) {
            return Some(looks);
        }
        let parts: Vec<&str> = text.split_whitespace().collect();
        let old = match parts[..] {
            [at_ms, cursor, cache_id] => {
                at_ms
                    .parse()
                    .ok()
                    .zip(cursor.parse().ok())
                    .map(|(at_ms, cursor)| Looks {
                        cache_id: cache_id.to_owned(),
                        base: Some(Mark { at_ms, cursor }),
                        repos: Default::default(),
                    })
            }
            // Before NEX-66: no cache ID.
            [_, _] => return None,
            _ => None,
        };
        if old.is_none() {
            tracing::warn!("cannot read {}: not a look", path.display());
        }
        old
    }

    /// Move each repo's mark to its cursor in `marks`, at `at_ms`, under
    /// the file's lock (`paths::locked`). A mark never moves back in one
    /// cache: another ngt may have saved a later one, and the user saw
    /// those events in that window. A look in another cache (a rebuild)
    /// replaces every mark. The other repos' marks stay. A file that
    /// cannot be read is an error, and nothing is written over it; a
    /// broken one is replaced, as `load` read it as no marks. Blocks on
    /// disk I/O.
    pub fn save(
        path: &Path,
        cache_id: &str,
        at_ms: i64,
        marks: &[(u64, i64)],
    ) -> crate::Result<()> {
        crate::paths::locked(path, || {
            let stored = match std::fs::read_to_string(path) {
                Ok(text) => parse(path, &text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(crate::Error::io(
                        format!("cannot read {}", path.display()),
                        e,
                    ));
                }
            };
            let mut looks = stored
                .filter(|l| l.cache_id == cache_id)
                .unwrap_or_else(|| Looks {
                    cache_id: cache_id.to_owned(),
                    ..Looks::default()
                });
            let mut moved = false;
            for &(repo, cursor) in marks {
                if looks.mark(repo).is_none_or(|m| m.cursor < cursor) {
                    looks.repos.insert(repo, Mark { at_ms, cursor });
                    moved = true;
                }
            }
            if !moved {
                return Ok(());
            }
            let text = serde_json::to_string(&looks).expect("numbers and text serialize");
            crate::paths::write_private(path, &text)
        })
    }
}

#[cfg(test)]
mod feed_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ngt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("looked").join("github.com-1")
    }

    fn mark(at_ms: i64, cursor: i64) -> Mark {
        Mark { at_ms, cursor }
    }

    /// Two windows save "since I last looked": per repo, the later cursor
    /// of one cache stays, and a look in a rebuilt cache replaces every
    /// mark. A save moves only its own repos (NEX-336).
    #[test]
    fn a_mark_never_moves_back_in_one_cache() {
        let path = scratch("looked");
        looked::save(&path, "a", 1, &[(7, 100), (8, 50)]).unwrap();
        looked::save(&path, "a", 2, &[(7, 90)]).unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!(
            (l.mark(7), l.mark(8)),
            (Some(mark(1, 100)), Some(mark(1, 50)))
        );
        looked::save(&path, "a", 3, &[(8, 60)]).unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!(
            (l.mark(7), l.mark(8)),
            (Some(mark(1, 100)), Some(mark(3, 60)))
        );
        assert_eq!(l.mark(9), None, "never looked at");
        looked::save(&path, "b", 4, &[(8, 5)]).unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!(l.cache_id, "b");
        assert_eq!((l.mark(7), l.mark(8)), (None, Some(mark(4, 5))));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// NEX-336: the one look of a file from before is the mark of every
    /// repo, until a repo gets its own. No mark is lost or made up. A file
    /// from before NEX-66 and a broken one read as never looked.
    #[test]
    fn an_old_look_becomes_every_repos_mark() {
        let path = scratch("looked-old");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "1000 40 a\n").unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!((l.cache_id.as_str(), l.base), ("a", Some(mark(1000, 40))));
        assert_eq!(
            (l.mark(7), l.mark(8)),
            (Some(mark(1000, 40)), Some(mark(1000, 40)))
        );
        // Below the old look: no move, and the file stays as it was.
        looked::save(&path, "a", 2000, &[(7, 30)]).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1000 40 a\n");
        looked::save(&path, "a", 2000, &[(7, 45)]).unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!(l.mark(7), Some(mark(2000, 45)));
        assert_eq!(l.mark(8), Some(mark(1000, 40)), "kept from the old look");
        for text in ["1000 40\n", "{\"cache_id\": 3}", "a b c\n", ""] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(looked::load(&path), None, "{text:?}");
        }
        // A save over a broken file starts from no marks.
        looked::save(&path, "a", 3000, &[(8, 2)]).unwrap();
        let l = looked::load(&path).unwrap();
        assert_eq!((l.mark(7), l.mark(8)), (None, Some(mark(3000, 2))));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// NEX-336: leaving moves each repo the feed showed up to the store's
    /// cursor at the read, never past a new event of that repo that the
    /// feed hid: by `--actor` or `--type` (`hid`), or by the view's filter.
    #[test]
    fn leaving_moves_only_past_what_was_shown() {
        let row = |repo: u64, seq: i64, new: bool| FeedRow {
            event: EventRecord {
                key: format!("activity:{seq}"),
                repo_db_id: repo,
                kind: "push".into(),
                git_ref: "refs/heads/main".into(),
                before_oid: None,
                after_oid: None,
                actor_login: None,
                actor_db_id: None,
                occurred_at: String::new(),
                occurred_at_ms: 0,
            },
            repo: String::new(),
            seq,
            new,
            pr: None,
            commits: None,
            pr_size: None,
            pr_size_later: false,
            pr_title: None,
            pr_branch: false,
            on_default: false,
            pr_merged: false,
        };
        let mut f = Feed {
            rows: vec![
                row(7, 9, true),
                row(8, 6, true),
                row(7, 5, true),
                row(9, 4, false),
            ],
            cursor: 12,
            ..Feed::default()
        };
        assert_eq!(f.looked(|_| true), [(7, 12), (8, 12), (9, 12)]);
        // The view's filter hid event 5 of repo 7, new, and event 4 of
        // repo 9, not new: only repo 7 stops below it, and repo 9 was not
        // shown.
        let shown = |r: &FeedRow| r.seq != 5 && r.seq != 4;
        assert_eq!(f.looked(shown), [(7, 4), (8, 12)]);
        // `--actor` hid event 3 of repo 8.
        f.hid.insert(8, 3);
        assert_eq!(f.looked(|_| true), [(7, 12), (8, 2), (9, 12)]);
    }

    #[test]
    fn older_reads_keep_scopes_and_stop_at_the_history_and_row_bounds() {
        let f = Filter {
            repo: Some("org/repo".into()),
            actor: Some("person".into()),
            kinds: vec!["force_push".into()],
            ..Filter::default()
        };
        let mut older = f.older(3).unwrap();
        assert_eq!(older.since, Since::Ago(Duration::from_secs(14 * 86_400)));
        older = older.older(3).unwrap();
        assert_eq!(older.since, Since::Ago(HISTORY));
        // NEX-340: on to what the cache keeps, then no further.
        older = older.older(3).unwrap();
        assert_eq!(older.since, Since::Ago(RETENTION));
        assert!(older.older(3).is_none());
        assert_eq!(
            (&older.repo, &older.actor, &older.kinds),
            (&f.repo, &f.actor, &f.kinds)
        );
        let last = Filter {
            since: Since::LastLooked,
            ..f
        };
        assert!(
            last.older(3).is_none(),
            "never change insertion-order last-look semantics"
        );
        let mut cut = last.older(10_000).unwrap();
        assert_eq!(cut.since, Since::LastLooked);
        while let Some(next) = cut.older(10_000) {
            cut = next;
        }
        assert_eq!(cut.limit, MAX_FEED_LIMIT);
    }

    #[test]
    fn since_parses_and_stays_within_the_retention() {
        assert_eq!(
            Since::parse("30m").unwrap(),
            Since::Ago(Duration::from_secs(1800))
        );
        assert_eq!(Since::parse("7d").unwrap(), Since::Ago(DEFAULT_SINCE));
        assert_eq!(Since::parse("last").unwrap(), Since::LastLooked);
        for bad in ["", "0d", "7", "7w", "-1d", "d", "91d", "7é", "日", "7🕒"] {
            assert!(Since::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn types_map_to_the_hosts_kinds() {
        use crate::grammar::{ActivityArgs, EventType};
        let f = Filter::from_args(&ActivityArgs {
            types: vec![EventType::Merge, EventType::Branch],
            ..ActivityArgs::default()
        })
        .unwrap();
        assert_eq!(
            f.kinds,
            [
                "pr_merge",
                "merge_queue_merge",
                "branch_creation",
                "branch_deletion"
            ]
        );
        assert_eq!(f.since, Since::Ago(DEFAULT_SINCE));
    }
}
