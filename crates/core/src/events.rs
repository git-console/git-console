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

use crate::landed::{Landings, read_facts, read_landings};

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
    /// The actor's account type as the host gives it (NEX-376): REST's
    /// `type`, read as GraphQL's `__typename` (NEX-237). `Unknown` for an
    /// event stored before gic read it, and with no actor.
    pub actor_kind: gic_proto::AuthorKind,
    /// The host's timestamp, verbatim.
    pub occurred_at: String,
    pub occurred_at_ms: i64,
}

/// A push to a branch whose PR gic reads (founder report 2026-11-06):
/// the event, its pushed commit, and its branch without `refs/heads/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushToRead {
    pub event_key: String,
    pub oid: String,
    pub branch: String,
}

/// What the host said of a push's PR when gic read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushPr {
    pub event_key: String,
    /// The one PR from the pushed branch that holds the commit, or else
    /// the one PR of the branch the host records with the commit as a
    /// head (NEX-319). `None`: no such PR, or more than one.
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
/// stays, also when a later batch fails. A push in no list was not
/// reached before the read's budget ran out (NEX-358): nothing is stored
/// for it, and it is read again at the next sync.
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

/// The time one repo's sync spends on the PRs of its pushes: no new
/// query starts after it (NEX-358). On oven-sh/bun GitHub took about
/// 0.4 s per pushed commit, and 100 pushes took 51 to 72 s in every sync
/// while 12,843 pushes waited. The pushes not reached are read first in
/// the next sync, newest first.
pub const PUSH_PRS_FOR: Duration = Duration::from_secs(10);

/// How long after its start a command's sync of my world still starts
/// history work: the PRs of pushes that no landing maps, and older events.
/// A first `gic sync` of 8 busy repos took 587 s, 315 s of it for history
/// (2027-01-02), and agents stop a command after 2 to 10 minutes. The
/// next sync goes on from there. The TUI waits for none of it and has no
/// such limit.
pub const HISTORY_WORK_FOR: Duration = Duration::from_secs(60);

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
    /// The newest event of the last whole walk, and its time: where the
    /// known part starts. `None` for the time when that event is no
    /// longer stored. Events stored since (a first page stored early,
    /// #691) are newer and are no known part.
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
    page: F,
) -> crate::Result<RepoEvents>
where
    F: FnMut(Option<String>, Option<String>) -> Fut,
    Fut: std::future::Future<Output = crate::Result<ActivityPage>>,
{
    let mut walk = NewWalk::new(repo_db_id, state, now_ms);
    match walk.read(MAX_PAGES, page).await? {
        Some(read) => Ok(read),
        None => Err(crate::Error::Internal(
            "the new-events walk ended before its cap".into(),
        )),
    }
}

/// One repo's read of new events (`read_new`), which can pause between
/// pages (NEX-337): the world sync reads the newest page of every repo
/// first, and the rest of each walk after. It reads the same pages as one
/// walk would.
#[derive(Debug)]
pub struct NewWalk {
    repo_db_id: u64,
    /// The stored state's ETag and history start.
    etag: Option<String>,
    stored_etag: Option<String>,
    stored_complete_ms: Option<i64>,
    oldest_kept: i64,
    overlap_from: Option<i64>,
    now_ms: i64,
    events: Vec<EventRecord>,
    first_etag: Option<String>,
    cursor: Option<String>,
    pages: usize,
}

impl NewWalk {
    pub fn new(repo_db_id: u64, state: &EventState, now_ms: i64) -> Self {
        Self {
            repo_db_id,
            // Only a store with events can say "unchanged".
            etag: state.newest_key.as_ref().and(state.etag.clone()),
            stored_etag: state.etag.clone(),
            stored_complete_ms: state.complete_since_ms,
            oldest_kept: now_ms - RETENTION.as_millis() as i64,
            // Only a good sync's events say where the known part starts. A
            // sync stores its first page before the walk ends (NEX-169);
            // after a failed or stopped walk that page is no known part:
            // reading only down to it would mark the whole retention
            // complete and leave a gap. So the state's time is that of
            // the last whole walk's newest event (#691), and a first
            // sync has no success yet.
            overlap_from: state
                .last_success_ms
                .and(state.newest_at_ms)
                .map(|t| t - OVERLAP.as_millis() as i64),
            now_ms,
            events: Vec::new(),
            first_etag: None,
            cursor: None,
            pages: 0,
        }
    }

    /// Pages read so far.
    pub fn pages(&self) -> usize {
        self.pages
    }

    /// Read pages until the walk ends, or until it has read `until`
    /// pages in all. `Some`: the walk ended (at the latest at
    /// `MAX_PAGES`); `None`: it waits for the next call.
    pub async fn read<F, Fut>(
        &mut self,
        until: usize,
        mut page: F,
    ) -> crate::Result<Option<RepoEvents>>
    where
        F: FnMut(Option<String>, Option<String>) -> Fut,
        Fut: std::future::Future<Output = crate::Result<ActivityPage>>,
    {
        while self.pages < until.min(MAX_PAGES) {
            let n = self.pages;
            let answer = page(
                self.cursor.take(),
                if n == 0 { self.etag.clone() } else { None },
            )
            .await?;
            self.pages += 1;
            let (batch, next, tag) = match answer {
                ActivityPage::NotModified if n == 0 => {
                    return Ok(Some(RepoEvents {
                        repo_db_id: self.repo_db_id,
                        events: Vec::new(),
                        etag: self.stored_etag.clone(),
                        complete_since_ms: None,
                        not_modified: true,
                        older_cursor: None,
                    }));
                }
                ActivityPage::NotModified => {
                    return Err(crate::Error::Internal(
                        "a later activity page answered 304".into(),
                    ));
                }
                ActivityPage::Page { events, next, etag } => (events, next, etag),
            };
            if n == 0 {
                self.first_etag = tag;
            }
            let mut reached_known = false;
            let mut reached_old = false;
            for e in batch {
                if e.occurred_at_ms < self.oldest_kept {
                    reached_old = true;
                    break;
                }
                // Past the stored history, with a margin: GitHub may index
                // an event later than its time (NEX-60). Known keys are
                // ignored when stored.
                if self
                    .overlap_from
                    .is_some_and(|from| e.occurred_at_ms < from)
                {
                    reached_known = true;
                    break;
                }
                self.events.push(e);
            }
            if reached_known || reached_old || next.is_none() {
                // Complete back to the retention limit or the start of the
                // repo's history; at the known part, unchanged: it goes on
                // where it stands when this is stored, which an
                // older-events read may have moved since `state` was read
                // (#417).
                let complete_since_ms = match (reached_known, self.stored_complete_ms) {
                    (true, Some(_)) => None,
                    _ => Some(self.oldest_kept),
                };
                return Ok(Some(RepoEvents {
                    repo_db_id: self.repo_db_id,
                    events: std::mem::take(&mut self.events),
                    etag: self.first_etag.take(),
                    complete_since_ms,
                    not_modified: false,
                    // The known part goes on where it stood.
                    older_cursor: (!reached_known).then_some(None),
                }));
            }
            self.cursor = next;
        }
        if self.pages < MAX_PAGES {
            return Ok(None);
        }
        // The page cap came first: complete only from the oldest event
        // read. A later sync reads on from the next page (NEX-162); after
        // a gap in a known history, that page is the gap's newest end.
        let since = self.events.last().map(|e| e.occurred_at_ms);
        Ok(Some(RepoEvents {
            repo_db_id: self.repo_db_id,
            events: std::mem::take(&mut self.events),
            etag: self.first_etag.take(),
            complete_since_ms: since,
            not_modified: false,
            // No cursor once the history reaches `HISTORY`: nothing older
            // is read.
            older_cursor: Some(
                since
                    .filter(|s| *s > self.now_ms - HISTORY.as_millis() as i64)
                    .and(self.cursor.take()),
            ),
        }))
    }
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

/// A feed on screen (NEX-337): Activity or Landed, and the repo it asks
/// for (`owner/name`), if one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnScreen {
    pub repo: Option<String>,
}

