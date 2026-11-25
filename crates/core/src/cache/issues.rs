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
    Actor, Closer, Dependencies, FixPr, Fixes, IssueComment, IssueDetailRecord, IssueFields,
    IssueLink, IssueLinkRepo, IssueRecord, Landing, Ship, StateReason, SubIssues, TabFetch,
    Timeline,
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
const ROW_COLUMNS: [&str; 31] = [
    "node_id",
    "title",
    "state",
    "state_reason",
    "state_reason_known",
    "type_known",
    "type_name",
    "fields_json",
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
/// 3). The closing PRs follow the same rule: they change without moving
/// `updatedAt` (CI, a merge), so among reads of one update the
/// later-started wins, but an older update never writes them. A live row of another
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
        // GitHub's `updatedAt` decides, as for a PR: it is the host's
        // clock, so a clock step of this machine never lets an older
        // answer win. A read that started 16 minutes before the stored
        // one (a late answer after a 5-minute step back) once did, and
        // put an older update time back (NEX-422, the issue model test).
        // On a tie, the later-started read, which `older` judges with the
        // clock step in mind.
        Some((_, stored_updated, stored_fetched, _)) => {
            issue.updated_at_ms > stored_updated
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
        end_state_read(tx, pk, issue.updated_at_ms, started)
            .map_err(|e| Error::cache(format!("end the state read of {}", what()), e))?;
        pk
    } else {
        existing
            .map(|(pk, ..)| pk)
            .expect("an older read has a row")
    };

    if let Some(fixes) = &issue.fixes {
        // An answer older than the stored update never writes them: its
        // read can start later and still answer older (a late answer, a
        // clock step). On a tie (CI and merges move no `updatedAt`), the
        // later-started read wins.
        let newer_fixes = match existing {
            None => true,
            Some((_, stored_updated, _, stored_fixes)) => {
                issue.updated_at_ms > stored_updated
                    || (issue.updated_at_ms == stored_updated
                        && stored_fixes.is_none_or(|at| !older(started, at)))
            }
        };
        if newer_fixes {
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

/// A row of update `updated_ms` was written by a read that started at
/// `started`: a state read that says the issue is not open ends when this
/// is newer by the host's time, or on a tie (and with no host time) by
/// ngt's, with a clock step in mind (review of #655: after a step back,
/// the read times alone kept it for ever).
fn end_state_read(
    tx: &Connection,
    pk: i64,
    updated_ms: i64,
    started: i64,
) -> rusqlite::Result<usize> {
    execute_cached(
        tx,
        "DELETE FROM issue_state_reads
         WHERE issue_pk = ?1 AND state <> 'open'
           AND (host_updated_ms < ?2
                OR ((host_updated_ms IS NULL OR host_updated_ms = ?2)
                    AND (?3 >= read_ms OR read_ms - ?3 > ?4)))",
        params![pk, updated_ms, started, crate::time::CLOCK_STEP_MS],
    )
}

/// The upsert of a row: insert, or update when a value differs, so an
/// unchanged row is not written again (rule 4). Returns the row's key
/// when it wrote. A read that did not ask for the issue fields
/// (`fields: None`: a GitHub Enterprise Server whose version ngt cannot
/// read now) keeps the stored ones (#614): it says nothing about them.
/// So does a read that could not see the parent or the duplicate (#645),
/// when it is of the same update: after a newer one, what they are now is
/// not known.
fn row_sql() -> String {
    let cols = ROW_COLUMNS.join(", ");
    let values = (1..=ROW_COLUMNS.len() + 2)
        .map(|n| format!("?{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let new_of = |c: &str| match c {
        "fields_json" => format!("coalesce(excluded.{c}, issues.{c})"),
        "parent_json" | "duplicate_of_json" => format!(
            "CASE WHEN excluded.{c} IS NULL AND excluded.updated_at_ms = issues.updated_at_ms
                      THEN issues.{c} ELSE excluded.{c} END"
        ),
        _ => format!("excluded.{c}"),
    };
    let set = ROW_COLUMNS
        .iter()
        .map(|c| format!("{c} = {}", new_of(c)))
        .collect::<Vec<_>>()
        .join(", ");
    let old = ROW_COLUMNS
        .iter()
        .map(|c| format!("issues.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let new = ROW_COLUMNS
        .iter()
        .map(|c| new_of(c))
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
        issue
            .fields
            .as_ref()
            .map_or(Value::Null, |f| Value::Text(json(f))),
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
               author_login, author_kind, title)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18)",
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
                f.title,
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
           last_seen_ms = excluded.last_seen_ms,
           first_seen_ms = min(first_seen_ms, excluded.last_seen_ms)
         -- Also after the clock went back: else the row says for ever that
         -- the last read returned it (review of #655).
         WHERE excluded.last_seen_ms > last_seen_ms
            OR last_seen_ms - excluded.last_seen_ms > ?4",
        params![tab_key, pk, started, crate::time::CLOCK_STEP_MS],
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
    record_tab_with(conn, host, fetch, &mut |_, _, _, _| Ok(()), &mut |_, _| {
        Ok(())
    })
}

/// `record_tab`, and `each` is called in the same transaction for every
/// issue of the read: its place in the read, its row's key, and whether
/// this read's facts are the row's now (not older than the stored ones).
/// `leaving` is called for a complete read that is not outdated, with the
/// keys of the rows it read, before the other members leave.
pub(super) fn record_tab_with(
    conn: &mut Connection,
    host: &Host,
    fetch: &TabFetch,
    each: &mut dyn FnMut(&Connection, usize, i64, bool) -> Result<()>,
    leaving: &mut dyn FnMut(&Connection, &[i64]) -> Result<()>,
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
    for (i, issue) in search.issues.iter().enumerate() {
        let (pk, change) = upsert_issue(&tx, host, issue, started)?;
        let current = !matches!(change, Change::SkippedOlder);
        match change {
            Change::Inserted => result.inserted += 1,
            Change::Updated => result.updated += 1,
            Change::SkippedOlder => result.skipped_older += 1,
        }
        each(&tx, i, pk, current)?;
        seen.push(pk);
    }
    if !outdated {
        for pk in &seen {
            add_member(&tx, &fetch.tab_key, *pk, started)?;
        }
        if search.complete {
            leaving(&tx, &seen)?;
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

/// Store one search page of an issue tab's sync (NEX-422, as
/// `record_section_page`): its issues and their membership, in one
/// transaction, so the view shows them before the walk ends. Nothing of
/// the sync's state: the tab is not synced until the whole read is stored
/// (`record_tab`), and a page prunes nothing. Each issue is an upsert with
/// the walk's start time, so a newer stored row stays. A page of a walk
/// that started before the tab's last stored read changes nothing: that
/// read pruned what left. Returns whether it stored the page.
pub(super) fn record_tab_page(
    conn: &mut Connection,
    host: &Host,
    tab_key: &str,
    started: i64,
    issues: &[IssueRecord],
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let synced: Option<i64> = tx
        .query_row(
            "SELECT last_synced_at_ms FROM sync_state WHERE scope = ?1",
            [tab_scope(tab_key)],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read issue tab state", e))?
        .flatten();
    if synced.is_some_and(|last| older(started, last)) {
        return Ok(false);
    }
    for issue in issues {
        let (pk, _) = upsert_issue(&tx, host, issue, started)?;
        add_member(&tx, tab_key, pk, started)?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(true)
}

/// Forget the issue tabs not among `keep` (#645): removed from the config,
/// or their query changed (the key is the query). Their members and their
/// `sync_state` rows go. Not the triage repos' own tabs (`triage::forget`).
pub(super) fn forget_tabs(tx: &Connection, keep: &[String]) -> Result<()> {
    let keys = serde_json::to_string(keep).expect("strings serialize");
    tx.execute(
        "DELETE FROM issue_members
         WHERE tab_key NOT IN (SELECT value FROM json_each(?1))
           AND tab_key NOT GLOB 'triage:[0-9]*'",
        [&keys],
    )
    .map_err(|e| Error::cache("forget removed issue tabs", e))?;
    tx.execute(
        "DELETE FROM sync_state WHERE scope LIKE 'issues:%'
           AND substr(scope, 8) NOT IN (SELECT value FROM json_each(?1))
           AND substr(scope, 8) NOT GLOB 'triage:[0-9]*'",
        [&keys],
    )
    .map_err(|e| Error::cache("forget removed issue tabs' sync", e))?;
    Ok(())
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
            "INSERT INTO issue_details (issue_pk, fetched_at_ms, comments_total, older, timeline_json,
                                        updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (issue_pk) DO UPDATE SET
               fetched_at_ms = excluded.fetched_at_ms, comments_total = excluded.comments_total,
               older = excluded.older, timeline_json = excluded.timeline_json,
               updated_ms = excluded.updated_ms",
            params![
                pk,
                started,
                to_i64(detail.comments_total, "comment count")?,
                detail.older,
                json(&detail.timeline),
                detail.issue.updated_at_ms,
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

/// The links of one read of an issue's sub-issues or blockers, as
/// stored (rule 79): GitHub's count and the issues read, in GitHub's
/// order.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
struct StoredLinks {
    total: u64,
    items: Vec<IssueLink>,
}

impl StoredLinks {
    fn of(related: &crate::issues::Related) -> Self {
        Self {
            total: related.total.max(related.issues.len() as u64),
            items: related
                .issues
                .iter()
                .map(|i| IssueLink {
                    repo_db_id: i.repo.db_id,
                    full_name: i.repo.full_name.clone(),
                    number: i.number,
                })
                .collect(),
        }
    }
}

/// Store one read of what issue `id` names (NEX-423, rule 79): each
/// related issue's row as a list read stores it (`upsert_issue`, so a
/// newer stored row stays), and the links as one snapshot that replaces
/// the stored one, unless that is from a later read. An issue not in the
/// cache stores nothing: the links hang on its row.
pub(super) fn record_related(
    conn: &mut Connection,
    host: &Host,
    started: i64,
    id: &IssueId,
    related: &crate::issues::IssueRelated,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let pk: Option<i64> = tx
        .query_row(
            "SELECT pk FROM issues WHERE repo_db_id = ?1 AND number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "issue number")?
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("find the issue of its links", e))?;
    let Some(pk) = pk else {
        return Ok(());
    };
    let rows = related
        .sub_issues
        .issues
        .iter()
        .chain(related.blocked_by.iter().flat_map(|b| &b.issues))
        .chain(&related.parent);
    for issue in rows {
        upsert_issue(&tx, host, issue, started)?;
    }
    let stored: Option<i64> = tx
        .query_row(
            "SELECT fetched_at_ms FROM issue_related WHERE issue_pk = ?1",
            [pk],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the issue's links", e))?;
    if stored.is_none_or(|at| !older(started, at)) {
        tx.execute(
            "INSERT INTO issue_related (issue_pk, fetched_at_ms, subs_json, blocked_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (issue_pk) DO UPDATE SET
               fetched_at_ms = excluded.fetched_at_ms, subs_json = excluded.subs_json,
               blocked_json = excluded.blocked_json",
            params![
                pk,
                started,
                json(&StoredLinks::of(&related.sub_issues)),
                related
                    .blocked_by
                    .as_ref()
                    .map(|b| json(&StoredLinks::of(b))),
            ],
        )
        .map_err(|e| Error::cache("store the issue's links", e))?;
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
    /// Whether its fix shipped (NEX-422), from Landed's stored releases.
    pub ship: Ship,
    /// The place in `record.fixes` of the PR whose merge decides `ship`
    /// (`issues::ship_placed`); `None`: no PR does.
    pub ship_at: Option<usize>,
    /// A later read of its state alone says that it is not open (#645):
    /// `record` is from before it, with its state as this read says.
    pub state_read: Option<StateRead>,
}

/// What a read of an issue's state alone said, when it is newer than the
/// issue's row (#645).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateRead {
    pub at_ms: i64,
    pub said: SaidNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaidNow {
    /// Closed: why, when and by whom was not read.
    Closed,
    /// The host has no such issue in this repo: deleted, moved, or made a
    /// discussion.
    Gone,
    /// A whole read of the repo's open issues did not return it: closed or
    /// gone.
    Left,
}

impl StoredIssue {
    /// How the issue stands, with what a later state read says.
    pub fn standing(&self) -> crate::issues::Standing {
        match self.state_read.map(|s| s.said) {
            Some(SaidNow::Gone | SaidNow::Left) => crate::issues::Standing::NotKnown,
            _ => crate::issues::Standing::of(&self.record),
        }
    }
}

/// The stored state read (`issue_state_reads`: its state, when it was
/// read, the host's `updatedAt`) when it is newer than an open row of
/// update `updated` read at `fetched`. The host's times decide, as for a
/// row; without one, ngt's.
pub(super) fn state_read(
    state: Option<&str>,
    read_ms: Option<i64>,
    host_updated: Option<i64>,
    open: bool,
    updated: i64,
    fetched: i64,
) -> Option<StateRead> {
    let at_ms = read_ms?;
    let newer = match host_updated {
        Some(h) => h > updated || (h == updated && at_ms >= fetched),
        None => at_ms > fetched,
    };
    let said = match state? {
        "closed" => SaidNow::Closed,
        "gone" => SaidNow::Gone,
        "left" => SaidNow::Left,
        _ => return None,
    };
    (open && newer).then_some(StateRead { at_ms, said })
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
    /// The issue's `updatedAt` as this read saw it (host time, NEX-426):
    /// the comments are the newest when it is at or after the issue's
    /// stored update. `None`: stored before schema step 80.
    pub issue_updated_ms: Option<i64>,
    pub comments: Vec<IssueComment>,
    pub comments_total: u64,
    pub older: bool,
    pub timeline: Timeline,
}

/// `SELECT_ISSUE` with the body (`?BODY?` is its column).
const SELECT_ISSUE: &str = "SELECT i.pk, i.repo_db_id, r.node_id, r.full_name, r.is_private,
    i.number, i.node_id, i.title, ?BODY?, i.state, i.state_reason, i.state_reason_known,
    i.type_known, i.type_name, i.fields_json,
    i.author_login, i.author_kind, i.author_association, i.labels_json, i.labels_total,
    i.assignees_json,
    i.assignees_total, i.comments_total, i.thumbs_up, i.sub_total, i.sub_completed,
    i.blocked_by_open, i.blocked_by_total, i.blocking_open, i.blocking_total, i.parent_json,
    i.duplicate_of_json, i.closer_json, i.created_at_ms, i.updated_at_ms, i.host_updated_at,
    i.closed_at_ms, i.fetched_at_ms, i.fixes_total, i.fixes_at_ms, i.moved_to,
    s.state, s.read_ms, s.host_updated_ms
  FROM issues i JOIN repos r ON r.repo_db_id = i.repo_db_id
  LEFT JOIN issue_state_reads s ON s.issue_pk = i.pk";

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
/// `body`: read each issue's body; without it the record's body is
/// `None` (not read). A list shows no body: a big body costs a read that
/// does not select it (core AGENTS.md, NEX-422).
pub(super) fn read_issues(
    conn: &Connection,
    host: &Host,
    tail: &str,
    values: impl rusqlite::Params,
    body: bool,
) -> Result<Vec<StoredIssue>> {
    type Raw = Vec<rusqlite::types::Value>;
    let select = SELECT_ISSUE.replace(
        "?BODY?",
        if body {
            "(SELECT b.body FROM issue_bodies b WHERE b.issue_pk = i.pk)"
        } else {
            "NULL"
        },
    );
    let mut stmt = conn
        .prepare_cached(&format!("{select} {tail}"))
        .map_err(|e| Error::cache("read issues", e))?;
    let raws: Vec<Raw> = stmt
        .query_map(values, |r| {
            // Every column of `SELECT_ISSUE`.
            (0..r.as_ref().column_count())
                .map(|i| r.get::<_, rusqlite::types::Value>(i))
                .collect()
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read issues", e))?;
    let mut pks = Vec::with_capacity(raws.len());
    let mut out = Vec::with_capacity(raws.len());
    for raw in raws {
        let (pk, mut issue) = issue_of(host, raw)?;
        if !body {
            issue.record.body = None;
        }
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
    // Whether each fix shipped, from Landed's stored releases (NEX-422):
    // each repo's releases are read once.
    let mut releases = Releases::default();
    for issue in &mut out {
        let mut failed = None;
        // Not known to be open: no "merged, but the issue is open".
        let state = match issue.state_read {
            Some(_) => IssueState::Closed,
            None => issue.record.state,
        };
        (issue.ship, issue.ship_at) = crate::issues::ship_placed(
            issue.record.fixes.as_ref(),
            state,
            |pr, oid| match releases.first(conn, pr, oid) {
                Ok(r) => r,
                Err(e) => {
                    failed = Some(e);
                    Landing::Release(crate::landed::Release::Unknown)
                }
            },
        );
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(out)
}

/// The stored releases of the repos a read asks about, and whether the
/// repo holds landed commits whose revert link was not read; each read
/// once.
#[derive(Default)]
struct Releases(
    std::collections::HashMap<i64, (Vec<crate::landed::StoredTag>, crate::landed::TagState, bool)>,
);

impl Releases {
    /// Where Landed's store puts merge commit `oid` of `pr`: reverted by
    /// a stored landed commit of its repo (NEX-69) with no unread commit
    /// after the revert, or its first stored release, as Landed places a
    /// landed commit (NEX-65): by its number on the stored first-parent
    /// chain, its landing's time and when ngt read that landing. A commit
    /// Landed has not placed is not known.
    fn first(&mut self, conn: &Connection, pr: &FixPr, oid: &str) -> Result<Landing> {
        let repo = to_i64(pr.repo.db_id, "repo ID")?;
        // Both through `landed_reverts` by key: the revert, then a revert
        // of it (`CROSS JOIN` keeps that order; else the planner can read
        // every revert of the repo first).
        let (reverted, undone): (bool, bool) = conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM landed_commits
                                WHERE repo_db_id = ?1 AND reverts_oid = ?2),
                        EXISTS (SELECT 1 FROM landed_commits r
                                CROSS JOIN landed_commits u
                                  ON u.repo_db_id = r.repo_db_id AND u.reverts_oid = r.oid
                                WHERE r.repo_db_id = ?1 AND r.reverts_oid = ?2)",
            )
            .and_then(|mut s| s.query_row(params![repo, oid], |r| Ok((r.get(0)?, r.get(1)?))))
            .map_err(|e| Error::cache("read the revert of a fix", e))?;
        if undone {
            return Ok(Landing::RevertReverted);
        }
        let (tags, state, unread) = self.repo(conn, repo)?;
        if reverted {
            // A revert of the revert may be stored unread, as for a
            // release claim below: a landing whose revert link was not
            // read, or a commit after the newest revert on the chain with
            // no read link (NEX-422 follow-up). A revert off the stored
            // chain has no "after" to check.
            let revert_seq: Option<i64> = conn
                .prepare_cached(
                    "SELECT max(m.seq) FROM landed_commits c
                     JOIN main_chain m ON m.repo_db_id = c.repo_db_id AND m.oid = c.oid
                     WHERE c.repo_db_id = ?1 AND c.reverts_oid = ?2",
                )
                .and_then(|mut s| s.query_row(params![repo, oid], |r| r.get(0)))
                .map_err(|e| Error::cache("read the place of a fix's revert", e))?;
            let seen = !*unread
                && match revert_seq {
                    Some(seq) => !chain_gap(conn, repo, seq, i64::MAX)?,
                    None => false,
                };
            return Ok(if seen {
                Landing::Reverted
            } else {
                Landing::RevertUndoneNotKnown
            });
        }
        let placed: Option<(i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT m.seq, e.occurred_at_ms, e.fetched_at_ms FROM main_chain m
                 JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
                 JOIN events e ON e.event_key = c.event_key
                 WHERE m.repo_db_id = ?1 AND m.oid = ?2",
            )
            .and_then(|mut s| {
                s.query_row(params![repo, oid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()
            })
            .map_err(|e| Error::cache("read the landing of a fix", e))?;
        // Not placed: `first_release` says no releases, or not known.
        let (seq, at, fetched) = match placed {
            Some((seq, at, fetched)) => (Some(seq), at, fetched),
            None => (None, pr.merged_at_ms.unwrap_or(i64::MAX), i64::MAX),
        };
        let release = crate::landed::first_release(seq, at, fetched, tags, state);
        // The chain the claim covers: up to the release's base, or the
        // tip for "not released".
        let upto = match &release {
            crate::landed::Release::Tag { name, .. } => tags
                .iter()
                .find(|t| !t.moving && t.tag.name == *name)
                .and_then(|t| t.base_seq),
            crate::landed::Release::NotYet => Some(i64::MAX),
            _ => None,
        };
        // A release claimed while a revert may be stored unread: not known,
        // as Landed's "reverted by" (rule 23). So is one claimed while a
        // commit after the merge on the chain has no landing whose revert
        // link was read: Landed did not read what it reverts (second review
        // of NEX-422).
        let gap = match (seq, upto) {
            (Some(seq), Some(upto)) if !*unread => chain_gap(conn, repo, seq, upto)?,
            _ => false,
        };
        Ok(match release {
            crate::landed::Release::Tag { .. } | crate::landed::Release::NotYet
                if *unread || gap =>
            {
                Landing::RevertNotKnown
            }
            release => Landing::Release(release),
        })
    }

    /// Repo `repo`'s stored releases, their state, and whether it holds
    /// landed commits whose revert link was not read; read once.
    fn repo(
        &mut self,
        conn: &Connection,
        repo: i64,
    ) -> Result<&mut (Vec<crate::landed::StoredTag>, crate::landed::TagState, bool)> {
        Ok(match self.0.entry(repo) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let unread: bool = conn
                    .prepare_cached(
                        "SELECT EXISTS (SELECT 1 FROM landed_commits
                                        WHERE repo_db_id = ?1 AND reverts_known = 0)",
                    )
                    .and_then(|mut s| s.query_row([repo], |r| r.get(0)))
                    .map_err(|e| Error::cache("read the revert links of a repo", e))?;
                e.insert((
                    super::read::release_tags(conn, repo)?,
                    super::read::tag_state(conn, repo)?,
                    unread,
                ))
            }
        })
    }
}

/// Whether a commit of repo `repo`'s stored first-parent chain after
/// number `after`, up to `upto`, has no stored landing whose revert link
/// was read (NEX-69). It stops at the first one, through the chain's
/// `(repo_db_id, seq)` index and each landing's key.
fn chain_gap(conn: &Connection, repo: i64, after: i64, upto: i64) -> Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM main_chain m
                        WHERE m.repo_db_id = ?1 AND m.seq > ?2 AND m.seq <= ?3
                          AND NOT EXISTS (SELECT 1 FROM landed_commits c
                                          WHERE c.repo_db_id = m.repo_db_id
                                            AND c.oid = m.oid AND c.reverts_known = 1))",
    )
    .and_then(|mut s| s.query_row(params![repo, after, upto], |r| r.get(0)))
    .map_err(|e| Error::cache("read the chain after a fix", e))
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
    let fields: Option<IssueFields> = text(next())
        .map(|t| parse_json(&t, "issue fields"))
        .transpose()?;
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
    let (said, said_ms, said_updated) = (text(next()), int(next()), int(next()));
    let state_read = state_read(
        said.as_deref(),
        said_ms,
        said_updated,
        state == IssueState::Open,
        updated_at_ms,
        fetched_at_ms,
    );
    let mut record = IssueRecord {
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
        fields,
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
    if state_read.is_some_and(|s| s.said == SaidNow::Closed) {
        // Closed; why, when, by whom and as what was not read.
        record.state = IssueState::Closed;
        (record.state_reason, record.state_reason_known) = (None, false);
        (record.closed_at_ms, record.closer) = (None, None);
        record.duplicate_of = record.duplicate_of.filter(Option::is_some);
    }
    Ok((
        pk,
        StoredIssue {
            id: record.id(host),
            record,
            fetched_at_ms,
            fixes_at_ms,
            moved_to,
            ship: Ship::NoFix,
            ship_at: None,
            state_read,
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
                    review_known, ci_state, ci_known, author_login, author_kind, title
             FROM issue_fixes WHERE issue_pk IN (SELECT value FROM json_each(?1))
             ORDER BY issue_pk, position",
        )
        .map_err(|e| Error::cache("read closing PRs", e))?;
    type Row = (
        i64,
        (String, i64, String, i64, String, bool, i64, Option<i64>),
        (Option<String>, Option<String>, bool, Option<String>, bool),
        (Option<String>, Option<String>, Option<String>),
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
                (r.get(14)?, r.get(15)?, r.get(16)?),
            ))
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read closing PRs", e))?;
    for (
        pk,
        (node_id, repo, full_name, number, state, is_draft, created, merged),
        (merge_oid, review, review_known, ci, ci_known),
        (author_login, author_kind, title),
    ) in rows
    {
        let fix = FixPr {
            node_id,
            title,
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
    tab_with(conn, host, tab_key, limit, true)
}

/// An issue tab as the list shows it (NEX-422): `tab` without the
/// bodies, and with each tab member's count beside it.
pub(super) fn tab_rows(
    conn: &Connection,
    host: &Host,
    tab_key: &str,
    limit: usize,
) -> Result<IssueTabView> {
    tab_with(conn, host, tab_key, limit, false)
}

fn tab_with(
    conn: &Connection,
    host: &Host,
    tab_key: &str,
    limit: usize,
    body: bool,
) -> Result<IssueTabView> {
    let sync = super::read::sync_status_of(conn, &tab_scope(tab_key))?;
    let issues = read_issues(
        conn,
        host,
        "JOIN issue_members m ON m.issue_pk = i.pk AND m.tab_key = ?1
         ORDER BY i.updated_at_ms DESC, i.pk DESC LIMIT ?2",
        params![tab_key, i64::try_from(limit).unwrap_or(i64::MAX)],
        body,
    )?;
    Ok(IssueTabView { sync, issues })
}

/// One issue tab's size as stored (NEX-422, the NEX-405 rules): its sync
/// and its members per repo, so a tab counts under any scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueTabSize {
    pub key: String,
    pub sync: Option<SyncStatus>,
    /// `owner/name` and how many of the tab's issues it holds.
    pub repos: Vec<(String, usize)>,
}

impl IssueTabSize {
    /// Every member as of the last whole read.
    pub fn rows(&self) -> usize {
        self.repos.iter().map(|(_, n)| n).sum()
    }
}

/// The stored size of each of these tabs, in their order: the members as
/// of the tab's last whole read. A member that only a later walk's page
/// stored (`first_seen_ms` after that read's start) is left out, so the
/// count stays as it was until a whole read is stored, also after a walk
/// that failed or was dropped, however long after (reviews of NEX-422).
/// A whole read stores its members at its own start, so they count. After
/// the clock steps back, members first seen before the step may be left
/// out until a whole read starts after them.
pub(super) fn tab_sizes(conn: &Connection, keys: &[String]) -> Result<Vec<IssueTabSize>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT r.full_name, count(*) FROM issue_members m
             JOIN issues i ON i.pk = m.issue_pk
             JOIN repos r ON r.repo_db_id = i.repo_db_id
             WHERE m.tab_key = ?1
               AND m.first_seen_ms <= ?2
             GROUP BY r.full_name ORDER BY r.full_name",
        )
        .map_err(|e| Error::cache("count issue tabs", e))?;
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let sync = super::read::sync_status_of(conn, &tab_scope(key))?;
        // No whole read yet: no member counts.
        let repos = match sync.as_ref().and_then(|s| s.last_synced_at_ms) {
            Some(synced) => stmt
                .query_map(params![key, synced], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize))
                })
                .and_then(Iterator::collect)
                .map_err(|e| Error::cache("count issue tabs", e))?,
            None => Vec::new(),
        };
        out.push(IssueTabSize {
            key: key.clone(),
            sync,
            repos,
        });
    }
    Ok(out)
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
        true,
    )?
    .pop())
}

/// One issue's last detail read; `None`: not read yet.
pub(super) fn detail(conn: &Connection, id: &IssueId) -> Result<Option<StoredIssueDetail>> {
    type Row = (i64, i64, i64, bool, String, Option<i64>);
    let row: Option<Row> = conn
        .query_row(
            "SELECT i.pk, d.fetched_at_ms, d.comments_total, d.older, d.timeline_json, d.updated_ms
             FROM issues i JOIN issue_details d ON d.issue_pk = i.pk
             WHERE i.repo_db_id = ?1 AND i.number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "issue number")?
            ],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read the issue's detail", e))?;
    let Some((pk, fetched_at_ms, total, older, timeline, updated_ms)) = row else {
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
        issue_updated_ms: updated_ms,
        comments,
        comments_total: u64_of(total, "comment count")?,
        older,
        timeline: parse_json(&timeline, "timeline")?,
    }))
}

/// What the issues view's preview reads from the cache for one issue
/// (NEX-422): the issue as stored, its description as lines, and the
/// first member reply from its last detail read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuePreview {
    pub issue: StoredIssue,
    /// The body as lines for a terminal, parsed off the UI loop.
    pub doc: std::sync::Arc<crate::markdown::Doc>,
    /// `None`: the issue's comments were never read (its detail).
    pub reply: Option<crate::issues::Reply>,
    /// Where a moved issue lives now, as `owner/name#n`; `None`: it did
    /// not move, or the cache holds no name for its new repo.
    pub moved_ref: Option<String>,
}

/// The preview of issue `id`; `None`: not in the cache.
pub(super) fn preview(
    conn: &Connection,
    host: &Host,
    id: &IssueId,
) -> Result<Option<IssuePreview>> {
    let Some(issue) = self::issue(conn, host, id)? else {
        return Ok(None);
    };
    let doc = std::sync::Arc::new(crate::markdown::Doc::parse(
        issue.record.body.as_deref().unwrap_or(""),
    ));
    let reply = detail(conn, id)?.map(|d| crate::issues::first_reply(&issue.record, &d));
    let moved_ref = moved_ref(conn, &issue)?;
    Ok(Some(IssuePreview {
        issue,
        doc,
        reply,
        moved_ref,
    }))
}

/// Issues one issue names, as the last read of its links stored them
/// (NEX-423): GitHub's count, and each issue read with its stored row
/// (`None`: no longer in the cache).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedRows {
    pub total: u64,
    pub issues: Vec<(IssueLink, Option<StoredIssue>)>,
}

/// The last read of an issue's links (NEX-423).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRelated {
    pub fetched_at_ms: i64,
    pub sub_issues: RelatedRows,
    /// `None`: not read (a host without issue dependencies).
    pub blocked_by: Option<RelatedRows>,
}

/// What the issue view shows of one issue (NEX-423), from the cache
/// only, parsed off the UI loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuePage {
    /// The issue with its body.
    pub issue: StoredIssue,
    /// The body as lines for a terminal.
    pub doc: std::sync::Arc<crate::markdown::Doc>,
    /// The last detail read: its comments and timeline. `None`: never
    /// read.
    pub detail: Option<StoredIssueDetail>,
    /// Each comment of `detail` as lines, in its order.
    pub comment_docs: Vec<std::sync::Arc<crate::markdown::Doc>>,
    /// Its sub-issues and blockers; `None`: never read.
    pub related: Option<StoredRelated>,
    /// The parent's stored row; `None`: no parent, or not in the cache.
    pub parent: Option<StoredIssue>,
    /// Where the fix that decides the ship landed (`ship_at`, else the
    /// merged PR the FIX column shows): its CI on the default branch and
    /// its release's time. `None`: no merged fix decides.
    pub landing: Option<crate::landed::PrLanding>,
    /// Where a moved issue lives now, as `owner/name#n`.
    pub moved_ref: Option<String>,
    /// The repo's intake label, as the Triage tab takes it (the config's,
    /// else found among the labels stored for the triage repo): the
    /// journey's triage leaves it out. `None`: not known.
    pub intake: Option<String>,
}

