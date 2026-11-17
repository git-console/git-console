//! Issues in the cache (NEX-421, ADR 0034): writes and reads of the
//! tables of schema step 74. Rule 74 of `docs/specs/cache-schema.md`.

use ngt_proto::{AuthorKind, CiState, Host, IssueId, IssueState, PrState, ReviewDecision};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::FetchResult;
use super::read::SyncStatus;
use super::write::{
    Label, RepoRecord, clock_stepped, execute_cached, labels_json, older, record_scope_failure,
    to_i64, upsert_repo,
};
use crate::issues::{
    Actor, Closer, Dependencies, FixPr, Fixes, IssueComment, IssueDetailRecord, IssueLink,
    IssueLinkRepo, IssueRecord, StateReason, SubIssues, TabFetch, Timeline,
};
use crate::{Error, Result};

pub(super) fn tab_scope(tab_key: &str) -> String {
    format!("issues:{tab_key}")
}

/// What an upsert did to one issue row.
enum Change {
    Inserted,
    Updated,
    SkippedOlder,
}

fn kind_text(kind: AuthorKind) -> Option<&'static str> {
    match kind {
        AuthorKind::Unknown => None,
        k => Some(k.as_str()),
    }
}

fn kind_of(text: Option<String>) -> AuthorKind {
    text.as_deref()
        .and_then(AuthorKind::parse)
        .unwrap_or(AuthorKind::Unknown)
}

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("plain data serializes")
}

fn opt_i64(value: Option<u64>, what: &str) -> Result<Option<i64>> {
    value.map(|v| to_i64(v, what)).transpose()
}

/// The issue row's own columns past its key, in the order of `ROW_SQL`'s
/// values from `?3`. Not `moved_to`: a row write never clears it. A late
/// read of the old ref (the search index lags) would make two live rows
/// for one node ID, and the whole read would roll back. Only a transfer
/// sets it, on evidence (ADR 0034).
const ROW_COLUMNS: [&str; 30] = [
    "node_id",
    "title",
    "state",
    "state_reason",
    "state_reason_known",
    "type_known",
    "type_name",
    "author_login",
    "author_kind",
    "author_association",
    "labels_json",
    "labels_total",
    "assignees_json",
    "assignees_total",
    "comments_total",
    "thumbs_up",
    "sub_total",
    "sub_completed",
    "blocked_by_open",
    "blocked_by_total",
    "blocking_open",
    "blocking_total",
    "parent_json",
    "duplicate_of_json",
    "closer_json",
    "created_at_ms",
    "updated_at_ms",
    "host_updated_at",
    "closed_at_ms",
    "fetched_at_ms",
];