/// Why a feed that asks for one repo by name covers no repo (NEX-337).
/// Set by the session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RepoAsked {
    /// The feed covers the repo, or asks for none.
    #[default]
    Read,
    /// In `[changes] repos`, or asked for by the user
    /// (`Command::ReadRepo`), and not read yet: the next world sync looks
    /// it up and reads it.
    Queued,
    /// One of those, and GitHub did not find it, or this account cannot
    /// see it.
    NotFound,
    /// Not in my world: gic does not read it.
    NotRead,
}

impl RepoAsked {
    /// Why a feed that asks for `repo` by name is not read, if it is not
    /// (NEX-337): the one rule of the TUI, the CLI and `gic mcp`
    /// (NEX-362). `covered`: the repos of my world the feed covers;
    /// `config`: `[changes] repos`; `not_found`: the config repos GitHub
    /// did not find (`Cache::config_not_found`). Names compare in any
    /// case. A stored name the config no longer lists says nothing of
    /// the repo.
    pub fn of(
        repo: Option<&str>,
        covered: u64,
        config: &[String],
        not_found: &[(String, i64)],
    ) -> Self {
        let Some(name) = repo.filter(|_| covered == 0) else {
            return Self::Read;
        };
        let same = |n: &str| n.eq_ignore_ascii_case(name);
        if !config.iter().any(|n| same(n)) {
            Self::NotRead
        } else if not_found.iter().any(|(n, _)| same(n)) {
            Self::NotFound
        } else {
            Self::Queued
        }
    }

    /// Its word in the CLI's `meta.repo_status` (NEX-362).
    pub fn code(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Queued => "queued",
            Self::NotFound => "not_found",
            Self::NotRead => "not_read",
        }
    }
}

/// A name of `[changes] repos` whose lookup failed (#775).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFailed {
    pub name: String,
    pub fault: ConfigFault,
    /// The error, with what helps where gic knows it. For `Renamed` the
    /// repo's name now.
    pub why: String,
}

/// What a lookup says of the repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFault {
    /// GitHub did not find it, or this account cannot see it.
    NotFound,
    /// GitHub has it under another name. gic reads it, and looks the old
    /// name up again once a day.
    Renamed,
    /// Nothing: the network or the host failed, and can work next time.
    Passing,
    /// Nothing: the host refuses the read, and the next one likely too.
    Refused,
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
    /// `[changes] repos` that could not be looked up (NEX-52): nothing of
    /// them is read, and the next sync looks them up again. And the renamed
    /// ones, which are read.
    pub unknown_config: Vec<ConfigFailed>,
    /// Repos whose older events a later sync goes on reading (NEX-162).
    pub history_left: usize,
}

impl WorldSync {
    /// Add what one step did.
    fn add(&mut self, step: WorldSync) {
        self.new_events += step.new_events;
        self.landed += step.landed;
        self.failed.extend(step.failed);
        self.history_left += step.history_left;
    }

    /// What the config's names need, each cause once with its names (#775).
    /// `None`: every name was found.
    pub fn config_problem(&self) -> Option<String> {
        let mut said: Vec<((ConfigFault, &str), Vec<&str>)> = Vec::new();
        for c in &self.unknown_config {
            // GitHub's answer for a name not found names it again.
            let why = match c.fault {
                ConfigFault::NotFound => "",
                _ => c.why.as_str(),
            };
            match said.iter_mut().find(|(k, _)| *k == (c.fault, why)) {
                Some((_, names)) => names.push(&c.name),
                None => said.push(((c.fault, why), vec![&c.name])),
            }
        }
        let words = said.iter().map(|((fault, why), names)| {
            let names = names.join(", ");
            match fault {
                ConfigFault::NotFound => {
                    format!("[changes] repos not found or not visible: {names}")
                }
                ConfigFault::Renamed => {
                    format!("[changes] repos renamed: {names} is now {why}; write its new name")
                }
                ConfigFault::Passing => {
                    format!("[changes] repos not read, the next sync tries again: {names} ({why})")
                }
                ConfigFault::Refused => format!("[changes] repos not read: {names} ({why})"),
            }
        });
        let words: Vec<String> = words.collect();
        (!words.is_empty()).then(|| words.join(" · "))
    }

    /// The config's names that nothing is read of.
    pub fn config_unread(&self) -> impl Iterator<Item = &ConfigFailed> {
        (self.unknown_config.iter()).filter(|c| c.fault != ConfigFault::Renamed)
    }
}

/// Read new events for every repo of my world: the repos of my sections,
/// `extra` (`owner/name` from the config, looked up once), and the repos
/// of what `follows` follows, until it ends (NEX-438). Then read
/// older events of the repos whose history does not reach `HISTORY` yet
/// (NEX-162). A failure of one repo is recorded and the others go on; a
/// rate limit or a refused token stops the run, since every next request
/// would fail too. For a command, which waits for the end: it starts no
/// history work after `HISTORY_WORK_FOR`.
pub async fn sync_world<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    follows: &crate::follows::Choices,
    clock: crate::session::Clock,
) -> crate::Result<WorldSync> {
    let scope = Scope {
        extra,
        follows,
        only: None,
        history: Some(HISTORY_WORK_FOR),
    };
    held_world(provider, cache, scope, clock, &|| {}, &|| None).await
}

/// `sync_world` for one repo of my world (`owner/name`, any case): what a
/// command that shows only this repo needs. The others keep what they
/// have, with its age. A name that is not in my world reads nothing.
pub async fn sync_repo<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    follows: &crate::follows::Choices,
    only: &str,
    clock: crate::session::Clock,
) -> crate::Result<WorldSync> {
    let scope = Scope {
        extra,
        follows,
        only: Some(only),
        history: Some(HISTORY_WORK_FOR),
    };
    held_world(provider, cache, scope, clock, &|| {}, &|| None).await
}

