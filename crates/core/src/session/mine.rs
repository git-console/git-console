//! `gic watch mine` (#670, NEX-438, the amendment of ADR 0015 of
//! 2026-12-10): one stream of the news of every change the user follows.
//! A command the user starts, with an end time; no daemon.
//!
//! It shares the schedule with every other gic. Two reads feed the change
//! log, each under its own claim, as in the TUI: the search for my PRs
//! (a section's slot) and my world (the events' slot). A slot that
//! another process read lately is left to it: the loop then reads only
//! the cache. After a read it runs the log's pass, and prints each new
//! event of the log as `gic next --following` does. The first read of my
//! world can take many minutes: the loop goes on beside it.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gic_proto::PrId;
use serde_json::Value;

use super::claims::Claim;
use super::{Clock, Connected, Section, ms, sane, schedule, sync_section, token_refused};
use crate::agent::Cursor;
use crate::cache::{Cache, SyncStatus};
use crate::events::{hold_rate_limit, rate_limit_held, sync_world_with};
use crate::follows::Choices;
use crate::provider::Provider;
use crate::{Error, ErrorCode, Result};

/// Seconds between two reads of one slot while something moves; also the
/// least `--interval`.
pub const ACTIVE_SECS: u64 = 60;
/// The same after `QUIET_AFTER` with no news.
pub const QUIET_SECS: u64 = 5 * 60;
pub const QUIET_AFTER: Duration = Duration::from_secs(60 * 60);
/// A loop the user forgot stops, as the alerts do.
pub const DEFAULT_TIMEOUT_SECS: u64 = crate::alert::STOP.as_secs();
/// Followed PRs whose detail one read of my PRs reads again at most: one
/// batch request, 4 points (cli/cli, 2026-12-06).
pub const DETAILS_PER_SYNC: usize = crate::provider::DETAIL_BATCH;
/// The most GraphQL points an hour for my PRs, their details and the
/// details of what else is followed, of GitHub's 5,000. With more open PRs
/// a search costs more, so it comes less often ([`Budget::of`]).
pub const POINTS_CAP: u64 = 1000;
/// PRs on one page of a search, 1 point each page.
const SEARCH_PAGE: u64 = 25;
/// Events of one read of the log.
const PAGE: usize = crate::agent::DEFAULT_LIMIT;
/// How long the end waits to give a claim back, as the TUI's quit.
const GIVE_BACK: Duration = Duration::from_millis(500);
/// How long the end waits for room for the `end` record: a reader that
/// stopped reading must not hold the process.
pub const LAST_RECORD: Duration = Duration::from_secs(1);

/// The loop's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Go on after this cursor. `None`: only what comes from now on.
    pub after: Option<Cursor>,
    /// The least time between two reads of one slot, at least
    /// `ACTIVE_SECS`.
    pub interval_secs: u64,
    pub timeout_ms: u64,
    /// What the connect took of `timeout_ms`.
    pub spent_ms: u64,
}

/// What the loop reads, from the config.
#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// The follow file is under it.
    pub state_dir: PathBuf,
    /// Every configured section's key, for the daily prune.
    pub sections: Vec<String>,
    /// `[changes] repos`.
    pub repos: Vec<String>,
}

/// Why the loop ended, when no error ended it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// `--timeout`.
    Timeout,
    /// A signal (Ctrl-C), with its number.
    Signal(u8),
    /// Nobody reads the output.
    Closed,
}

impl Ended {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Signal(_) => "interrupted",
            Self::Closed => "closed",
        }
    }

    /// 10 at the timeout, as `watch pr`; 128 and the signal's number, as
    /// the TUI; a closed pipe is no error.
    pub fn exit_status(self) -> u8 {
        match self {
            Self::Timeout => ErrorCode::WatchTimeout.exit_status(),
            Self::Signal(n) => 128 + n,
            Self::Closed => 0,
        }
    }
}

/// What the loop asks in an hour at most, for the `meta` record. The
/// points are an estimate: 1 for each query, 4 for a batch of details
/// (cli/cli, 2026-12-06). What landed, its CI and its releases come on
/// top, and only when something landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Open PRs of mine that the last good search counted. `None`: none
    /// yet, and the loop then counts on one page.
    pub open_prs: Option<u64>,
    /// Seconds between two searches for my PRs while something moves.
    pub mine_interval_secs: u64,
    pub syncs: u64,
    pub quiet_syncs: u64,
    pub details: u64,
    /// At most `POINTS_CAP`.
    pub points: u64,
}

impl Budget {
    pub fn of(interval_secs: u64, open_prs: Option<u64>) -> Self {
        let batch = DETAILS_PER_SYNC as u64;
        // The world sync's own caps, over every process.
        let prs = crate::events::FOLLOW_DETAILS_PER_HOUR as u64;
        let issues = crate::events::FOLLOW_ISSUES_PER_HOUR as u64;
        let fixed = prs.div_ceil(batch) * 4 + issues;
        let each = Self::points_of_a_read(open_prs.unwrap_or(0));
        // As often as the rest of the cap allows, never under the floor.
        let secs = (3600 * each)
            .div_ceil(POINTS_CAP - fixed)
            .max(ACTIVE_SECS)
            .max(interval_secs);
        let syncs = 3600 / secs;
        Self {
            open_prs,
            mine_interval_secs: secs,
            syncs,
            quiet_syncs: 3600 / secs.max(QUIET_SECS),
            details: syncs * batch + prs + issues,
            points: syncs * each + fixed,
        }
    }

