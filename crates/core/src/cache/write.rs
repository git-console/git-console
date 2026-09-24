//! Writes. Every public function is one transaction: readers never see half
//! an update, and a failed write changes nothing.
//!
//! Data rules (AGENTS.md, "Correctness and data accuracy"):
//! - A response older than the stored row never overwrites it.
//! - Review and CI details are stored with their fetch time. A record without
//!   details keeps the old details and their old time, so their age stays
//!   visible; it never turns them into "none".
//! - Section members are removed only after a complete fetch.

use ngt_proto::{CiState, Host, PrId, PrState, ReviewDecision};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::{Error, Result};

/// PRs in no section are deleted after this long without a fetch or open.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRecord {
    pub db_id: u64,
    pub node_id: String,
    /// `owner/name`. Mutable; the key is `db_id`.
    pub full_name: String,
    pub is_private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    /// Hex colour without `#`, as GitHub sends it.
    pub color: String,
}

/// What the host said about one PR in one response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRecord {
    pub repo: RepoRecord,
    pub number: u64,
    pub node_id: String,
    pub title: String,
    pub body: String,
    /// `None`: the author's account was deleted.
    pub author_login: Option<String>,
    pub author_is_bot: bool,
    pub state: PrState,
    pub is_draft: bool,
    pub labels: Vec<Label>,
    pub comments_count: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// The host's `updated_at`, verbatim (ADR 0004).
    pub host_updated_at: String,
    /// `None`: this response did not include review and CI details.
    pub details: Option<PrDetails>,
}

/// Review and CI state as fetched. `None` inside means the host reported none
/// (no review required, no checks), not "unknown".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetails {
    pub review_decision: Option<ReviewDecision>,
    pub ci_state: Option<CiState>,
    pub head_sha: Option<String>,
}

/// One fetch of a saved section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionFetch {
    /// Stable key of the section's normalized query.
    pub section_key: String,
    /// When the fetch started. Members not seen since then are stale.
    pub started_ms: i64,
    /// True only if every page loaded and the host said the result is
    /// complete. Only a complete fetch may remove members.
    pub complete: bool,
    pub prs: Vec<PrRecord>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FetchResult {
    pub inserted: usize,
    pub updated: usize,
    /// Rows kept because the stored row was newer than the response.
    pub skipped_older: usize,
    pub members_removed: usize,
}