/// `sync_world`, and `progress` is called after each repo that stored
/// something, so open feeds can show it before the run ends (NEX-162).
/// A stored rate limit, the world sync's own or a section's, stops it
/// before any request; a rate limit it meets is stored for every process
/// and every section (NEX-183). `focus` names the repo (`owner/name`)
/// the feed on screen asks for, if any: its reads go first (NEX-337). It
/// is asked again before each step. `follows`: the follow file's choices;
/// the repos of what is followed stay in my world until it ends (NEX-438).
pub async fn sync_world_with<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    extra: &[String],
    follows: &crate::follows::Choices,
    clock: crate::session::Clock,
    progress: &(dyn Fn() + Sync),
    focus: &(dyn Fn() -> Option<String> + Sync),
) -> crate::Result<WorldSync> {
    let scope = Scope {
        extra,
        follows,
        only: None,
        history: None,
    };
    held_world(provider, cache, scope, clock, progress, focus).await
}

/// Which repos a world sync reads, and for how long.
struct Scope<'a> {
    extra: &'a [String],
    follows: &'a crate::follows::Choices,
    /// Only this repo of them.
    only: Option<&'a str>,
    /// When it starts no more history; `None`: no limit.
    history: Option<Duration>,
}

/// Read, unless a stored rate limit holds the account; store one it meets.
async fn held_world<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    scope: Scope<'_>,
    clock: crate::session::Clock,
    progress: &(dyn Fn() + Sync),
    focus: &(dyn Fn() -> Option<String> + Sync),
) -> crate::Result<WorldSync> {
    if let Some(e) = rate_limit_held(cache, clock).await? {
        return Err(e);
    }
    let result = world(provider, cache, scope, clock, progress, focus).await;
    if let Err(e) = &result {
        hold_rate_limit(cache, e, clock).await;
    }
    result
}

