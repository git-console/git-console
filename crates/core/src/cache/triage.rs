//! The Triage tab in the cache (NEX-424): the tables of schema step 78
//! and the viewer's decisions in `issue_triage` (step 74). Rule 78 of
//! `docs/specs/cache-schema.md`.
//!
//! A repo's read is stored as an issue tab whose key is
//! `triage:<repo_db_id>` (`issues::record_tab_with`): its issues, their
//! membership (pruned only after a complete read), its sync state, and
//! each issue's triage facts, in one transaction.

use std::collections::HashMap;

use ngt_proto::{Host, IssueId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::FetchResult;
use super::write::{execute_cached, to_i64, upsert_repo};
use crate::issues::TabFetch;
use crate::triage::{
    Act, Can, Known, Queue, RepoRead, RepoState, Row, Rules, Said, Similar, Snooze, Staged,
    StateNow, Suggestion, TriageConfig, TriageFacts, TriageRepo, Write,
};
use crate::{Error, Result};

/// The tab key of one repo's triage read.
pub fn repo_key(repo_db_id: u64) -> String {
    format!("triage:{repo_db_id}")
}

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("plain data serializes")
}

fn corrupt(what: &str) -> Error {
    Error::Internal(format!("the cache holds an invalid {what}"))
}

fn parse<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| corrupt(what))
}