pub(super) fn record_section_fetch(
    conn: &mut Connection,
    host: &Host,
    fetch: &SectionFetch,
    now_ms: i64,
) -> Result<FetchResult> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let mut result = FetchResult::default();
    for pr in &fetch.prs {
        let outcome = upsert_pr(&tx, host, pr, now_ms)?;
        match outcome.change {
            Change::Inserted => result.inserted += 1,
            Change::Updated => result.updated += 1,
            Change::SkippedOlder => result.skipped_older += 1,
        }
        tx.execute(
            "INSERT INTO section_members (section_key, pr_pk, first_seen_ms, last_seen_ms)
             VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (section_key, pr_pk) DO UPDATE SET last_seen_ms = excluded.last_seen_ms",
            params![fetch.section_key, outcome.pk, now_ms],
        )
        .map_err(|e| Error::cache("record section member", e))?;
    }
    if fetch.complete {
        result.members_removed = tx
            .execute(
                "DELETE FROM section_members WHERE section_key = ?1 AND last_seen_ms < ?2",
                params![fetch.section_key, fetch.started_ms],
            )
            .map_err(|e| Error::cache("remove stale section members", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(result)
}

enum Change {
    Inserted,
    Updated,
    SkippedOlder,
}

struct Outcome {
    pk: i64,
    change: Change,
}

fn upsert_pr(tx: &Connection, host: &Host, pr: &PrRecord, now_ms: i64) -> Result<Outcome> {
    let repo_id = to_i64(pr.repo.db_id, "repo ID")?;
    let number = to_i64(pr.number, "PR number")?;
    let what = || format!("{}/{}#{}", host, pr.repo.full_name, pr.number);

    tx.execute(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           node_id = excluded.node_id, full_name = excluded.full_name,
           is_private = excluded.is_private, fetched_at_ms = excluded.fetched_at_ms",
        params![
            repo_id,
            pr.repo.node_id,
            pr.repo.full_name,
            pr.repo.is_private,
            now_ms
        ],
    )
    .map_err(|e| Error::cache(format!("store repo of {}", what()), e))?;
    tx.execute(
        "INSERT INTO repo_names (full_name, repo_db_id, first_seen_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (full_name, repo_db_id) DO UPDATE SET last_seen_ms = excluded.last_seen_ms",
        params![pr.repo.full_name, repo_id, now_ms],
    )
    .map_err(|e| Error::cache(format!("store repo name of {}", what()), e))?;

    let existing: Option<(i64, i64)> = tx
        .query_row(
            "SELECT pk, updated_at_ms FROM pull_requests WHERE node_id = ?1",
            [&pr.node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache(format!("look up {}", what()), e))?;

    let labels = labels_json(&pr.labels);
    let (review, ci, sha, detail_at) = match &pr.details {
        Some(d) => (
            d.review_decision.map(ReviewDecision::as_str),
            d.ci_state.map(CiState::as_str),
            d.head_sha.as_deref(),
            Some(now_ms),
        ),
        None => (None, None, None, None),
    };

    match existing {
        Some((pk, stored_updated)) if stored_updated > pr.updated_at_ms => Ok(Outcome {
            pk,
            change: Change::SkippedOlder,
        }),
        Some((pk, _)) => {
            tx.execute(
                "UPDATE pull_requests SET
                   repo_db_id = ?2, number = ?3, title = ?4, body = ?5, author_login = ?6,
                   author_is_bot = ?7, state = ?8, is_draft = ?9, labels_json = ?10,
                   comments_count = ?11, created_at_ms = ?12, updated_at_ms = ?13,
                   host_updated_at = ?14, fetched_at_ms = ?15,
                   review_decision      = CASE WHEN ?16 IS NULL THEN review_decision ELSE ?17 END,
                   ci_state             = CASE WHEN ?16 IS NULL THEN ci_state ELSE ?18 END,
                   head_sha             = CASE WHEN ?16 IS NULL THEN head_sha ELSE ?19 END,
                   detail_fetched_at_ms = COALESCE(?16, detail_fetched_at_ms)
                 WHERE pk = ?1",
                params![
                    pk,
                    repo_id,
                    number,
                    pr.title,
                    pr.body,
                    pr.author_login,
                    pr.author_is_bot,
                    pr.state.as_str(),
                    pr.is_draft,
                    labels,
                    to_i64(pr.comments_count, "comment count")?,
                    pr.created_at_ms,
                    pr.updated_at_ms,
                    pr.host_updated_at,
                    now_ms,
                    detail_at,
                    review,
                    ci,
                    sha,
                ],
            )
            .map_err(|e| Error::cache(format!("update {}", what()), e))?;
            Ok(Outcome {
                pk,
                change: Change::Updated,
            })
        }
        None => {
            tx.execute(
                "INSERT INTO pull_requests (
                   repo_db_id, number, node_id, title, body, author_login, author_is_bot,
                   state, is_draft, labels_json, comments_count, created_at_ms, updated_at_ms,
                   host_updated_at, fetched_at_ms, review_decision, ci_state, head_sha,
                   detail_fetched_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                         ?16, ?17, ?18, ?19)",
                params![
                    repo_id,
                    number,
                    pr.node_id,
                    pr.title,
                    pr.body,
                    pr.author_login,
                    pr.author_is_bot,
                    pr.state.as_str(),
                    pr.is_draft,
                    labels,
                    to_i64(pr.comments_count, "comment count")?,
                    pr.created_at_ms,
                    pr.updated_at_ms,
                    pr.host_updated_at,
                    now_ms,
                    review,
                    ci,
                    sha,
                    detail_at,
                ],
            )
            .map_err(|e| Error::cache(format!("insert {}", what()), e))?;
            Ok(Outcome {
                pk: tx.last_insert_rowid(),
                change: Change::Inserted,
            })
        }
    }
}

pub(super) fn mark_opened(conn: &Connection, host: &Host, id: &PrId, now_ms: i64) -> Result<()> {
    if &id.host != host {
        return Ok(());
    }
    conn.execute(
        "UPDATE pull_requests SET last_opened_ms = ?3 WHERE repo_db_id = ?1 AND number = ?2",
        params![
            to_i64(id.repo_db_id, "repo ID")?,
            to_i64(id.number, "PR number")?,
            now_ms
        ],
    )
    .map_err(|e| Error::cache("mark opened", e))?;
    Ok(())
}

pub(super) fn prune(conn: &mut Connection, now_ms: i64) -> Result<usize> {
    let cutoff = now_ms - RETENTION_MS;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin prune", e))?;
    let deleted = tx
        .execute(
            "DELETE FROM pull_requests
             WHERE pk NOT IN (SELECT pr_pk FROM section_members)
               AND max(fetched_at_ms, coalesce(last_opened_ms, 0)) < ?1",
            [cutoff],
        )
        .map_err(|e| Error::cache("prune pull requests", e))?;
    tx.execute(
        "DELETE FROM repos WHERE repo_db_id NOT IN (SELECT repo_db_id FROM pull_requests)",
        [],
    )
    .map_err(|e| Error::cache("prune repos", e))?;
    tx.commit().map_err(|e| Error::cache("commit prune", e))?;
    Ok(deleted)
}

fn labels_json(labels: &[Label]) -> String {
    serde_json::Value::Array(
        labels
            .iter()
            .map(|l| serde_json::json!({ "name": l.name, "color": l.color }))
            .collect(),
    )
    .to_string()
}

/// SQLite integers are signed. Host IDs above `i64::MAX` are rejected loudly
/// instead of wrapping into a wrong key.
pub(super) fn to_i64(value: u64, what: &str) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| Error::Internal(format!("{what} {value} is too large to store")))
}
