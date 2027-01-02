//! `history.db`: the landings that outlive the cache (ADR 0037, NEX-440).
//!
//! The cache keeps 30 days and a rebuild empties it. This file keeps one
//! row of numbers and IDs per landed commit for `KEEP_DAYS`, which hours
//! of each repo were read whole, and nothing else: no titles, logins,
//! branch names or tag names. Spec: `docs/specs/history.md`.
//!
//! One file per account in the state directory (0600, WAL), with its own
//! connection and thread (`HistoryFile`). It reads the cache through a
//! read-only connection of its own, so a write never waits behind a view
//! and a view never waits behind it. Its failure is logged; the numbers
//! that would read it say "not read".

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use gic_proto::AccountId;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::{Error, Result, paths};

/// The file's name in its account's folder.
pub const FILE: &str = "history.db";

/// Days a row stays open: re-runs, reverts and releases still change it.
/// Then it is sealed and never written again.
pub const OPEN_DAYS: i64 = 31;

/// Days a row is kept.
pub const KEEP_DAYS: i64 = 400;

/// The version of the rule that fills a row. A write of an older rule
/// never replaces a row of a newer one; numbers of two rules are never
/// compared.
pub const RULE: i64 = 1;

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = crate::landed::HOUR_MS;

/// How long a write waits for another gic that holds the file. The file
/// is never on the render path: a short wait is no harm, and a longer
/// one means the other gic is stuck.
pub(crate) const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Tests hold the file to see what gic says then: they wait less.
const OPEN_WAIT: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(200)
} else {
    BUSY_WAIT
};

/// The history file of `account` under `state_dir` (`Dirs::state`): keyed
/// by the account's stable ID, never its login.
pub fn path(state_dir: &Path, account: &AccountId) -> PathBuf {
    state_dir
        .join("stats")
        .join(paths::account_name(account))
        .join(FILE)
}

/// The schema, one step per version. Forward only: a step is never
/// changed after a release, and a file of a newer version is not read or
/// written (`Newer`).
const STEPS: &[&str] = &[
    // Step 1 (ADR 0037).
    r#"
CREATE TABLE meta (
  key   TEXT PRIMARY KEY CHECK (key <> ''),
  value TEXT NOT NULL
) STRICT;

CREATE TABLE landings (
  repo_db_id     INTEGER NOT NULL CHECK (repo_db_id > 0),
  oid            TEXT NOT NULL CHECK (length(oid) IN (40, 64) AND oid NOT GLOB '*[^0-9a-f]*'),
  landed_at_ms   INTEGER NOT NULL,
  kind           TEXT NOT NULL
                 CHECK (kind IN ('push', 'pr_merge', 'merge_queue_merge', 'force_push')),
  position       INTEGER NOT NULL CHECK (position >= 0),
  pr             TEXT NOT NULL CHECK (pr IN ('pr', 'none', 'unknown')),
  pr_number      INTEGER CHECK (pr_number IS NULL OR pr_number > 0),
  author_kind    TEXT CHECK (author_kind IS NULL OR author_kind IN ('user', 'bot', 'unknown')),
  ci             TEXT NOT NULL CHECK (ci IN ('pass', 'fail', 'running', 'waiting', 'pending',
                                             'cancelled', 'no runs', 'unknown')),
  ci_of          TEXT NOT NULL CHECK (ci_of IN ('own', 'push_tip')),
  first          TEXT NOT NULL CHECK (first IN ('no_runs', 'green', 'failed', 'cancelled',
                                                'skipped', 'rerun', 'running', 'queue',
                                                'not_reached', 'not_settled', 'expired',
                                                'not_known', 'not_seen', 'push_tip')),
  first_took_ms  INTEGER CHECK (first_took_ms IS NULL OR first_took_ms >= 0),
  first_ended_ms INTEGER,
  queued_ms      INTEGER CHECK (queued_ms IS NULL OR queued_ms >= 0),
  attempts       INTEGER CHECK (attempts IS NULL OR attempts >= 1),
  ship           TEXT NOT NULL
                 CHECK (ship IN ('released', 'unreleased', 'no_releases', 'reverted', 'unknown')),
  released_at_ms INTEGER,
  reverted_at_ms INTEGER,
  gone           INTEGER NOT NULL CHECK (gone IN (0, 1)),
  rule           INTEGER NOT NULL CHECK (rule >= 1),
  written_ms     INTEGER NOT NULL,
  sealed         INTEGER NOT NULL CHECK (sealed IN (0, 1)),
  CHECK ((pr = 'pr') = (pr_number IS NOT NULL)),
  CHECK ((pr = 'pr') = (author_kind IS NOT NULL)),
  CHECK ((first_took_ms IS NULL) = (first_ended_ms IS NULL)),
  CHECK (first_took_ms IS NULL OR first IN ('green', 'failed')),
  CHECK (first <> 'push_tip' OR ci_of = 'push_tip'),
  CHECK (released_at_ms IS NULL OR ship = 'released'),
  PRIMARY KEY (repo_db_id, oid)
) STRICT, WITHOUT ROWID;
CREATE INDEX landings_by_time ON landings (repo_db_id, landed_at_ms);

CREATE TABLE reads (
  repo_db_id INTEGER NOT NULL CHECK (repo_db_id > 0),
  from_hour  INTEGER NOT NULL,
  to_hour    INTEGER NOT NULL,
  CHECK (from_hour < to_hour),
  PRIMARY KEY (repo_db_id, from_hour)
) STRICT, WITHOUT ROWID;
"#,
    // Step 2 (#946): only a prerelease ships the change, by
    // `LandedRow::ship_prerelease`. NULL: not `released`, not known, or a
    // row written before this step: never stable.
    r#"
ALTER TABLE landings ADD COLUMN prerelease INTEGER
  CHECK (prerelease IS NULL OR (prerelease IN (0, 1) AND ship = 'released'));
"#,
];

/// The schema version this build writes.
pub const VERSION: i64 = STEPS.len() as i64;

/// One landed commit, as the history keeps it: numbers and stable IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub repo_db_id: u64,
    pub oid: String,
    /// The landing event's time (the host's).
    pub landed_at_ms: i64,
    /// The landing event's kind (`landed::LANDING_KINDS`).
    pub kind: String,
    /// Its place in its landing: 0 is the tip.
    pub position: u32,
    pub pr: crate::landed::PrLink,
    /// Its PR's author's kind. `None` with no PR.
    pub author_kind: Option<gic_proto::AuthorKind>,
    /// Its CI as the landed feed says it (newest attempts, all checks).
    pub ci: crate::landed::Ci,
    /// `ci` is the tip's of the push it came inside (NEX-335).
    pub ci_on_tip: bool,
    /// Attempt 1 of its own push runs (`main_ci_time::FirstAttempts`).
    pub first: First,
    /// The highest attempt of its own push runs. `None`: no run stored.
    pub attempts: Option<u32>,
    /// Where the change stands (`landed::Placement::key`).
    pub ship: &'static str,
    /// With `ship` `released`: only a prerelease ships it
    /// (`LandedRow::ship_prerelease`, #946). `None`: another `ship`, or
    /// not known.
    pub prerelease: Option<bool>,
    /// When its first release was published: a GitHub Release only.
    pub released_at_ms: Option<i64>,
    /// When the commit that reverts it landed.
    pub reverted_at_ms: Option<i64>,
    /// A revert stored before does not hold any more (#987): gic knows
    /// that none stands, that its revert was itself reverted, or that a
    /// later commit may have undone it. `false`: one stands, or the cache
    /// lost what it knew of it; a revert stored before stays then.
    pub drop_revert: bool,
    /// The default branch no longer holds it (#902). `None`: not known;
    /// what is stored stays.
    pub gone: Option<bool>,
}

/// What attempt 1 of a landed commit's own push runs says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// Its CI is its push tip's: it has no runs of its own.
    PushTip,
    /// gic did not see a first attempt start and end.
    NotSeen,
    /// The rule's outcome (`Actions::key`) with its time: the time is
    /// there for `green` and `failed` only.
    Ran {
        actions: crate::landed::Actions,
        took_ms: Option<i64>,
        ended_at_ms: Option<i64>,
        queued_ms: Option<i64>,
    },
}

impl First {
    fn key(&self) -> &'static str {
        match self {
            Self::PushTip => "push_tip",
            Self::NotSeen => "not_seen",
            Self::Ran { actions, .. } => actions.key(),
        }
    }
}

/// What one write of a repo holds: its landed commits in the cache's
/// window, and the hours of that window read whole.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoRows {
    pub repo_db_id: u64,
    pub landings: Vec<Landing>,
    /// Hour numbers (UTC ms / `HOUR_MS`) whose landings were all read.
    pub hours_read: Vec<i64>,
}

/// What a write changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    /// Rows inserted or updated.
    pub rows: usize,
    pub sealed: usize,
    /// Rows past `KEEP_DAYS`, deleted.
    pub deleted: usize,
}

/// A file that a newer gic wrote: this one does not read or write it, and
/// never rebuilds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Newer {
    pub version: i64,
    pub known: i64,
}

