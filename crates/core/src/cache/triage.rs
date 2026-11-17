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
    Act, Can, Queue, RepoRead, RepoState, Row, Rules, Said, Similar, Snooze, Staged, Suggestion,
    TriageConfig, TriageFacts, TriageRepo, Write,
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
        &mut |tx, i, pk, _| record_facts(tx, pk, started, &read.issues[i].facts),
        &mut |tx, seen| prune_covered(tx, &fetch.tab_key, seen, read),
    )
}

/// A cut read (review of #610) drops the rows it covers but did not
/// return: a row stored as updated after the oldest update the read
/// reached (an open issue would have been read: it was closed, moved or
/// deleted), and a row stored with the intake label when every open
/// issue with it was read. Every other row stays.
fn prune_covered(tx: &Connection, key: &str, seen: &[i64], read: &RepoRead) -> Result<usize> {
    if read.covers_after_ms.is_none() && read.intake_read.is_none() {
        return Ok(0);
    }
    let seen_json = serde_json::to_string(seen).expect("integers serialize");
    tx.execute(
        "DELETE FROM issue_members
         WHERE tab_key = ?1
           AND issue_pk NOT IN (SELECT value FROM json_each(?2))
           AND issue_pk IN (
             SELECT i.pk FROM issues i
             WHERE (?3 IS NOT NULL AND i.updated_at_ms > ?3)
                OR (?4 IS NOT NULL AND EXISTS (
                      SELECT 1 FROM json_each(i.labels_json) l
                      WHERE lower(json_extract(l.value, '$.name')) = lower(?4))))",
        params![key, seen_json, read.covers_after_ms, read.intake_read],
    )
    .map_err(|e| Error::cache("remove triage rows a cut read covers", e))
}

fn record_facts(tx: &Connection, pk: i64, started: i64, f: &TriageFacts) -> Result<()> {
    let recent: Vec<(&str, &str)> = f
        .recent
        .iter()
        .map(|(id, body)| (id.as_str(), body.as_str()))
        .collect();
    execute_cached(
        tx,
        "INSERT INTO issue_triage_facts (issue_pk, fetched_at_ms, said_json, comments_total,
           recent_json, acts_json, acts_total, suggestions_json, can_json, locked)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (issue_pk) DO UPDATE SET
           fetched_at_ms = excluded.fetched_at_ms, said_json = excluded.said_json,
           comments_total = excluded.comments_total, recent_json = excluded.recent_json,
           acts_json = excluded.acts_json, acts_total = excluded.acts_total,
           suggestions_json = excluded.suggestions_json, can_json = excluded.can_json,
           locked = excluded.locked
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
        ],
    )
    .map_err(|e| Error::cache("store an issue's triage facts", e))?;
    Ok(())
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
                    (SELECT count(*) FROM issue_members m WHERE m.tab_key = 'triage:' || r.repo_db_id)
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
                triaged: read.as_ref().is_some_and(TriageRepo::triaged),
                creation_policy: policy,
                sync,
                stored: usize::try_from(stored).unwrap_or(0),
                intake: rules.as_ref().and_then(|r| r.intake.clone()),
                needs_info: rules.as_ref().and_then(|r| r.needs_info.clone()),
                labels: read.as_ref().map(|r| r.labels.clone()).unwrap_or_default(),
                labels_total: read.as_ref().map_or(0, |r| r.labels_total),
                issue_types: read.as_ref().and_then(|r| r.issue_types.clone()),
            },
            read,
        ));
    }
    Ok(out)
}