/// Store the triage facts of a batch of repos, in one transaction. A
/// repo's row is replaced only by a read that started after the stored
/// one.
pub(super) fn record_repos(
    conn: &mut Connection,
    repos: &[TriageRepo],
    started: i64,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for r in repos {
        upsert_repo(&tx, &r.repo, started)?;
        execute_cached(
            &tx,
            "INSERT INTO triage_repos (repo_db_id, fetched_at_ms, permission, has_issues, archived,
               creation_policy, labels_json, labels_total, types_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (repo_db_id) DO UPDATE SET
               fetched_at_ms = excluded.fetched_at_ms, permission = excluded.permission,
               has_issues = excluded.has_issues, archived = excluded.archived,
               creation_policy = excluded.creation_policy, labels_json = excluded.labels_json,
               labels_total = excluded.labels_total, types_json = excluded.types_json
             WHERE excluded.fetched_at_ms >= fetched_at_ms",
            params![
                to_i64(r.repo.db_id, "repo ID")?,
                started,
                r.permission,
                r.has_issues,
                r.archived,
                r.creation_policy,
                json(&r.labels),
                to_i64(r.labels_total, "label count")?,
                r.issue_types.as_ref().map(json),
            ],
        )
        .map_err(|e| Error::cache("store a triage repo", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))
}

/// Store one repo's triage read in one transaction: its issues and
/// their membership as an issue tab (`triage:<repo_db_id>`), and each
/// issue's facts unless newer ones are stored.
pub(super) fn record_read(
    conn: &mut Connection,
    host: &Host,
    repo_db_id: u64,
    started: i64,
    finished: i64,
    read: &RepoRead,
) -> Result<FetchResult> {
    let fetch = TabFetch {
        tab_key: repo_key(repo_db_id),
        started_ms: started,
        finished_ms: finished,
        search: crate::issues::IssueSearch {
            issues: read.issues.iter().map(|i| i.issue.clone()).collect(),
            complete: read.complete,
            total: read.total,
            hidden: None,
            read_all: read.complete,
        },
    };
    super::issues::record_tab_with(
        conn,
        host,
        &fetch,
        &mut |tx, i, pk, _| {
            let i = &read.issues[i];
            record_facts(tx, pk, started, i.issue.updated_at_ms, &i.facts)
        },
        &mut |tx, seen| note_left(tx, &fetch.tab_key, started, seen),
    )
}

/// A whole read did not return these members: they leave, and their rows
/// are not "open" any more; closed, moved or deleted is not known (#645).
fn note_left(tx: &Connection, key: &str, started: i64, seen: &[i64]) -> Result<()> {
    let seen_json = serde_json::to_string(seen).expect("integers serialize");
    tx.execute(
        "INSERT INTO issue_state_reads (issue_pk, sync_ms, read_ms, state)
         SELECT m.issue_pk, ?2, ?2, 'left' FROM issue_members m JOIN issues i ON i.pk = m.issue_pk
         WHERE m.tab_key = ?1 AND i.state = 'open' AND i.fetched_at_ms < ?2
           AND m.issue_pk NOT IN (SELECT value FROM json_each(?3))
         ON CONFLICT (issue_pk) DO UPDATE SET
           sync_ms = excluded.sync_ms, read_ms = excluded.read_ms, state = excluded.state,
           host_updated_ms = NULL",
        params![key, started, seen_json],
    )
    .map_err(|e| Error::cache("note the issues a whole read did not return", e))?;
    Ok(())
}

/// Store one issue's facts, of its update `updated_ms`.
fn record_facts(
    tx: &Connection,
    pk: i64,
    started: i64,
    updated_ms: i64,
    f: &TriageFacts,
) -> Result<()> {
    let recent: Vec<(&str, &str)> = f
        .recent
        .iter()
        .map(|(id, body)| (id.as_str(), body.as_str()))
        .collect();
    execute_cached(
        tx,
        "INSERT INTO issue_triage_facts (issue_pk, fetched_at_ms, said_json, comments_total,
           recent_json, acts_json, acts_total, suggestions_json, can_json, locked, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (issue_pk) DO UPDATE SET
           fetched_at_ms = excluded.fetched_at_ms, said_json = excluded.said_json,
           comments_total = excluded.comments_total, recent_json = excluded.recent_json,
           acts_json = excluded.acts_json, acts_total = excluded.acts_total,
           suggestions_json = excluded.suggestions_json, can_json = excluded.can_json,
           locked = excluded.locked, updated_ms = excluded.updated_ms
         WHERE excluded.fetched_at_ms >= fetched_at_ms",
        params![
            pk,
            started,
            json(&f.said),
            to_i64(f.comments_total, "comment count")?,
            json(&recent),
            json(&f.acts),
            to_i64(f.acts_total, "event count")?,
            f.suggestions.as_ref().map(json),
            json(&f.can),
            f.locked,
            updated_ms,
        ],
    )
    .map_err(|e| Error::cache("store an issue's triage facts", e))?;
    Ok(())
}

/// Store what the host says now of issues of one repo (#645), read at
/// `read_ms` after the repo's read that started at `began`: a closed or
/// gone issue leaves the tab. The fact stays beside its row
/// (`issues::StateRead`), which a newer read of the issue ends. Nothing of a read when a newer
/// one is stored, and nothing of an issue a read has returned since. In
/// one transaction. Returns how many left.
pub(super) fn record_states(
    conn: &mut Connection,
    repo_db_id: u64,
    began: i64,
    read_ms: i64,
    states: &[(String, StateNow)],
) -> Result<usize> {
    let key = repo_key(repo_db_id);
    let repo_id = to_i64(repo_db_id, "repo ID")?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let synced: Option<i64> = tx
        .query_row(
            "SELECT last_synced_at_ms FROM sync_state WHERE scope = ?1",
            [super::issues::tab_scope(&key)],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the triage repo's state", e))?
        .flatten();
    if synced != Some(began) {
        return Ok(0);
    }
    let mut left = 0;
    for (node_id, now) in states {
        let pk: Option<i64> = tx
            .prepare_cached(
                "SELECT m.issue_pk FROM issue_members m JOIN issues i ON i.pk = m.issue_pk
                 WHERE m.tab_key = ?1 AND i.node_id = ?2 AND i.repo_db_id = ?3
                   AND i.moved_to IS NULL AND m.last_seen_ms < ?4",
            )
            .and_then(|mut s| {
                s.query_row(params![key, node_id, repo_id, began], |r| r.get(0))
                    .optional()
            })
            .map_err(|e| Error::cache("find an issue of the triage tab", e))?;
        let Some(pk) = pk else { continue };
        let (state, updated) = match *now {
            StateNow::Open { updated_at_ms } => ("open", Some(updated_at_ms)),
            StateNow::Closed { updated_at_ms } => ("closed", Some(updated_at_ms)),
            StateNow::Gone => ("gone", None),
        };
        execute_cached(
            &tx,
            "INSERT INTO issue_state_reads (issue_pk, sync_ms, read_ms, state, host_updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (issue_pk) DO UPDATE SET
               sync_ms = excluded.sync_ms, read_ms = excluded.read_ms, state = excluded.state,
               host_updated_ms = excluded.host_updated_ms",
            params![pk, began, read_ms, state, updated],
        )
        .map_err(|e| Error::cache("store an issue's state", e))?;
        if state != "open" {
            left += execute_cached(
                &tx,
                "DELETE FROM issue_members WHERE tab_key = ?1 AND issue_pk = ?2",
                params![key, pk],
            )
            .map_err(|e| Error::cache("remove a triage row", e))?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(left)
}

/// What ngt knows of one member of a triage repo, and when it last read
/// that it is open. `synced`: the repo's last good read. With none yet, no
/// read can have missed the member.
fn known_of(m: &Member, synced: Option<i64>, issue_updated: i64) -> (Known, i64) {
    // The facts are of the issue's newest update the cache holds: a later
    // read of the issue alone moves its row, never its facts. Facts with
    // no update time of their own (before schema step 87) are not known
    // to be.
    let current = |updated: i64| m.facts_updated_ms.is_some_and(|f| f >= updated);
    let of = |updated: i64| {
        if current(updated) {
            Known::Current
        } else {
            Known::Changed
        }
    };
    // A time far after the read is from before the clock went back.
    let seen = synced
        .is_none_or(|at| m.last_seen_ms >= at && m.last_seen_ms - at <= crate::time::CLOCK_STEP_MS);
    if seen {
        return (of(issue_updated), m.last_seen_ms);
    }
    match m.open {
        Some(o) if synced.is_none_or(|at| o.sync_ms >= at) => {
            (of(issue_updated.max(o.updated_ms)), o.read_ms)
        }
        open => (
            Known::NotRead,
            open.map_or(m.last_seen_ms, |o| o.read_ms.max(m.last_seen_ms)),
        ),
    }
}

/// Members of repo `repo_db_id` that no read returned and no state read
/// found open in the `retention` before its last good read: rows that wait
/// on nobody in a repo that is never read whole, which nothing else
/// removes (review of #655). Only for a sync that read the state of every
/// row the queue shows (`triage::read_unseen`): then each of those has a
/// newer read, and only rows the queue does not show are left here. A row
/// with a decision stays. Returns how many went.
pub(super) fn forget_unseen(
    conn: &Connection,
    repo_db_id: u64,
    retention_ms: i64,
) -> Result<usize> {
    conn.execute(
        "DELETE FROM issue_members
         WHERE tab_key = ?2
           AND max(last_seen_ms, coalesce(
                 (SELECT s.sync_ms FROM issue_state_reads s
                  WHERE s.issue_pk = issue_members.issue_pk AND s.state = 'open'), 0))
               < (SELECT y.last_synced_at_ms FROM sync_state y
                  WHERE y.scope = 'issues:' || ?2) - ?1
           AND NOT EXISTS (SELECT 1 FROM issue_triage d
                           JOIN issues i ON i.pk = issue_members.issue_pk
                           WHERE d.kind IN ('staged', 'sending')
                             AND d.issue_id GLOB '*:' || i.repo_db_id || ':' || i.number)",
        params![retention_ms, repo_key(repo_db_id)],
    )
    .map_err(|e| Error::cache("forget triage rows not seen for long", e))
}

/// What a sync found of the repos it looked at, after every batch was read
/// whole.
#[derive(Debug, Clone, Default)]
pub struct Looked {
    /// The host has no such repo for the token.
    pub gone: Vec<u64>,
    /// Read, and the viewer cannot triage it (`RepoNow::lost`).
    pub lost: Vec<u64>,
    /// Read, and the viewer triages it.
    pub triaged: Vec<u64>,
    /// Every repo the sync looked at; `None`: it may have missed one (a
    /// config repo that was not found), so no repo is "not looked at".
    pub all: Option<Vec<u64>>,
}

/// Forget the triage reads of the repos that are lost, or not looked at
/// any more (#645), in one transaction. One sync can be wrong about that
/// (an answer, a narrower token, a world that lapsed while the user was
/// away, a clock jump, another config directory), and a cut read never
/// gives old rows back. So a repo is first marked (`meta`, key
/// `triage_lost:<id>`); the mark goes when a sync finds it triaged again.
/// Its members and its sync go only when the mark and its last good read
/// are both older than `retention`. Until then the queue shows none of its
/// rows: it is not among the repos asked for, or its stored facts say that
/// the viewer cannot triage it. A repo with no members and no sync gets no
/// mark. The stored facts of a repo that is gone
/// leave at once (nothing is known of it now), those of one not looked at
/// with its rows; those of a lost one stay, the sync just read them. The
/// issues stay until the daily prune finds them in no tab; the viewer's
/// decisions stay. Returns how many members went.
pub(super) fn forget(
    conn: &mut Connection,
    now_ms: i64,
    retention_ms: i64,
    looked: &Looked,
) -> Result<usize> {
    let fail = |what: &str| {
        let what = what.to_owned();
        move |e| Error::cache(what, e)
    };
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    // Which repos GitHub did not find at this sync (`RepoState::gone`).
    let gone: Vec<String> = (looked.gone.iter())
        .map(|id| format!("triage_gone:{id}"))
        .collect();
    let gone = serde_json::to_string(&gone).map_err(|e| Error::Internal(e.to_string()))?;
    tx.execute(
        "DELETE FROM meta WHERE key GLOB 'triage_gone:*'
           AND key NOT IN (SELECT value FROM json_each(?1))",
        [&gone],
    )
    .and_then(|_| {
        tx.execute(
            "INSERT OR IGNORE INTO meta (key, value)
             SELECT value, CAST(?2 AS TEXT) FROM json_each(?1)",
            params![gone, now_ms],
        )
    })
    .map_err(fail("mark the repos not found"))?;
    let stored: Vec<i64> = tx
        .prepare_cached(
            "SELECT CAST(substr(tab_key, 8) AS INTEGER) FROM issue_members
               WHERE tab_key GLOB 'triage:[0-9]*'
             UNION SELECT CAST(substr(scope, 15) AS INTEGER) FROM sync_state
               WHERE scope GLOB 'issues:triage:[0-9]*'
             UNION SELECT repo_db_id FROM triage_repos",
        )
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .map_err(fail("read the triage repos stored"))?;
    let all = looked.all.as_ref().filter(|a| !a.is_empty());
    let mut members = 0;
    for id in stored {
        let is = |list: &[u64]| list.iter().any(|x| i64::try_from(*x) == Ok(id));
        let mark = format!("triage_lost:{id}");
        if is(&looked.triaged) {
            tx.execute("DELETE FROM meta WHERE key = ?1", [&mark])
                .map_err(fail("unmark a triage repo"))?;
            continue;
        }
        let gone = is(&looked.gone);
        let unlooked = all.is_some_and(|a| !is(a));
        if !(gone || unlooked || is(&looked.lost)) {
            continue;
        }
        if gone {
            tx.execute("DELETE FROM triage_repos WHERE repo_db_id = ?1", [id])
                .map_err(fail("forget a gone repo's triage facts"))?;
        }
        let key = format!("triage:{id}");
        let scope = super::issues::tab_scope(&key);
        let synced: Option<i64> = tx
            .query_row(
                "SELECT last_synced_at_ms FROM sync_state WHERE scope = ?1",
                [&scope],
                |r| r.get(0),
            )
            .optional()
            .map_err(fail("read the triage repo's state"))?
            .flatten();
        let old = |at: i64| now_ms - at > retention_ms;
        // Nothing to forget later: no mark. The facts of a repo that is not
        // looked at leave by their own age.
        let rows: bool = tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM issue_members WHERE tab_key = ?1)
                     OR EXISTS (SELECT 1 FROM sync_state WHERE scope = ?2)",
                [&key, &scope],
                |r| r.get(0),
            )
            .map_err(fail("read whether a triage repo has rows"))?;
        if !rows {
            if unlooked {
                tx.execute(
                    "DELETE FROM triage_repos WHERE repo_db_id = ?1 AND fetched_at_ms < ?2",
                    params![id, now_ms - retention_ms],
                )
                .map_err(fail("forget old triage facts"))?;
            }
            continue;
        }
        // A mark after now is from before a clock step: it counts again.
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, CAST(?2 AS TEXT))
             ON CONFLICT (key) DO UPDATE SET value = excluded.value
               WHERE CAST(value AS INTEGER) > ?2",
            params![mark, now_ms],
        )
        .map_err(fail("mark a lost triage repo"))?;
        let since: i64 = tx
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?1",
                [&mark],
                |r| r.get(0),
            )
            .map_err(fail("read since when a triage repo is lost"))?;
        if !old(since) || synced.is_some_and(|at| !old(at)) {
            continue;
        }
        members += tx
            .execute("DELETE FROM issue_members WHERE tab_key = ?1", [&key])
            .map_err(fail("forget triage rows"))?;
        tx.execute("DELETE FROM sync_state WHERE scope = ?1", [&scope])
            .map_err(fail("forget a triage sync"))?;
        if unlooked {
            tx.execute("DELETE FROM triage_repos WHERE repo_db_id = ?1", [id])
                .map_err(fail("forget triage facts"))?;
        }
        tx.execute("DELETE FROM meta WHERE key = ?1", [&mark])
            .map_err(fail("unmark a triage repo"))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(members)
}

