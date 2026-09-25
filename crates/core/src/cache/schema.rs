//! Cache schema and migrations (spec: `docs/specs/cache-schema.md`).
//!
//! `PRAGMA user_version` counts applied steps. Steps only append. A cache is
//! rebuildable, so a breaking change bumps `CACHE_VERSION` instead, and the
//! file is deleted and created again (ADR 0010).

use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

/// Bump for a change that old rows cannot survive. Opening a cache with a
/// different version deletes it.
pub const CACHE_VERSION: &str = "1";

pub const STEPS: &[&str] = &[
    r#"
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE repos (
  repo_db_id    INTEGER PRIMARY KEY CHECK (repo_db_id > 0),
  node_id       TEXT NOT NULL UNIQUE CHECK (node_id <> ''),
  full_name     TEXT NOT NULL CHECK (full_name LIKE '%_/_%'),
  is_private    INTEGER NOT NULL CHECK (is_private IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE repo_names (
  full_name     TEXT NOT NULL COLLATE NOCASE,
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL,
  PRIMARY KEY (full_name, repo_db_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX repo_names_repo ON repo_names (repo_db_id);

CREATE TABLE pull_requests (
  pk                   INTEGER PRIMARY KEY,
  repo_db_id           INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number               INTEGER NOT NULL CHECK (number > 0),
  node_id              TEXT NOT NULL UNIQUE CHECK (node_id <> ''),
  title                TEXT NOT NULL,
  body                 TEXT NOT NULL DEFAULT '',
  author_login         TEXT,
  author_is_bot        INTEGER NOT NULL DEFAULT 0 CHECK (author_is_bot IN (0, 1)),
  state                TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
  is_draft             INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
  labels_json          TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(labels_json) AND json_type(labels_json) = 'array'),
  review_decision      TEXT CHECK (review_decision IN ('approved', 'changes_requested', 'review_required')),
  ci_state             TEXT CHECK (ci_state IN ('success', 'failure', 'pending', 'error', 'expected')),
  head_sha             TEXT,
  comments_count       INTEGER NOT NULL DEFAULT 0 CHECK (comments_count >= 0),
  created_at_ms        INTEGER NOT NULL,
  updated_at_ms        INTEGER NOT NULL,
  host_updated_at      TEXT NOT NULL,
  fetched_at_ms        INTEGER NOT NULL,
  detail_fetched_at_ms INTEGER,
  last_opened_ms       INTEGER,
  UNIQUE (repo_db_id, number),
  -- Review and CI values exist only together with the time they were fetched.
  CHECK (detail_fetched_at_ms IS NOT NULL
         OR (review_decision IS NULL AND ci_state IS NULL AND head_sha IS NULL))
) STRICT;
CREATE INDEX pr_updated ON pull_requests (updated_at_ms);

CREATE TABLE section_members (
  section_key   TEXT NOT NULL CHECK (section_key <> ''),
  pr_pk         INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL CHECK (last_seen_ms >= first_seen_ms),
  PRIMARY KEY (section_key, pr_pk)
) STRICT, WITHOUT ROWID;
CREATE INDEX section_members_pr ON section_members (pr_pk);

CREATE TABLE sync_state (
  scope              TEXT PRIMARY KEY,
  etag               TEXT,
  host_watermark     TEXT,
  cursor             TEXT,
  last_synced_at_ms  INTEGER,
  next_due_at_ms     INTEGER,
  next_allowed_at_ms INTEGER,
  lease_owner        TEXT,
  lease_until_ms     INTEGER,
  last_error         TEXT
) STRICT, WITHOUT ROWID;

CREATE VIRTUAL TABLE pr_fts USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = "unicode61 remove_diacritics 2 tokenchars '-_'",
  prefix = '2 3'
);
CREATE TRIGGER pr_ai AFTER INSERT ON pull_requests BEGIN
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
CREATE TRIGGER pr_ad AFTER DELETE ON pull_requests BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
END;
CREATE TRIGGER pr_au AFTER UPDATE OF title, body ON pull_requests
  WHEN old.title IS NOT new.title OR old.body IS NOT new.body BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
"#,
    // Step 2 (NEX-25): per-section freshness. `last_synced_at_ms` is the start
    // of the last successful fetch; `last_attempt_at_ms` the start of the
    // last attempt, successful or not.
    r#"
ALTER TABLE sync_state ADD COLUMN last_attempt_at_ms INTEGER;
ALTER TABLE sync_state ADD COLUMN last_complete INTEGER CHECK (last_complete IN (0, 1));
ALTER TABLE sync_state ADD COLUMN last_total INTEGER CHECK (last_total >= 0);
ALTER TABLE sync_state ADD COLUMN last_error_code TEXT;
"#,
];

/// Outcome of looking at an existing file's version.
#[derive(Debug, PartialEq, Eq)]
pub enum Fit {
    /// Empty or older: migrate forward.
    Migrate,
    /// Written by an incompatible version: delete and start again.
    Rebuild,
}

pub fn check_fit(conn: &Connection) -> Result<Fit> {
    let applied = user_version(conn)?;
    if applied == 0 {
        return Ok(Fit::Migrate);
    }
    if applied > STEPS.len() {
        return Ok(Fit::Rebuild);
    }
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'cache_version'",
            [],
            |r| r.get(0),
        )
        .or_else(none_if_missing)
        .map_err(|e| Error::cache("read cache version", e))?;
    Ok(if version.as_deref() == Some(CACHE_VERSION) {
        Fit::Migrate
    } else {
        Fit::Rebuild
    })
}

/// True when every step is applied and the file carries this version.
pub fn is_current(conn: &Connection) -> Result<bool> {
    Ok(user_version(conn)? == STEPS.len() && check_fit(conn)? == Fit::Migrate)
}

/// Apply pending steps in one transaction, then check foreign keys.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let applied = user_version(conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin migration", e))?;
    for (i, step) in STEPS.iter().enumerate().skip(applied) {
        tx.execute_batch(step)
            .map_err(|e| Error::cache(format!("migration step {}", i + 1), e))?;
    }
    tx.pragma_update(None, "user_version", STEPS.len() as i64)
        .map_err(|e| Error::cache("set schema version", e))?;
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('cache_version', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [CACHE_VERSION],
    )
    .map_err(|e| Error::cache("write cache version", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit migration", e))?;

    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .map_err(|e| Error::cache("foreign key check", e))?;
    if broken > 0 {
        return Err(Error::Internal(format!(
            "cache has {broken} rows with broken references after migration"
        )));
    }
    Ok(())
}

fn user_version(conn: &Connection) -> Result<usize> {
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| Error::cache("read schema version", e))?;
    usize::try_from(v).map_err(|_| Error::Internal(format!("negative schema version {v}")))
}

pub(crate) fn none_if_missing<T>(e: rusqlite::Error) -> rusqlite::Result<Option<T>> {
    match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other),
    }
}