impl IssuePage {
    /// The closing PR whose merge decides the ship, else the one the FIX
    /// column shows when it merged: its place in the fixes.
    pub fn decided_by(issue: &StoredIssue) -> Option<usize> {
        if issue.ship_at.is_some() {
            return issue.ship_at;
        }
        match crate::issues::fix_of(issue.record.fixes.as_ref()) {
            crate::issues::Fix::Pr {
                at,
                state: crate::issues::FixState::Merged,
                ..
            } => Some(at),
            _ => None,
        }
    }
}

/// Stored rows of the issues `links` name, by link; one query.
fn rows_of(
    conn: &Connection,
    host: &Host,
    links: &[IssueLink],
) -> Result<Vec<(IssueLink, Option<StoredIssue>)>> {
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let keys: Vec<(u64, u64)> = links.iter().map(|l| (l.repo_db_id, l.number)).collect();
    let keys = serde_json::to_string(&keys).expect("integers serialize");
    let mut rows = read_issues(
        conn,
        host,
        "WHERE (i.repo_db_id, i.number) IN
           (SELECT j.value ->> 0, j.value ->> 1 FROM json_each(?1) j)",
        [keys],
        false,
    )?;
    Ok(links
        .iter()
        .map(|l| {
            let at = rows
                .iter()
                .position(|r| r.id.repo_db_id == l.repo_db_id && r.id.number == l.number);
            (l.clone(), at.map(|at| rows.swap_remove(at)))
        })
        .collect())
}