/// Open the file for writing: create it (0600) and its folder (0700),
/// migrate it forward, and check that it is `account`'s. A file of a newer
/// version is left as it is (`Err(Newer)` inside).
pub fn open(path: &Path, account: &AccountId) -> Result<std::result::Result<Connection, Newer>> {
    open_within(path, account, OPEN_WAIT)
}

/// `open`, with how long it waits for another gic.
pub(crate) fn open_within(
    path: &Path,
    account: &AccountId,
    wait: std::time::Duration,
) -> Result<std::result::Result<Connection, Newer>> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Internal("the history file has no folder".into()))?;
    paths::ensure_private_dir(dir)?;
    crate::cache::create_private_file(path)?;
    let mut conn = Connection::open(path).map_err(|e| Error::cache("open the history file", e))?;
    conn.busy_timeout(wait)
        .map_err(|e| Error::cache("set the history file's busy wait", e))?;
    // Before any pragma: WAL mode alone changes a newer file's header.
    let at = user_version(&conn)?;
    if at > VERSION {
        return Ok(Err(Newer {
            version: at,
            known: VERSION,
        }));
    }
    crate::cache::use_wal(&conn, wait)
        .map_err(|e| Error::cache("switch the history file to WAL mode", e))?;
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA secure_delete = ON;",
    )
    .map_err(|e| Error::cache("set the history file's pragmas", e))?;
    if let Err(newer) = migrate(&mut conn)? {
        return Ok(Err(newer));
    }
    own(&conn, account)?;
    Ok(Ok(conn))
}

fn user_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| Error::cache("read the history file's version", e))
}

/// Take the file to `VERSION`, in one transaction per open.
fn migrate(conn: &mut Connection) -> Result<std::result::Result<(), Newer>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin the history file's migration", e))?;
    let at = user_version(&tx)?;
    if at > VERSION {
        return Ok(Err(Newer {
            version: at,
            known: VERSION,
        }));
    }
    for step in &STEPS[usize::try_from(at).unwrap_or(0)..] {
        tx.execute_batch(step)
            .map_err(|e| Error::cache("migrate the history file", e))?;
    }
    if at < VERSION {
        tx.execute_batch(&format!("PRAGMA user_version = {VERSION};"))
            .map_err(|e| Error::cache("set the history file's version", e))?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit the history file's migration", e))?;
    Ok(Ok(()))
}

/// The account a file is for, as `meta` holds it.
fn owner_text(account: &AccountId) -> String {
    format!("{}/{}", account.host.domain(), account.user_db_id)
}

/// Mark a new file as `account`'s, or refuse another account's file.
fn own(conn: &Connection, account: &AccountId) -> Result<()> {
    let want = owner_text(account);
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('account', ?1) ON CONFLICT (key) DO NOTHING",
        [&want],
    )
    .map_err(|e| Error::cache("mark the history file's account", e))?;
    let have: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'account'", [], |r| {
            r.get(0)
        })
        .map_err(|e| Error::cache("read the history file's account", e))?;
    if have != want {
        return Err(Error::Internal(
            "the history file belongs to another account; it is not read or written".into(),
        ));
    }
    Ok(())
}

/// The stored CI stays: it is an answer and the new one is not (#987).
macro_rules! keep_ci {
    () => {
        "(excluded.ci = 'unknown' AND landings.ci IN ('pass', 'fail', 'cancelled', 'no runs'))"
    };
}

/// The stored first attempt stays: it is final, or the CI it goes with
/// stays the commit's own.
macro_rules! keep_first {
    () => {
        concat!(
            "((landings.first IN ('green', 'failed', 'cancelled', 'skipped')
               AND excluded.first <> 'push_tip')
              OR (excluded.first = 'push_tip' AND landings.ci_of = 'own' AND ",
            keep_ci!(),
            "))"
        )
    };
}

/// Where the change stands: the new answer, else a stored release, or a
/// stored revert that nothing new puts in doubt. "No releases" claims
/// nothing of a revert (`Placement::of`).
macro_rules! keep_ship {
    () => {
        "CASE WHEN landings.ship = 'reverted' AND NOT ?24
                   AND excluded.ship IN ('unknown', 'no_releases') THEN 'reverted'
              WHEN excluded.ship <> 'unknown' THEN excluded.ship
              WHEN landings.ship = 'released' THEN 'released'
              ELSE 'unknown' END"
    };
}

/// `keep_ship` is `released`.
macro_rules! keep_released {
    () => {
        "(excluded.ship = 'released'
          OR (excluded.ship = 'unknown' AND landings.ship = 'released'))"
    };
}

