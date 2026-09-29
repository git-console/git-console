//! A read-only look at cache files, for `ngt doctor` (NEX-23).
//!
//! A diagnostic must not change what it looks at. This module never creates,
//! migrates, rebuilds or writes a cache: it opens SQLite read-only. Opening
//! with `Cache::open` would rebuild a file whose owner does not match.
//!
//! One side effect remains: SQLite creates empty `-wal` and `-shm` files next
//! to a closed database, because a WAL reader needs them. They hold no data
//! and take the database's mode. `immutable=1` would avoid them, but it also
//! skips changes a running app has not yet folded into the main file, and
//! doctor would show stale data.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::schema::{self, Fit};
use crate::{Error, Result};

/// What one cache file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheInfo {
    pub path: PathBuf,
    /// The database with its WAL and shared-memory files.
    pub bytes: u64,
    pub host: Option<String>,
    pub user_db_id: Option<u64>,
    pub login: Option<String>,
    pub scopes: Option<String>,
    pub schema: SchemaState,
    /// Empty unless `schema` is `Current`.
    pub sections: Vec<SectionSync>,
    /// What SQLite and the cache's own rules say about the file (NEX-92).
    pub integrity: Integrity,
}

/// What SQLite and the cache's own rules say about one file. Names and
/// counts only: no row data, so it can go into a bug report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Integrity {
    /// `quick_check`, or `integrity_check` (slower; also checks UNIQUE,
    /// CHECK and NOT NULL).
    pub check: &'static str,
    /// What SQLite found, at most `PROBLEMS_SHOWN`, in its own words
    /// (tables, indexes, pages). Empty: the file is sound.
    pub problems: Vec<String>,
    /// References to rows that are gone, per table (`foreign_key_check`).
    pub broken_refs: Vec<(String, u64)>,
    /// ngt's own times (fetches, attempts, when it saw a row) that lie
    /// after now plus the clock-step margin, per `table.column`. After the
    /// clock went back this is expected; ngt handles it (NEX-91).
    pub future_times: Vec<(String, u64)>,
}

/// SQLite's findings shown at most.
const PROBLEMS_SHOWN: usize = 10;