/// Store one issue's row, body and closing PRs (rule 74). The key is
/// `(repo, number)`; the node ID is data. An older `updatedAt` never
/// overwrites newer fields; on a tie the later-started read wins (rule
/// 3). The closing PRs change without moving `updatedAt` (CI, a merge):
/// they are ordered by the read's start alone. A live row of another
/// repo and number with the same node ID is the issue before a transfer:
/// it gets `moved_to` and keeps its last data (ADR 0034).
fn upsert_issue(
    tx: &Connection,
    host: &Host,
    issue: &IssueRecord,
    started: i64,
) -> Result<(i64, Change)> {
    upsert_repo(tx, &issue.repo, started)?;
    let repo_id = to_i64(issue.repo.db_id, "repo ID")?;
    let number = to_i64(issue.number, "issue number")?;
    // No repo name in the error: the log prints cache errors whole.
    let what = || format!("issue #{} of repo {}", issue.number, issue.repo.db_id);
    let id = issue.id(host).to_string();

    // The same issue stored live elsewhere: it moved here, unless the
    // stored row is newer news.
    execute_cached(
        tx,
        "UPDATE issues SET moved_to = ?3
         WHERE node_id = ?1 AND moved_to IS NULL
           AND NOT (repo_db_id = ?4 AND number = ?5)
           AND updated_at_ms <= ?2",
        params![issue.node_id, issue.updated_at_ms, id, repo_id, number],
    )
    .map_err(|e| Error::cache(format!("mark the old row of {}", what()), e))?;

    let existing: Option<(i64, i64, i64, Option<i64>)> = tx
        .prepare_cached(
            "SELECT pk, updated_at_ms, fetched_at_ms, fixes_at_ms
             FROM issues WHERE repo_db_id = ?1 AND number = ?2",
        )
        .and_then(|mut s| {
            s.query_row(params![repo_id, number], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
        })
        .optional()
        .map_err(|e| Error::cache(format!("look up {}", what()), e))?;

    let newer_row = match existing {
        None => true,
        Some((_, stored_updated, stored_fetched, _)) => {
            clock_stepped(started, stored_fetched)
                || issue.updated_at_ms > stored_updated
                || (issue.updated_at_ms == stored_updated && !older(started, stored_fetched))
        }
    };
    let pk = if newer_row {
        let values = row_values(issue, started)?;
        let pk: i64 = tx
            .prepare_cached(&row_sql())
            .and_then(|mut s| {
                s.query_row(
                    rusqlite::params_from_iter(
                        [repo_id.into(), number.into()].into_iter().chain(values),
                    ),
                    |r| r.get(0),
                )
            })
            .optional()
            .map_err(|e| Error::cache(format!("store {}", what()), e))?
            .or(existing.map(|(pk, ..)| pk))
            .ok_or_else(|| Error::Internal(format!("no row for {}", what())))?;
        if let Some(body) = &issue.body {
            record_body(tx, pk, body)
                .map_err(|e| Error::cache(format!("store the body of {}", what()), e))?;
        }
        pk
    } else {
        existing
            .map(|(pk, ..)| pk)
            .expect("an older read has a row")
    };

    if let Some(fixes) = &issue.fixes {
        let stored_fixes = existing.and_then(|(_, _, _, at)| at);
        if stored_fixes.is_none_or(|at| !older(started, at)) {
            record_fixes(tx, pk, fixes, started)
                .map_err(|e| Error::cache(format!("store the closing PRs of {}", what()), e))?;
        }
    }
    let change = match (existing, newer_row) {
        (None, _) => Change::Inserted,
        (Some(_), true) => Change::Updated,
        (Some(_), false) => Change::SkippedOlder,
    };
    Ok((pk, change))
}

/// The upsert of a row: insert, or update when a value differs, so an
/// unchanged row is not written again (rule 4). Returns the row's key
/// when it wrote.
fn row_sql() -> String {
    let cols = ROW_COLUMNS.join(", ");
    let values = (1..=ROW_COLUMNS.len() + 2)
        .map(|n| format!("?{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let set = ROW_COLUMNS
        .iter()
        .map(|c| format!("{c} = excluded.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let old = ROW_COLUMNS
        .iter()
        .map(|c| format!("issues.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let new = ROW_COLUMNS
        .iter()
        .map(|c| format!("excluded.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "INSERT INTO issues (repo_db_id, number, {cols}) VALUES ({values})
         ON CONFLICT (repo_db_id, number) DO UPDATE SET {set}
         WHERE ({old}) IS NOT ({new})
         RETURNING pk"
    )
}

fn row_values(issue: &IssueRecord, started: i64) -> Result<Vec<rusqlite::types::Value>> {
    use rusqlite::types::Value;
    let text = |s: Option<&str>| s.map_or(Value::Null, |s| Value::Text(s.to_owned()));
    let int = |n: Option<i64>| n.map_or(Value::Null, Value::Integer);
    let link = |l: &Option<Option<IssueLink>>| match l {
        None => Value::Null,
        Some(l) => Value::Text(json(l)),
    };
    let assignees: Vec<serde_json::Value> = issue
        .assignees
        .iter()
        .map(|a| serde_json::json!({ "login": a.login, "kind": kind_text(a.kind) }))
        .collect();
    // An open issue has no closer (a CHECK): its last close event is
    // from before a reopen.
    let closer = issue
        .closer
        .as_ref()
        .filter(|_| issue.state == IssueState::Closed);
    let (sub_total, sub_completed) = match issue.sub_issues {
        Some(s) => (Some(s.total), Some(s.completed)),
        None => (None, None),
    };
    let d = issue.dependencies;
    Ok(vec![
        Value::Text(issue.node_id.clone()),
        Value::Text(issue.title.clone()),
        Value::Text(issue.state.as_str().into()),
        text(
            issue
                .state_reason
                .filter(|_| issue.state_reason_known)
                .map(StateReason::as_str),
        ),
        Value::Integer(i64::from(issue.state_reason_known)),
        Value::Integer(i64::from(issue.issue_type.is_some())),
        text(issue.issue_type.as_ref().and_then(|t| t.as_deref())),
        text(issue.author_login.as_deref()),
        text(kind_text(issue.author_kind).filter(|_| issue.author_login.is_some())),
        Value::Text(issue.author_association.clone()),
        Value::Text(labels_json(&issue.labels)),
        Value::Integer(to_i64(issue.labels_total, "label count")?),
        Value::Text(serde_json::Value::Array(assignees).to_string()),
        Value::Integer(to_i64(issue.assignees_total, "assignee count")?),
        int(opt_i64(issue.comments_total, "comment count")?),
        int(opt_i64(issue.thumbs_up, "+1 count")?),
        int(opt_i64(sub_total, "sub-issue count")?),
        int(opt_i64(sub_completed, "sub-issue count")?),
        int(opt_i64(d.map(|d| d.blocked_by_open), "dependency count")?),
        int(opt_i64(d.map(|d| d.blocked_by_total), "dependency count")?),
        int(opt_i64(d.map(|d| d.blocking_open), "dependency count")?),
        int(opt_i64(d.map(|d| d.blocking_total), "dependency count")?),
        link(&issue.parent),
        link(&issue.duplicate_of),
        closer.map_or(Value::Null, |c| Value::Text(json(c))),
        Value::Integer(issue.created_at_ms),
        Value::Integer(issue.updated_at_ms),
        Value::Text(issue.host_updated_at.clone()),
        int(issue
            .closed_at_ms
            .filter(|_| issue.state == IssueState::Closed)),
        Value::Integer(started),
    ])
}

fn record_body(tx: &Connection, pk: i64, body: &str) -> rusqlite::Result<usize> {
    if body.is_empty() {
        execute_cached(tx, "DELETE FROM issue_bodies WHERE issue_pk = ?1", [pk])
    } else {
        execute_cached(
            tx,
            "INSERT INTO issue_bodies (issue_pk, body) VALUES (?1, ?2)
             ON CONFLICT (issue_pk) DO UPDATE SET body = excluded.body
             WHERE body IS NOT excluded.body",
            params![pk, body],
        )
    }
}

/// Replace an issue's closing PRs with one read's, as a whole.
fn record_fixes(tx: &Connection, pk: i64, fixes: &Fixes, started: i64) -> rusqlite::Result<()> {
    let total = i64::try_from(fixes.total).unwrap_or(i64::MAX);
    execute_cached(
        tx,
        "UPDATE issues SET fixes_total = ?2, fixes_at_ms = ?3 WHERE pk = ?1",
        params![pk, total, started],
    )?;
    execute_cached(tx, "DELETE FROM issue_fixes WHERE issue_pk = ?1", [pk])?;
    for (i, f) in fixes.prs.iter().enumerate() {
        execute_cached(
            tx,
            "INSERT INTO issue_fixes (issue_pk, position, pr_node_id, pr_repo_db_id,
               pr_full_name, pr_number, state, is_draft, created_at_ms, merged_at_ms,
               merge_oid, review_decision, review_known, ci_state, ci_known,
               author_login, author_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                pk,
                i as i64,
                f.node_id,
                i64::try_from(f.repo.db_id).unwrap_or(i64::MAX),
                f.repo.full_name,
                i64::try_from(f.number).unwrap_or(i64::MAX),
                f.state.as_str(),
                f.is_draft,
                f.created_at_ms,
                f.merged_at_ms,
                f.merge_oid,
                f.review_decision.map(ReviewDecision::as_str),
                f.review_known,
                f.ci_state.map(CiState::as_str),
                f.ci_known,
                f.author_login,
                kind_text(f.author_kind).filter(|_| f.author_login.is_some()),
            ],
        )?;
    }
    Ok(())
}

fn add_member(tx: &Connection, tab_key: &str, pk: i64, started: i64) -> Result<()> {
    execute_cached(
        tx,
        "INSERT INTO issue_members (tab_key, issue_pk, first_seen_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (tab_key, issue_pk) DO UPDATE SET
           last_seen_ms = max(last_seen_ms, excluded.last_seen_ms)
         WHERE excluded.last_seen_ms > last_seen_ms",
        params![tab_key, pk, started],
    )
    .map_err(|e| Error::cache("record issue tab member", e))?;
    Ok(())
}

/// Store one whole read of an issue tab in one transaction (rules 1, 6 and
/// 74): its issues, its members, and the tab's sync. Only a complete read
/// drops members, by set difference. A read that started before the tab's
/// last stored read changes no membership and no freshness.
pub(super) fn record_tab(
    conn: &mut Connection,
    host: &Host,
    fetch: &TabFetch,
) -> Result<FetchResult> {
    let started = fetch.started_ms;
    let scope = tab_scope(&fetch.tab_key);
    let search = &fetch.search;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let (last_synced, last_attempt): (Option<i64>, Option<i64>) = tx
        .query_row(
            "SELECT last_synced_at_ms, last_attempt_at_ms FROM sync_state WHERE scope = ?1",
            [&scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read issue tab state", e))?
        .unwrap_or_default();
    let stepped = last_synced.is_some_and(|last| clock_stepped(started, last));
    let newest_attempt = last_attempt.is_none_or(|last| !older(started, last));
    let outdated = last_synced.is_some_and(|last| older(started, last));
    let mut result = FetchResult {
        outdated,
        ..FetchResult::default()
    };
    let mut seen = Vec::with_capacity(search.issues.len());
    for issue in &search.issues {
        let (pk, change) = upsert_issue(&tx, host, issue, started)?;
        match change {
            Change::Inserted => result.inserted += 1,
            Change::Updated => result.updated += 1,
            Change::SkippedOlder => result.skipped_older += 1,
        }
        seen.push(pk);
    }
    if !outdated {
        for pk in &seen {
            add_member(&tx, &fetch.tab_key, *pk, started)?;
        }
        if search.complete {
            let seen_json = serde_json::to_string(&seen).expect("integers serialize");
            result.members_removed = tx
                .execute(
                    "DELETE FROM issue_members
                     WHERE tab_key = ?1
                       AND issue_pk NOT IN (SELECT value FROM json_each(?2))",
                    params![fetch.tab_key, seen_json],
                )
                .map_err(|e| Error::cache("remove issue tab members", e))?;
        }
        tx.execute(
            "INSERT INTO sync_state (scope, last_synced_at_ms, last_attempt_at_ms,
                                     last_complete, last_total, last_error, last_error_code,
                                     hidden_count, hidden_why, hidden_hint, last_synced_end_ms,
                                     last_read_all)
             VALUES (?1, ?2, ?2, ?3, ?4, NULL, NULL, ?5, ?6, ?7, ?9, ?11)
             ON CONFLICT (scope) DO UPDATE SET
               last_synced_at_ms = excluded.last_synced_at_ms,
               last_synced_end_ms = excluded.last_synced_end_ms,
               hidden_count = excluded.hidden_count,
               hidden_why = excluded.hidden_why,
               hidden_hint = excluded.hidden_hint,
               last_attempt_at_ms = CASE WHEN ?8 OR ?10 THEN excluded.last_attempt_at_ms
                                         ELSE max(coalesce(last_attempt_at_ms, 0),
                                                  excluded.last_attempt_at_ms) END,
               last_complete = excluded.last_complete,
               last_read_all = excluded.last_read_all,
               last_total = excluded.last_total,
               last_error = CASE WHEN ?10 THEN NULL ELSE last_error END,
               last_error_code = CASE WHEN ?10 THEN NULL ELSE last_error_code END,
               next_allowed_at_ms = CASE WHEN ?10 THEN NULL ELSE next_allowed_at_ms END",
            params![
                scope,
                started,
                search.complete,
                to_i64(search.total, "total")?,
                search
                    .hidden
                    .as_ref()
                    .map(|h| to_i64(h.count, "hidden count"))
                    .transpose()?,
                search.hidden.as_ref().map(|h| h.why.as_str()),
                search.hidden.as_ref().map(|h| h.hint.as_str()),
                stepped,
                fetch.finished_ms.max(started),
                newest_attempt,
                search.read_all || search.complete,
            ],
        )
        .map_err(|e| Error::cache("record issue tab state", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(result)
}

/// A failed read of an issue tab: keeps every row and the last good
/// read's time; stores the error and the next allowed try.
pub(super) fn record_tab_failure(
    conn: &Connection,
    tab_key: &str,
    started_ms: i64,
    code: &str,
    message: &str,
    next_allowed_ms: Option<i64>,
) -> Result<()> {
    record_scope_failure(
        conn,
        &tab_scope(tab_key),
        started_ms,
        code,
        message,
        next_allowed_ms,
    )
}

/// Hold an issue tab, every other tab and every section until `until_ms`
/// or later: a rate limit binds the whole account (NEX-52).
pub(super) fn hold_tab(conn: &Connection, tab_key: &str, until_ms: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (scope, next_allowed_at_ms) VALUES (?1, ?2)
         ON CONFLICT (scope) DO NOTHING",
        params![tab_scope(tab_key), until_ms],
    )
    .map_err(|e| Error::cache("hold the issue tab", e))?;
    conn.execute(
        "UPDATE sync_state SET next_allowed_at_ms = max(coalesce(next_allowed_at_ms, 0), ?1)
         WHERE scope LIKE 'section:%' OR scope LIKE 'issues:%'",
        [until_ms],
    )
    .map_err(|e| Error::cache("hold the sections", e))?;
    Ok(())
}

/// Store one issue's detail read (rule 74): its row and closing PRs as a
/// list read stores them, and its body, comments and timeline as one
/// snapshot that replaces the stored one, unless that is from a later
/// read. `asked`: the issue the read asked for (by its stored node ID, or
/// by number). When the host answered with another issue, the stored row
/// of the one asked for is marked moved only on evidence: the answer
/// names a transfer from the asked issue's repo. Else the answer is its
/// own row and the asked row stays as it is: a renamed or reused repo
/// name gives another issue, and ngt never merges by guess (ADR 0034).
pub(super) fn record_detail(
    conn: &mut Connection,
    host: &Host,
    started: i64,
    detail: &IssueDetailRecord,
    asked: Option<&IssueId>,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let id = detail.issue.id(host);
    if let Some(asked) =
        asked.filter(|a| **a != id && detail.transferred_from.contains(&a.repo_db_id))
    {
        tx.execute(
            "UPDATE issues SET moved_to = ?3
             WHERE repo_db_id = ?1 AND number = ?2 AND moved_to IS NULL",
            params![
                to_i64(asked.repo_db_id, "repo ID")?,
                to_i64(asked.number, "issue number")?,
                id.to_string()
            ],
        )
        .map_err(|e| Error::cache("mark the moved issue", e))?;
    }
    let (pk, _) = upsert_issue(&tx, host, &detail.issue, started)?;
    let stored: Option<i64> = tx
        .query_row(
            "SELECT fetched_at_ms FROM issue_details WHERE issue_pk = ?1",
            [pk],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the issue's detail state", e))?;
    if stored.is_none_or(|at| !older(started, at)) {
        tx.execute(
            "INSERT INTO issue_details (issue_pk, fetched_at_ms, comments_total, older, timeline_json)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (issue_pk) DO UPDATE SET
               fetched_at_ms = excluded.fetched_at_ms, comments_total = excluded.comments_total,
               older = excluded.older, timeline_json = excluded.timeline_json",
            params![
                pk,
                started,
                to_i64(detail.comments_total, "comment count")?,
                detail.older,
                json(&detail.timeline),
            ],
        )
        .map_err(|e| Error::cache("store the issue's detail", e))?;
        let listed = serde_json::to_string(
            &detail
                .comments
                .iter()
                .map(|c| c.node_id.as_str())
                .collect::<Vec<_>>(),
        )
        .expect("strings serialize");
        tx.execute(
            "DELETE FROM issue_comments
             WHERE issue_pk = ?1 AND node_id NOT IN (SELECT value FROM json_each(?2))",
            params![pk, listed],
        )
        .map_err(|e| Error::cache("drop the issue's old comments", e))?;
        for c in &detail.comments {
            execute_cached(
                &tx,
                "INSERT INTO issue_comments (issue_pk, node_id, author_login, author_kind,
                   author_association, body, created_at_ms, updated_at_ms, is_minimized,
                   minimized_reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (issue_pk, node_id) DO UPDATE SET
                   author_login = excluded.author_login, author_kind = excluded.author_kind,
                   author_association = excluded.author_association, body = excluded.body,
                   created_at_ms = excluded.created_at_ms, updated_at_ms = excluded.updated_at_ms,
                   is_minimized = excluded.is_minimized,
                   minimized_reason = excluded.minimized_reason
                 WHERE (author_login, author_kind, author_association, body, created_at_ms,
                        updated_at_ms, is_minimized, minimized_reason)
                   IS NOT (excluded.author_login, excluded.author_kind,
                           excluded.author_association, excluded.body, excluded.created_at_ms,
                           excluded.updated_at_ms, excluded.is_minimized,
                           excluded.minimized_reason)",
                params![
                    pk,
                    c.node_id,
                    c.author_login,
                    kind_text(c.author_kind).filter(|_| c.author_login.is_some()),
                    c.author_association,
                    c.body,
                    c.created_at_ms,
                    c.updated_at_ms,
                    c.is_minimized,
                    c.minimized_reason.as_ref().filter(|_| c.is_minimized),
                ],
            )
            .map_err(|e| Error::cache("store an issue comment", e))?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))
}

/// One stored issue, with what the cache knows about its reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIssue {
    pub id: IssueId,
    /// The issue as stored: what the reads gave, parts not read as `None`.
    pub record: IssueRecord,
    /// Start of the read that stored the row's facts.
    pub fetched_at_ms: i64,
    /// Start of the read of the closing PRs; `None`: not read.
    pub fixes_at_ms: Option<i64>,
    /// The issue now lives elsewhere (ADR 0034).
    pub moved_to: Option<IssueId>,
}

/// An issue tab as stored: its sync and its issues, newest update first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueTabView {
    pub sync: Option<SyncStatus>,
    pub issues: Vec<StoredIssue>,
}

/// One issue's last detail read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIssueDetail {
    pub fetched_at_ms: i64,
    pub comments: Vec<IssueComment>,
    pub comments_total: u64,
    pub older: bool,
    pub timeline: Timeline,
}

const SELECT_ISSUE: &str = "SELECT i.pk, i.repo_db_id, r.node_id, r.full_name, r.is_private,
    i.number, i.node_id, i.title, b.body, i.state, i.state_reason, i.state_reason_known,
    i.type_known, i.type_name,
    i.author_login, i.author_kind, i.author_association, i.labels_json, i.labels_total,
    i.assignees_json,
    i.assignees_total, i.comments_total, i.thumbs_up, i.sub_total, i.sub_completed,
    i.blocked_by_open, i.blocked_by_total, i.blocking_open, i.blocking_total, i.parent_json,
    i.duplicate_of_json, i.closer_json, i.created_at_ms, i.updated_at_ms, i.host_updated_at,
    i.closed_at_ms, i.fetched_at_ms, i.fixes_total, i.fixes_at_ms, i.moved_to
  FROM issues i JOIN repos r ON r.repo_db_id = i.repo_db_id
  LEFT JOIN issue_bodies b ON b.issue_pk = i.pk";

fn corrupt(what: &str) -> Error {
    Error::Internal(format!("the cache holds an unreadable {what}"))
}

fn u64_of(v: i64, what: &str) -> Result<u64> {
    u64::try_from(v).map_err(|_| corrupt(what))
}

fn opt_u64(v: Option<i64>, what: &str) -> Result<Option<u64>> {
    v.map(|v| u64_of(v, what)).transpose()
}

fn parse_json<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| corrupt(what))
}

/// Read issue rows with `SELECT_ISSUE` and `tail` (a WHERE and ORDER).
fn read_issues(
    conn: &Connection,
    host: &Host,
    tail: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<StoredIssue>> {
    type Raw = Vec<rusqlite::types::Value>;
    let mut stmt = conn
        .prepare_cached(&format!("{SELECT_ISSUE} {tail}"))
        .map_err(|e| Error::cache("read issues", e))?;
    let raws: Vec<Raw> = stmt
        .query_map(values, |r| {
            (0..40)
                .map(|i| r.get::<_, rusqlite::types::Value>(i))
                .collect()
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read issues", e))?;
    let mut pks = Vec::with_capacity(raws.len());
    let mut out = Vec::with_capacity(raws.len());
    for raw in raws {
        let (pk, issue) = issue_of(host, raw)?;
        pks.push(pk);
        out.push(issue);
    }
    // The closing PRs of every issue read, in one query.
    let read: Vec<i64> = pks
        .iter()
        .zip(&out)
        .filter(|(_, i)| i.record.fixes.is_some())
        .map(|(pk, _)| *pk)
        .collect();
    let mut prs = read_fixes(conn, &read)?;
    for (pk, issue) in pks.into_iter().zip(&mut out) {
        if let Some(fixes) = issue.record.fixes.as_mut() {
            fixes.prs = prs.remove(&pk).unwrap_or_default();
        }
    }
    Ok(out)
}

fn issue_of(host: &Host, raw: Vec<rusqlite::types::Value>) -> Result<(i64, StoredIssue)> {
    use rusqlite::types::Value;
    let mut v = raw.into_iter();
    let mut next = || v.next().unwrap_or(Value::Null);
    let int = |x: Value| match x {
        Value::Integer(n) => Some(n),
        _ => None,
    };
    let text = |x: Value| match x {
        Value::Text(t) => Some(t),
        _ => None,
    };
    let pk = int(next()).ok_or_else(|| corrupt("issue key"))?;
    let repo_db_id = u64_of(int(next()).unwrap_or(-1), "repo ID")?;
    let repo_node = text(next()).ok_or_else(|| corrupt("repo"))?;
    let full_name = text(next()).ok_or_else(|| corrupt("repo"))?;
    let is_private = int(next()) == Some(1);
    let number = u64_of(int(next()).unwrap_or(-1), "issue number")?;
    let node_id = text(next()).ok_or_else(|| corrupt("issue node ID"))?;
    let title = text(next()).ok_or_else(|| corrupt("issue title"))?;
    let body = text(next()).unwrap_or_default();
    let state = text(next())
        .as_deref()
        .and_then(IssueState::parse)
        .ok_or_else(|| corrupt("issue state"))?;
    let state_reason = text(next())
        .map(|t| StateReason::parse(&t).ok_or_else(|| corrupt("state reason")))
        .transpose()?;
    let state_reason_known = int(next()) == Some(1);
    let type_known = int(next()) == Some(1);
    let type_name = text(next());
    let author_login = text(next());
    let author_kind = kind_of(text(next()));
    let author_association = text(next()).ok_or_else(|| corrupt("association"))?;
    let labels: Vec<Label> = parse_json(&text(next()).unwrap_or_default(), "label list")?;
    let labels_total = u64_of(int(next()).unwrap_or(-1), "label count")?;
    let assignees: Vec<StoredActor> =
        parse_json(&text(next()).unwrap_or_default(), "assignee list")?;
    let assignees_total = u64_of(int(next()).unwrap_or(-1), "assignee count")?;
    let comments_total = opt_u64(int(next()), "comment count")?;
    let thumbs_up = opt_u64(int(next()), "+1 count")?;
    let sub = (
        opt_u64(int(next()), "sub-issues")?,
        opt_u64(int(next()), "sub-issues")?,
    );
    let deps = [
        opt_u64(int(next()), "dependencies")?,
        opt_u64(int(next()), "dependencies")?,
        opt_u64(int(next()), "dependencies")?,
        opt_u64(int(next()), "dependencies")?,
    ];
    let parent = text(next()).map(|t| parse_json(&t, "parent")).transpose()?;
    let duplicate_of = text(next())
        .map(|t| parse_json(&t, "duplicate"))
        .transpose()?;
    let closer: Option<Closer> = text(next()).map(|t| parse_json(&t, "closer")).transpose()?;
    let created_at_ms = int(next()).ok_or_else(|| corrupt("issue time"))?;
    let updated_at_ms = int(next()).ok_or_else(|| corrupt("issue time"))?;
    let host_updated_at = text(next()).ok_or_else(|| corrupt("issue time"))?;
    let closed_at_ms = int(next());
    let fetched_at_ms = int(next()).ok_or_else(|| corrupt("issue read time"))?;
    let fixes_total = opt_u64(int(next()), "fix count")?;
    let fixes_at_ms = int(next());
    let moved_to = text(next())
        .map(|t| t.parse::<IssueId>().map_err(|_| corrupt("moved issue ID")))
        .transpose()?;
    let record = IssueRecord {
        repo: RepoRecord {
            db_id: repo_db_id,
            node_id: repo_node,
            full_name,
            is_private,
        },
        number,
        node_id,
        title,
        body: Some(body),
        state,
        state_reason,
        state_reason_known,
        issue_type: type_known.then_some(type_name),
        author_login,
        author_kind,
        author_association,
        labels,
        labels_total,
        assignees: assignees.into_iter().map(StoredActor::into_actor).collect(),
        assignees_total,
        comments_total,
        thumbs_up,
        sub_issues: match sub {
            (Some(total), Some(completed)) => Some(SubIssues { total, completed }),
            _ => None,
        },
        dependencies: match deps {
            [Some(a), Some(b), Some(c), Some(d)] => Some(Dependencies {
                blocked_by_open: a,
                blocked_by_total: b,
                blocking_open: c,
                blocking_total: d,
            }),
            _ => None,
        },
        parent,
        duplicate_of,
        created_at_ms,
        updated_at_ms,
        host_updated_at,
        closed_at_ms,
        fixes: fixes_total.map(|total| Fixes {
            total,
            prs: Vec::new(),
        }),
        closer,
    };
    Ok((
        pk,
        StoredIssue {
            id: record.id(host),
            record,
            fetched_at_ms,
            fixes_at_ms,
            moved_to,
        },
    ))
}

/// An actor as stored: its kind `null` when not known.
#[derive(serde::Deserialize)]
struct StoredActor {
    login: String,
    kind: Option<String>,
}

impl StoredActor {
    fn into_actor(self) -> Actor {
        Actor {
            login: self.login,
            kind: kind_of(self.kind),
        }
    }
}

/// The closing PRs of these issues (keys), each issue's in GitHub's
/// order.
fn read_fixes(
    conn: &Connection,
    pks: &[i64],
) -> Result<std::collections::HashMap<i64, Vec<FixPr>>> {
    let mut out: std::collections::HashMap<i64, Vec<FixPr>> = std::collections::HashMap::new();
    if pks.is_empty() {
        return Ok(out);
    }
    let mut stmt = conn
        .prepare_cached(
            "SELECT issue_pk, pr_node_id, pr_repo_db_id, pr_full_name, pr_number, state,
                    is_draft, created_at_ms, merged_at_ms, merge_oid, review_decision,
                    review_known, ci_state, ci_known, author_login, author_kind
             FROM issue_fixes WHERE issue_pk IN (SELECT value FROM json_each(?1))
             ORDER BY issue_pk, position",
        )
        .map_err(|e| Error::cache("read closing PRs", e))?;
    type Row = (
        i64,
        (String, i64, String, i64, String, bool, i64, Option<i64>),
        (Option<String>, Option<String>, bool, Option<String>, bool),
        (Option<String>, Option<String>),
    );
    let keys = serde_json::to_string(pks).expect("integers serialize");
    let rows: Vec<Row> = stmt
        .query_map([keys], |r| {
            Ok((
                r.get(0)?,
                (
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ),
                (r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?),
                (r.get(14)?, r.get(15)?),
            ))
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read closing PRs", e))?;
    for (
        pk,
        (node_id, repo, full_name, number, state, is_draft, created, merged),
        (merge_oid, review, review_known, ci, ci_known),
        (author_login, author_kind),
    ) in rows
    {
        let fix = FixPr {
            node_id,
            repo: IssueLinkRepo {
                db_id: u64_of(repo, "fix repo")?,
                full_name,
            },
            number: u64_of(number, "fix number")?,
            state: PrState::parse(&state).ok_or_else(|| corrupt("fix state"))?,
            is_draft,
            created_at_ms: created,
            merged_at_ms: merged,
            merge_oid,
            review_decision: review
                .map(|r| ReviewDecision::parse(&r).ok_or_else(|| corrupt("fix review")))
                .transpose()?,
            review_known,
            ci_state: ci
                .map(|c| CiState::parse(&c).ok_or_else(|| corrupt("fix CI")))
                .transpose()?,
            ci_known,
            author_login,
            author_kind: kind_of(author_kind),
        };
        out.entry(pk).or_default().push(fix);
    }
    Ok(out)
}

/// An issue tab as stored: its sync and at most `limit` issues, newest
/// update first.
pub(super) fn tab(
    conn: &Connection,
    host: &Host,
    tab_key: &str,
    limit: usize,
) -> Result<IssueTabView> {
    let sync = super::read::sync_status_of(conn, &tab_scope(tab_key))?;
    let issues = read_issues(
        conn,
        host,
        "JOIN issue_members m ON m.issue_pk = i.pk AND m.tab_key = ?1
         ORDER BY i.updated_at_ms DESC, i.pk DESC LIMIT ?2",
        params![tab_key, i64::try_from(limit).unwrap_or(i64::MAX)],
    )?;
    Ok(IssueTabView { sync, issues })
}

/// One stored issue by its stable ID; a moved row too.
pub(super) fn issue(conn: &Connection, host: &Host, id: &IssueId) -> Result<Option<StoredIssue>> {
    Ok(read_issues(
        conn,
        host,
        "WHERE i.repo_db_id = ?1 AND i.number = ?2",
        params![
            to_i64(id.repo_db_id, "repo ID")?,
            to_i64(id.number, "issue number")?
        ],
    )?
    .pop())
}

/// One issue's last detail read; `None`: not read yet.
pub(super) fn detail(conn: &Connection, id: &IssueId) -> Result<Option<StoredIssueDetail>> {
    let row: Option<(i64, i64, i64, bool, String)> = conn
        .query_row(
            "SELECT i.pk, d.fetched_at_ms, d.comments_total, d.older, d.timeline_json
             FROM issues i JOIN issue_details d ON d.issue_pk = i.pk
             WHERE i.repo_db_id = ?1 AND i.number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "issue number")?
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read the issue's detail", e))?;
    let Some((pk, fetched_at_ms, total, older, timeline)) = row else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT node_id, author_login, author_kind, author_association, body, created_at_ms,
                    updated_at_ms, is_minimized, minimized_reason
             FROM issue_comments WHERE issue_pk = ?1 ORDER BY created_at_ms, comment_pk",
        )
        .map_err(|e| Error::cache("read issue comments", e))?;
    let comments = stmt
        .query_map([pk], |r| {
            Ok(IssueComment {
                node_id: r.get(0)?,
                author_login: r.get(1)?,
                author_kind: kind_of(r.get(2)?),
                author_association: r.get(3)?,
                body: r.get(4)?,
                created_at_ms: r.get(5)?,
                updated_at_ms: r.get(6)?,
                is_minimized: r.get(7)?,
                minimized_reason: r.get(8)?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read issue comments", e))?;
    Ok(Some(StoredIssueDetail {
        fetched_at_ms,
        comments,
        comments_total: u64_of(total, "comment count")?,
        older,
        timeline: parse_json(&timeline, "timeline")?,
    }))
}