/// The stored rate limit that holds the account now, as the error a
/// request would meet (NEX-183): the world sync's own, or a section's.
/// It stops the world sync, `:next`'s sync and a one-section sync before
/// they ask the host (NEX-350). A wait further ahead than the client's
/// longest is from before a backward clock step (NEX-91).
pub async fn rate_limit_held(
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

/// An error while a stored rate limit holds the account: a read the user
/// asked for then sends nothing and says why (NEX-371).
pub(crate) async fn not_held(
    cache: &crate::cache::Cache,
    clock: crate::session::Clock,
) -> crate::Result<()> {
    match rate_limit_held(cache, clock).await? {
        Some(held) => Err(held),
        None => Ok(()),
    }
}

/// Store a rate limit the world sync or `:next`'s details met, for every
/// process and every section: it binds the account (NEX-52, NEX-183,
/// NEX-350).
pub(crate) async fn hold_rate_limit(
    cache: &crate::cache::Cache,
    e: &crate::Error,
    clock: crate::session::Clock,
) {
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

/// `history`: how long after the start the run may still start history
/// work, the PRs of old pushes and older events. `None`: always.
async fn world<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    scope: Scope<'_>,
    clock: crate::session::Clock,
    progress: &(dyn Fn() + Sync),
    focus: &(dyn Fn() -> Option<String> + Sync),
) -> crate::Result<WorldSync> {
    let Scope {
        extra,
        follows,
        only,
        history,
    } = scope;
    let now = clock();
    let run_began = tokio::time::Instant::now();
    let history_over = || history.is_some_and(|h| run_began.elapsed() >= h);
    let mut repos = cache.world_repos(now - STAY.as_millis() as i64).await?;
    // Only these renew the stay; a repo in the world only by its stay
    // leaves when the stay ends (NEX-106). A followed change's repo is
    // one of them until the change ends (NEX-438).
    let mut current = cache.section_repos().await?;
    for id in cache.followed_repos(follows.clone(), now).await? {
        if !repos.contains(&id) {
            repos.push(id);
        }
        if !current.contains(&id) {
            current.push(id);
        }
    }
    let mut unknown_config = Vec::new();
    // What the lookups learned, stored for later runs (NEX-312): a name
    // found, or one GitHub did not find and when gic looked.
    let mut found = Vec::new();
    let mut not_found = Vec::new();
    let (mut looked_up, stopped) = look_up(provider, cache, extra, clock).await?;
    for name in extra {
        // A name twice in the config is looked up once, and is in the
        // cache by now unless the lookup failed. Or an error stopped the
        // lookups before this one.
        let known = match (
            looked_up.remove(name),
            cache.named_repo(name.clone()).await?,
        ) {
            (None, None) => continue,
            (None, Some(known)) => known,
            (Some((started, answer)), known) => {
                match (answer, known) {
                    (Ok(repo), _) => {
                        let known = crate::cache::NamedRepo {
                            db_id: repo.db_id,
                            full_name: repo.full_name.clone(),
                            seen_at_ms: started,
                        };
                        // With its world mark: a prune between the two
                        // would take the repo (NEX-353).
                        cache
                            .record_config_repo(name.clone(), repo, started, now)
                            .await?;
                        known
                    }
                    // An old name that could not be looked up again still
                    // means the repo it meant before. One that GitHub no
                    // longer knows means none.
                    (Err(e), Some(known)) if e.code() != crate::ErrorCode::NotFound => {
                        tracing::warn!(
                            code = e.code().as_str(),
                            "a config repo's old name cannot be looked up again"
                        );
                        known
                    }
                    (Err(e), _) => {
                        tracing::warn!(code = e.code().as_str(), "a config repo cannot be read");
                        let fault = if e.code() == crate::ErrorCode::NotFound {
                            not_found.push((name.clone(), started));
                            ConfigFault::NotFound
                        } else if e.is_transient() {
                            ConfigFault::Passing
                        } else {
                            ConfigFault::Refused
                        };
                        let why = match e.remediation().filter(|_| e.is_org_denial()) {
                            Some(hint) => format!("{e} · {hint}"),
                            None => e.to_string(),
                        };
                        unknown_config.push(ConfigFailed {
                            name: name.clone(),
                            fault,
                            why,
                        });
                        continue;
                    }
                }
            }
        };
        let id = known.db_id;
        if known.renamed(name) {
            unknown_config.push(ConfigFailed {
                name: name.clone(),
                fault: ConfigFault::Renamed,
                why: known.full_name,
            });
        }
        found.push(name.clone());
        if !repos.contains(&id) {
            repos.push(id);
        }
        current.push(id);
    }
    // What was found before a rate limit is stored: it is not asked again.
    if let Some(e) = stopped {
        return Err(e);
    }
    cache
        .record_config_lookups(extra.to_vec(), found, not_found)
        .await?;
    cache.mark_world(current, now).await?;
    if let Some(only) = only {
        let id = cache.repo_id(only.to_owned()).await?;
        repos.retain(|r| Some(*r) == id);
    }
    let world = repos.clone();
    let out = WorldSync {
        repos: repos.len(),
        unknown_config,
        ..WorldSync::default()
    };
    // The order (NEX-337): the newest page of every repo first, cheap
    // with ETags; then the rest of each repo's new pages and its landings.
    // A repo the feed on screen asks for goes first, with all its reads;
    // then the repos never read, then by ID. A new repo shows within
    // seconds, not after the landings of every repo before it. `ABREAST`
    // workers take the steps in this order (#1009).
    let newest: std::collections::VecDeque<u64> = {
        let mut order = Vec::with_capacity(repos.len());
        for &repo in &repos {
            let read_before = cache.event_state(repo).await?.last_success_ms.is_some();
            order.push((read_before, repo));
        }
        order.sort_unstable();
        order.into_iter().map(|(_, repo)| repo).collect()
    };
    let order = newest.clone();
    let steps = tokio::sync::Mutex::new(Steps {
        newest,
        ..Steps::default()
    });
    let done = std::sync::Mutex::new(out);
    // The feeds are told as soon as a repo's events or landings are stored
    // (NEX-169), before later reads can hold them up. A failure is told
    // with the next step.
    let told = Told {
        untold: false.into(),
        progress,
    };
    let began = std::time::Instant::now();
    // The failure that stops the run: its repo, the read's start, and if
    // its events were not read. It is stored after the run stopped: while
    // it was stored first, the reads next to it asked for more repos.
    let stopped_at = std::sync::Mutex::new(None);
    let stop = |e: crate::Error, repo: u64, started: i64, events: bool| {
        *lock(&stopped_at) = Some((repo, started, events));
        Err(e)
    };
    let all_read = abreast(|| async {
        loop {
            let mut out = WorldSync::default();
            let task = steps.lock().await.next(cache, focus).await?;
            match task {
                None => return Ok(()),
                Some(Task::Newest(repo)) => {
                    let state = cache.event_state(repo).await?;
                    told.tell();
                    let repo_began = std::time::Instant::now();
                    let mut t = Rest {
                        repo,
                        started: clock(),
                        walk: None,
                        // A first sync changes the feeds' counts, rows or not.
                        first: state.last_success_ms.is_none(),
                        early_added: 0,
                        events_ms: 0,
                    };
                    let mut walk = NewWalk::new(repo, &state, t.started);
                    let got = walk_pages(provider, cache, &mut walk, 1, &mut t, progress).await;
                    t.events_ms = repo_began.elapsed().as_millis() as u64;
                    let read = match got {
                        Ok(Some(r)) => {
                            told.note(store_new(cache, r, &t, &mut out).await?);
                            told.tell();
                            true
                        }
                        Ok(None) => {
                            t.walk = Some(walk);
                            true
                        }
                        Err(e) if e.stops_all() => return stop(e, repo, t.started, true),
                        Err(e) => {
                            out.new_events += t.early_added;
                            new_events_failed(cache, repo, t.started, e, &mut out).await?;
                            told.note(true);
                            false
                        }
                    };
                    if read {
                        steps.lock().await.rest.push(t);
                    }
                }
                Some(Task::Rest(mut t)) => {
                    let repo_began = std::time::Instant::now();
                    let mut read = true;
                    // A new repo with more pages: its newest page is stored
                    // and holds its newest landings. They show now, not
                    // after the walk and the PRs of 30 days of landings.
                    if t.first && t.walk.is_some() {
                        let started = clock();
                        match first_landings(provider, cache, t.repo, started, clock).await {
                            Ok(stored) => {
                                told.note(stored);
                                told.tell();
                            }
                            // Its events are not read whole yet.
                            Err(e) if e.stops_all() => return stop(e, t.repo, t.started, true),
                            // The read below asks again, and records it.
                            Err(e) => tracing::warn!(
                                code = e.code().as_str(),
                                "the first landings of repo {}: {}",
                                t.repo,
                                e.log_text()
                            ),
                        }
                    }
                    if let Some(mut walk) = t.walk.take() {
                        let got =
                            walk_pages(provider, cache, &mut walk, MAX_PAGES, &mut t, progress)
                                .await
                                .and_then(|r| {
                                    r.ok_or_else(|| {
                                        crate::Error::Internal(
                                            "the new-events walk did not end".into(),
                                        )
                                    })
                                });
                        match got {
                            Ok(r) => {
                                told.note(store_new(cache, r, &t, &mut out).await?);
                                told.tell();
                            }
                            Err(e) if e.stops_all() => return stop(e, t.repo, t.started, true),
                            Err(e) => {
                                out.new_events += t.early_added;
                                new_events_failed(cache, t.repo, t.started, e, &mut out).await?;
                                told.note(true);
                                read = false;
                            }
                        }
                    }
                    if read {
                        let events_ms = t.events_ms + repo_began.elapsed().as_millis() as u64;
                        // The feeds show the events before the repo's landings.
                        // A new repo's landings show first (#1009): what
                        // belongs to them waits for every new repo's.
                        let mut facts = None;
                        let started = clock();
                        let landings = read_landings(provider, cache, t.repo, started).await;
                        let whole = match landings {
                            Ok(l) if l.waits() => {
                                if let Some(early) = l.early() {
                                    cache.record_early_landings(early, started, clock()).await?;
                                    told.note(true);
                                }
                                facts = Some(l);
                                None
                            }
                            Ok(l) => Some(read_facts(provider, l).await),
                            Err(e) => Some(Err(e)),
                        };
                        if let Some(read) = whole {
                            let read = match read {
                                Err(e) if e.stops_all() => return stop(e, t.repo, started, false),
                                read => read,
                            };
                            let landed =
                                store_landed(cache, t.repo, started, read, clock, &mut out).await?;
                            told.note(landed > 0);
                        }
                        told.tell();
                        tracing::debug!(
                            repo = t.repo,
                            events_ms,
                            ms = t.events_ms + repo_began.elapsed().as_millis() as u64,
                            "repo read"
                        );
                        let mut steps = steps.lock().await;
                        match facts {
                            Some(landings) => steps.facts.push((t.repo, landings)),
                            None => steps.read.push(t.repo),
                        }
                    }
                }
                Some(Task::Facts(repo, landings)) => {
                    let started = landings.now_ms;
                    let read = match read_facts(provider, *landings).await {
                        Err(e) if e.stops_all() => return stop(e, repo, started, false),
                        read => read,
                    };
                    let landed = store_landed(cache, repo, started, read, clock, &mut out).await?;
                    told.note(landed > 0);
                    told.tell();
                    steps.lock().await.read.push(repo);
                }
            }
            lock(&done).add(out);
        }
    })
    .await;
    if let Err(e) = all_read {
        let at = lock(&stopped_at).take();
        if let Some((repo, started, events)) = at {
            let mut out = WorldSync::default();
            if events {
                new_events_failed(cache, repo, started, e, &mut out).await?;
            } else {
                store_landed(cache, repo, started, Err(e), clock, &mut out).await?;
            }
            // Both give the error of a stop back.
            return Err(crate::Error::Internal("a stopped sync went on".into()));
        }
        return Err(e);
    }
    let Steps {
        mut read,
        mut asked,
        ..
    } = steps.into_inner();
    // The passes below go in the order above, not in the order in which
    // the repos' reads ended; the feed's repo first here too.
    read.sort_by_key(|r| order.iter().position(|o| o == r));
    if let Some(f) = asked.id(cache, focus()).await?
        && let Some(i) = read.iter().position(|r| *r == f)
    {
        let repo = read.remove(i);
        read.insert(0, repo);
    }
    let new_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // How long each repo keeps CI history (NEX-75): once a day per repo,
    // a few repos per run, before the minutes of history below: until
    // then "no runs" reads unknown. A failure leaves it for a later run.
    let due = cache
        .retention_due(world, now - crate::ci::DAY_MS, RETENTION_PER_RUN)
        .await?;
    let asked = !due.is_empty();
    for (repo, name) in due {
        let at = clock();
        match provider.ci_retention(&name, at).await {
            Ok(kept) => cache.record_retention(repo, kept, at).await?,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "CI retention of repo {repo}: {}",
                e.log_text()
            ),
        }
    }
    if asked {
        progress();
    }
    let retention_ms = began.elapsed().as_millis() as u64;
    // The PRs of pushes, once every repo has its new events and landings
    // (review of #430): a slow read must not hold up the next repo's new
    // events, and a push a landing maps is not read here. The feeds hear
    // of each repo whose reads changed a row. A host that is down ends
    // the pass, not the sync (second review of #430): the next repo's
    // reads would fail too, after the client's tries.
    let began = std::time::Instant::now();
    // One repo at a time: each has `PUSH_PRS_FOR`, which counts the wait
    // for the lane too, and a rate limit stores what was read before it.
    for &repo in &read {
        if history_over() {
            break;
        }
        let pass = push_prs_of(provider, cache, repo, clock).await?;
        told.note(pass.changed > 0);
        told.tell();
        if pass.host_down {
            break;
        }
    }
    let push_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // Older events, once every repo has its new ones (NEX-162).
    let queue = std::sync::Mutex::new(std::collections::VecDeque::from(read));
    abreast(|| async {
        while let Some(repo) = take(&queue) {
            let state = cache.event_state(repo).await?;
            let started = clock();
            if !history_due(&state, started) {
                continue;
            }
            if history_over() {
                lock(&done).history_left += 1;
                continue;
            }
            told.tell();
            let mut out = WorldSync::default();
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
            told.note(true);
            told.tell();
            lock(&done).add(out);
        }
        Ok(())
    })
    .await?;
    let out = done
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let older_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // Followed PRs that no list reads (#928): their detail again, once it
    // passed its limit, so auto-merge and the other detail facts do not
    // stay old. A few per sync and per hour.
    let details = follow_details(provider, cache, follows, clock).await?;
    let details_ms = began.elapsed().as_millis() as u64;
    let began = std::time::Instant::now();
    // Followed issues (#900): their closing PRs again, so a fix PR that
    // came after the last read shows. A few per sync and per hour.
    let issues = follow_issues(provider, cache, follows, clock).await?;
    // Retention of the events, once a day (#1017). A failure keeps the
    // rows, and does not fail the sync.
    if let Err(e) = cache.prune_events_if_due(clock()).await {
        tracing::warn!("cannot remove old events: {}", e.log_text());
    }
    tracing::debug!(
        new_ms,
        push_ms,
        older_ms,
        retention_ms,
        details,
        details_ms,
        issues,
        issues_ms = began.elapsed().as_millis() as u64,
        "world sync steps"
    );
    Ok(out)
}