/// The stored triage facts of repos `ids`, with each repo's tab sync.
fn repo_states(
    conn: &Connection,
    ids: &[u64],
    config: &TriageConfig,
) -> Result<Vec<(RepoState, Option<TriageRepo>)>> {
    let mut out = Vec::with_capacity(ids.len());
    let mut stmt = conn
        .prepare_cached(
            "SELECT r.full_name, r.is_private, r.node_id, t.permission, t.has_issues, t.archived,
                    t.creation_policy, t.labels_json, t.labels_total, t.types_json,
                    (SELECT count(*) FROM issue_members m WHERE m.tab_key = 'triage:' || r.repo_db_id),
                    EXISTS (SELECT 1 FROM meta WHERE key = 'triage_gone:' || r.repo_db_id)
             FROM repos r LEFT JOIN triage_repos t ON t.repo_db_id = r.repo_db_id
             WHERE r.repo_db_id = ?1",
        )
        .map_err(|e| Error::cache("read triage repos", e))?;
    type RawRepo = (
        String,
        bool,
        String,
        Option<String>,
        Option<bool>,
        Option<bool>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        i64,
        bool,
    );
    for &id in ids {
        let raw: Option<RawRepo> = stmt
            .query_row([to_i64(id, "repo ID")?], |r| {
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
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                ))
            })
            .optional()
            .map_err(|e| Error::cache("read a triage repo", e))?;
        let Some((
            name,
            private,
            node_id,
            permission,
            issues,
            archived,
            policy,
            labels,
            total,
            types,
            stored,
            gone,
        )) = raw
        else {
            continue;
        };
        let sync = super::read::sync_status_of(conn, &super::issues::tab_scope(&repo_key(id)))?;
        let read = match (issues, archived, labels, total) {
            (Some(has_issues), Some(archived), Some(labels), Some(total)) => Some(TriageRepo {
                repo: super::RepoRecord {
                    db_id: id,
                    node_id,
                    full_name: name.clone(),
                    is_private: private,
                },
                permission: permission.clone(),
                has_issues,
                archived,
                creation_policy: policy.clone(),
                labels: parse(&labels, "triage repo labels")?,
                labels_total: u64::try_from(total).map_err(|_| corrupt("label count"))?,
                issue_types: types
                    .as_deref()
                    .map(|t| parse(t, "triage repo types"))
                    .transpose()?,
            }),
            _ => None,
        };
        let rules = read.as_ref().map(|r| Rules::of(config, r, None));
        out.push((
            RepoState {
                full_name: name,
                repo_db_id: id,
                private,
                permission,
                gone,
                triaged: read.as_ref().is_some_and(TriageRepo::triaged),
                creation_policy: policy,
                sync,
                stored: usize::try_from(stored).unwrap_or(0),
                intake: rules.as_ref().and_then(|r| r.intake.clone()),
                needs_info: rules.as_ref().and_then(|r| r.needs_info.clone()),
                intake_unknown: rules.as_ref().is_none_or(|r| r.intake_unknown),
                needs_info_unknown: rules.as_ref().is_none_or(|r| r.needs_info_unknown),
                labels: read.as_ref().map(|r| r.labels.clone()).unwrap_or_default(),
                labels_total: read.as_ref().map_or(0, |r| r.labels_total),
                issue_types: read.as_ref().and_then(|r| r.issue_types.clone()),
            },
            read,
        ));
    }
    Ok(out)
}