    /// The most that one read of `prs` open PRs of mine asks: the pages of
    /// the search, one batch of details, and the section's own reads after
    /// the search, each at its cap (`sync_section`).
    fn points_of_a_read(prs: u64) -> u64 {
        let of = |most: usize, chunk: usize| prs.min(most as u64).div_ceil(chunk as u64);
        // A search gives 1,000 rows at most.
        let pages = of(super::LIST_LIMIT, SEARCH_PAGE as usize).max(1);
        let checks = of(super::WAITING_MAX, super::WAITING_CHUNK)
            + of(super::CHECKS_MAX, super::WAITING_CHUNK);
        let files = of(super::FILES_MAX, crate::files::BATCH);
        // Each with a read of the checks of its groups.
        let links = 2 * of(super::LINKS_MAX, super::LINKS_CHUNK);
        // The states of PRs that left, and of those a search did not see.
        let states = 3;
        pages + 4 + checks + files + links + states
    }
}

/// How many changes the user follows that have not ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Followed {
    pub mine: usize,
    pub chosen_prs: usize,
    pub issues: usize,
    /// Changes past the limit of what is followed (`followed::LIMIT`): no
    /// news of them comes. `None`: not known.
    pub held_out: Option<u64>,
}

/// What a `state` record says: where the news comes from now, or why none
/// can come. The first that holds, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// GitHub's rate limit holds every read until this time.
    RateLimited(i64),
    Offline,
    /// GitHub answered with an error.
    HostError,
    /// The follow file cannot be read: no pass runs, so no news comes.
    FollowFile,
    /// The last read of this many repos of my world failed.
    ReposFailing(usize),
    /// The details of this many followed PRs failed more than once: their
    /// `ready`, `queued` and `left_queue` can be missing.
    DetailsFailing(usize),
    /// Another gic read GitHub last, and well; this loop reads the cache.
    Cache,
    /// This loop reads GitHub.
    GitHub,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimited(_) => "rate_limited",
            Self::Offline => "offline",
            Self::HostError => "host_error",
            Self::FollowFile => "follow_file",
            Self::ReposFailing(_) => "repos_failing",
            Self::DetailsFailing(_) => "details_failing",
            Self::Cache => "cache",
            Self::GitHub => "github",
        }
    }

    /// What a failed read says, by the error's code. `limit_ms`: when the
    /// rate limit ends.
    fn of_code(code: &str, limit_ms: i64) -> Self {
        if code == ErrorCode::RateLimited.as_str() {
            Self::RateLimited(limit_ms)
        } else if code == ErrorCode::Network.as_str() {
            Self::Offline
        } else {
            Self::HostError
        }
    }
}

/// A first connect that failed (#670): what to say, and how long to wait
/// before the next try, as after a failed sync. `None`: trying again does
/// not help (no token, a token refused, a cache that cannot be opened).
pub fn connect_again(e: &Error, failures: u32, now_ms: i64) -> Option<(State, Duration)> {
    if !e.is_transient() && !matches!(e, Error::RateLimited { .. }) {
        return None;
    }
    let wait = schedule::backoff(e, failures, schedule::random_unit())?;
    let state = State::of_code(e.code().as_str(), now_ms + ms(wait));
    Some((state, super::debug_read_again().unwrap_or(wait)))
}

/// How old what the loop knows is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ages {
    /// The last good search for my PRs, by any process. `None`: none yet.
    pub mine_read_ms: Option<i64>,
    /// The last good read of a repo of my world.
    pub world_read_ms: Option<i64>,
}

/// What ended, for the `end` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub outcome: &'static str,
    pub events: u64,
    pub syncs: u64,
    pub elapsed_ms: i64,
    pub next: Option<String>,
}

/// The loop's waits. A debug build takes `GIC_DEBUG_READ_AGAIN_MS` for
/// each of them, so a test needs no real minutes.
#[derive(Debug, Clone, Copy)]
struct Waits {
    active: Duration,
    quiet: Duration,
    /// How often it looks at the cache, as the TUI's feeds do; also how
    /// much longer it waits for the process that read a slot last, so
    /// that one goes on.
    look: Duration,
    interval_secs: u64,
    /// A debug wait: the number of PRs does not slow it.
    debug: bool,
}

impl Waits {
    fn of(interval_secs: u64) -> Self {
        if let Some(every) = super::debug_read_again() {
            return Self {
                active: every,
                quiet: every,
                look: every,
                interval_secs,
                debug: true,
            };
        }
        let at_least = |secs: u64| Duration::from_secs(secs.max(interval_secs));
        Self {
            active: at_least(ACTIVE_SECS),
            quiet: at_least(QUIET_SECS),
            look: schedule::FEED_FOCUSED,
            interval_secs,
            debug: false,
        }
    }