/// How long after the last read of a followed issue's closing PRs, or
/// after its last claim, the world sync reads them again (#900).
pub const FOLLOW_ISSUE_EVERY_MS: i64 = 60 * 60 * 1000;
/// Followed issues that one world sync reads at most (#900): one request
/// each.
pub const FOLLOW_ISSUES_PER_SYNC: usize = 3;
/// Followed issues that the world syncs read in an hour at most, over
/// every process (#900): one issue's read cost 1 point (cli/cli and
/// astral-sh/uv, 2026-12-08), so at most 20 points an hour.
pub const FOLLOW_ISSUES_PER_HOUR: usize = 20;

/// Read again followed issues that nothing else read within the hour
/// (#900; `follow.md`, section 2), as `Cache::claim_follow_issues` picks
/// them, through the issue read of the issue view and `:next`
/// (`issue_records::read_issue`), which stores the issue and its closing
/// PRs in one transaction. In the background lane, never on the UI loop.
/// A rate limit, a refused token or a cache failure stops the sync;
/// another failure (also an organization's denial of one issue) is
/// logged, keeps the stored facts, and its issue waits for its claim to
/// pass (one hour). How many were stored.
async fn follow_issues<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    follows: &crate::follows::Choices,
    clock: crate::session::Clock,
) -> crate::Result<usize> {
    // Only a choice follows an issue: with none, no claim on the writer.
    let any = (follows.keys()).any(|k| {
        matches!(
            crate::follows::Key::parse(k),
            Some(crate::follows::Key::Issue(_))
        )
    });
    if !any {
        return Ok(0);
    }
    let picked = cache
        .claim_follow_issues(
            follows.clone(),
            clock(),
            FOLLOW_ISSUES_PER_SYNC,
            FOLLOW_ISSUES_PER_HOUR,
        )
        .await?;
    let mut stored = 0;
    for id in picked {
        let target = crate::grammar::IssueTarget::Id(id);
        match crate::issue_records::read_issue(provider, cache, &target, clock).await {
            Ok(()) => {
                stored += 1;
                tracing::debug!("a followed issue read again");
            }
            Err(e) if e.stops_all() => return Err(e),
            // The store failed: a data path error, as in `follow_details`.
            Err(e @ crate::Error::Cache { .. }) => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "a followed issue's read: {}",
                e.log_text()
            ),
        }
    }
    Ok(stored)
}

/// Followed PRs whose detail one world sync reads at most (#928): one
/// batch request.
pub const FOLLOW_DETAILS_PER_SYNC: usize = crate::provider::DETAIL_BATCH;
/// Followed PRs whose detail the world syncs read in an hour at most, over
/// every process (#928): a batch of three cost 4 points (cli/cli,
/// 2026-12-06), so at most about 80 points an hour.
pub const FOLLOW_DETAILS_PER_HOUR: usize = 60;