/// One member of a triage repo's tab: its facts, and how it was last
/// read.
struct Member {
    facts: TriageFacts,
    facts_at_ms: i64,
    /// The issue's `updatedAt` as the facts' read saw it; `None`: stored
    /// before schema step 87.
    facts_updated_ms: Option<i64>,
    last_seen_ms: i64,
    /// The last state read, when it found it open.
    open: Option<OpenRead>,
}

/// A state read that found an issue open: when its repo's read started,
/// when it was read, and the host's `updatedAt`.
#[derive(Clone, Copy)]
struct OpenRead {
    sync_ms: i64,
    read_ms: i64,
    updated_ms: i64,
}

/// The members of tab `key` that have triage facts, by issue number.
fn facts_of(conn: &Connection, key: &str) -> Result<HashMap<u64, Member>> {
    members(
        conn,
        "JOIN issue_members m ON m.issue_pk = i.pk WHERE m.tab_key = ?1",
        [key],
    )
}

/// Issue `id`'s triage facts, also when it is in no tab any more.
fn facts_of_issue(conn: &Connection, id: &IssueId) -> Result<Option<TriageFacts>> {
    let found = members(
        conn,
        "JOIN (SELECT 0 AS last_seen_ms) m WHERE i.repo_db_id = ?1 AND i.number = ?2",
        params![
            to_i64(id.repo_db_id, "repo ID")?,
            to_i64(id.number, "issue number")?
        ],
    )?;
    Ok(found.into_values().next().map(|m| m.facts))
}

/// The issues with triage facts that `tail` (a join of `m` and a WHERE)
/// keeps, by issue number.
fn members(
    conn: &Connection,
    tail: &str,
    values: impl rusqlite::Params,
) -> Result<HashMap<u64, Member>> {
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT i.number, f.fetched_at_ms, f.said_json, f.comments_total, f.recent_json,
                    f.acts_json, f.acts_total, f.suggestions_json, f.can_json, f.locked,
                    f.updated_ms, m.last_seen_ms, s.sync_ms, s.read_ms, s.host_updated_ms
             FROM issues i
             JOIN issue_triage_facts f ON f.issue_pk = i.pk
             LEFT JOIN issue_state_reads s ON s.issue_pk = i.pk AND s.state = 'open'
             {tail}"
        ))
        .map_err(|e| Error::cache("read triage facts", e))?;
    type Raw = (
        (
            i64,
            i64,
            String,
            i64,
            String,
            String,
            i64,
            Option<String>,
            String,
            bool,
        ),
        (Option<i64>, i64, Option<i64>, Option<i64>, Option<i64>),
    );
    let rows: Vec<Raw> = stmt
        .query_map(values, |r| {
            Ok((
                (
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ),
                (r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?),
            ))
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read triage facts", e))?;
    let count = |n: i64, what: &str| u64::try_from(n).map_err(|_| corrupt(what));
    let mut out = HashMap::with_capacity(rows.len());
    for (
        (number, at, said, total, recent, acts, acts_total, suggestions, can, locked),
        (facts_updated_ms, last_seen_ms, sync_ms, read_ms, updated_ms),
    ) in rows
    {
        let recent: Vec<(String, String)> = parse(&recent, "triage comment texts")?;
        let facts = TriageFacts {
            said: parse::<Vec<Said>>(&said, "triage comments")?,
            comments_total: count(total, "comment count")?,
            recent,
            acts: parse::<Vec<Act>>(&acts, "triage events")?,
            acts_total: count(acts_total, "event count")?,
            suggestions: suggestions
                .as_deref()
                .map(|s| parse::<Vec<Suggestion>>(s, "triage suggestions"))
                .transpose()?,
            can: parse::<Can>(&can, "triage permissions")?,
            locked,
        };
        out.insert(
            count(number, "issue number")?,
            Member {
                facts,
                facts_at_ms: at,
                facts_updated_ms,
                last_seen_ms,
                open: match (sync_ms, read_ms, updated_ms) {
                    (Some(sync_ms), Some(read_ms), Some(updated_ms)) => Some(OpenRead {
                        sync_ms,
                        read_ms,
                        updated_ms,
                    }),
                    _ => None,
                },
            },
        );
    }
    Ok(out)
}

/// Every staged decision, in the order decided. Not the decisions a
/// send claimed (`sending`): those are `sending`'s.
pub(super) fn staged(conn: &Connection, host: &Host) -> Result<Vec<Staged>> {
    decisions(conn, host, "staged")
}

/// The decisions a send claimed and has not given back (review of
/// #610): being sent now, or left by a send that stopped (a crash, a
/// quit) after a write may have gone out. Never sent again by itself.
pub(super) fn sending(conn: &Connection, host: &Host) -> Result<Vec<Staged>> {
    decisions(conn, host, "sending")
}

fn decisions(conn: &Connection, host: &Host, kind: &str) -> Result<Vec<Staged>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT issue_id, seq, decided_at_ms, fingerprint, writes_json FROM issue_triage
             WHERE kind = ?1 ORDER BY seq",
        )
        .map_err(|e| Error::cache("read staged decisions", e))?;
    let rows: Vec<(String, i64, i64, Option<String>, String)> = stmt
        .query_map([kind], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read staged decisions", e))?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, seq, at, seen, writes) in rows {
        let Ok(issue) = id.parse::<IssueId>() else {
            return Err(corrupt("staged issue ID"));
        };
        // Another host's decision is another account's.
        if issue.host != *host {
            continue;
        }
        let stored: Vec<StoredWrite> = parse(&writes, "staged writes")?;
        out.push(Staged {
            issue,
            seq,
            decided_at_ms: at,
            seen_updated: seen.unwrap_or_default(),
            leaves: (stored.iter())
                .filter(|w| !w.leaves.is_empty())
                .map(|w| (w.write.clone(), w.leaves.clone()))
                .collect(),
            writes: stored.into_iter().map(|w| w.write).collect(),
            sending: kind == "sending",
        });
    }
    Ok(out)
}