/// The first attempt's outcome is final once it is green, failed,
/// cancelled or skipped: a later write (a host that deleted the runs, a
/// run list read again) never replaces it, as the cache keeps attempt 1
/// (schema step 98). Only a row whose CI became its push tip's takes the
/// new value. A sealed row and a row of a newer rule are not written.
///
/// "Not known" never replaces an answer (#987): a cache that lost a fact
/// for a day (a chain read cut at its page cap, a rollup not read) would
/// else lose it here for good, as the row seals. An answer is a settled
/// CI (passed, failed, cancelled, no runs), a PR link, its author's kind,
/// a release, a stable release (`prerelease` 0) and a revert; with each
/// go the columns that say of what it is. One answer still replaces
/// another: a later release, a re-run, a revert undone. `?24`
/// (`Landing::drop_revert`): new facts put the stored revert in doubt, so
/// it goes also when the answer is "not known".
///
/// "Not yet" is no such answer: CI that runs or waits, `unreleased`,
/// `no_releases`, and `prerelease` 1 (no stable release yet) are true as
/// of their read only. Kept past it, they would say in a sealed row that
/// a change was never released when gic does not know.
const UPSERT_SQL: &str = concat!(
    "INSERT INTO landings (repo_db_id, oid, landed_at_ms, kind, position, pr,
   pr_number, author_kind, ci, ci_of, first, first_took_ms, first_ended_ms, queued_ms, attempts,
   ship, released_at_ms, reverted_at_ms, gone, rule, written_ms, sealed, prerelease)
 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, coalesce(?19, 0),
   ?20, ?21, ?3 < ?22, ?23)
 ON CONFLICT (repo_db_id, oid) DO UPDATE SET
   landed_at_ms = excluded.landed_at_ms,
   kind = excluded.kind,
   position = excluded.position,
   pr = iif(excluded.pr = 'unknown', landings.pr, excluded.pr),
   pr_number = iif(excluded.pr = 'unknown', landings.pr_number, excluded.pr_number),
   author_kind = iif(excluded.pr = 'unknown'
                     OR (excluded.author_kind = 'unknown' AND excluded.pr_number IS landings.pr_number),
                     landings.author_kind, excluded.author_kind),
   ci = iif(",
    keep_ci!(),
    ", landings.ci, excluded.ci),
   ci_of = iif(",
    keep_ci!(),
    ", landings.ci_of, excluded.ci_of),
   first = iif(",
    keep_first!(),
    ", landings.first, excluded.first),
   first_took_ms = iif(",
    keep_first!(),
    ", landings.first_took_ms, excluded.first_took_ms),
   first_ended_ms = iif(",
    keep_first!(),
    ", landings.first_ended_ms, excluded.first_ended_ms),
   queued_ms = iif(",
    keep_first!(),
    ", landings.queued_ms, excluded.queued_ms),
   attempts = coalesce(max(landings.attempts, excluded.attempts), landings.attempts,
                       excluded.attempts),
   ship = ",
    keep_ship!(),
    ",
   prerelease = iif(",
    keep_released!(),
    ", coalesce(excluded.prerelease, nullif(landings.prerelease, 1)), NULL),
   released_at_ms = iif(",
    keep_released!(),
    ", coalesce(excluded.released_at_ms, landings.released_at_ms), NULL),
   reverted_at_ms = iif(?24, excluded.reverted_at_ms,
                        coalesce(excluded.reverted_at_ms, landings.reverted_at_ms)),
   gone = coalesce(?19, landings.gone),
   rule = excluded.rule,
   written_ms = excluded.written_ms
 WHERE landings.sealed = 0 AND landings.rule <= excluded.rule",
);

/// Store one repo's rows in one transaction: seal the rows past
/// `OPEN_DAYS`, insert or update the open ones by (repo, commit), add the
/// hours read, and delete what is past `KEEP_DAYS`. A sealed row is never
/// written again, and a row of a newer rule is never replaced.
pub fn write(conn: &mut Connection, rows: &RepoRows, now_ms: i64) -> Result<Written> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin a history write", e))?;
    let open_from = now_ms - OPEN_DAYS * DAY_MS;
    let mut out = Written {
        sealed: seal(&tx, now_ms)?,
        ..Written::default()
    };
    {
        let mut stmt = tx
            .prepare_cached(UPSERT_SQL)
            .map_err(|e| Error::cache("prepare a history row", e))?;
        for l in &rows.landings {
            let repo = to_i64(l.repo_db_id)?;
            if l.repo_db_id != rows.repo_db_id {
                return Err(Error::Internal(format!(
                    "a history write of repo {} holds a row of repo {}",
                    rows.repo_db_id, l.repo_db_id
                )));
            }
            let (pr, pr_number) = match l.pr {
                crate::landed::PrLink::Pr(n) => ("pr", Some(to_i64(n)?)),
                crate::landed::PrLink::None => ("none", None),
                crate::landed::PrLink::Unknown => ("unknown", None),
            };
            let author_kind = (pr == "pr").then(|| {
                l.author_kind
                    .unwrap_or(gic_proto::AuthorKind::Unknown)
                    .as_str()
            });
            let (took, ended, queued) = match l.first {
                First::Ran {
                    took_ms,
                    ended_at_ms,
                    queued_ms,
                    ..
                } => (took_ms, ended_at_ms, queued_ms),
                First::PushTip | First::NotSeen => (None, None, None),
            };
            let released = l.released_at_ms.filter(|_| l.ship == "released");
            out.rows += stmt
                .execute(params![
                    repo,
                    l.oid,
                    l.landed_at_ms,
                    l.kind,
                    l.position,
                    pr,
                    pr_number,
                    author_kind,
                    l.ci.as_str(),
                    if l.ci_on_tip { "push_tip" } else { "own" },
                    l.first.key(),
                    took,
                    ended,
                    queued,
                    l.attempts,
                    l.ship,
                    released,
                    l.reverted_at_ms,
                    l.gone,
                    RULE,
                    now_ms,
                    open_from,
                    l.prerelease,
                    l.drop_revert,
                ])
                .map_err(|e| Error::cache("store a history row", e))?;
        }
    }
    add_hours(&tx, rows.repo_db_id, &rows.hours_read)?;
    out.deleted = forget_old(&tx, now_ms)?;
    tx.commit()
        .map_err(|e| Error::cache("commit a history write", e))?;
    Ok(out)
}

/// Seal and retention alone, in one transaction: what `write` does with
/// no row to write. The daily write runs it also when no repo has a
/// landed sync (a rebuilt cache), so no row outlives `KEEP_DAYS`.
pub fn tidy(conn: &mut Connection, now_ms: i64) -> Result<Written> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin a history write", e))?;
    let out = Written {
        sealed: seal(&tx, now_ms)?,
        deleted: forget_old(&tx, now_ms)?,
        rows: 0,
    };
    tx.commit()
        .map_err(|e| Error::cache("commit a history write", e))?;
    Ok(out)
}

/// Seal the rows past `OPEN_DAYS`. Returns how many.
fn seal(tx: &Connection, now_ms: i64) -> Result<usize> {
    tx.execute(
        "UPDATE landings SET sealed = 1 WHERE sealed = 0 AND landed_at_ms < ?1",
        [now_ms - OPEN_DAYS * DAY_MS],
    )
    .map_err(|e| Error::cache("seal history rows", e))
}

/// Delete the rows and the hours past `KEEP_DAYS`. Returns the rows
/// deleted.
fn forget_old(tx: &Connection, now_ms: i64) -> Result<usize> {
    let keep_from = now_ms - KEEP_DAYS * DAY_MS;
    let deleted = tx
        .execute("DELETE FROM landings WHERE landed_at_ms < ?1", [keep_from])
        .map_err(|e| Error::cache("delete old history rows", e))?;
    let keep_hour = keep_from.div_euclid(HOUR_MS);
    tx.execute("DELETE FROM reads WHERE to_hour <= ?1", [keep_hour])
        .map_err(|e| Error::cache("delete old history reads", e))?;
    tx.execute(
        "UPDATE reads SET from_hour = ?1 WHERE from_hour < ?1",
        [keep_hour],
    )
    .map_err(|e| Error::cache("cut old history reads", e))?;
    Ok(deleted)
}

fn to_i64(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Internal(format!("{n} does not fit the history file")))
}

/// The first-attempt rows of one repo that main CI's usual time reads
/// (`main_ci_time::Expected::of_history`): in a span of time, with push
/// runs of their own, newest first, with the rule that wrote each. It
/// walks the repo's rows by `landings_by_time`
/// (`the_usual_main_ci_read_walks_one_repos_rows`). Its columns are all
/// of step 1: `kept_first_attempts` runs it on a file of any step (#973),
/// so a column of a later step needs a check of the file's version there.
pub(crate) const KEPT_SQL: &str = "SELECT landed_at_ms, first, first_took_ms, rule
     FROM landings INDEXED BY landings_by_time
     WHERE repo_db_id = ?1 AND landed_at_ms >= ?2 AND landed_at_ms <= ?3
       AND attempts IS NOT NULL AND first <> 'push_tip'
     ORDER BY landed_at_ms DESC";

/// The keys a row's `first` can hold, as the schema's CHECK lists them.
const FIRST_KEYS: &[&str] = &[
    "no_runs",
    "green",
    "failed",
    "cancelled",
    "skipped",
    "rerun",
    "running",
    "queue",
    "not_reached",
    "not_settled",
    "expired",
    "not_known",
    "not_seen",
    "push_tip",
];

/// What the file at `path` holds of repo `repo_db_id` for main CI's usual
/// time, over the `main_ci_time::HISTORY_DAYS` before `now_ms`: only the
/// landings in the newest span of hours read whole, newest first. An
/// hour not read is not known, never quiet, so the walk never crosses
/// one to older rows, and the coverage starts at the span's start. It
/// reads until it has `main_ci_time::SAMPLES` green first attempts, and
/// stops at the first row of another rule than this build's `RULE`: two
/// rules are never compared, and rows past a newer rule's are not the
/// newest.
///
/// It never creates, migrates or changes the file, and it never waits for
/// a lock: a view does not wait for the file (ADR 0037). A file of an
/// older step, which the next write migrates, is read as it is (#973): its
/// queries use columns of step 1 only. `Ok(None)`: no file, or nothing
/// written in it yet. An error: not read (a lock, a broken file, a newer
/// gic's file, or another account's).
pub fn kept_first_attempts(
    path: &Path,
    account: &AccountId,
    repo_db_id: u64,
    now_ms: i64,
) -> Result<Option<crate::main_ci_time::Kept>> {
    use crate::main_ci_time::{HISTORY_DAYS, Kept, KeptLanding, SAMPLES};
    if !path.exists() {
        return Ok(None);
    }
    let fail = |e| Error::cache("read the history file", e);
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(fail)?;
    conn.busy_timeout(std::time::Duration::ZERO).map_err(fail)?;
    // One snapshot for the version, the account, the hours and the rows.
    let tx = conn.transaction().map_err(fail)?;
    match user_version(&tx)? {
        0 => return Ok(None),
        1..=VERSION => {}
        _ => {
            return Err(Error::Internal(
                "the history file is from a newer gic: this gic does not read it".into(),
            ));
        }
    }
    let owner: Option<String> = tx
        .query_row("SELECT value FROM meta WHERE key = 'account'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(fail)?;
    match owner {
        None => return Ok(None),
        Some(o) if o != owner_text(account) => {
            return Err(Error::Internal(
                "the history file belongs to another account; it is not read".into(),
            ));
        }
        Some(_) => {}
    }
    let repo = to_i64(repo_db_id)?;
    let window = crate::stats::Window {
        from_ms: now_ms - HISTORY_DAYS * DAY_MS,
        to_ms: now_ms,
    };
    // The newest span of hours read whole in the window. Spans never
    // overlap or touch (`add_hours`).
    let span: Option<(i64, i64)> = tx
        .query_row(
            "SELECT from_hour, to_hour FROM reads
             WHERE repo_db_id = ?1 AND to_hour > ?2 AND from_hour <= ?3
             ORDER BY from_hour DESC LIMIT 1",
            params![
                repo,
                window.from_ms.div_euclid(HOUR_MS),
                window.to_ms.div_euclid(HOUR_MS)
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(fail)?;
    let Some((from_hour, to_hour)) = span else {
        return Ok(Some(Kept {
            repo_db_id,
            landings: Vec::new(),
            window,
            covered_from_ms: None,
        }));
    };
    let from_ms = (from_hour * HOUR_MS).max(window.from_ms);
    let to_ms = (to_hour * HOUR_MS - 1).min(window.to_ms);
    let mut landings = Vec::new();
    let mut green = 0;
    {
        let mut stmt = tx.prepare_cached(KEPT_SQL).map_err(fail)?;
        let mut rows = stmt.query(params![repo, from_ms, to_ms]).map_err(fail)?;
        while green < SAMPLES {
            let Some(r) = rows.next().map_err(fail)? else {
                break;
            };
            let rule: i64 = r.get(3).map_err(fail)?;
            if rule != RULE {
                break;
            }
            let landed_at_ms: i64 = r.get(0).map_err(fail)?;
            let first: String = r.get(1).map_err(fail)?;
            let first = FIRST_KEYS
                .iter()
                .find(|k| **k == first)
                .copied()
                .unwrap_or("not_known");
            let took_ms: Option<i64> = r.get(2).map_err(fail)?;
            if first == "green" && took_ms.is_some() {
                green += 1;
            }
            landings.push(KeptLanding {
                landed_at_ms,
                first,
                took_ms,
            });
        }
    }
    // The window ends where the span ends (review of #936): hours after
    // it were not read, so the days counted stop there, never at now.
    let window = crate::stats::Window {
        from_ms: window.from_ms,
        to_ms,
    };
    Ok(Some(Kept {
        repo_db_id,
        landings,
        window,
        covered_from_ms: Some(from_ms),
    }))
}

/// Join the hours read to the repo's stored spans: spans that overlap or
/// touch become one.
fn add_hours(tx: &Connection, repo_db_id: u64, hours: &[i64]) -> Result<()> {
    if hours.is_empty() {
        return Ok(());
    }
    let repo = to_i64(repo_db_id)?;
    let mut spans: Vec<(i64, i64)> = tx
        .prepare_cached("SELECT from_hour, to_hour FROM reads WHERE repo_db_id = ?1")
        .and_then(|mut s| {
            s.query_map([repo], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|e| Error::cache("read the history's hours", e))?;
    spans.extend(hours.iter().map(|h| (*h, h + 1)));
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (from, to) in spans {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    tx.execute("DELETE FROM reads WHERE repo_db_id = ?1", [repo])
        .map_err(|e| Error::cache("replace the history's hours", e))?;
    let mut insert = tx
        .prepare_cached("INSERT INTO reads (repo_db_id, from_hour, to_hour) VALUES (?1, ?2, ?3)")
        .map_err(|e| Error::cache("prepare the history's hours", e))?;
    for (from, to) in merged {
        insert
            .execute(params![repo, from, to])
            .map_err(|e| Error::cache("store the history's hours", e))?;
    }
    Ok(())
}

/// How long a one-shot process waits, when it ends, for the history
/// writes it queued (`flush`): a command that synced keeps what it read
/// (ADR 0037).
pub const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// A handle to the history file's thread; the cache holds one
/// (`Cache::keep_history`). Nothing opens until the first job, on the
/// thread: making a handle does no I/O. Dropping it waits for nothing:
/// the thread finishes the jobs queued, and ends. A process that ends
/// after a sync calls `flush` first, or loses the writes still queued.
pub struct HistoryFile {
    tx: mpsc::Sender<Job>,
    path: PathBuf,
}

type Job = Box<dyn FnOnce(&mut Worker) + Send>;

/// The history jobs of this process queued and not done, of every handle.
static PENDING: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
/// Told each time a job is done.
static DONE: std::sync::Condvar = std::sync::Condvar::new();

fn pending() -> std::sync::MutexGuard<'static, usize> {
    // A count stays a count after a panic elsewhere.
    PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One queued job: counted from its queueing to its end, also when it
/// is dropped without running or panics.
struct Queued;

impl Queued {
    fn new() -> Self {
        *pending() += 1;
        Self
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        let mut n = pending();
        *n = n.saturating_sub(1);
        DONE.notify_all();
    }
}

/// Wait up to `wait` until every history write this process queued is
/// done, on any handle. It blocks: a process calls it when it ends, off
/// its async workers (the binary's one-shot runtime, after its work).
/// Returns false when a write was still queued or running then; that
/// write is lost whole, never half.
pub fn flush(wait: std::time::Duration) -> bool {
    let (n, _) = DONE
        .wait_timeout_while(pending(), wait, |n| *n > 0)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let done = *n == 0;
    if !done {
        tracing::warn!(
            left = *n,
            "the history file's last writes did not end in time"
        );
    }
    done
}

/// The thread's state: its two connections, opened on first use.
struct Worker {
    path: PathBuf,
    account: AccountId,
    cache_path: PathBuf,
    history: Option<Connection>,
    /// A newer gic's file: never opened again by this process.
    refused: Option<Newer>,
    cache: Option<Connection>,
}

impl Worker {
    /// The open file. `None`: a newer gic's file, which this one leaves
    /// as it is.
    fn history(&mut self) -> Result<Option<&mut Connection>> {
        if self.refused.is_some() {
            return Ok(None);
        }
        if self.history.is_none() {
            match open(&self.path, &self.account)? {
                Ok(conn) => self.history = Some(conn),
                Err(newer) => {
                    tracing::warn!(
                        version = newer.version,
                        known = newer.known,
                        "the history file is from a newer gic: this gic does not read or write it"
                    );
                    self.refused = Some(newer);
                    return Ok(None);
                }
            }
        }
        Ok(self.history.as_mut())
    }

    fn cache(&mut self) -> Result<&Connection> {
        if self.cache.is_none() {
            self.cache = Some(crate::cache::history::connect(&self.cache_path)?);
        }
        Ok(self.cache.as_ref().expect("opened above"))
    }

    /// Read one repo from the cache and store it.
    fn write_repo(&mut self, repo_db_id: u64, now_ms: i64) -> Result<Option<Written>> {
        let rows = crate::cache::history::rows(self.cache()?, repo_db_id, now_ms)?;
        let Some(rows) = rows else {
            return Ok(None);
        };
        let Some(conn) = self.history()? else {
            return Ok(None);
        };
        write(conn, &rows, now_ms).map(Some)
    }

    /// Every repo with a landed sync, then seal and retention also when
    /// there is none. An account with no landed sync gets no file: the
    /// file is made at a landed sync.
    fn write_all(&mut self, now_ms: i64) -> Result<usize> {
        let repos = crate::cache::history::repos(self.cache()?)?;
        if repos.is_empty() && self.history.is_none() && !self.path.exists() {
            return Ok(0);
        }
        // A newer file is refused before anything is written.
        if self.history()?.is_none() {
            return Ok(0);
        }
        let mut rows = 0;
        for repo in repos {
            rows += self.write_repo(repo, now_ms)?.map_or(0, |w| w.rows);
        }
        if let Some(conn) = self.history()? {
            tidy(conn, now_ms)?;
        }
        Ok(rows)
    }
}

impl HistoryFile {
    /// The handle of `account`'s file under `state_dir`, which reads the
    /// cache at `cache_path` (`Cache::path`). It starts a thread and
    /// opens nothing.
    pub fn start(state_dir: &Path, account: &AccountId, cache_path: PathBuf) -> Result<Self> {
        let path = path(state_dir, account);
        let (tx, rx) = mpsc::channel::<Job>();
        let mut worker = Worker {
            path: path.clone(),
            account: account.clone(),
            cache_path,
            history: None,
            refused: None,
            cache: None,
        };
        std::thread::Builder::new()
            .name("gic-history".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job(&mut worker);
                }
            })
            .map_err(|e| Error::io("cannot start the history thread", e))?;
        Ok(Self { tx, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Queue `job`, counted for `flush` until it is done.
    fn send(&self, job: Job) -> std::result::Result<(), ()> {
        let queued = Queued::new();
        self.tx
            .send(Box::new(move |w: &mut Worker| {
                let _done = queued;
                job(w);
            }))
            .map_err(|_| ())
    }

    /// A landed sync of `repo_db_id` was stored: store its rows, later, on
    /// the thread. Nothing waits for it; a failure is logged.
    pub fn landed(&self, repo_db_id: u64, now_ms: i64) {
        let job: Job = Box::new(move |w: &mut Worker| {
            if let Err(e) = w.write_repo(repo_db_id, now_ms) {
                tracing::warn!(
                    "cannot write the landings to the history file: {}",
                    e.log_text()
                );
            }
        });
        if self.send(job).is_err() {
            tracing::warn!("the history thread stopped");
        }
    }

    /// Store every repo with a landed sync now, and wait for it: the cache
    /// is about to prune (`Cache::prune_if_due`). Returns the rows written.
    pub async fn write_all(&self, now_ms: i64) -> Result<usize> {
        self.run(move |w| w.write_all(now_ms)).await
    }

    async fn run<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Worker) -> Result<T> + Send + 'static,
    {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.send(Box::new(move |w: &mut Worker| {
            let _ = reply.send(f(w));
        }))
        .map_err(|_| Error::Internal("the history thread stopped".into()))?;
        let dropped = || Error::Internal("the history thread dropped a request".into());
        // As `Cache::run`: core's tests hold tokio's paused clock while
        // the thread works.
        #[cfg(test)]
        let answer = tokio::task::spawn_blocking(move || answer.blocking_recv())
            .await
            .map_err(|_| dropped())?;
        #[cfg(not(test))]
        let answer = answer.await;
        answer.map_err(|_| dropped())?
    }

    /// Wait until every job sent before this one is done (tests).
    #[cfg(test)]
    pub(crate) async fn settled(&self) -> Result<()> {
        self.run(|_| Ok(())).await
    }
}

/// What `gic doctor` says of a history file. Read-only: it never creates,
/// migrates or changes the file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Info {
    pub path: String,
    pub exists: bool,
    /// Its schema version; `None` when it cannot be read.
    pub version: Option<i64>,
    /// A newer gic wrote it: this gic does not read or write it.
    pub newer: bool,
    /// Landed commits kept, and of how many repos.
    pub landings: Option<u64>,
    pub repos: Option<u64>,
    /// The oldest landing kept.
    pub oldest_ms: Option<i64>,
    /// The file and its WAL, in bytes.
    pub bytes: Option<u64>,
    /// Why it cannot be read.
    pub error: Option<String>,
}

/// Look at the file at `path` without changing it.
pub fn inspect(path: &Path) -> Info {
    let mut info = Info {
        path: path.display().to_string(),
        exists: path.exists(),
        version: None,
        newer: false,
        landings: None,
        repos: None,
        oldest_ms: None,
        bytes: None,
        error: None,
    };
    if !info.exists {
        return info;
    }
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    info.bytes = Some(size(path) + size(&wal));
    // Landings, repos and the oldest landing; `None` for a file of
    // another version.
    type Counts = Option<(u64, u64, Option<i64>)>;
    let read = || -> rusqlite::Result<(i64, Counts)> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        // Doctor never waits long: a read-only WAL reader waits only
        // for a file another gic is opening.
        conn.busy_timeout(std::time::Duration::from_secs(1))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 || version > VERSION {
            return Ok((version, None));
        }
        let counts = conn
            .query_row(
                "SELECT count(*), count(DISTINCT repo_db_id), min(landed_at_ms) FROM landings",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get(2)?)),
            )
            .optional()?
            .map(|(n, repos, oldest)| (n.unsigned_abs(), repos.unsigned_abs(), oldest));
        Ok((version, counts))
    };
    match read() {
        Ok((version, counts)) => {
            info.version = Some(version);
            info.newer = version > VERSION;
            if let Some((n, repos, oldest)) = counts {
                info.landings = Some(n);
                info.repos = Some(repos);
                info.oldest_ms = oldest;
            }
        }
        Err(e) => info.error = Some(e.to_string()),
    }
    info
}

/// One account's history file, as `gic stats forget` lists it: counts
/// and paths, never a repo name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Found {
    /// The account's folder: the host and the numeric user ID.
    pub account: String,
    pub path: String,
    /// The file and its WAL, in bytes.
    pub bytes: u64,
    /// Landed commits kept. `None`: the file cannot be read.
    pub landings: Option<u64>,
    /// The files removed: none in a preview.
    pub removed: Vec<String>,
}

/// What `gic stats forget` found and did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ForgetReport {
    /// `preview` (nothing removed), `removed`, or `nothing` (no file).
    pub outcome: &'static str,
    pub files: Vec<Found>,
}

impl ForgetReport {
    /// 6 for a preview, as every write without `--confirm`; else 0.
    pub fn exit_status(&self) -> u8 {
        if self.outcome == "preview" { 6 } else { 0 }
    }
}

/// The history files under `state_dir`: every account's, or `only`'s.
/// With `confirm`, remove each with its side files, and its folder when
/// that is then empty. A file that cannot be removed stops it: the error
/// names it, and the files before it are gone.
pub fn forget_all(
    state_dir: &Path,
    only: Option<&AccountId>,
    confirm: bool,
) -> Result<ForgetReport> {
    let folders: Vec<PathBuf> = match only {
        Some(account) => path(state_dir, account)
            .parent()
            .map(Path::to_path_buf)
            .into_iter()
            .collect(),
        None => {
            let root = state_dir.join("stats");
            match std::fs::read_dir(&root) {
                Ok(entries) => {
                    let mut dirs: Vec<PathBuf> = entries
                        .filter_map(std::io::Result::ok)
                        // Not through a link: its files are not gic's.
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|e| e.path())
                        .collect();
                    dirs.sort();
                    dirs
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(Error::io(format!("cannot read {}", root.display()), e)),
            }
        }
    };
    let mut files = Vec::new();
    for folder in folders {
        let file = folder.join(FILE);
        let side = |end: &str| PathBuf::from(format!("{}{end}", file.display()));
        if ![file.clone(), side("-wal"), side("-shm")]
            .iter()
            .any(|p| p.exists())
        {
            continue;
        }
        let info = inspect(&file);
        let mut found = Found {
            account: folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: file.display().to_string(),
            bytes: info.bytes.unwrap_or(0),
            landings: info.landings,
            removed: Vec::new(),
        };
        if confirm {
            found.removed = forget(&file)?
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            // Only an empty folder: never what another tool put there.
            let _ = std::fs::remove_dir(&folder);
        }
        files.push(found);
    }
    let outcome = match (files.is_empty(), confirm) {
        (true, _) => "nothing",
        (false, true) => "removed",
        (false, false) => "preview",
    };
    Ok(ForgetReport { outcome, files })
}

/// Remove the file at `path` and its side files. Returns the paths that
/// were there. Another gic that still has it open writes only to the
/// removed file, which is gone when that gic closes it.
pub fn forget(path: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for p in [
        path.to_path_buf(),
        PathBuf::from(format!("{}-wal", path.display())),
        PathBuf::from(format!("{}-shm", path.display())),
    ] {
        match std::fs::remove_file(&p) {
            Ok(()) => removed.push(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(format!("cannot remove {}", p.display()), e)),
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landed::{Actions, Ci, PrLink};

    const DAY: i64 = DAY_MS;
    const T: i64 = 1_800_000_000_000;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("gic-history-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            Self(p)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn account(user: u64) -> AccountId {
        AccountId {
            host: gic_proto::Host::github_com(),
            user_db_id: user,
        }
    }

    fn opened(dir: &Dir) -> Connection {
        open(&path(&dir.0, &account(1)), &account(1))
            .unwrap()
            .unwrap()
    }

    /// A green landing of repo 1 at `at`, with a first attempt of `took`.
    fn green(c: char, at: i64, took: i64) -> Landing {
        Landing {
            repo_db_id: 1,
            oid: c.to_string().repeat(40),
            landed_at_ms: at,
            kind: "pr_merge".into(),
            position: 0,
            pr: PrLink::Pr(7),
            author_kind: Some(gic_proto::AuthorKind::User),
            ci: Ci::Pass,
            ci_on_tip: false,
            first: First::Ran {
                actions: Actions::Green,
                took_ms: Some(took),
                ended_at_ms: Some(at + took),
                queued_ms: Some(1_000),
            },
            attempts: Some(1),
            ship: "unreleased",
            prerelease: None,
            released_at_ms: None,
            reverted_at_ms: None,
            drop_revert: true,
            gone: Some(false),
        }
    }

    fn rows(landings: Vec<Landing>, hours: Vec<i64>) -> RepoRows {
        RepoRows {
            repo_db_id: 1,
            landings,
            hours_read: hours,
        }
    }

    type Row = (String, Option<i64>, String, Option<i64>, i64);

    /// (first, first_took_ms, ci, attempts, sealed) of commit `c`.
    fn row(conn: &Connection, c: char) -> Option<Row> {
        conn.query_row(
            "SELECT first, first_took_ms, ci, attempts, sealed FROM landings WHERE oid = ?1",
            [c.to_string().repeat(40)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .unwrap()
    }

    fn spans(conn: &Connection) -> Vec<(i64, i64)> {
        conn.prepare("SELECT from_hour, to_hour FROM reads ORDER BY 1")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// ADR 0037: a write is an upsert by (repo, commit). A re-run moves the
    /// row's CI and attempts, never its first attempt; a later write that
    /// no longer sees the first attempt (the host deleted the runs) keeps
    /// it too. Writing the same rows again changes nothing.
    #[test]
    fn a_landing_keeps_its_first_attempt() {
        let dir = Dir::new("first");
        let mut conn = opened(&dir);
        let first = rows(vec![green('a', T - DAY, 600_000)], vec![]);
        assert_eq!(write(&mut conn, &first, T).unwrap().rows, 1);
        write(&mut conn, &first, T).unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM landings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let mut rerun = green('a', T - DAY, 60_000);
        rerun.ci = Ci::Fail;
        rerun.attempts = Some(2);
        rerun.first = First::Ran {
            actions: Actions::Expired,
            took_ms: None,
            ended_at_ms: None,
            queued_ms: None,
        };
        write(&mut conn, &rows(vec![rerun], vec![]), T).unwrap();
        assert_eq!(
            row(&conn, 'a'),
            Some(("green".into(), Some(600_000), "fail".into(), Some(2), 0))
        );
        // A first attempt that was not known yet takes the new value.
        let mut later = green('b', T - DAY, 0);
        later.first = First::NotSeen;
        write(&mut conn, &rows(vec![later], vec![]), T).unwrap();
        write(
            &mut conn,
            &rows(vec![green('b', T - DAY, 420_000)], vec![]),
            T,
        )
        .unwrap();
        assert_eq!(row(&conn, 'b').unwrap().1, Some(420_000));
    }

    /// #987: "not known" never replaces an answer, and then seals. One
    /// answer replaces another, and a revert in new doubt goes.
    #[test]
    fn not_known_never_replaces_an_answer() {
        let dir = Dir::new("not-known");
        let mut conn = opened(&dir);
        let at = T - DAY;
        // What the cache says of a landing it lost the facts of.
        let lost = || Landing {
            pr: PrLink::Unknown,
            author_kind: None,
            ci: Ci::Unknown,
            first: First::NotSeen,
            attempts: None,
            ship: "unknown",
            drop_revert: false,
            ..green('a', at, 1)
        };
        let released = |prerelease: bool| Landing {
            ship: "released",
            prerelease: Some(prerelease),
            released_at_ms: Some(at + 60_000),
            ..green('a', at, 600_000)
        };
        let reverted = || Landing {
            ship: "reverted",
            reverted_at_ms: Some(at + 5_000),
            drop_revert: false,
            ..green('a', at, 600_000)
        };
        type Kept = (
            String,
            Option<i64>,
            Option<String>,
            String,
            String,
            String,
            Option<bool>,
            Option<i64>,
            Option<i64>,
        );
        let mut after = |writes: Vec<Landing>| -> Kept {
            conn.execute("DELETE FROM landings", []).unwrap();
            for l in writes {
                write(&mut conn, &rows(vec![l], vec![]), T).unwrap();
            }
            conn.query_row(
                "SELECT pr, pr_number, author_kind, ci, ci_of, ship, prerelease, released_at_ms,
                        reverted_at_ms FROM landings",
                [],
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
                    ))
                },
            )
            .unwrap()
        };
        let whole: Kept = (
            "pr".into(),
            Some(7),
            Some("user".into()),
            "pass".into(),
            "own".into(),
            "released".into(),
            Some(false),
            Some(at + 60_000),
            None,
        );
        assert_eq!(after(vec![released(false), lost()]), whole);
        // Its CI would be its push tip's, and that is not known.
        let tip = Landing {
            ci_on_tip: true,
            first: First::PushTip,
            ..lost()
        };
        assert_eq!(after(vec![released(false), tip.clone()]), whole);
        let red_tip = Landing {
            ci: Ci::Fail,
            ..tip
        };
        let got = after(vec![released(false), red_tip]);
        assert_eq!((got.3.as_str(), got.4.as_str()), ("fail", "push_tip"));
        // The author's kind alone is not known.
        let unkind = Landing {
            author_kind: Some(gic_proto::AuthorKind::Unknown),
            ..released(false)
        };
        assert_eq!(after(vec![released(false), unkind]), whole);

        let place = |k: Kept| (k.5, k.6, k.7, k.8);
        // A revert stays while gic does not know, and goes when it does.
        let kept = ("reverted".into(), None, None, Some(at + 5_000));
        assert_eq!(place(after(vec![reverted(), lost()])), kept);
        let timeless = Landing {
            reverted_at_ms: None,
            ..reverted()
        };
        assert_eq!(place(after(vec![reverted(), timeless])), kept);
        let undone = Landing {
            drop_revert: true,
            ..lost()
        };
        assert_eq!(
            place(after(vec![reverted(), undone])),
            ("unknown".into(), None, None, None)
        );
        assert_eq!(
            place(after(vec![reverted(), released(false)])),
            ("released".into(), Some(false), Some(at + 60_000), None)
        );
        // "No releases" says nothing of a revert the cache lost.
        let none = Landing {
            ship: "no_releases",
            ..lost()
        };
        assert_eq!(place(after(vec![reverted(), none.clone()])), kept);
        let none_and_whole = Landing {
            drop_revert: true,
            ..none
        };
        assert_eq!(
            place(after(vec![reverted(), none_and_whole])),
            ("no_releases".into(), None, None, None)
        );
        // One answer replaces another: a release GitHub does not list now.
        assert_eq!(
            place(after(vec![released(false), green('a', at, 1)])),
            ("unreleased".into(), None, None, None)
        );
        // A stable release stays; "only a prerelease yet" was true then.
        let unmarked = || Landing {
            prerelease: None,
            released_at_ms: None,
            ..released(false)
        };
        for (prerelease, mark) in [(false, Some(false)), (true, None)] {
            assert_eq!(
                place(after(vec![released(prerelease), unmarked()])),
                ("released".into(), mark, Some(at + 60_000), None)
            );
        }
        // Off the branch: stays while that is not known.
        let mut gone = |now: Option<bool>| -> i64 {
            let l = Landing {
                gone: now,
                ..lost()
            };
            write(&mut conn, &rows(vec![l], vec![]), T).unwrap();
            conn.query_row("SELECT gone FROM landings", [], |r| r.get(0))
                .unwrap()
        };
        let read = [None, Some(true), None, Some(false), None].map(&mut gone);
        assert_eq!(read, [0, 1, 1, 0, 0]);
    }

    /// "Not yet" is true as of its read only (#987): an unfinished CI and
    /// no release so far give way to "not known".
    #[test]
    fn not_yet_gives_way_to_not_known() {
        let dir = Dir::new("not-yet");
        let mut conn = opened(&dir);
        let at = T - DAY;
        let open = Landing {
            ci: Ci::Running,
            ..green('a', at, 1)
        };
        let lost = Landing {
            ci: Ci::Unknown,
            ship: "unknown",
            ..open.clone()
        };
        write(&mut conn, &rows(vec![open], vec![]), T).unwrap();
        write(&mut conn, &rows(vec![lost], vec![]), T).unwrap();
        let got: (String, String) = conn
            .query_row("SELECT ci, ship FROM landings", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(got, ("unknown".into(), "unknown".into()));
    }

    /// A row is open for `OPEN_DAYS`, then sealed: never written again.
    /// After `KEEP_DAYS` it is deleted, with the hours read before then.
    #[test]
    fn rows_seal_after_31_days_and_leave_after_400() {
        let dir = Dir::new("seal");
        let mut conn = opened(&dir);
        let h = |ms: i64| ms.div_euclid(HOUR_MS);
        write(
            &mut conn,
            &rows(
                vec![green('a', T - 30 * DAY, 600_000)],
                vec![h(T - 30 * DAY)],
            ),
            T,
        )
        .unwrap();
        assert_eq!(row(&conn, 'a').unwrap().4, 0);
        let later = T + 2 * DAY;
        let mut rerun = green('a', T - 30 * DAY, 600_000);
        rerun.ci = Ci::Fail;
        let w = write(&mut conn, &rows(vec![rerun], vec![]), later).unwrap();
        assert_eq!((w.sealed, w.rows), (1, 0));
        assert_eq!(row(&conn, 'a').unwrap().2, "pass");
        assert_eq!(row(&conn, 'a').unwrap().4, 1);
        // A landing first seen after 31 days goes in sealed.
        write(
            &mut conn,
            &rows(vec![green('b', later - 32 * DAY, 1)], vec![]),
            later,
        )
        .unwrap();
        assert_eq!(row(&conn, 'b').unwrap().4, 1);
        let gone = T - 30 * DAY + KEEP_DAYS * DAY + 2 * HOUR_MS;
        let w = write(&mut conn, &rows(vec![], vec![h(gone - DAY)]), gone).unwrap();
        assert_eq!(w.deleted, 2);
        assert_eq!(row(&conn, 'a'), None);
        assert_eq!(spans(&conn), vec![(h(gone - DAY), h(gone - DAY) + 1)]);
    }

    /// Hours read join into spans; an hour not read stays out: unknown,
    /// never zero.
    #[test]
    fn hours_read_join_into_spans() {
        let dir = Dir::new("hours");
        let mut conn = opened(&dir);
        let base = T.div_euclid(HOUR_MS);
        write(&mut conn, &rows(vec![], vec![base, base + 1, base + 3]), T).unwrap();
        write(&mut conn, &rows(vec![], vec![base + 2, base + 7]), T).unwrap();
        assert_eq!(spans(&conn), vec![(base, base + 4), (base + 7, base + 8)]);
    }

    /// A row of a newer rule is not replaced by an older rule's write.
    #[test]
    fn an_older_rule_never_replaces_a_newer_one() {
        let dir = Dir::new("rule");
        let mut conn = opened(&dir);
        write(&mut conn, &rows(vec![green('a', T - DAY, 1)], vec![]), T).unwrap();
        conn.execute("UPDATE landings SET rule = ?1, ci = 'unknown'", [RULE + 1])
            .unwrap();
        let w = write(&mut conn, &rows(vec![green('a', T - DAY, 1)], vec![]), T).unwrap();
        assert_eq!(w.rows, 0);
        assert_eq!(row(&conn, 'a').unwrap().2, "unknown");
    }

    /// The schema refuses what the code must never write: a title in the
    /// kind, a branch name for a commit, a word gic does not know, a time
    /// for a run that did not end.
    #[test]
    fn the_schema_refuses_bad_rows() {
        let dir = Dir::new("checks");
        let mut conn = opened(&dir);
        let mut bad = |f: &dyn Fn(&mut Landing)| {
            let mut l = green('a', T - DAY, 1);
            f(&mut l);
            write(&mut conn, &rows(vec![l], vec![]), T).is_err()
        };
        assert!(bad(&|l| l.kind = "Fix the login page".into()));
        assert!(bad(&|l| l.oid = "main".into()));
        assert!(bad(&|l| l.ship = "shipped"));
        // #946: the prerelease mark only with `released`.
        assert!(bad(&|l| l.prerelease = Some(false)));
        assert!(bad(&|l| {
            l.first = First::Ran {
                actions: Actions::Running,
                took_ms: Some(1),
                ended_at_ms: Some(2),
                queued_ms: None,
            }
        }));
        let count: i64 = conn
            .query_row("SELECT count(*) FROM landings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    /// #946: a row written before step 2 says nothing of a prerelease.
    /// Its `prerelease` is NULL (not known), never 0 (stable). A sealed
    /// row stays so; an open row takes the rule's answer at its next
    /// write.
    #[test]
    fn rows_before_the_prerelease_step_are_not_known() {
        let dir = Dir::new("step-2");
        let file = path(&dir.0, &account(1));
        paths::ensure_private_dir(file.parent().unwrap()).unwrap();
        crate::cache::create_private_file(&file).unwrap();
        // A file of step 1, as a gic before #946 wrote it: two released
        // rows, one sealed and one open.
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(STEPS[0]).unwrap();
        conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('account', ?1)",
            [owner_text(&account(1))],
        )
        .unwrap();
        for (c, at, sealed) in [('a', T - 40 * DAY, 1), ('b', T - DAY, 0)] {
            conn.execute(
                "INSERT INTO landings (repo_db_id, oid, landed_at_ms, kind, position, pr, ci,
                   ci_of, first, ship, released_at_ms, gone, rule, written_ms, sealed)
                 VALUES (1, ?1, ?2, 'push', 0, 'none', 'pass', 'own', 'not_seen', 'released',
                   ?2 + 60000, 0, 1, ?2, ?3)",
                params![c.to_string().repeat(40), at, sealed],
            )
            .unwrap();
        }
        drop(conn);
        let mut conn = opened(&dir);
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, VERSION);
        let mark = |conn: &Connection, c: char| -> Option<i64> {
            conn.query_row(
                "SELECT prerelease FROM landings WHERE oid = ?1",
                [c.to_string().repeat(40)],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!((mark(&conn, 'a'), mark(&conn, 'b')), (None, None));
        let released = |c: char, at: i64, prerelease: Option<bool>| Landing {
            ship: "released",
            released_at_ms: Some(at + 60_000),
            prerelease,
            ..green(c, at, 1)
        };
        let next = vec![
            released('a', T - 40 * DAY, Some(false)),
            released('b', T - DAY, Some(true)),
            released('c', T - DAY, Some(false)),
        ];
        write(&mut conn, &rows(next, vec![]), T).unwrap();
        assert_eq!(
            (mark(&conn, 'a'), mark(&conn, 'b'), mark(&conn, 'c')),
            (None, Some(1), Some(0))
        );
    }

    /// A newer gic's file is not read, written or rebuilt; another
    /// account's file is refused.
    #[test]
    fn a_newer_or_foreign_file_is_left_as_it_is() {
        let dir = Dir::new("newer");
        let file = path(&dir.0, &account(1));
        drop(opened(&dir));
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(&format!(
            "PRAGMA user_version = {}; CREATE TABLE later (x);",
            VERSION + 1
        ))
        .unwrap();
        drop(conn);
        let newer = open(&file, &account(1)).unwrap();
        assert_eq!(
            newer.err(),
            Some(Newer {
                version: VERSION + 1,
                known: VERSION
            })
        );
        let info = inspect(&file);
        assert!(info.newer && info.exists);
        assert_eq!(info.landings, None);
        let conn = Connection::open(&file).unwrap();
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, VERSION + 1);
        let other = Dir::new("foreign");
        let file = path(&other.0, &account(1));
        drop(opened(&other));
        assert!(open(&file, &account(2)).is_err());
    }

    /// `forget` removes the file and its side files; a second forget
    /// finds nothing. `inspect` never creates a file.
    #[test]
    fn forget_removes_the_file() {
        let dir = Dir::new("forget");
        let file = path(&dir.0, &account(1));
        assert!(!inspect(&file).exists);
        assert!(!file.exists());
        let mut conn = opened(&dir);
        write(&mut conn, &rows(vec![green('a', T - DAY, 1)], vec![]), T).unwrap();
        let info = inspect(&file);
        assert_eq!((info.landings, info.repos), (Some(1), Some(1)));
        assert_eq!(info.oldest_ms, Some(T - DAY));
        drop(conn);
        let removed = forget(&file).unwrap();
        assert!(removed.contains(&file));
        assert!(!file.exists());
        assert_eq!(forget(&file).unwrap(), Vec::<PathBuf>::new());
    }

    /// Dropping the last handle waits for nothing, also with a slow
    /// write queued (it may drop on an async worker). A process that ends
    /// after a sync still keeps that write: `flush` waits for it.
    #[test]
    fn a_drop_waits_for_nothing_and_flush_keeps_the_writes() {
        let dir = Dir::new("drop");
        let history = HistoryFile::start(&dir.0, &account(1), dir.0.join("no-cache.db")).unwrap();
        let file = history.path().to_owned();
        let started = std::sync::Arc::new(std::sync::Barrier::new(2));
        let go = started.clone();
        history
            .send(Box::new(move |w: &mut Worker| {
                go.wait();
                // As a slow write.
                std::thread::sleep(std::time::Duration::from_millis(1_500));
                let conn = w.history().unwrap().unwrap();
                write(conn, &rows(vec![green('a', T - DAY, 1)], vec![]), T).unwrap();
            }))
            .unwrap();
        started.wait();
        let at = std::time::Instant::now();
        drop(history);
        let took = at.elapsed();
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
        assert_eq!(inspect(&file).landings, None);
        assert!(flush(std::time::Duration::from_secs(30)));
        assert_eq!(inspect(&file).landings, Some(1));
    }

    /// A gic that still has the file open when it is removed writes to
    /// the removed file only: when it closes, nothing of it is left, and
    /// no file comes back. (Windows refuses the removal of an open file
    /// instead.)
    #[cfg(unix)]
    #[test]
    fn a_removed_file_comes_not_back() {
        let dir = Dir::new("removed");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        write(&mut conn, &rows(vec![green('a', T - DAY, 1)], vec![]), T).unwrap();
        forget(&file).unwrap();
        let _ = write(&mut conn, &rows(vec![green('b', T - DAY, 1)], vec![]), T);
        drop(conn);
        for end in ["", "-wal", "-shm"] {
            assert!(
                !PathBuf::from(format!("{}{end}", file.display())).exists(),
                "{end}"
            );
        }
    }

    /// Landing `i` of repo 1, green with a first attempt of `took`, at
    /// hour `hour` (an hour number) and 10 minutes.
    fn landing(i: u64, hour: i64, took: i64) -> Landing {
        Landing {
            oid: format!("{i:040x}"),
            ..green('a', hour * HOUR_MS + 600_000, took)
        }
    }

    /// The usual time's read of the file (ADR 0037): only rows with push
    /// runs of their own, in hours read whole, newest first, until 20 are
    /// green. The rule over them is main CI's:
    /// the newer failed and not seen landings left out, the window and
    /// from when the hours read cover it.
    #[test]
    fn the_usual_time_reads_kept_rows_of_its_rule_in_hours_read() {
        use crate::main_ci_time::{Expected, HISTORY_DAYS, HISTORY_SOURCE};
        const MIN: i64 = 60_000;
        let dir = Dir::new("kept");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        let now_hour = T.div_euclid(HOUR_MS);
        // 25 green landings an hour apart, 40 days ago: 10m to 12m.
        let start = now_hour - 40 * 24;
        let mut landings: Vec<Landing> = (0..25)
            .map(|i| landing(i, start + i as i64, 10 * MIN + i as i64 * 5_000))
            .collect();
        // Newer: one failed, one not seen, one with no push run of its
        // own, one inside a push.
        let mut failed = landing(100, start + 30, 3 * MIN);
        failed.first = First::Ran {
            actions: Actions::Failed,
            took_ms: Some(3 * MIN),
            ended_at_ms: Some(1),
            queued_ms: None,
        };
        let mut not_seen = landing(101, start + 31, 0);
        not_seen.first = First::NotSeen;
        let mut no_runs = landing(102, start + 32, 0);
        (no_runs.first, no_runs.attempts) = (ran_without(Actions::None), None);
        let mut inside = landing(103, start + 33, 0);
        (inside.first, inside.ci_on_tip, inside.attempts) = (First::PushTip, true, None);
        landings.extend([failed, not_seen, no_runs, inside]);
        // Every hour from the first landing's read whole.
        let hours: Vec<i64> = (start..start + 40).collect();
        write(&mut conn, &rows(landings, hours), T).unwrap();
        let kept = kept_first_attempts(&file, &account(1), 1, T)
            .unwrap()
            .unwrap();
        // The window ends at the span's last hour read, not at now
        // (review of #936): the hours after it were not read.
        let window = crate::stats::Window {
            from_ms: T - HISTORY_DAYS * DAY,
            to_ms: (start + 40) * HOUR_MS - 1,
        };
        assert_eq!((kept.repo_db_id, kept.window), (1, window));
        assert_eq!(kept.covered_from_ms, Some(start * HOUR_MS));
        let firsts: Vec<&str> = kept.landings.iter().map(|l| l.first).collect();
        // Newest first; the read stops at the 20th green.
        assert_eq!(&firsts[..2], ["not_seen", "failed"]);
        assert_eq!(firsts.len(), 22);
        assert_eq!(
            kept.landings[2].landed_at_ms,
            (start + 24) * HOUR_MS + 600_000
        );
        let Expected::Usual(u) = Expected::of_history(&kept, Some(T)) else {
            panic!("{:?}", Expected::of_history(&kept, Some(T)))
        };
        // The newest 20 green: landings 5 to 24, 10m 25s to 12m.
        assert_eq!((u.measure.n, u.measure.unknown), (20, 1));
        assert_eq!(
            u.measure.excluded,
            std::collections::BTreeMap::from([("failed", 1)])
        );
        assert_eq!(
            (u.p50_ms, u.p90_ms),
            (10 * MIN + 70_000, 10 * MIN + 110_000)
        );
        assert_eq!(u.oldest_ms, (start + 5) * HOUR_MS + 600_000);
        assert_eq!(u.done_by_ms, Some(T + u.within_ms));
        assert_eq!(
            (u.measure.source, u.measure.window, u.measure.coverage),
            (HISTORY_SOURCE, Some(window), Some(start * HOUR_MS))
        );
        assert_eq!(
            u.words(crate::main_ci_time::Fit::Whole),
            "usually done by 15m (20 landings, 1 day, history)"
        );
        // Another repo's rows are not this one's.
        let none = kept_first_attempts(&file, &account(1), 2, T)
            .unwrap()
            .unwrap();
        assert!(none.landings.is_empty());
    }

    /// Gaps are data (ADR 0037): a landing in an hour not read whole is
    /// not counted, and an hour not read is not quiet. The count says what
    /// was read; the coverage starts at the first hour read.
    #[test]
    fn hours_not_read_are_not_counted() {
        use crate::main_ci_time::Expected;
        let dir = Dir::new("gaps");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        let start = T.div_euclid(HOUR_MS) - 40 * 24;
        let landings: Vec<Landing> = (0..25)
            .map(|i| landing(i, start + i as i64, 600_000))
            .collect();
        // Only the newest 15 hours were read whole.
        let hours: Vec<i64> = (start + 10..start + 25).collect();
        write(&mut conn, &rows(landings, hours), T).unwrap();
        let kept = kept_first_attempts(&file, &account(1), 1, T)
            .unwrap()
            .unwrap();
        assert_eq!(kept.landings.len(), 15);
        assert_eq!(kept.covered_from_ms, Some((start + 10) * HOUR_MS));
        let Expected::TooFew(few) = Expected::of_history(&kept, None) else {
            panic!("too few")
        };
        assert_eq!(few.measure.n, 15);
        // No hour read: no coverage, and nothing counted.
        let bare_dir = Dir::new("gaps-none");
        let mut bare = opened(&bare_dir);
        write(&mut bare, &rows(vec![landing(1, start, 1)], vec![]), T).unwrap();
        let none = kept_first_attempts(&path(&bare_dir.0, &account(1)), &account(1), 1, T)
            .unwrap()
            .unwrap();
        assert_eq!((none.landings.len(), none.covered_from_ms), (0, None));
    }

    /// Rows of another rule end the walk (review of #936): a newer gic
    /// writes its rule on the newest rows, and the rows past them are not
    /// the newest. Two rules are never compared.
    #[test]
    fn rows_of_another_rule_end_the_walk() {
        let dir = Dir::new("rules");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        let start = T.div_euclid(HOUR_MS) - 40 * 24;
        let landings: Vec<Landing> = (0..30)
            .map(|i| landing(i, start + i as i64, 600_000))
            .collect();
        write(&mut conn, &rows(landings, (start..start + 40).collect()), T).unwrap();
        let read = || {
            kept_first_attempts(&file, &account(1), 1, T)
                .unwrap()
                .unwrap()
                .landings
        };
        assert_eq!(read().len(), 20);
        // A newer rule wrote the newest five rows: nothing is counted.
        conn.execute(
            "UPDATE landings SET rule = ?1 WHERE landed_at_ms >= ?2",
            params![RULE + 1, (start + 25) * HOUR_MS],
        )
        .unwrap();
        assert_eq!(read(), []);
        // One row of another rule among them: the walk ends at it.
        conn.execute("UPDATE landings SET rule = ?1", [RULE])
            .unwrap();
        conn.execute(
            "UPDATE landings SET rule = ?1 WHERE landed_at_ms >= ?2 AND landed_at_ms < ?3",
            params![RULE + 1, (start + 20) * HOUR_MS, (start + 21) * HOUR_MS],
        )
        .unwrap();
        let newest = read();
        assert_eq!(newest.len(), 9);
        assert_eq!(
            newest.last().unwrap().landed_at_ms,
            (start + 21) * HOUR_MS + 600_000
        );
    }

    /// Only the newest span of hours read counts (review of #936): an hour
    /// not read is not known, never quiet, so the walk never crosses it
    /// to older rows. The coverage starts at the newer span.
    #[test]
    fn only_the_newest_span_of_hours_read_counts() {
        use crate::main_ci_time::Expected;
        let dir = Dir::new("spans");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        let start = T.div_euclid(HOUR_MS) - 60 * 24;
        // 30 landings in hours read, 3 in hours not read, 5 in hours read
        // after them.
        let landings: Vec<Landing> = (0..30)
            .map(|i| (i, start + i as i64))
            .chain([(30, start + 32), (31, start + 33), (32, start + 34)])
            .chain((33..38).map(|i| (i, start + 8 + i as i64)))
            .map(|(i, hour)| landing(i, hour, 600_000))
            .collect();
        let hours: Vec<i64> = (start..start + 30).chain(start + 40..start + 50).collect();
        write(&mut conn, &rows(landings, hours), T).unwrap();
        let kept = kept_first_attempts(&file, &account(1), 1, T)
            .unwrap()
            .unwrap();
        assert_eq!(kept.landings.len(), 5);
        assert_eq!(
            kept.landings.last().unwrap().landed_at_ms,
            (start + 41) * HOUR_MS + 600_000
        );
        assert_eq!(kept.covered_from_ms, Some((start + 40) * HOUR_MS));
        let Expected::TooFew(few) = Expected::of_history(&kept, None) else {
            panic!("too few")
        };
        assert_eq!(
            (few.measure.n, few.measure.coverage),
            (5, kept.covered_from_ms)
        );
    }

    /// A file the read cannot use is "not read", at once: a lock, a broken
    /// file, a newer gic's file, another account's. No file is nothing
    /// kept. The read changes nothing in the file.
    #[test]
    fn a_file_the_read_cannot_use_is_not_read_at_once() {
        let dir = Dir::new("unread");
        let file = path(&dir.0, &account(1));
        assert_eq!(kept_first_attempts(&file, &account(1), 1, T).unwrap(), None);
        let start = T.div_euclid(HOUR_MS) - 24;
        let mut conn = opened(&dir);
        write(&mut conn, &rows(vec![landing(1, start, 1)], vec![start]), T).unwrap();
        drop(conn);
        // Another account's file.
        assert!(kept_first_attempts(&file, &account(2), 1, T).is_err());
        // A lock that keeps readers out.
        let lock = Connection::open(&file).unwrap();
        lock.execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; UPDATE meta SET value = value;",
        )
        .unwrap();
        let at = std::time::Instant::now();
        assert!(kept_first_attempts(&file, &account(1), 1, T).is_err());
        let took = at.elapsed();
        assert!(took < std::time::Duration::from_millis(100), "{took:?}");
        drop(lock);
        assert!(
            kept_first_attempts(&file, &account(1), 1, T)
                .unwrap()
                .is_some()
        );
        // A newer gic's file: not read, and left byte for byte.
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(&format!("PRAGMA user_version = {};", VERSION + 1))
            .unwrap();
        drop(conn);
        let before = std::fs::read(&file).unwrap();
        assert!(kept_first_attempts(&file, &account(1), 1, T).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), before);
        // A broken file.
        std::fs::write(
            &file,
            b"not a database, not at all, but long enough to be read",
        )
        .unwrap();
        assert!(kept_first_attempts(&file, &account(1), 1, T).is_err());
    }

    /// #973: after an update that adds a step, the usual time reads the
    /// older file at once, before a write migrates it, and changes nothing
    /// in it. A newer file is refused
    /// (`a_file_the_read_cannot_use_is_not_read_at_once`).
    #[test]
    fn a_file_of_an_older_step_is_read_at_once() {
        let dir = Dir::new("older-step");
        let file = path(&dir.0, &account(1));
        let mut conn = opened(&dir);
        let start = T.div_euclid(HOUR_MS) - 40 * 24;
        let landings: Vec<Landing> = (0..20)
            .map(|i| landing(i, start + i as i64, 600_000))
            .collect();
        write(&mut conn, &rows(landings, (start..start + 20).collect()), T).unwrap();
        let read = || kept_first_attempts(&file, &account(1), 1, T).unwrap();
        let current = read().unwrap();
        assert_eq!(current.landings.len(), 20);
        // A file of step 1: what step 2 (#946) adds is gone.
        conn.execute_batch("ALTER TABLE landings DROP COLUMN prerelease; PRAGMA user_version = 1;")
            .unwrap();
        drop(conn);
        let before = std::fs::read(&file).unwrap();
        assert_eq!(read(), Some(current));
        assert_eq!(std::fs::read(&file).unwrap(), before, "not migrated");
    }

    /// The usual time's read walks one repo's rows in its window by
    /// `landings_by_time`, never the whole table.
    #[test]
    fn the_usual_main_ci_read_walks_one_repos_rows() {
        let dir = Dir::new("plan");
        let conn = opened(&dir);
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {KEPT_SQL}"))
            .unwrap()
            .query_map(params![1, 0, T], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            plan,
            [
                "SEARCH landings USING INDEX landings_by_time (repo_db_id=? AND landed_at_ms>? AND landed_at_ms<?)"
            ]
        );
    }

    /// A first attempt with no time.
    fn ran_without(actions: Actions) -> First {
        First::Ran {
            actions,
            took_ms: None,
            ended_at_ms: None,
            queued_ms: None,
        }
    }
}