/// The issue view's read of issue `id`; `None`: not in the cache.
pub(super) fn page(
    conn: &Connection,
    host: &Host,
    id: &IssueId,
    triage: &crate::triage::TriageConfig,
) -> Result<Option<IssuePage>> {
    let Some(issue) = self::issue(conn, host, id)? else {
        return Ok(None);
    };
    let doc = std::sync::Arc::new(crate::markdown::Doc::parse(
        issue.record.body.as_deref().unwrap_or(""),
    ));
    let detail = detail(conn, id)?;
    let comment_docs = detail
        .iter()
        .flat_map(|d| &d.comments)
        .map(|c| std::sync::Arc::new(crate::markdown::Doc::parse(&c.body)))
        .collect();
    let key = (
        to_i64(id.repo_db_id, "repo ID")?,
        to_i64(id.number, "issue number")?,
    );
    let related: Option<(i64, String, Option<String>)> = conn
        .prepare_cached(
            "SELECT r.fetched_at_ms, r.subs_json, r.blocked_json FROM issue_related r
             JOIN issues i ON i.pk = r.issue_pk
             WHERE i.repo_db_id = ?1 AND i.number = ?2",
        )
        .and_then(|mut s| {
            s.query_row(params![key.0, key.1], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
        })
        .map_err(|e| Error::cache("read the issue's links", e))?;
    let related = match related {
        None => None,
        Some((fetched_at_ms, subs, blocked)) => {
            let rows = |links: StoredLinks| -> Result<RelatedRows> {
                Ok(RelatedRows {
                    total: links.total,
                    issues: rows_of(conn, host, &links.items)?,
                })
            };
            Some(StoredRelated {
                fetched_at_ms,
                sub_issues: rows(parse_json(&subs, "sub-issues")?)?,
                blocked_by: blocked
                    .map(|b| rows(parse_json(&b, "blockers")?))
                    .transpose()?,
            })
        }
    };
    let parent = match &issue.record.parent {
        Some(Some(link)) => rows_of(conn, host, std::slice::from_ref(link))?
            .pop()
            .and_then(|(_, row)| row),
        _ => None,
    };
    let landing = match IssuePage::decided_by(&issue)
        .and_then(|at| issue.record.fixes.as_ref()?.prs.get(at))
        .filter(|pr| pr.state == PrState::Merged)
    {
        Some(pr) => Some(super::read::pr_landing(
            conn,
            &ngt_proto::PrId {
                host: host.clone(),
                repo_db_id: pr.repo.db_id,
                number: pr.number,
            },
            pr.merge_oid.as_deref(),
        )?),
        None => None,
    };
    let moved_ref = moved_ref(conn, &issue)?;
    let intake = intake_label(conn, id.repo_db_id, triage)?;
    Ok(Some(IssuePage {
        issue,
        doc,
        detail,
        comment_docs,
        related,
        parent,
        landing,
        moved_ref,
        intake,
    }))
}

/// Repo `repo_db_id`'s intake label as `triage::Rules::of` takes it: the
/// config's, else the first of `INTAKE_LABELS` among the labels stored for
/// the triage repo. `None`: the config names none and the repo's labels
/// were not read.
fn intake_label(
    conn: &Connection,
    repo_db_id: u64,
    triage: &crate::triage::TriageConfig,
) -> Result<Option<String>> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let row: Option<(String, Option<String>)> = conn
        .prepare_cached(
            "SELECT r.full_name, t.labels_json FROM repos r
             LEFT JOIN triage_repos t ON t.repo_db_id = r.repo_db_id
             WHERE r.repo_db_id = ?1",
        )
        .and_then(|mut s| {
            s.query_row([repo], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
        })
        .map_err(|e| Error::cache("read the repo's intake label", e))?;
    let Some((name, labels)) = row else {
        return Ok(None);
    };
    if let Some(own) = triage.rules(&name).and_then(|r| r.intake_label.clone()) {
        return Ok(Some(own));
    }
    let Some(labels) = labels else {
        return Ok(None);
    };
    let labels: Vec<String> = parse_json(&labels, "triage repo labels")?;
    Ok(crate::triage::find_label(&labels, crate::triage::INTAKE_LABELS).map(str::to_owned))
}

/// Where a moved issue lives now, as `owner/name#n`; `None`: it did not
/// move, or the cache holds no name for its new repo.
fn moved_ref(conn: &Connection, issue: &StoredIssue) -> Result<Option<String>> {
    let Some(to) = &issue.moved_to else {
        return Ok(None);
    };
    let repo = to_i64(to.repo_db_id, "repo ID")?;
    Ok(conn
        .prepare_cached("SELECT full_name FROM repos WHERE repo_db_id = ?1")
        .and_then(|mut s| s.query_row([repo], |r| r.get::<_, String>(0)).optional())
        .map_err(|e| Error::cache("read the repo of a moved issue", e))?
        .map(|name| format!("{name}#{}", to.number)))
}

/// One issue a PR closes, with what the cache knows of it (NEX-422: the
/// PR view's Fixes line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedIssue {
    /// `owner/name`, host text.
    pub repo: String,
    pub number: u64,
    /// The issue as an issue tab stored it; `None`: not in the cache.
    pub issue: Option<StoredIssue>,
}