/// The columns that hold ngt's own times, never the host's, and never a
/// schedule time that lies ahead on purpose (`next_due_at_ms`).
const OWN_TIMES: &[(&str, &str)] = &[
    ("repos", "fetched_at_ms"),
    ("repos", "ci_retention_checked_ms"),
    ("repo_names", "last_seen_ms"),
    ("pull_requests", "fetched_at_ms"),
    ("pull_requests", "detail_fetched_at_ms"),
    ("pull_requests", "last_opened_ms"),
    ("pull_requests", "waiting_at_ms"),
    ("section_members", "last_seen_ms"),
    ("sync_state", "last_attempt_at_ms"),
    ("sync_state", "last_synced_at_ms"),
    ("sync_state", "last_synced_end_ms"),
    ("pr_detail_state", "fetched_at_ms"),
    ("review_changes", "fetched_at_ms"),
    ("pr_diffs", "fetched_at_ms"),
    ("events", "fetched_at_ms"),
    ("event_sync", "last_attempt_ms"),
    ("event_sync", "last_success_ms"),
    ("world", "last_in_world_ms"),
    ("landed_sync", "last_attempt_ms"),
    ("landed_sync", "last_success_ms"),
    ("workflow_runs", "fetched_at_ms"),
    ("blobs", "fetched_at_ms"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaState {
    Current,
    /// The next start upgrades it in place.
    Older,
    /// Written by an incompatible version; the next start rebuilds it.
    Incompatible,
}

/// The freshness of one saved section, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSync {
    pub section_key: String,
    pub last_synced_at_ms: Option<i64>,
    pub last_attempt_at_ms: Option<i64>,
    pub last_error_code: Option<String>,
    /// PRs the last good fetch could not see (NEX-63).
    pub hidden: Option<crate::provider::Hidden>,
}

/// Every `cache.db` one level below each host directory under `cache_root`,
/// sorted. A missing root means no caches yet.
pub fn find(cache_root: &Path) -> Vec<PathBuf> {
    let Ok(hosts) = std::fs::read_dir(cache_root) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = hosts
        .flatten()
        .filter_map(|host| std::fs::read_dir(host.path()).ok())
        .flat_map(|users| users.flatten())
        .map(|user| user.path().join("cache.db"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found
}

/// Read one cache file without changing it. `full` runs SQLite's
/// `integrity_check` instead of `quick_check`; `now_ms` is for the check
/// of times in the future.
pub fn inspect(path: &Path, full: bool, now_ms: i64) -> Result<CacheInfo> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| Error::cache("open read-only", e))?;
    conn.busy_timeout(std::time::Duration::from_secs(1))
        .map_err(|e| Error::cache("set busy timeout", e))?;

    let schema = match schema::check_fit(&conn)? {
        Fit::Rebuild => SchemaState::Incompatible,
        Fit::Migrate if schema::is_current(&conn)? => SchemaState::Current,
        Fit::Migrate => SchemaState::Older,
    };
    let meta = |key: &str| -> Result<Option<String>> {
        if schema == SchemaState::Incompatible || !has_table(&conn, "meta")? {
            return Ok(None);
        }
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .or_else(schema::none_if_missing)
            .map_err(|e| Error::cache("read owner", e))
    };
    let sections = if schema == SchemaState::Current {
        sections(&conn)?
    } else {
        Vec::new()
    };
    let integrity = integrity(&conn, full, schema == SchemaState::Current, now_ms)?;
    Ok(CacheInfo {
        path: path.to_owned(),
        bytes: ["", "-wal", "-shm"]
            .iter()
            .filter_map(|suffix| {
                let mut name = path.as_os_str().to_owned();
                name.push(suffix);
                std::fs::metadata(PathBuf::from(name)).ok()
            })
            .map(|m| m.len())
            .sum(),
        host: meta("host")?,
        user_db_id: meta("user_db_id")?.and_then(|v| v.parse().ok()),
        login: meta("login")?,
        scopes: meta("scopes")?,
        schema,
        sections,
        integrity,
    })
}

/// SQLite's check, broken references, and ngt's rules the schema cannot
/// hold. `rules`: the file has the current schema, so the rules apply.
fn integrity(conn: &Connection, full: bool, rules: bool, now_ms: i64) -> Result<Integrity> {
    let check = if full {
        "integrity_check"
    } else {
        "quick_check"
    };
    let mut problems = Vec::new();
    let found = conn
        .prepare(&format!("PRAGMA {check}({PROBLEMS_SHOWN})"))
        .and_then(|mut s| {
            s.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        });
    match found {
        Ok(lines) => problems.extend(lines.into_iter().filter(|l| l != "ok")),
        // SQLite stopped at damage it cannot read past: that is the answer.
        Err(e) if crate::error::damaged(&e) => problems.push(e.to_string()),
        Err(e) => return Err(Error::cache("check the cache", e)),
    }
    let mut out = Integrity {
        check,
        problems,
        ..Integrity::default()
    };
    if !rules || !out.problems.is_empty() {
        return Ok(out);
    }
    let mut stmt = conn
        .prepare("SELECT \"table\", count(*) FROM pragma_foreign_key_check GROUP BY 1 ORDER BY 1")
        .map_err(|e| Error::cache("check references", e))?;
    out.broken_refs = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs())))
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("check references", e))?;
    let limit = now_ms.saturating_add(crate::time::CLOCK_STEP_MS);
    for (table, column) in OWN_TIMES {
        if !has_column(conn, table, column)? {
            continue;
        }
        let n: i64 = conn
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE {column} > ?1"),
                [limit],
                |r| r.get(0),
            )
            .map_err(|e| Error::cache("check times", e))?;
        if n > 0 {
            out.future_times
                .push((format!("{table}.{column}"), n.unsigned_abs()));
        }
    }
    Ok(out)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2",
        [table, column],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| Error::cache("inspect schema", e))
}

fn has_table(conn: &Connection, name: &str) -> Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| Error::cache("inspect schema", e))
}

fn sections(conn: &Connection) -> Result<Vec<SectionSync>> {
    let mut stmt = conn
        .prepare(
            "SELECT substr(scope, 9), last_synced_at_ms, last_attempt_at_ms, last_error_code,
                    hidden_count, hidden_why, hidden_hint
             FROM sync_state WHERE scope LIKE 'section:%' ORDER BY scope",
        )
        .map_err(|e| Error::cache("read sync state", e))?;
    stmt.query_map([], |r| {
        Ok(SectionSync {
            section_key: r.get(0)?,
            last_synced_at_ms: r.get(1)?,
            last_attempt_at_ms: r.get(2)?,
            last_error_code: r.get(3)?,
            hidden: match (
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ) {
                (Some(n), Some(why), Some(hint)) => Some(crate::provider::Hidden {
                    count: u64::try_from(n).unwrap_or(0),
                    why,
                    hint,
                }),
                _ => None,
            },
        })
    })
    .and_then(Iterator::collect)
    .map_err(|e| Error::cache("read sync state", e))
}