    /// The least time between two searches for `open_prs` PRs of mine.
    fn of_search(&self, open_prs: Option<u64>) -> Duration {
        if self.debug {
            return Duration::ZERO;
        }
        Duration::from_secs(Budget::of(self.interval_secs, open_prs).mine_interval_secs)
    }
}

/// Who reads a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    This,
    Other,
}

/// What this loop knows of one slot of the shared schedule.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    /// When this loop read it last.
    read_ms: Option<i64>,
    /// The last attempt the cache held right after that read: another
    /// one is another process's.
    stored_ms: Option<i64>,
    reader: Option<Reader>,
}

impl Slot {
    /// Who holds the slot now: it is not due. `None`: due. A time of its
    /// own from before a backward clock step is none (NEX-91); the caller
    /// drops such a stored one.
    fn holder(&self, stored: Option<i64>, now: i64, pace: i64, look: i64) -> Option<Reader> {
        let read = self
            .read_ms
            .filter(|at| *at <= now + crate::time::CLOCK_STEP_MS);
        let last = stored.max(read)?;
        let (reader, wait) = if read.is_some() && stored == self.stored_ms {
            (Reader::This, pace)
        } else {
            (Reader::Other, pace + look)
        };
        (now < last + wait).then_some(reader)
    }
}

/// A followed PR's detail, asked for one update of the PR.
#[derive(Debug, Clone, Copy, Default)]
struct Asked {
    /// Reads in a row with no answer.
    failures: usize,
    /// The next try. `None`: GitHub answered; not again for this update.
    again_ms: Option<i64>,
}

/// How a slot's step ended.
enum Step {
    /// Not due, held, or read (good or with a trouble).
    Done,
    /// The host refused the token.
    Refused(Error),
    /// Nobody reads the output.
    Closed,
}

struct Loop<P, C> {
    /// Shared with the read of my world, which runs beside the loop.
    provider: Arc<P>,
    cache: Cache,
    connect: C,
    account: String,
    setup: Setup,
    clock: Clock,
    waits: Waits,
    started_ms: i64,
    mine: Section,
    /// The log and the last event printed, or passed over as silent.
    log_id: Option<String>,
    seq: i64,
    /// The last news, or the start.
    moved_ms: i64,
    choices: Choices,
    follows_error: Option<String>,
    prs: Slot,
    world: Slot,
    /// The claims of the reads that run now: the end gives them back.
    claims: Vec<Arc<Claim>>,
    /// When the last rate limit that this loop saw ends, or ended.
    limit_ms: Option<i64>,
    /// Failed searches in a row, for the backoff.
    failures: u32,
    /// Open PRs of mine by the last good search of any process.
    open_prs: Option<u64>,
    /// The details asked for, each with the PR's update it was for.
    asked: HashMap<(PrId, i64), Asked>,
    /// The token was read again since the last good read.
    token_reread: bool,
    /// The host refused the token to the search beside a read of my world:
    /// no further search, and the token is read again once that read ends.
    refused: Option<Error>,
    /// This loop read something since the last pass.
    synced: bool,
    /// The newest attempt of any process on a slot.
    attempt_ms: Option<i64>,
    said: Option<State>,
    events: u64,
    syncs: u64,
}