fn snoozes(conn: &Connection) -> Result<Vec<Snooze>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT issue_id, until_ms, fingerprint FROM issue_triage WHERE kind = 'snooze'",
        )
        .map_err(|e| Error::cache("read snoozes", e))?;
    let rows: Vec<(String, i64, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read snoozes", e))?;
    rows.into_iter()
        .map(|(id, until, activity)| {
            Ok(Snooze {
                issue: id.parse().map_err(|_| corrupt("snoozed issue ID"))?,
                until_ms: until,
                activity: activity.unwrap_or_default(),
            })
        })
        .collect()
}

fn asks(conn: &Connection) -> Result<HashMap<String, i64>> {
    let mut stmt = conn
        .prepare_cached("SELECT issue_id, asked_at_ms FROM issue_triage_asked")
        .map_err(|e| Error::cache("read asks", e))?;
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read asks", e))
}

/// What the queue's read needs besides the cache: the repos to show (my
/// world and the config, by ID, without the skipped), the config, the
/// viewer and the time.
#[derive(Debug, Clone)]
pub struct QueueAsk {
    pub repos: Vec<u64>,
    /// Repos the config names that GitHub did not find, or that are not
    /// in the cache: they count `?`.
    pub unknown: usize,
    pub config: TriageConfig,
    pub viewer: Option<String>,
    pub now_ms: i64,
}

/// The rows of each triaged repo of `ask` as stored, judged by the queue
/// rule (`triage::judge`), and the repos, with the newest good read.
struct Judged {
    rows: Vec<Row>,
    repos: Vec<RepoState>,
    /// Repos not read yet.
    unread: usize,
    synced_at_ms: Option<i64>,
}

fn judged(conn: &Connection, host: &Host, ask: &QueueAsk) -> Result<Judged> {
    let staged = staged(conn, host)?;
    let sending = sending(conn, host)?;
    let asked = asks(conn)?;
    let states = repo_states(conn, &ask.repos, &ask.config)?;
    let mut out = Judged {
        rows: Vec::new(),
        unread: states.iter().filter(|(_, read)| read.is_none()).count(),
        repos: Vec::with_capacity(states.len()),
        synced_at_ms: None,
    };
    for (state, read) in states {
        let synced = state.sync.as_ref().and_then(|s| s.last_synced_at_ms);
        if let Some(at) = synced {
            out.synced_at_ms = Some(out.synced_at_ms.map_or(at, |s| s.max(at)));
        }
        let (Some(read), true) = (read, state.triaged) else {
            out.repos.push(state);
            continue;
        };
        let rules = Rules::of(&ask.config, &read, ask.viewer.as_deref());
        let key = repo_key(state.repo_db_id);
        let mut members = facts_of(conn, &key)?;
        let issues = super::issues::read_issues(
            conn,
            host,
            "JOIN issue_members m ON m.issue_pk = i.pk AND m.tab_key = ?1
             WHERE i.state = 'open' AND i.moved_to IS NULL
             ORDER BY i.updated_at_ms DESC, i.pk",
            [&key],
            true,
        )?;
        for issue in issues {
            let Some(m) = members.remove(&issue.record.number) else {
                continue;
            };
            let (known, open_at_ms) = known_of(&m, synced, issue.record.updated_at_ms);
            let f = m.facts;
            let id = issue.id.to_string();
            let judged = crate::triage::judge(
                &issue.record,
                &f,
                &rules,
                asked.get(&id).copied(),
                ask.now_ms,
            );
            let tags = crate::triage::tags(&issue.record, &f);
            // A staged decision, else one a send claimed: it shows apart
            // ("may have gone out"), never as staged.
            let staged = staged
                .iter()
                .chain(&sending)
                .find(|s| s.issue == issue.id)
                .cloned();
            out.rows.push(Row {
                issue,
                facts: f,
                judged,
                tags,
                similar: Vec::new(),
                staged,
                facts_at_ms: m.facts_at_ms,
                known,
                open_at_ms,
            });
        }
        out.repos.push(state);
    }
    Ok(out)
}