/// The issues PR `pr` closes, as GitHub links them (NEX-422): the PR's
/// stored closing links for its last update (`issue_links`, step 54),
/// in GitHub's order. They are the whole answer when they hold every
/// link: an issue tab's read of the same link can be older, from before
/// the PR's body changed (review of NEX-422). Without them, or when the
/// PR closes more issues than they hold, every stored issue whose
/// closing PRs name the PR (`issue_fixes`) adds to them. Empty: no
/// stored link names it, which is not "it closes none".
pub(super) fn closed_by(
    conn: &Connection,
    host: &Host,
    pr: &ngt_proto::PrId,
    links: Option<&crate::links::Links>,
) -> Result<Vec<ClosedIssue>> {
    let repo = to_i64(pr.repo_db_id, "repo ID")?;
    let number = to_i64(pr.number, "PR number")?;
    let mut out: Vec<ClosedIssue> = links
        .into_iter()
        .flat_map(|l| &l.issues)
        .map(|i| ClosedIssue {
            repo: i.repo.clone(),
            number: i.number,
            issue: None,
        })
        .collect();
    let whole = links.is_some_and(|l| !l.more_issues);
    let linked: Vec<(String, i64)> = if whole {
        Vec::new()
    } else {
        conn.prepare_cached(
            "SELECT r.full_name, i.number FROM issue_fixes f
             JOIN issues i ON i.pk = f.issue_pk
             JOIN repos r ON r.repo_db_id = i.repo_db_id
             WHERE f.pr_repo_db_id = ?1 AND f.pr_number = ?2
             ORDER BY i.updated_at_ms DESC, i.pk DESC",
        )
        .and_then(|mut s| {
            s.query_map(params![repo, number], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .map_err(|e| Error::cache("read the issues a PR closes", e))?
    };
    for (repo, number) in linked {
        let number = u64_of(number, "issue number")?;
        if !out
            .iter()
            .any(|c| c.number == number && c.repo.eq_ignore_ascii_case(&repo))
        {
            out.push(ClosedIssue {
                repo,
                number,
                issue: None,
            });
        }
    }
    for c in &mut out {
        c.issue = read_issues(
            conn,
            host,
            "WHERE i.number = ?2 AND i.repo_db_id =
               (SELECT repo_db_id FROM repos WHERE full_name = ?1 COLLATE NOCASE)",
            params![c.repo, to_i64(c.number, "issue number")?],
            false,
        )?
        .pop();
    }
    Ok(out)
}

/// Issues by the repo ID and number of the PR that closes them, each as
/// `owner/name` and number.
pub(super) type ClosesByPr = std::collections::HashMap<(u64, u64), Vec<(String, u64)>>;

/// The PRs of `keys` (repo, number) whose closing links are stored for
/// their last update with no more issues than read (NEX-426): by the PR
/// view or `:next` (`issue_links`), or by the landed sync
/// (`landed_pr_closes`, #613). Their `closes_by_pr` is the whole answer.
pub(super) fn links_read(
    conn: &Connection,
    keys: &[(u64, u64)],
) -> Result<std::collections::HashSet<(u64, u64)>> {
    if keys.is_empty() {
        return Ok(Default::default());
    }
    let keys = serde_json::to_string(keys).expect("integers serialize");
    let rows: Vec<(i64, i64, String)> = conn
        .prepare_cached(
            "SELECT p.repo_db_id, p.number, l.links_json FROM json_each(?1) j
             CROSS JOIN pull_requests p
               ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
             JOIN issue_links l ON l.pr_pk = p.pk
             WHERE l.updated_ms = p.updated_at_ms AND p.state_fetched IS NULL",
        )
        .and_then(|mut s| {
            s.query_map([&keys], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })
        .map_err(|e| Error::cache("read which PRs' closing links are read", e))?;
    let mut out = std::collections::HashSet::new();
    for (repo, pr, json) in rows {
        if !crate::links::from_stored(&json)?.more_issues {
            out.insert((u64_of(repo, "repo ID")?, u64_of(pr, "PR number")?));
        }
    }
    for (repo, pr, more, _) in landed_closes(conn, &keys)? {
        if !more {
            out.insert((u64_of(repo, "repo ID")?, u64_of(pr, "PR number")?));
        }
    }
    Ok(out)
}

/// One landed PR's closing links as stored (#613): repo ID, number,
/// `more`, and each issue as `owner/name` and number.
type LandedCloses = (i64, i64, bool, Vec<(String, u64)>);

/// The landed sync's closing links of these PRs (#613, step 81; `keys`
/// as JSON), each as repo ID, number, `more` and its issues. Only a
/// merged PR's read (not one GitHub could not give), for its last update: at or after the stored PR row's, or any when
/// the cache holds no row of the PR.
fn landed_closes(conn: &Connection, keys: &str) -> Result<Vec<LandedCloses>> {
    let rows: Vec<(i64, i64, bool, String)> = conn
        .prepare_cached(
            "SELECT l.repo_db_id, l.pr_number, l.more, l.issues_json FROM json_each(?1) j
             CROSS JOIN landed_pr_closes l
               ON l.repo_db_id = j.value ->> 0 AND l.pr_number = j.value ->> 1
             LEFT JOIN pull_requests p
               ON p.repo_db_id = l.repo_db_id AND p.number = l.pr_number
             WHERE l.kind = 'read' AND (p.pk IS NULL OR l.updated_ms >= p.updated_at_ms)",
        )
        .and_then(|mut s| {
            s.query_map([keys], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
        })
        .map_err(|e| Error::cache("read the closing links of landed PRs", e))?;
    rows.into_iter()
        .map(|(repo, pr, more, json)| {
            let issues: Vec<(String, u64)> = serde_json::from_str(&json).map_err(|_| {
                Error::Internal("cache holds an invalid landed closing links row".into())
            })?;
            Ok((repo, pr, more, issues))
        })
        .collect()
}

/// The issues each of these merged PRs closes (`keys`: repo ID and
/// number), by the PR's repo ID and number (NEX-422: Landed's `closes
/// #n`): from the closing PRs the issue tabs read, and from merged PRs'
/// own stored closing links for their last update (`issue_links`, and
/// the landed sync's `landed_pr_closes`, #613). Each issue as
/// `owner/name` and number. Only the keys asked are read: Landed shows a
/// window of rows, not every merged PR (review of NEX-422).
pub(super) fn closes_by_pr(conn: &Connection, keys: &[(u64, u64)]) -> Result<ClosesByPr> {
    if keys.is_empty() {
        return Ok(ClosesByPr::new());
    }
    let keys = serde_json::to_string(keys).expect("integers serialize");
    // `issue_fixes` has no index on the PR: one pass over it, keeping
    // the keys asked.
    let rows: Vec<(i64, i64, String, i64)> = conn
        .prepare_cached(
            "SELECT f.pr_repo_db_id, f.pr_number, r.full_name, i.number FROM issue_fixes f
             JOIN issues i ON i.pk = f.issue_pk
             JOIN repos r ON r.repo_db_id = i.repo_db_id
             WHERE f.state = 'merged' AND i.moved_to IS NULL
               AND (f.pr_repo_db_id, f.pr_number) IN
                   (SELECT j.value ->> 0, j.value ->> 1 FROM json_each(?1) j)
             ORDER BY f.pr_repo_db_id, f.pr_number, i.number",
        )
        .and_then(|mut s| {
            s.query_map([&keys], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect()
        })
        .map_err(|e| Error::cache("read the issues merged PRs close", e))?;
    // The stored closing links of these PRs, for their last update
    // (step 54). When the fetch said open (#661), the row's `updatedAt` is
    // from before the merge: its links can be older than the PR.
    let links: Vec<(i64, i64, String)> = conn
        .prepare_cached(
            "SELECT p.repo_db_id, p.number, l.links_json FROM json_each(?1) j
             CROSS JOIN pull_requests p
               ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
             JOIN issue_links l ON l.pr_pk = p.pk
             WHERE l.updated_ms = p.updated_at_ms AND p.state = 'merged'
               AND p.state_fetched IS NULL",
        )
        .and_then(|mut s| {
            s.query_map([&keys], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })
        .map_err(|e| Error::cache("read the issues merged PRs close", e))?;
    let mut rows = rows;
    for (repo, pr, json) in links {
        for issue in crate::links::from_stored(&json)?.issues {
            rows.push((repo, pr, issue.repo, to_i64(issue.number, "issue number")?));
        }
    }
    // And the landed sync's reads of them (#613).
    for (repo, pr, _, issues) in landed_closes(conn, &keys)? {
        for (full_name, number) in issues {
            rows.push((repo, pr, full_name, to_i64(number, "issue number")?));
        }
    }
    let mut out = ClosesByPr::new();
    for (repo, pr, full_name, number) in rows {
        let key = (u64_of(repo, "repo ID")?, u64_of(pr, "PR number")?);
        let issue = (full_name, u64_of(number, "issue number")?);
        let list = out.entry(key).or_default();
        if !list
            .iter()
            .any(|(r, n)| *n == issue.1 && r.eq_ignore_ascii_case(&issue.0))
        {
            list.push(issue);
        }
    }
    Ok(out)
}