/// Run the loop until `--timeout`, `stop` (a signal, or nobody reads) or
/// an error. `emit` prints one record and says whether someone still
/// reads: `meta`, then each event and each change of state, then `end`.
/// It may wait for a slow reader: the end time and `stop` cut that wait,
/// and the record it held is not counted as printed.
/// The claim of a read that is cut short is given back.
pub async fn run<P, C, F>(
    connected: Connected<P>,
    reconnect: C,
    setup: Setup,
    plan: Plan,
    clock: Clock,
    stop: impl Future<Output = Ended>,
    mut emit: impl AsyncFnMut(Value) -> bool,
) -> Result<Ended>
where
    P: Provider,
    C: FnMut() -> F,
    F: Future<Output = Result<Connected<P>>>,
{
    let now = clock();
    let started_ms = now - i64::try_from(plan.spent_ms).unwrap_or(0);
    let timeout_ms = i64::try_from(plan.timeout_ms).unwrap_or(i64::MAX);
    let end_ms = started_ms.saturating_add(timeout_ms);
    let mut watch = Loop {
        provider: Arc::new(connected.provider),
        cache: connected.cache,
        connect: reconnect,
        account: connected.label,
        setup,
        clock,
        waits: Waits::of(plan.interval_secs),
        started_ms,
        mine: crate::next::Source::Mine.section(),
        log_id: None,
        seq: 0,
        moved_ms: now,
        choices: Choices::new(),
        follows_error: None,
        prs: Slot::default(),
        world: Slot::default(),
        claims: Vec::new(),
        limit_ms: None,
        failures: 0,
        open_prs: None,
        asked: HashMap::new(),
        token_reread: false,
        refused: None,
        synced: false,
        attempt_ms: None,
        said: None,
        events: 0,
        syncs: 0,
    };
    if !watch.begin(&plan, &mut emit).await? {
        return Ok(Ended::Closed);
    }
    let mut stop = std::pin::pin!(stop);
    let ended = loop {
        // By the wall clock: after a laptop's sleep the time is over.
        let left = end_ms - clock();
        if left <= 0 {
            break Ok(Ended::Timeout);
        }
        tokio::select! {
            biased;
            why = &mut stop => break Ok(why),
            () = tokio::time::sleep(Duration::from_millis(left as u64)) => {
                break Ok(Ended::Timeout);
            }
            // Boxed: a sync's future is large (Windows' main stack is not).
            round = Box::pin(watch.round(&mut emit)) => match round {
                Ok(true) => {}
                Ok(false) => break Ok(Ended::Closed),
                Err(e) => break Err(e),
            },
        }
    };
    let claims = std::mem::take(&mut watch.claims);
    // Both at once: the second write is in the queue too when the first
    // waits behind a long one. A slot has one claim, so there are two.
    let give = async |i: usize| {
        if let Some(claim) = claims.get(i) {
            claim.give_back().await;
        }
    };
    let give_back = async { tokio::join!(give(0), give(1)) };
    if tokio::time::timeout(GIVE_BACK, give_back).await.is_err() {
        tracing::warn!("the sync claim was not given back in time; it runs out");
    }
    let end = match &ended {
        Ok(Ended::Closed) => None,
        Ok(why) => Some(watch.summary(why.as_str())),
        // The error follows on stderr. The reader goes on from `next`, also
        // after an error of the cache: what it did not print comes then.
        Err(e) => {
            let mut end = watch.summary("error");
            if e.code() == ErrorCode::CursorGone {
                end.next = None;
            }
            Some(end)
        }
    };
    if let Some(end) = end {
        let last = emit(crate::agent::watch_mine_end(&end));
        let _ = tokio::time::timeout(LAST_RECORD, last).await;
    }
    ended
}