/// The rows of the decisions (staged, or claimed by a send) that no row
/// of `rows` shows: their issue left the queue (it closed, moved or was
/// deleted), or its repo is not looked at. They stay on screen: a claimed
/// one is the only sign that a write may have gone out (review of #655).
/// And how many the cache holds no issue for.
fn decided(
    conn: &Connection,
    host: &Host,
    ask: &QueueAsk,
    rows: &[Row],
) -> Result<(Vec<Row>, usize)> {
    let mut out = Vec::new();
    let mut not_shown = 0;
    let decisions = staged(conn, host)?.into_iter().chain(sending(conn, host)?);
    for d in decisions {
        if rows.iter().chain(&out).any(|r: &Row| r.issue.id == d.issue) {
            continue;
        }
        let issue = super::issues::read_issues(
            conn,
            host,
            "WHERE i.repo_db_id = ?1 AND i.number = ?2",
            params![
                to_i64(d.issue.repo_db_id, "repo ID")?,
                to_i64(d.issue.number, "issue number")?
            ],
            true,
        )?
        .pop();
        let Some(issue) = issue else {
            not_shown += 1;
            continue;
        };
        let facts = match facts_of_issue(conn, &issue.id)? {
            Some(f) => f,
            // No facts read: more comments and events than read.
            None => TriageFacts {
                said: Vec::new(),
                comments_total: issue.record.comments_total.unwrap_or(0).max(1),
                recent: Vec::new(),
                acts: Vec::new(),
                acts_total: 1,
                suggestions: None,
                can: Can::default(),
                locked: false,
            },
        };
        let known = if issue.standing() == crate::issues::Standing::Open && issue.moved_to.is_none()
        {
            Known::NotRead
        } else {
            Known::Left
        };
        out.push(Row {
            judged: crate::triage::judge(
                &issue.record,
                &facts,
                &Rules::default(),
                None,
                ask.now_ms,
            ),
            tags: crate::triage::tags(&issue.record, &facts),
            similar: Vec::new(),
            staged: Some(d),
            facts_at_ms: issue.fetched_at_ms,
            known,
            open_at_ms: issue.fetched_at_ms,
            issue,
            facts,
        });
    }
    Ok((out, not_shown))
}

/// The node IDs of the rows the queue shows whose state the last read of
/// their repo did not give (#645): the longest not read first, at most
/// `UNSEEN_MAX`. Rows that wait on nobody are not shown, so they cost no
/// read.
pub(super) fn unseen(conn: &Connection, host: &Host, ask: &QueueAsk) -> Result<Vec<String>> {
    let mut rows: Vec<Row> = judged(conn, host, ask)?
        .rows
        .into_iter()
        .filter(|r| {
            r.known == Known::NotRead
                && (r.staged.is_some()
                    || r.judged.lane.is_some()
                    || r.judged.on_reporter_ms.is_some())
        })
        .collect();
    rows.sort_by_key(|r| (r.open_at_ms, r.issue.record.number));
    Ok(rows
        .into_iter()
        .take(crate::triage::UNSEEN_MAX)
        .map(|r| r.issue.record.node_id)
        .collect())
}

/// The Triage tab as stored: each triaged repo's open issues judged by
/// the queue rule, in lanes.
pub(super) fn queue(conn: &Connection, host: &Host, ask: &QueueAsk) -> Result<Queue> {
    let snoozes = snoozes(conn)?;
    let Judged {
        mut rows,
        repos,
        unread,
        synced_at_ms,
    } = judged(conn, host, ask)?;
    let (decided, decisions_not_shown) = decided(conn, host, ask, &rows)?;
    rows.extend(decided);
    let (mut lanes, on_reporter, on_reporter_unknown, snoozed) =
        crate::triage::lanes(rows, &snoozes, ask.now_ms);
    // A similar title of the same repo, for the rows that wait: a hint
    // in WHY, never "duplicate".
    for (_, rows) in &mut lanes {
        for row in rows.iter_mut() {
            row.similar = similar(conn, host, &row.issue.id, &row.issue.record.title)?;
            if let Some(first) = row.similar.first() {
                row.tags.push(crate::triage::Tag::Similar {
                    number: first.number,
                });
            }
        }
    }
    Ok(Queue {
        lanes,
        on_reporter,
        on_reporter_unknown,
        decisions_not_shown,
        snoozed,
        unknown_repos: ask.unknown + unread,
        repos,
        synced_at_ms,
        sync: super::read::sync_status_of(conn, &super::issues::tab_scope(crate::triage::TAB_KEY))?,
        warn_ms: ask.config.warn_ms(),
        alert_ms: ask.config.alert_ms(),
        window_ms: ask.config.window_ms(),
    })
}

/// Words that say nothing of what an issue is about.
const COMMON: &[&str] = &[
    "about", "after", "also", "been", "being", "cannot", "could", "does", "doesn", "from", "have",
    "into", "issue", "just", "like", "make", "more", "need", "only", "should", "some", "than",
    "that", "their", "them", "then", "there", "these", "they", "this", "when", "where", "which",
    "while", "will", "with", "without", "would", "your", "feature", "request", "support", "error",
    "using", "work", "working", "works", "fails", "failed",
];