/// Read again the detail of followed PRs that no list reads (#928), and
/// of listed ones with auto-merge on whose detail is old (#948;
/// `follow.md`, section 2), as `Cache::claim_follow_details` picks them:
/// in the background lane, never on the UI loop. A rate limit or a
/// refused token stops the sync; another failure is logged and its PR
/// waits for its claim to pass (one hour). How many were stored.
async fn follow_details<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    follows: &crate::follows::Choices,
    clock: crate::session::Clock,
) -> crate::Result<usize> {
    let picked = cache
        .claim_follow_details(
            follows.clone(),
            clock(),
            FOLLOW_DETAILS_PER_SYNC,
            FOLLOW_DETAILS_PER_HOUR,
        )
        .await?;
    let read = read_details(provider, cache, picked, clock).await?;
    Ok(read.stored)
}

/// What one batch of followed PRs' details gave.
#[derive(Debug, Default)]
pub(crate) struct DetailsRead {
    pub stored: usize,
    /// The PRs GitHub answered for: their detail is stored, or GitHub has
    /// none for this token (gone, or an organization keeps it). Every other
    /// PR asked for has no answer yet (#670).
    pub answered: Vec<gic_proto::PrId>,
}

/// Read and store the details of followed PRs in one batch request (at
/// most `DETAIL_BATCH`), in the caller's lane. A rate limit or a refused
/// token is returned; another failure is logged, and its PRs are not
/// among `answered`.
pub(crate) async fn read_details<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    picked: Vec<(gic_proto::PrId, String)>,
    clock: crate::session::Clock,
) -> crate::Result<DetailsRead> {
    if picked.is_empty() {
        return Ok(DetailsRead::default());
    }
    let (ids, nodes): (Vec<gic_proto::PrId>, Vec<String>) = picked.into_iter().unzip();
    let started = clock();
    let details = match provider.pr_details(&nodes).await {
        Ok(details) => details,
        Err(e) if e.stops_all() => return Err(e),
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "followed PRs' details: {}",
                e.log_text()
            );
            return Ok(DetailsRead::default());
        }
    };
    // A batch answers each PR asked, in order: another count is no answer,
    // as for the prefetch. The claims hold an hour.
    if details.len() != ids.len() {
        tracing::warn!(
            asked = ids.len(),
            got = details.len(),
            "followed PRs' details: the batch returned another row count"
        );
        return Ok(DetailsRead::default());
    }
    let mut out = DetailsRead::default();
    for (id, detail) in ids.iter().zip(details) {
        match detail {
            Ok(d) if d.pr.repo.db_id == id.repo_db_id && d.pr.number == id.number => {
                cache.record_pr_detail(started, d).await?;
                out.stored += 1;
                out.answered.push(id.clone());
            }
            Ok(_) => tracing::warn!("a followed PR's detail read gave another PR"),
            // An organization's denial is of this PR alone (NEX-400).
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "a followed PR's detail: {}",
                    e.log_text()
                );
                if e.is_org_denial() || e.code() == crate::ErrorCode::NotFound {
                    out.answered.push(id.clone());
                }
            }
        }
    }
    Ok(out)
}

/// One step of the world sync (NEX-337).
enum Task {
    /// A repo's newest events page.
    Newest(u64),
    /// The rest of its new pages, then its landings.
    Rest(Box<Rest>),
    /// What belongs to a new repo's landings: runs, releases, sizes.
    Facts(u64, Box<Landings>),
}

/// How long an old name of a repo in the config means that repo before gic
/// asks the host again: another repo can take the name.
const OLD_NAME_HOLDS: Duration = Duration::from_secs(24 * 60 * 60);

/// The answers for the config's repos that the cache does not know, and for
/// old names, each with when it was asked for.
type LookedUp = std::collections::HashMap<String, (i64, crate::Result<crate::cache::RepoRecord>)>;

/// Look up the config's repos that the cache does not know, and once a day
/// those the config names by an old name, side by side (#1009). An error
/// that stops every read ends the lookups: it comes with the answers
/// before it. One organization's denial says nothing of the others.
async fn look_up<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    names: &[String],
    clock: crate::session::Clock,
) -> crate::Result<(LookedUp, Option<crate::Error>)> {
    let mut unknown = std::collections::VecDeque::new();
    for name in names {
        let holds = (cache.named_repo(name.clone()).await?).is_some_and(|r| {
            !r.renamed(name) || clock() - r.seen_at_ms < OLD_NAME_HOLDS.as_millis() as i64
        });
        if !holds && !unknown.contains(name) {
            unknown.push_back(name.clone());
        }
    }
    let unknown = std::sync::Mutex::new(unknown);
    let found = std::sync::Mutex::new((LookedUp::new(), None));
    abreast(|| async {
        while let Some(name) = take(&unknown) {
            let started = clock();
            match provider.repo(&name).await {
                Err(e) if e.stops_all() => {
                    lock(&unknown).clear();
                    lock(&found).1 = Some(e);
                }
                answer => {
                    lock(&found).0.insert(name, (started, answer));
                }
            }
        }
        Ok(())
    })
    .await?;
    Ok(found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// How many repos the world sync reads at a time (#1009). The client
/// says how many of their requests go at once.
const ABREAST: usize = 3;

/// Run `work` `ABREAST` times side by side, on this task: each takes
/// steps from a shared queue until none is left. The first error stops
/// them all, also in the middle of a request: a rate limit or a refused
/// token would stop each of them.
async fn abreast<F: Future<Output = crate::Result<()>>>(work: impl Fn() -> F) -> crate::Result<()> {
    const { assert!(ABREAST == 3) };
    // Boxed: each holds a whole repo read, and three of them side by side
    // in the caller's future overflowed a test thread's stack.
    tokio::try_join!(Box::pin(work()), Box::pin(work()), Box::pin(work()))?;
    Ok(())
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The next item of a queue that the workers share.
fn take<T>(queue: &std::sync::Mutex<std::collections::VecDeque<T>>) -> Option<T> {
    lock(queue).pop_front()
}

/// What the workers of the world sync's first part share.
#[derive(Default)]
struct Steps {
    /// Repos whose newest page is not read yet.
    newest: std::collections::VecDeque<u64>,
    rest: Vec<Rest>,
    /// New repos whose landings are stored, without what belongs to them.
    facts: Vec<(u64, Landings)>,
    /// Repos read to the end.
    read: Vec<u64>,
    asked: FocusId,
}

impl Steps {
    /// The step to do next: those of the repo on screen first.
    async fn next(
        &mut self,
        cache: &crate::cache::Cache,
        focus: &(dyn Fn() -> Option<String> + Sync),
    ) -> crate::Result<Option<Task>> {
        if let Some(f) = self.asked.id(cache, focus()).await? {
            if let Some(i) = self.newest.iter().position(|r| *r == f) {
                return Ok(self.newest.remove(i).map(Task::Newest));
            }
            if let Some(i) = self.rest.iter().position(|r| r.repo == f) {
                return Ok(Some(Task::Rest(Box::new(self.rest.remove(i)))));
            }
            if let Some(i) = self.facts.iter().position(|(r, _)| *r == f) {
                let (repo, landings) = self.facts.remove(i);
                return Ok(Some(Task::Facts(repo, Box::new(landings))));
            }
        }
        if let Some(repo) = self.newest.pop_front() {
            return Ok(Some(Task::Newest(repo)));
        }
        if !self.rest.is_empty() {
            return Ok(Some(Task::Rest(Box::new(self.rest.remove(0)))));
        }
        Ok((!self.facts.is_empty()).then(|| {
            let (repo, landings) = self.facts.remove(0);
            Task::Facts(repo, Box::new(landings))
        }))
    }
}

/// Whether something is stored that the feeds were not told yet.
struct Told<'a> {
    untold: std::sync::atomic::AtomicBool,
    progress: &'a (dyn Fn() + Sync),
}

impl Told<'_> {
    fn note(&self, changed: bool) {
        self.untold
            .fetch_or(changed, std::sync::atomic::Ordering::Relaxed);
    }

    fn tell(&self) {
        if self
            .untold
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            (self.progress)();
        }
    }
}