impl<P, C, F> Loop<P, C>
where
    P: Provider,
    C: FnMut() -> F,
    F: Future<Output = Result<Connected<P>>>,
{
    fn cursor(&self) -> Option<Cursor> {
        self.log_id.as_ref().map(|id| Cursor {
            cache_id: id.clone(),
            seq: self.seq,
        })
    }

    fn summary(&self, outcome: &'static str) -> Summary {
        Summary {
            outcome,
            events: self.events,
            syncs: self.syncs,
            elapsed_ms: (self.clock)() - self.started_ms,
            next: self.cursor().map(|c| c.encode()),
        }
    }

    /// Find where to start, then print `meta`. A cursor that is gone ends
    /// the command before it prints anything, as in `next --following`.
    async fn begin(
        &mut self,
        plan: &Plan,
        emit: &mut impl AsyncFnMut(Value) -> bool,
    ) -> Result<bool> {
        self.read_choices().await;
        let newest = |cache: &Cache| {
            let cache = cache.clone();
            // No event is seen that late: the page has no row, and its
            // `next` is the newest event.
            async move { cache.change_log(None, i64::MAX, 1).await }
        };
        match &plan.after {
            Some(cursor) => {
                let page = self.cache.change_log(Some(cursor.seq), 0, 1).await?;
                cursor.check_log(&page)?;
                self.log_id = page.log_id;
                self.seq = cursor.seq;
            }
            None => {
                let mut page = newest(&self.cache).await?;
                // No pass ever ran: this one is the silent baseline of
                // what is stored, and gives the log its ID.
                if page.log_id.is_none() && self.follows_error.is_none() {
                    self.pass().await?;
                    page = newest(&self.cache).await?;
                }
                self.log_id = page.log_id;
                self.seq = page.next;
            }
        }
        let now = (self.clock)();
        let (view, mine_read_ms) = self
            .cache
            .followed_for_status(self.choices.clone(), now)
            .await?;
        let status = self.cache.section_status(self.mine.key.clone()).await?;
        self.open_prs = status.and_then(|s| s.total);
        let vis = self.cache.visibility().await?;
        let rows: Vec<_> = view.followed().filter(|r| !r.ended()).collect();
        let mut followed = Followed {
            held_out: view.held_out,
            ..Default::default()
        };
        // The stream can name a repo that is not stored yet.
        let unknown = crate::records::Confidentiality::Unknown;
        let mut labels = vec![crate::records::Trust::host_text(unknown)];
        for row in &rows {
            let repo = match &row.what {
                crate::followed::What::Issue(id, _) => {
                    followed.issues += 1;
                    id.repo_db_id
                }
                crate::followed::What::Pr(id, _) => {
                    if row.follow == crate::standing::Follow::Auto {
                        followed.mine += 1;
                    } else {
                        followed.chosen_prs += 1;
                    }
                    id.repo_db_id
                }
            };
            labels.push(crate::records::Trust::host_text(vis.of_id(repo)));
        }
        let meta = crate::agent::watch_mine_meta(&crate::agent::WatchMineStart {
            account: &self.account,
            now_ms: now,
            plan,
            cursor: self.cursor().map(|c| c.encode()),
            // Before my PRs were ever read, or without the choices, the
            // counts are not known: never 0.
            followed: (mine_read_ms.is_some() && self.follows_error.is_none()).then_some(followed),
            budget: Budget::of(plan.interval_secs, self.open_prs),
            follows_error: self.follows_error.as_deref(),
            trust: crate::records::Trust::strictest(labels),
        });
        Ok(emit(meta).await)
    }

    /// The follow file, read again each round: `*` in the TUI counts at
    /// once. One that cannot be read is never "none chosen".
    async fn read_choices(&mut self) {
        let file = crate::follows::file(&self.setup.state_dir, self.cache.account());
        match crate::follows::read(file).await {
            Ok(choices) => {
                self.choices = choices;
                self.follows_error = None;
            }
            Err(e) => {
                if self.follows_error.is_none() {
                    tracing::warn!("{}", e.log_text());
                }
                // Its words name no path.
                self.follows_error = Some(e.to_string());
                self.choices = Choices::new();
            }
        }
    }

    async fn pass(&mut self) -> Result<()> {
        let pass = self
            .cache
            .follow_pass(self.choices.clone(), (self.clock)())
            .await?;
        tracing::debug!(events = pass.events, "watch mine: the log's pass ran");
        self.synced = false;
        Ok(())
    }

    /// Read what is due, run the log's pass, print what is new, then wait
    /// for the next look. `false`: nobody reads the output.
    async fn round(&mut self, emit: &mut impl AsyncFnMut(Value) -> bool) -> Result<bool> {
        self.read_choices().await;
        if !self.sync(emit).await? {
            return Ok(false);
        }
        if !self.news(emit).await? || !self.say(emit).await? {
            return Ok(false);
        }
        tokio::time::sleep(self.wait()).await;
        Ok(true)
    }

    fn pace_ms(&self, now: i64) -> i64 {
        ms(if now - self.moved_ms < ms(QUIET_AFTER) {
            self.waits.active
        } else {
            self.waits.quiet
        })
    }

    /// `pace_ms` of the search for my PRs: many PRs make it slower.
    fn search_pace_ms(&self, now: i64) -> i64 {
        (self.pace_ms(now)).max(ms(self.waits.of_search(self.open_prs)))
    }

    /// Until the next look at the cache, or the next read of its own if
    /// that is sooner.
    fn wait(&self) -> Duration {
        let now = (self.clock)();
        let due = [
            (&self.prs, self.search_pace_ms(now)),
            (&self.world, self.pace_ms(now)),
        ]
        .into_iter()
        .filter(|(s, _)| s.reader == Some(Reader::This))
        .filter_map(|(s, pace)| Some(s.read_ms? + pace - now))
        .filter(|left| *left > 0)
        .min()
        .unwrap_or(i64::MAX);
        Duration::from_millis(due.min(ms(self.waits.look)).max(1) as u64)
    }

    /// Read the two slots, each when it is due and its claim is won. A
    /// rate limit, this process's or another's, holds both. `false`:
    /// nobody reads the output.
    async fn sync(&mut self, emit: &mut impl AsyncFnMut(Value) -> bool) -> Result<bool> {
        if self.limited().await? {
            return Ok(true);
        }
        for world in [false, true] {
            // A network that is down fails the next read too.
            if world && (self.offline().await? || self.limited().await?) {
                break;
            }
            let mut again = false;
            loop {
                let step = if world {
                    self.read_world(again, emit).await?
                } else {
                    self.read_prs(again).await?
                };
                match step {
                    Step::Done => break,
                    Step::Refused(e) => self.reconnect(e).await?,
                    Step::Closed => return Ok(false),
                }
                again = true;
            }
        }
        if let Some(e) = self.refused.take() {
            self.reconnect(e).await?;
            if let Step::Refused(e) = self.read_prs(true).await? {
                return Err(e);
            }
        }
        Ok(true)
    }

    /// Whether a stored rate limit holds the account now.
    async fn limited(&mut self) -> Result<bool> {
        let Some(Error::RateLimited {
            retry_after_secs, ..
        }) = rate_limit_held(&self.cache, self.clock).await?
        else {
            return Ok(false);
        };
        self.limit_ms = Some((self.clock)() + super::wait_ms(retry_after_secs));
        Ok(true)
    }

    /// How the last search for my PRs ended, whichever gic ran it.
    async fn status(&self) -> Result<Option<SyncStatus>> {
        self.cache.section_status(self.mine.key.clone()).await
    }

    /// The last search for my PRs met no network.
    async fn offline(&self) -> Result<bool> {
        let error = self.status().await?.and_then(|s| s.last_error);
        Ok(error.is_some_and(|e| e.code == ErrorCode::Network.as_str()))
    }

    /// How long a claim lasts: shorter than the time to the next read.
    fn lease_ms(&self, longest: Duration) -> i64 {
        ms(schedule::jitter(longest.min(self.waits.active), 0.0))
    }

    /// Take `claim` for a read now. `false`: another process holds the
    /// slot, or a rate limit began meanwhile and the claim went back.
    async fn take(&mut self, claim: &Arc<Claim>, now: i64, until: i64) -> Result<bool> {
        self.claims.push(claim.clone());
        if !claim.take(now, until, false).await? {
            self.drop_claim(claim);
            return Ok(false);
        }
        if self.limited().await? {
            claim.give_back().await;
            self.drop_claim(claim);
            return Ok(false);
        }
        Ok(true)
    }

    /// The read under `claim` ended: the end does not give it back.
    fn drop_claim(&mut self, claim: &Arc<Claim>) {
        self.claims.retain(|c| !Arc::ptr_eq(c, claim));
    }

    /// The search for my PRs, then the details their rows are ahead of.
    /// `again`: after a refused token, whatever the schedule says.
    async fn read_prs(&mut self, again: bool) -> Result<Step> {
        let now = (self.clock)();
        let key = self.mine.key.clone();
        let shared = sane(self.cache.schedule_state(key.clone()).await?, now);
        self.attempt_ms = self.attempt_ms.max(shared.last_attempt_at_ms);
        let status = self.status().await?;
        // A good read by another process ends this one's failures (#760).
        if status.as_ref().is_none_or(|s| s.last_error.is_none()) {
            self.failures = 0;
        }
        self.open_prs = status.and_then(|s| s.total);
        let pace = self.search_pace_ms(now);
        let look = ms(self.waits.look);
        if !again {
            if let Some(reader) = self.prs.holder(shared.last_attempt_at_ms, now, pace, look) {
                self.prs.reader = Some(reader);
                return Ok(Step::Done);
            }
            // The backoff after a failure, also another process's.
            if shared.next_allowed_at_ms > Some(now) {
                return Ok(Step::Done);
            }
        }
        let claim = Arc::new(Claim::section(self.cache.clone(), key.clone()));
        let until = now + self.lease_ms(schedule::FOCUSED);
        if !self.take(&claim, now, until).await? {
            self.prs.reader = Some(Reader::Other);
            return Ok(Step::Done);
        }
        let clock = self.clock;
        let read = {
            let Self {
                provider,
                cache,
                mine,
                setup,
                failures,
                choices,
                asked,
                ..
            } = self;
            let read = async {
                sync_section(&**provider, cache, mine, &setup.sections, clock, *failures)
                    .await
                    .map_err(|f| f.error)?;
                read_details(&**provider, cache, choices, asked, clock).await
            };
            claim.hold(until, clock, read).await
        };
        self.syncs += 1;
        self.synced = true;
        match read {
            Ok(()) => {
                self.failures = 0;
                self.token_reread = false;
            }
            Err(e) if token_refused(&e) => {
                claim.give_back().await;
                self.drop_claim(&claim);
                return Ok(Step::Refused(e));
            }
            Err(e) => {
                self.failures += 1;
                self.met(e).await?;
            }
        }
        self.drop_claim(&claim);
        let stored = sane(self.cache.schedule_state(key).await?, (self.clock)());
        self.prs = Slot {
            read_ms: Some(now),
            stored_ms: stored.last_attempt_at_ms,
            reader: Some(Reader::This),
        };
        Ok(Step::Done)
    }

    /// My world, with the repos of what is followed: what landed, CI on
    /// main, releases, and the followed PRs and issues that no list reads.
    ///
    /// The first read of many busy repos takes minutes (21 repos: 26
    /// minutes, 2026-12-11). So the loop goes on beside it, as the TUI
    /// does: each look reads my PRs when they are due, runs the log's pass
    /// on what is stored so far, and prints the news and the state. The
    /// read is polled all the time, so no request of it waits for a look.
    async fn read_world(
        &mut self,
        again: bool,
        emit: &mut impl AsyncFnMut(Value) -> bool,
    ) -> Result<Step> {
        let now = (self.clock)();
        let stored = self.world_attempt(now).await?;
        self.attempt_ms = self.attempt_ms.max(stored);
        let pace = self.pace_ms(now);
        let look = ms(self.waits.look);
        if !again && let Some(reader) = self.world.holder(stored, now, pace, look) {
            self.world.reader = Some(reader);
            return Ok(Step::Done);
        }
        let claim = Arc::new(Claim::events(self.cache.clone()));
        let until = now + self.lease_ms(schedule::FOCUSED);
        if !self.take(&claim, now, until).await? {
            self.world.reader = Some(Reader::Other);
            return Ok(Step::Done);
        }
        // `state` says who reads while the read runs.
        self.world.reader = Some(Reader::This);
        let first = now + self.lease_ms(schedule::FEED_FOCUSED);
        let (provider, cache) = (self.provider.clone(), self.cache.clone());
        let (repos, choices) = (self.setup.repos.clone(), self.choices.clone());
        let (clock, look) = (self.clock, self.waits.look);
        // Something is stored that no pass saw yet.
        let stored_more = AtomicBool::new(false);
        let progress = || stored_more.store(true, Ordering::Relaxed);
        let no_focus = || None;
        let sync = sync_world_with(
            &*provider, &cache, &repos, &choices, clock, &progress, &no_focus,
        );
        let mut sync = std::pin::pin!(claim.hold(first, clock, sync));
        let mut read = None;
        while read.is_none() {
            tokio::select! {
                biased;
                done = &mut sync => read = Some(done),
                () = tokio::time::sleep(look) => {
                    self.synced |= stored_more.swap(false, Ordering::Relaxed);
                    let mut beside = std::pin::pin!(self.beside(emit));
                    let someone_reads = loop {
                        tokio::select! {
                            done = &mut sync, if read.is_none() => read = Some(done),
                            more = &mut beside => break more?,
                        }
                    };
                    if !someone_reads {
                        return Ok(Step::Closed);
                    }
                }
            }
        }
        let read = read.expect("the loop above ends with the read");
        self.syncs += 1;
        self.synced = true;
        match read {
            // The repos that failed are stored: `state` counts them.
            Ok(_) => self.token_reread = false,
            Err(e) if token_refused(&e) => {
                claim.give_back().await;
                self.drop_claim(&claim);
                return Ok(Step::Refused(e));
            }
            Err(e) => self.met(e).await?,
        }
        self.drop_claim(&claim);
        self.world = Slot {
            read_ms: Some(now),
            stored_ms: self.world_attempt((self.clock)()).await?,
            reader: Some(Reader::This),
        };
        Ok(Step::Done)
    }

    /// One look while my world is read: my PRs when they are due, then the
    /// news and the state. `false`: nobody reads the output. A refused
    /// token waits for the end of that read (`refused`): the connect swaps
    /// the provider and the cache. The stored refusal is no `state` then.
    async fn beside(&mut self, emit: &mut impl AsyncFnMut(Value) -> bool) -> Result<bool> {
        if self.refused.is_none()
            && !self.limited().await?
            && let Step::Refused(e) = self.read_prs(false).await?
        {
            self.refused = Some(e);
        }
        Ok(self.news(emit).await? && (self.refused.is_some() || self.say(emit).await?))
    }

    /// When a process last asked for my world; a time from before a
    /// backward clock step is none (NEX-91).
    async fn world_attempt(&self, now: i64) -> Result<Option<i64>> {
        let at = self.cache.last_event_attempt().await?;
        Ok(at.filter(|at| *at <= now + crate::time::CLOCK_STEP_MS))
    }

    /// A failed read of GitHub is stored, and the loop goes on: `state`
    /// says it. A rate limit holds both slots. An error of the cache or of
    /// gic ends the loop.
    async fn met(&mut self, e: Error) -> Result<()> {
        tracing::warn!(
            code = e.code().as_str(),
            "watch mine: a read failed: {}",
            e.log_text()
        );
        match e.code() {
            ErrorCode::RateLimited => {
                // For every process, also one that a detail met.
                hold_rate_limit(&self.cache, &e, self.clock).await;
                self.limited().await?;
                Ok(())
            }
            // An organization's denial is an `Auth` too.
            ErrorCode::Network | ErrorCode::Host | ErrorCode::NotFound | ErrorCode::Auth => Ok(()),
            _ => Err(e),
        }
    }

    /// The host refused the token (`refusal`): read it again through the
    /// same connect, once until a read works (#665). A second refusal, a
    /// connect that fails and another account's token end the loop.
    async fn reconnect(&mut self, refusal: Error) -> Result<()> {
        if self.token_reread {
            return Err(refusal);
        }
        self.token_reread = true;
        tracing::info!("watch mine: the token was refused; reading it again");
        match (self.connect)().await {
            Ok(c) if c.same_account(&self.cache) => {
                // The connect's own handle: it may have rebuilt the cache.
                (self.provider, self.cache) = (Arc::new(c.provider), c.cache);
                self.refused = None;
                Ok(())
            }
            Ok(_) => {
                tracing::warn!("watch mine: the token is another account's now");
                Err(refusal)
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "watch mine: cannot connect again: {}",
                    e.log_text()
                );
                Err(refusal)
            }
        }
    }

    /// Print the log's news after the cursor. A pass first, if a process
    /// read something since the last one: `gic sync` runs none. With a
    /// follow file that cannot be read, no pass: it would find every
    /// chosen change gone.
    async fn news(&mut self, emit: &mut impl AsyncFnMut(Value) -> bool) -> Result<bool> {
        let mut page = self.page().await?;
        if self.synced || self.attempt_ms > page.passed_ms {
            // Again: a sync can take minutes, and a pass with old choices
            // would find a change chosen meanwhile gone.
            self.read_choices().await;
            if self.follows_error.is_none() {
                self.pass().await?;
                page = self.page().await?;
            }
        }
        loop {
            if !page.rows.is_empty() {
                let vis = self.cache.visibility().await?;
                for row in &page.rows {
                    if !emit(crate::agent::following_change(row, &vis)).await {
                        return Ok(false);
                    }
                    self.seq = row.seq;
                    self.events += 1;
                    self.moved_ms = self.moved_ms.max(row.seen_ms);
                }
            }
            self.seq = page.next;
            if !page.more {
                return Ok(true);
            }
            page = self.page().await?;
        }
    }

    /// The log after the cursor: `cursor_gone` if it misses something.
    async fn page(&mut self) -> Result<crate::follow_log::LogPage> {
        let page = self.cache.change_log(Some(self.seq), 0, PAGE).await?;
        match self.cursor() {
            Some(cursor) => cursor.check_log(&page)?,
            None => self.log_id = page.log_id.clone(),
        }
        Ok(page)
    }

    /// The state now, from what is stored: how the last read of each slot
    /// ended, whichever gic ran it, also one that has quit.
    async fn state(&mut self) -> Result<(State, Ages)> {
        let now = (self.clock)();
        let limited = self.limited().await?;
        let status = self.status().await?;
        let ages = Ages {
            mine_read_ms: status.as_ref().and_then(|s| s.last_synced_at_ms),
            world_read_ms: self.cache.last_event_success().await?,
        };
        let failed = status.and_then(|s| Some((s.last_error?.code, s.next_allowed_at_ms)));
        let stay = ms(crate::events::STAY);
        let world = self.cache.world_repos(now - stay).await?;
        let failing = self.cache.failing_repos(world).await?;
        // One failure can be chance; the next try says.
        let details = (self.asked.values())
            .filter(|a| a.again_ms.is_some() && a.failures > 1)
            .count();
        let limit_ms = self.limit_ms.unwrap_or(now);
        let state = if limited {
            State::RateLimited(limit_ms)
        } else if let Some((code, allowed)) = failed {
            State::of_code(&code, allowed.unwrap_or(limit_ms))
        } else if self.follows_error.is_some() {
            State::FollowFile
        } else if failing > 0 {
            State::ReposFailing(failing)
        } else if details > 0 {
            State::DetailsFailing(details)
        } else if [self.prs.reader, self.world.reader] == [Some(Reader::Other); 2] {
            State::Cache
        } else {
            State::GitHub
        };
        Ok((state, ages))
    }

    /// Print the state if its kind changed, never once per round. A rate
    /// limit that now ends later is said again: it is another one.
    async fn say(&mut self, emit: &mut impl AsyncFnMut(Value) -> bool) -> Result<bool> {
        let (state, ages) = self.state().await?;
        let known = match (self.said, state) {
            // The stored wait is read in whole seconds.
            (Some(State::RateLimited(was)), State::RateLimited(until)) => until <= was + 5000,
            (Some(was), now) => was.as_str() == now.as_str(),
            (None, _) => false,
        };
        if known {
            return Ok(true);
        }
        self.said = Some(state);
        let now = (self.clock)();
        let problem = self.follows_error.as_deref();
        Ok(emit(crate::agent::watch_mine_state(state, ages, problem, now)).await)
    }
}