/// The title's words that can say what it is about: letters and digits,
/// 4 or more, lower case, no common word.
fn words(title: &str) -> Vec<String> {
    let mut out: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .filter(|w| !COMMON.contains(&w.as_str()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Stored issues of the same repo whose titles share at least two words
/// with this title (or every word of a short one), best first, at most
/// `SIMILAR`. From the cache's search index only.
pub(super) fn similar(
    conn: &Connection,
    host: &Host,
    id: &IssueId,
    title: &str,
) -> Result<Vec<Similar>> {
    let mine = words(title);
    if mine.is_empty() {
        return Ok(Vec::new());
    }
    let need = mine.len().min(2);
    let query = format!(
        "title : ({})",
        mine.iter()
            .map(|w| format!("\"{}\"", w.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ")
    );
    let mut stmt = conn
        .prepare_cached(
            "SELECT i.number, i.title, i.state, i.state_reason, i.updated_at_ms, r.full_name,
                    i.fetched_at_ms, s.state, s.read_ms, s.host_updated_ms,
                    max(i.fetched_at_ms, coalesce(m.last_seen_ms, 0),
                        CASE WHEN s.state = 'open' THEN s.sync_ms ELSE 0 END)
                      >= coalesce((SELECT y.last_synced_at_ms FROM sync_state y
                                   WHERE y.scope = 'issues:triage:' || i.repo_db_id), 0)
             FROM issue_fts f JOIN issues i ON i.pk = f.rowid
             JOIN repos r ON r.repo_db_id = i.repo_db_id
             LEFT JOIN issue_state_reads s ON s.issue_pk = i.pk
             LEFT JOIN issue_members m
               ON m.issue_pk = i.pk AND m.tab_key = 'triage:' || i.repo_db_id
             WHERE issue_fts MATCH ?1 AND i.repo_db_id = ?2 AND i.number <> ?3
               AND i.moved_to IS NULL
             ORDER BY bm25(issue_fts) LIMIT 20",
        )
        .map_err(|e| Error::cache("find similar issues", e))?;
    struct Found {
        number: i64,
        title: String,
        state: String,
        reason: Option<String>,
        updated: i64,
        full_name: String,
        fetched: i64,
        said: (Option<String>, Option<i64>, Option<i64>),
        seen: bool,
    }
    let rows: Vec<Found> = stmt
        .query_map(
            params![
                query,
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "issue number")?
            ],
            |r| {
                Ok(Found {
                    number: r.get(0)?,
                    title: r.get(1)?,
                    state: r.get(2)?,
                    reason: r.get(3)?,
                    updated: r.get(4)?,
                    full_name: r.get(5)?,
                    fetched: r.get(6)?,
                    said: (r.get(7)?, r.get(8)?, r.get(9)?),
                    seen: r.get(10)?,
                })
            },
        )
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("find similar issues", e))?;
    let mut out = Vec::new();
    for f in rows {
        let theirs = words(&f.title);
        let shared = mine.iter().filter(|w| theirs.contains(w)).count();
        if shared < need {
            continue;
        }
        let number = u64::try_from(f.number).map_err(|_| corrupt("issue number"))?;
        let (said, read, host_updated) = &f.said;
        let said = super::issues::state_read(
            said.as_deref(),
            *read,
            *host_updated,
            f.state == "open",
            f.updated,
            f.fetched,
        );
        out.push(Similar {
            id: IssueId {
                host: host.clone(),
                repo_db_id: id.repo_db_id,
                number,
            },
            full_name: f.full_name,
            number,
            title: f.title,
            standing: match (f.state.as_str(), f.reason.as_deref(), said) {
                (_, _, Some(s)) if s.said == super::issues::SaidNow::Closed => "closed",
                // Closed, moved, deleted, or a row the repo's last read
                // did not reach: never "open".
                (_, _, Some(_)) => "open or closed not known",
                ("open", _, None) if !f.seen => "open or closed not known",
                ("open", _, None) => "open",
                (_, Some("COMPLETED"), _) => "closed \u{b7} done",
                (_, Some("NOT_PLANNED"), _) => "closed \u{b7} not planned",
                (_, Some("DUPLICATE"), _) => "closed \u{b7} duplicate",
                _ => "closed",
            },
            updated_at_ms: f.updated,
        });
        if out.len() == crate::triage::SIMILAR {
            break;
        }
    }
    Ok(out)
}

/// Run `write` so that what it commits outlasts a power loss (#645): with
/// `synchronous = NORMAL` a commit in WAL mode is not synced, and the last
/// ones can be lost. `FULL` syncs the WAL at each commit (and with it every
/// commit before); on macOS only `fullfsync` makes the drive write it out.
/// Both go back to the connection's own values in every path.
pub(super) fn durable<T>(
    conn: &mut Connection,
    write: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    let full = Full(conn);
    // SQLite refuses the change inside a transaction. Read back too: a
    // write that is not durable must not run as if it were.
    full.0
        .execute_batch("PRAGMA fullfsync = ON; PRAGMA synchronous = FULL;")
        .map_err(|e| Error::cache("set durable writes", e))?;
    let level: i64 = full
        .0
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .map_err(|e| Error::cache("read the durability", e))?;
    if level != 2 {
        return Err(Error::Internal(format!(
            "durable writes are not on: synchronous is {level}"
        )));
    }
    write(full.0)
}

/// A connection whose commits are durable until it is dropped.
struct Full<'a>(&'a mut Connection);

impl Drop for Full<'_> {
    fn drop(&mut self) {
        // A failure leaves the safe side: slower, never less durable.
        if let Err(e) = (self.0).execute_batch(super::USUAL_DURABILITY) {
            tracing::warn!(
                "cannot end durable writes: {}",
                Error::cache("end durable writes", e).log_text()
            );
        }
    }
}

/// One write of `writes_json`: the write's own fields, and `leaves` beside
/// them, which an ngt from before #747 does not read.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StoredWrite {
    #[serde(flatten)]
    write: Write,
    #[serde(
        default,
        deserialize_with = "leaves_or_none",
        skip_serializing_if = "Vec::is_empty"
    )]
    leaves: Vec<String>,
}

/// Another shape (a newer ngt's) is no `leaves`: it must not make the
/// decision unreadable.
fn leaves_or_none<'de, D>(d: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let any = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(any).unwrap_or_default())
}

fn stored_writes(writes: &[Write], leaves: &[(Write, Vec<String>)]) -> String {
    let stored: Vec<StoredWrite> = (writes.iter())
        .map(|w| StoredWrite {
            write: w.clone(),
            leaves: (leaves.iter())
                .find(|(of, _)| of == w)
                .map(|(_, l)| l.clone())
                .unwrap_or_default(),
        })
        .collect();
    json(&stored)
}

/// Stage each of `items` as one decision, all in one transaction (a batch
/// of 300 marked rows is one synced commit): it replaces the issue's staged
/// decision, if any, and takes the next place. With `leaves` the writes are
/// an inverse. A write the replaced decision held keeps what it leaves.
/// Returns the decision each replaced, for undo, in the order given.
pub(super) fn stage(
    conn: &mut Connection,
    host: &Host,
    items: &[crate::triage::Stage],
    now_ms: i64,
) -> Result<Vec<Option<Staged>>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let mut staged: HashMap<IssueId, Staged> = (staged(&tx, host)?.into_iter())
        .map(|s| (s.issue.clone(), s))
        .collect();
    let mut replaced = Vec::with_capacity(items.len());
    for item in items {
        if item.writes.is_empty() {
            return Err(Error::Internal("a staged decision without a write".into()));
        }
        let before = staged.remove(&item.id);
        let leaves: Vec<(Write, Vec<String>)> = match &item.leaves[..] {
            [] => before.iter().flat_map(|s| s.leaves.clone()).collect(),
            leaves => (item.writes.iter())
                .map(|w| (w.clone(), leaves.to_vec()))
                .collect(),
        };
        let id = item.id.to_string();
        tx.execute(
            "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, fingerprint, writes_json)
             VALUES (?1, 'staged', (SELECT coalesce(max(seq), 0) + 1 FROM issue_triage), ?2, ?3, ?4)
             ON CONFLICT (issue_id, kind) DO UPDATE SET
               seq = excluded.seq, decided_at_ms = excluded.decided_at_ms,
               fingerprint = excluded.fingerprint, writes_json = excluded.writes_json",
            params![
                id,
                now_ms,
                item.seen_updated,
                stored_writes(&item.writes, &leaves)
            ],
        )
        .map_err(|e| Error::cache("stage a decision", e))?;
        // A staged issue is not snoozed: the user decided on it. A new
        // decision also replaces one a send left behind (`sending`): the
        // user saw it may have gone out, and decided again.
        tx.execute(
            "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind IN ('snooze', 'sending')",
            [id],
        )
        .map_err(|e| Error::cache("end a snooze", e))?;
        replaced.push(before);
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(replaced)
}