/// A repo whose newest page was read: what is left of its read.
struct Rest {
    repo: u64,
    /// When its walk started: the read's time for the store.
    started: i64,
    /// The walk, if it did not end on its first page.
    walk: Option<NewWalk>,
    /// The repo was never read before.
    first: bool,
    /// Events its first page stored early.
    early_added: usize,
    events_ms: u64,
}

/// The repo the feed on screen asks for, by name, found once per name.
#[derive(Default)]
struct FocusId(Option<(String, Option<u64>)>);

impl FocusId {
    async fn id(
        &mut self,
        cache: &crate::cache::Cache,
        name: Option<String>,
    ) -> crate::Result<Option<u64>> {
        let Some(name) = name else {
            return Ok(None);
        };
        if self.0.as_ref().is_none_or(|(n, _)| *n != name) {
            let id = cache.repo_id(name.clone()).await?;
            self.0 = Some((name, id));
        }
        Ok(self.0.as_ref().and_then(|(_, id)| *id))
    }
}

/// Go on with a repo's new-events walk up to `until` pages in all. The
/// newest page is stored and shown as it arrives, also on later syncs;
/// the watermark and ETag wait until the whole walk succeeds.
async fn walk_pages<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    walk: &mut NewWalk,
    until: usize,
    t: &mut Rest,
    progress: &(dyn Fn() + Sync),
) -> crate::Result<Option<RepoEvents>> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    let (repo, started) = (t.repo, t.started);
    let early = AtomicBool::new(walk.pages() == 0);
    let early_added = AtomicUsize::new(0);
    let got = walk
        .read(until, |after, etag| {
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
    t.early_added += early_added.load(Relaxed);
    got
}

/// Store the landings of a new repo's newest events page alone, as
/// `Landings::early` does: what belongs to them is not known, and the repo
/// not synced. Whether there were any.
async fn first_landings<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo: u64,
    started: i64,
    clock: crate::session::Clock,
) -> crate::Result<bool> {
    let landings = read_landings(provider, cache, repo, started).await?;
    let Some(early) = landings.early() else {
        return Ok(false);
    };
    cache.record_early_landings(early, started, clock()).await?;
    Ok(true)
}

/// Store a repo's whole new-events read. Whether the feeds change.
async fn store_new(
    cache: &crate::cache::Cache,
    r: RepoEvents,
    t: &Rest,
    out: &mut WorldSync,
) -> crate::Result<bool> {
    let quiet = r.not_modified;
    let added = cache.record_repo_events(r, t.started).await?;
    out.new_events += added + t.early_added;
    Ok(!quiet || added > 0 || t.first)
}

/// Map what landed on a repo's default branch (NEX-50), from the events
/// stored.
async fn landed_of<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo: u64,
    clock: crate::session::Clock,
    out: &mut WorldSync,
) -> crate::Result<usize> {
    let started = clock();
    let read = crate::landed::sync_repo(provider, cache, repo, started).await;
    store_landed(cache, repo, started, read, clock, out).await
}