/// Read the detail of the followed PRs whose row changed since, one batch
/// a read: a merge queue and the end of a draft stand only there. Each
/// update is asked for until GitHub answers; a PR with no answer waits
/// longer after each failure, as a prefetch does, and lets the others go
/// first. Not while the token's hourly budget is low (#459): other tools
/// share it.
async fn read_details<P: Provider>(
    provider: &P,
    cache: &Cache,
    choices: &Choices,
    asked: &mut HashMap<(PrId, i64), Asked>,
    clock: Clock,
) -> Result<()> {
    let now = clock();
    if provider
        .graphql_budget()
        .is_some_and(|b| !b.allows_background(now))
    {
        tracing::info!("watch mine: no details read, the GraphQL budget is low");
        return Ok(());
    }
    let mut behind = cache.follow_details_behind(choices.clone(), now).await?;
    // What is stored since, or changed again, is asked for no more.
    let wanted: std::collections::HashSet<_> = (behind.iter())
        .map(|b| (b.id.clone(), b.updated_at_ms))
        .collect();
    asked.retain(|key, _| wanted.contains(key));
    let before = |b: &crate::followed::Behind| asked.get(&(b.id.clone(), b.updated_at_ms)).copied();
    behind.retain(|b| before(b).is_none_or(|a| a.again_ms.is_some_and(|at| at <= now)));
    // Newest update first (`follow_details_behind`), the failed ones last.
    behind.sort_by_key(|b| before(b).map_or(0, |a| a.failures));
    behind.truncate(DETAILS_PER_SYNC);
    let keys: Vec<_> = (behind.iter())
        .map(|b| (b.id.clone(), b.updated_at_ms))
        .collect();
    let picked = behind.into_iter().map(|b| (b.id, b.node_id)).collect();
    // A rate limit or a refused token is no failure of these PRs.
    let read = crate::events::read_details(provider, cache, picked, clock).await?;
    for key in keys {
        let known = asked.entry(key.clone()).or_default();
        if read.answered.contains(&key.0) {
            *known = Asked::default();
        } else {
            let waits = super::PREFETCH_RETRY;
            let wait = waits[known.failures.min(waits.len() - 1)];
            known.failures += 1;
            known.again_ms = Some(now + ms(wait));
        }
    }
    Ok(())
}