/// Take back each issue's staged decision (or drop one a send left behind),
/// and put its `restore` back in its place as staged (undo of a replace or
/// a drop), all in one transaction. A decision a send claimed (`sending`)
/// is never put back as staged: some of it may have gone out, and a send
/// would repeat it (review of #610).
pub(super) fn unstage(conn: &mut Connection, items: &[(IssueId, Option<Staged>)]) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for (id, restore) in items {
        tx.execute(
            "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind IN ('staged', 'sending')",
            [id.to_string()],
        )
        .map_err(|e| Error::cache("take back a decision", e))?;
        let Some(s) = restore.as_ref().filter(|s| !s.sending) else {
            continue;
        };
        tx.execute(
            "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, fingerprint, writes_json)
             VALUES (?1, 'staged', ?2, ?3, ?4, ?5)",
            params![
                s.issue.to_string(),
                s.seq,
                s.decided_at_ms,
                s.seen_updated,
                stored_writes(&s.writes, &s.leaves)
            ],
        )
        .map_err(|e| Error::cache("restore a decision", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))
}

/// Claim issue `id`'s staged decision `seq` (decided at `decided_at_ms`)
/// for a send, before its first write (review of #610): it becomes
/// `sending` in one statement, so of two sends (two ngt on one cache)
/// only one gets it. `false`: it is not staged as planned any more (sent,
/// claimed, dropped or decided again), or a decision of the issue a send
/// left behind is still there: nothing may be sent.
pub(super) fn claim(
    conn: &mut Connection,
    id: &IssueId,
    seq: i64,
    decided_at_ms: i64,
) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE issue_triage SET kind = 'sending'
             WHERE issue_id = ?1 AND kind = 'staged' AND seq = ?2 AND decided_at_ms = ?3
               AND NOT EXISTS (SELECT 1 FROM issue_triage
                               WHERE issue_id = ?1 AND kind = 'sending')",
            params![id.to_string(), seq, decided_at_ms],
        )
        .map_err(|e| Error::cache("claim a decision", e))?;
    Ok(changed == 1)
}

/// The send of claimed decision `seq` ended. `applied`: a write of it
/// went out, or may have: it leaves for good. Else it is staged again,
/// unless the user decided again meanwhile (that decision stays).
pub(super) fn release(conn: &mut Connection, id: &IssueId, seq: i64, applied: bool) -> Result<()> {
    let sql = if applied {
        "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind = 'sending' AND seq = ?2"
    } else {
        "UPDATE issue_triage SET kind = 'staged'
         WHERE issue_id = ?1 AND kind = 'sending' AND seq = ?2
           AND NOT EXISTS (SELECT 1 FROM issue_triage WHERE issue_id = ?1 AND kind = 'staged')"
    };
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    tx.execute(sql, params![id.to_string(), seq])
        .map_err(|e| Error::cache("end a decision's send", e))?;
    if !applied {
        // A newer decision of the issue took its place.
        tx.execute(
            "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind = 'sending' AND seq = ?2",
            params![id.to_string(), seq],
        )
        .map_err(|e| Error::cache("end a decision's send", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))
}

/// Snooze issue `id` until `until_ms`, or end its snooze (`None`).
pub(super) fn snooze(
    conn: &Connection,
    id: &IssueId,
    until: Option<(i64, String)>,
    now_ms: i64,
) -> Result<()> {
    match until {
        Some((until_ms, activity)) => conn.execute(
            "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, until_ms, fingerprint)
             VALUES (?1, 'snooze', (SELECT coalesce(max(seq), 0) + 1 FROM issue_triage), ?2, ?3, ?4)
             ON CONFLICT (issue_id, kind) DO UPDATE SET
               decided_at_ms = excluded.decided_at_ms, until_ms = excluded.until_ms,
               fingerprint = excluded.fingerprint",
            params![id.to_string(), now_ms, until_ms, activity],
        ),
        None => conn.execute(
            "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind = 'snooze'",
            [id.to_string()],
        ),
    }
    .map_err(|e| Error::cache("store a snooze", e))?;
    Ok(())
}

/// ngt sent a "needs info" decision on issue `id` (rule 2's local
/// state).
pub(super) fn asked(conn: &Connection, id: &IssueId, at_ms: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO issue_triage_asked (issue_id, asked_at_ms) VALUES (?1, ?2)
         ON CONFLICT (issue_id) DO UPDATE SET asked_at_ms = max(asked_at_ms, excluded.asked_at_ms)",
        params![id.to_string(), at_ms],
    )
    .map_err(|e| Error::cache("store an ask", e))?;
    Ok(())
}

/// The repos and their node IDs, for the repos read: by ID, those the
/// cache holds.
pub(super) fn repo_nodes(conn: &Connection, ids: &[u64]) -> Result<Vec<(u64, String, String)>> {
    let mut stmt = conn
        .prepare_cached("SELECT node_id, full_name FROM repos WHERE repo_db_id = ?1")
        .map_err(|e| Error::cache("read repos", e))?;
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        let row: Option<(String, String)> = stmt
            .query_row([to_i64(id, "repo ID")?], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| Error::cache("read a repo", e))?;
        if let Some((node, name)) = row {
            out.push((id, node, name));
        }
    }
    Ok(out)
}

/// One stored triage repo, as the last repos read found it.
pub(super) fn triage_repo(
    conn: &Connection,
    id: u64,
    config: &TriageConfig,
) -> Result<Option<TriageRepo>> {
    Ok(repo_states(conn, &[id], config)?
        .into_iter()
        .next()
        .and_then(|(_, r)| r))
}