/// Store a repo's landed read. Returns the rows written; a failure is
/// recorded, and stops the run only if every next request would fail too.
async fn store_landed(
    cache: &crate::cache::Cache,
    repo: u64,
    started: i64,
    read: crate::Result<crate::landed::RepoLanded>,
    clock: crate::session::Clock,
    out: &mut WorldSync,
) -> crate::Result<usize> {
    match read {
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
/// (founder report 2026-11-06), newest first, at most `PUSHES_PER_SYNC`
/// and for at most `PUSH_PRS_FOR`:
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
    let got = match provider.push_prs(&node_id, &pushes, PUSH_PRS_FOR).await {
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
        // Not reached: the budget ran out.
        left = asked.saturating_sub(got.reads.len() + got.failed.len() + got.held.len()),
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

/// A repo's new events were not read, so its landings are not read either:
/// both feeds say that the repo failed to sync (#934). Before, only the
/// events did, and offline the landed feed said a calm "synced 29m ago".
async fn new_events_failed(
    cache: &crate::cache::Cache,
    repo: u64,
    started: i64,
    e: crate::Error,
    out: &mut WorldSync,
) -> crate::Result<()> {
    cache
        .record_landed_failure(repo, started, e.to_string())
        .await?;
    events_failed(cache, repo, started, e, out).await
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
        scratch.record_repo_events(read, started).await?;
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
    if let Some(e) = rate_limit_held(cache, clock).await? {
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
            hold_rate_limit(cache, e, clock).await;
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
            actor_kind: gic_proto::AuthorKind::Unknown,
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

    /// NEX-337: a walk paused after its first page reads on from the
    /// next page, and ends as one walk would: the same events, ETag,
    /// history start and cursor, at the cap too.
    #[test]
    fn a_paused_walk_reads_as_one_walk() {
        let pages = || -> Vec<ActivityPage> {
            (0..MAX_PAGES)
                .map(|p| {
                    let id = 10_000 - p as u64;
                    page(&[(id, (p as i64 + 1) * 1000)], Some(&format!("c{}", p + 1)))
                })
                .collect()
        };
        for state in [
            EventState::default(),
            EventState {
                newest_key: Some("activity:1".into()),
                ..EventState::default()
            },
        ] {
            let one = Feed::new(pages());
            let whole = block_on(read_new(1, &state, NOW, |a, e| one.page(a, e))).unwrap();
            let feed = Feed::new(pages());
            let mut walk = NewWalk::new(1, &state, NOW);
            let first = block_on(walk.read(1, |a, e| feed.page(a, e))).unwrap();
            assert_eq!(first, None, "it waits after one page");
            assert_eq!(walk.pages(), 1);
            let rest = block_on(walk.read(MAX_PAGES, |a, e| feed.page(a, e)))
                .unwrap()
                .expect("it ends at the cap");
            assert_eq!(rest, whole);
            assert_eq!(
                *feed.asked.borrow(),
                *one.asked.borrow(),
                "the same pages asked"
            );
            assert_eq!(rest.etag.as_deref(), Some("E"));
            assert_eq!(rest.events.len(), MAX_PAGES);
        }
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
                "`{text}` is longer than the {} days gic keeps",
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
    /// newest size gic read after the push (founder report 2026-11-06).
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

/// A feed's looks (NEX-336, NEX-380): my last looks, unless they were
/// for another cache (`lost`), and the marks of the repos it covers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedLooks {
    pub last: Option<Looks>,
    pub lost: bool,
    pub marks: Vec<(u64, Mark)>,
}

impl FeedLooks {
    /// `loaded` in the cache `cache_id`, for the repos `covered`. A look
    /// from another cache is lost: its cursors would hide every new row
    /// (NEX-66).
    pub fn of(loaded: Option<Looks>, cache_id: &str, covered: &[u64]) -> Self {
        let lost = loaded.as_ref().is_some_and(|l| l.cache_id != cache_id);
        let last = loaded.filter(|_| !lost);
        let marks = last
            .as_ref()
            .map(|l| {
                covered
                    .iter()
                    .filter_map(|&id| l.mark(id).map(|m| (id, m)))
                    .collect()
            })
            .unwrap_or_default();
        Self { last, lost, marks }
    }

    /// The window a feed reads: `since`, or since the oldest mark by the
    /// store's cursor, or `fallback` when no repo has a mark. A repo
    /// looked at later shows its rows up to its own mark too, not marked
    /// new.
    pub fn window(&self, since: Since, fallback: Duration, now_ms: i64) -> crate::cache::Window {
        let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
        let oldest = self.marks.iter().map(|(_, m)| *m).min_by_key(|m| m.cursor);
        let (since_ms, after) = match (since, oldest) {
            (Since::Ago(d), _) => (Some(now_ms - ms(d)), None),
            (Since::LastLooked, Some(m)) => (None, Some(m.cursor)),
            (Since::LastLooked, None) => (Some(now_ms - ms(fallback)), None),
        };
        crate::cache::Window {
            since_ms,
            after,
            marks: self.marks.iter().map(|(id, m)| (*id, m.cursor)).collect(),
            now_ms,
            people: None,
        }
    }

    /// The oldest mark's time, for "since you looked".
    pub fn looked_at_ms(&self) -> Option<i64> {
        self.marks.iter().map(|(_, m)| m.at_ms).min()
    }
}

/// The repos a feed covers, for its marks (NEX-336): my world, or the one
/// repo asked for when it is in my world.
pub async fn covered(
    cache: &crate::cache::Cache,
    repo: Option<&str>,
    world: &[u64],
) -> crate::Result<Vec<u64>> {
    Ok(match repo {
        None => world.to_vec(),
        Some(name) => cache
            .repo_id(name.to_owned())
            .await?
            .filter(|id| world.contains(id))
            .into_iter()
            .collect(),
    })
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
    /// Per repo, the first event stored after its mark that `--actor`,
    /// `--type` or the scope's people hid (NEX-336, NEX-320): leaving the feed moves the mark only up to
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
    /// Events the people terms of the TUI's scope hide (NEX-320): in no
    /// other number here.
    pub events_outside: u64,
    /// The scope's people hide an event after its repo's mark (NEX-320),
    /// of any age and kind the feed shows without `--type`: the mark can
    /// be older than the last look. A row shown as new can then be one the
    /// user saw, and the mark's time is not the look's: a view says
    /// neither. `hid` follows the window and `--type`; a saved mark does
    /// not.
    pub held: bool,
    /// Why the repo asked for by name is not read, if it is not
    /// (NEX-337). Set by the session.
    pub asked: RepoAsked,
}

impl Feed {
    /// The marks that leaving this feed moves (NEX-336): each repo it
    /// showed, up to the store's cursor at the read. Its events outside
    /// the window or past the row cap count as seen, as before NEX-336.
    /// Never past an event of that repo, stored after its mark, that the
    /// feed hid: by `--actor`, `--type` or the scope's people (`hid`), or
    /// by the view's own filter (`shown` is false for its row). A mark
    /// never moves back (`looked::save`).
    pub fn looked(&self, shown: impl Fn(&FeedRow) -> bool) -> Vec<(u64, i64)> {
        moved_marks(
            self.cursor,
            &self.hid,
            self.rows
                .iter()
                .map(|r| (r.event.repo_db_id, r.seq, r.new, shown(r))),
        )
    }
}

/// The marks a look moves (NEX-336), for activity and landed (NEX-380):
/// each repo with a row shown, up to `cursor`, never past a new row of
/// that repo the feed hid (`hid`, or a row not shown). `rows`: each
/// row's repo, sequence, whether it is new, and whether it is shown.
pub(crate) fn moved_marks(
    cursor: i64,
    hid: &std::collections::BTreeMap<u64, i64>,
    rows: impl Iterator<Item = (u64, i64, bool, bool)>,
) -> Vec<(u64, i64)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut hid = hid.clone();
    for (repo, seq, new, shown) in rows {
        if shown {
            seen.insert(repo);
        } else if new {
            let at = hid.entry(repo).or_insert(seq);
            *at = (*at).min(seq);
        }
    }
    seen.into_iter()
        .map(|repo| {
            let upto = hid.get(&repo).map_or(cursor, |h| cursor.min(h - 1));
            (repo, upto)
        })
        .collect()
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

/// Which events fill an agent's page (NEX-414): `activity --filter`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    /// Activity's `/` line.
    pub query: crate::filter::Query<FeedRow>,
    /// Each repo's mark of my last look at Activity (NEX-336), for
    /// `is:new`: its events stored after it are new.
    pub marks: std::collections::BTreeMap<u64, i64>,
}

/// One page of events for an agent (NEX-62), in insertion order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventPage {
    pub rows: Vec<FeedRow>,
    /// More rows match after the last one.
    pub more: bool,
    /// The sequence the next page starts after: the last row's, or the
    /// newest stored one when no more rows match.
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

    use gic_proto::AccountId;

    use super::{Looks, Mark};

    pub fn file(state_dir: &Path, account: &AccountId) -> PathBuf {
        state_dir
            .join("looked")
            .join(crate::paths::account_name(account))
    }

    /// Landed's looks (NEX-380): the same marks per repo, over when each
    /// landing was mapped (`landed_commits.mapped_seq`), not over events.
    pub fn landed_file(state_dir: &Path, account: &AccountId) -> PathBuf {
        state_dir
            .join("looked-landed")
            .join(crate::paths::account_name(account))
    }

    /// `load` on the blocking pool, for an async caller (the CLI).
    pub async fn load_async(path: PathBuf) -> Option<Looks> {
        tokio::task::spawn_blocking(move || load(&path))
            .await
            .unwrap_or_default()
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
    /// cache: another gic may have saved a later one, and the user saw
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
        let d = std::env::temp_dir().join(format!("gic-{name}-{}", std::process::id()));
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
                actor_kind: gic_proto::AuthorKind::Unknown,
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