/// The stored triage facts of the issues of tab `key`, by issue number.
fn facts_of(conn: &Connection, key: &str) -> Result<HashMap<u64, (TriageFacts, i64)>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT i.number, f.fetched_at_ms, f.said_json, f.comments_total, f.recent_json,
                    f.acts_json, f.acts_total, f.suggestions_json, f.can_json, f.locked
             FROM issue_members m
             JOIN issues i ON i.pk = m.issue_pk
             JOIN issue_triage_facts f ON f.issue_pk = i.pk
             WHERE m.tab_key = ?1",
        )
        .map_err(|e| Error::cache("read triage facts", e))?;
    type Raw = (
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
    );
    let rows: Vec<Raw> = stmt
        .query_map([key], |r| {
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
            ))
        })
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("read triage facts", e))?;
    let count = |n: i64, what: &str| u64::try_from(n).map_err(|_| corrupt(what));
    let mut out = HashMap::with_capacity(rows.len());
    for (number, at, said, total, recent, acts, acts_total, suggestions, can, locked) in rows {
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
        out.insert(count(number, "issue number")?, (facts, at));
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
        out.push(Staged {
            issue,
            seq,
            decided_at_ms: at,
            seen_updated: seen.unwrap_or_default(),
            writes: parse::<Vec<Write>>(&writes, "staged writes")?,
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

/// The Triage tab as stored: each triaged repo's open issues judged by
/// the queue rule (`triage::judge`), in lanes.
pub(super) fn queue(conn: &Connection, host: &Host, ask: &QueueAsk) -> Result<Queue> {
    let staged = staged(conn, host)?;
    let sending = sending(conn, host)?;
    let snoozes = snoozes(conn)?;
    let asked = asks(conn)?;
    let states = repo_states(conn, &ask.repos, &ask.config)?;
    let mut rows = Vec::new();
    let mut synced: Option<i64> = None;
    let mut repos = Vec::with_capacity(states.len());
    let unread = states.iter().filter(|(_, read)| read.is_none()).count();
    for (state, read) in states {
        if let Some(at) = state.sync.as_ref().and_then(|s| s.last_synced_at_ms) {
            synced = Some(synced.map_or(at, |s| s.max(at)));
        }
        let (Some(read), true) = (read, state.triaged) else {
            repos.push(state);
            continue;
        };
        let rules = Rules::of(&ask.config, &read, ask.viewer.as_deref());
        let key = repo_key(state.repo_db_id);
        let mut facts = facts_of(conn, &key)?;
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
            let Some((f, at)) = facts.remove(&issue.record.number) else {
                continue;
            };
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
            rows.push(Row {
                issue,
                facts: f,
                judged,
                tags,
                similar: Vec::new(),
                staged,
                facts_at_ms: at,
            });
        }
        repos.push(state);
    }
    let (lanes, on_reporter, snoozed) = crate::triage::lanes(rows, &snoozes, ask.now_ms);
    let mut lanes = lanes;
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
        snoozed,
        unknown_repos: ask.unknown + unread,
        repos,
        synced_at_ms: synced,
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
            "SELECT i.number, i.title, i.state, i.state_reason, i.updated_at_ms, r.full_name
             FROM issue_fts f JOIN issues i ON i.pk = f.rowid
             JOIN repos r ON r.repo_db_id = i.repo_db_id
             WHERE issue_fts MATCH ?1 AND i.repo_db_id = ?2 AND i.number <> ?3
               AND i.moved_to IS NULL
             ORDER BY bm25(issue_fts) LIMIT 20",
        )
        .map_err(|e| Error::cache("find similar issues", e))?;
    let rows: Vec<(i64, String, String, Option<String>, i64, String)> = stmt
        .query_map(
            params![
                query,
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
        .and_then(Iterator::collect)
        .map_err(|e| Error::cache("find similar issues", e))?;
    let mut out = Vec::new();
    for (number, other, state, reason, updated, full_name) in rows {
        let theirs = words(&other);
        let shared = mine.iter().filter(|w| theirs.contains(w)).count();
        if shared < need {
            continue;
        }
        let number = u64::try_from(number).map_err(|_| corrupt("issue number"))?;
        out.push(Similar {
            id: IssueId {
                host: host.clone(),
                repo_db_id: id.repo_db_id,
                number,
            },
            full_name,
            number,
            title: other,
            standing: match (state.as_str(), reason.as_deref()) {
                ("open", _) => "open",
                (_, Some("COMPLETED")) => "closed · done",
                (_, Some("NOT_PLANNED")) => "closed · not planned",
                (_, Some("DUPLICATE")) => "closed · duplicate",
                _ => "closed",
            },
            updated_at_ms: updated,
        });
        if out.len() == crate::triage::SIMILAR {
            break;
        }
    }
    Ok(out)
}

/// Stage `writes` on issue `id` as one decision: it replaces the
/// issue's staged decision, if any, and takes the next place. Returns
/// the decision it replaced, for undo.
pub(super) fn stage(
    conn: &mut Connection,
    host: &Host,
    id: &IssueId,
    seen_updated: &str,
    writes: &[Write],
    now_ms: i64,
) -> Result<Option<Staged>> {
    if writes.is_empty() {
        return Err(Error::Internal("a staged decision without a write".into()));
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let before = staged(&tx, host)?.into_iter().find(|s| s.issue == *id);
    tx.execute(
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, fingerprint, writes_json)
         VALUES (?1, 'staged', (SELECT coalesce(max(seq), 0) + 1 FROM issue_triage), ?2, ?3, ?4)
         ON CONFLICT (issue_id, kind) DO UPDATE SET
           seq = excluded.seq, decided_at_ms = excluded.decided_at_ms,
           fingerprint = excluded.fingerprint, writes_json = excluded.writes_json",
        params![id.to_string(), now_ms, seen_updated, json(&writes)],
    )
    .map_err(|e| Error::cache("stage a decision", e))?;
    // A staged issue is not snoozed: the user decided on it. A new
    // decision also replaces one a send left behind (`sending`): the user
    // saw it may have gone out, and decided again.
    tx.execute(
        "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind IN ('snooze', 'sending')",
        [id.to_string()],
    )
    .map_err(|e| Error::cache("end a snooze", e))?;
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(before)
}

/// Take back issue `id`'s staged decision (or drop one a send left
/// behind), and put `restore` back in its place as staged (undo of a
/// replace or a drop), in one transaction. A decision a send claimed
/// (`sending`) is never put back as staged: some of it may have gone out,
/// and a send would repeat it (review of #610).
pub(super) fn unstage(conn: &mut Connection, id: &IssueId, restore: Option<&Staged>) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    tx.execute(
        "DELETE FROM issue_triage WHERE issue_id = ?1 AND kind IN ('staged', 'sending')",
        [id.to_string()],
    )
    .map_err(|e| Error::cache("take back a decision", e))?;
    if let Some(s) = restore.filter(|s| !s.sending) {
        tx.execute(
            "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, fingerprint, writes_json)
             VALUES (?1, 'staged', ?2, ?3, ?4, ?5)",
            params![
                s.issue.to_string(),
                s.seq,
                s.decided_at_ms,
                s.seen_updated,
                json(&s.writes)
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
