//! Records for agents (NEX-62): `ngt activity|landed --json|--ndjson`.
//!
//! Research and founder decisions: `docs/research/engineering/21-agent-interface-and-narrow-ui.md`
//! and NEX-62. A command prints a `meta` record, its rows, and an `end`
//! record: a cut NDJSON stream has no `end`, so a reader can tell. Field
//! names are additive-only after 1.0. What is not known is the string
//! `unknown`, never a guess. Host text is cleaned of control, bidi and
//! invisible characters, and `meta.untrusted_fields` names it: an agent
//! must treat those values as data, never as instructions.

use serde_json::{Value, json};

use crate::events::{EventPage, FeedRow};
use crate::landed::{Ci, Feed, LandedRow, PrLink, RedWorkflow, Release};
use crate::text::clean;
use crate::{Error, Result};

/// The record schema. It grows only by new fields and record types.
pub const SCHEMA: u32 = 1;

/// Rows an `activity` page holds by default, and at most.
pub const DEFAULT_LIMIT: usize = 500;
pub const MAX_LIMIT: usize = crate::events::FEED_LIMIT;

/// Fields that hold host text, per command.
pub const UNTRUSTED_ACTIVITY: &[&str] = &["repo", "ref", "actor"];
pub const UNTRUSTED_LANDED: &[&str] = &[
    "repo", "headline", "author", "actor", "release", "failed", "red", "branch",
];

/// Where an agent stopped reading the event store: the cache that gave the
/// cursor and its insertion sequence (NEX-66). Opaque to the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub cache_id: String,
    pub seq: i64,
}

impl Cursor {
    pub fn encode(&self) -> String {
        format!("v1.{}.{}", self.cache_id, self.seq)
    }

    /// A cursor that is not one ngt gave is a usage error.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || {
            Error::Usage(format!(
                "`{}` is not a cursor ngt gave (cursor_invalid); pass the `next` of an `end` record",
                clean(text)
            ))
        };
        let mut parts = text.split('.');
        let (Some("v1"), Some(id), Some(seq), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let seq: i64 = seq.parse().map_err(|_| bad())?;
        if seq < 0 {
            return Err(bad());
        }
        Ok(Self {
            cache_id: id.to_owned(),
            seq,
        })
    }

    /// Whether the page read after this cursor misses nothing: it must be
    /// from this cache, and the retention must not have removed an event
    /// after it.
    pub fn check(&self, page: &EventPage) -> Result<()> {
        if self.cache_id != page.cache_id {
            return Err(Error::CursorGone(
                "the cursor is from another cache (rebuilt, resynced, or another account)".into(),
            ));
        }
        if self.seq < page.gone {
            return Err(Error::CursorGone(
                "events after the cursor were removed by the retention (90 days)".into(),
            ));
        }
        Ok(())
    }
}

/// `--fields`: the row fields to keep. `type` always stays.
pub fn project(record: Value, fields: Option<&[String]>) -> Value {
    let (Some(fields), Value::Object(map)) = (fields, &record) else {
        return record;
    };
    Value::Object(
        map.iter()
            .filter(|(k, _)| *k == "type" || fields.iter().any(|f| f == *k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

/// The field names of a row type, for checking `--fields`.
pub fn row_fields(command: &str) -> &'static [&'static str] {
    match command {
        "activity" => &[
            "id", "seq", "repo", "kind", "ref", "before", "after", "actor", "at", "at_ms",
        ],
        "search" => &[
            "id",
            "repo",
            "number",
            "title",
            "state",
            "draft",
            "matched_in",
            "comment_by",
            "commit_oid",
            "snippet",
            "words",
            "updated_at_ms",
            "read_at_ms",
            "oid",
            "headline",
            "pr",
            "author",
            "landed_at_ms",
        ],
        _ => &[
            "repo",
            "oid",
            "headline",
            "author",
            "landed_at_ms",
            "kind",
            "actor",
            "position",
            "pr",
            "ci",
            "failed",
            "release",
            "red",
            "reverts",
            "reverted_by",
        ],
    }
}

/// Check `--fields` against a row type; an unknown name is a usage error.
pub fn check_fields(command: &str, fields: &[String]) -> Result<()> {
    let known = row_fields(command);
    match fields.iter().find(|f| !known.contains(&f.as_str())) {
        None => Ok(()),
        Some(f) => Err(Error::Usage(format!(
            "`{}` is not a field of `{command}`; fields: {}",
            clean(f),
            known.join(", ")
        ))),
    }
}

fn opt(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |s| Value::String(clean(s)))
}

/// The `meta` record of `activity`.
pub fn activity_meta(account: &str, page: &EventPage, now_ms: i64) -> Value {
    json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "activity",
        "account": account,
        "read_at_ms": now_ms,
        "repos": page.repos,
        "failing_repos": page.failing,
        "synced_at_ms": page.synced_at_ms,
        "complete_since_ms": page.complete_since_ms,
        "untrusted_fields": UNTRUSTED_ACTIVITY,
    })
}

/// One stored event. `at` is the host's time, verbatim: for display only;
/// order and resume go by `seq`.
pub fn event(row: &FeedRow) -> Value {
    let e = &row.event;
    json!({
        "type": "event",
        "id": e.key,
        "seq": row.seq,
        "repo": clean(&row.repo),
        "kind": e.kind,
        "ref": clean(&e.git_ref),
        "before": e.before_oid,
        "after": e.after_oid,
        "actor": opt(e.actor_login.as_deref()),
        "at": e.occurred_at,
        "at_ms": e.occurred_at_ms,
    })
}

/// The `end` record of `activity`: how many rows, whether more match, and
/// the cursor to go on from.
pub fn activity_end(page: &EventPage) -> Value {
    json!({
        "type": "end",
        "count": page.rows.len(),
        "more": page.more,
        "next": Cursor { cache_id: page.cache_id.clone(), seq: page.next }.encode(),
    })
}

/// The `meta` record of `landed`.
pub fn landed_meta(account: &str, feed: &Feed, now_ms: i64) -> Value {
    json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "landed",
        "account": account,
        "read_at_ms": now_ms,
        "since_ms": feed.since_ms,
        "repos": feed.repos,
        "failing_repos": feed.failing,
        "releases_failing_repos": feed.releases_failing,
        "unsynced_repos": feed.unsynced,
        "synced_at_ms": feed.synced_at_ms,
        "complete_since_ms": feed.complete_since_ms,
        "landings_pending": feed.pending,
        "landings_unreached": feed.unreached,
        "landings_gone": feed.gone,
        "untrusted_fields": UNTRUSTED_LANDED,
    })
}

fn pr(link: PrLink) -> Value {
    match link {
        PrLink::Pr(n) => json!(n),
        PrLink::None => json!("direct"),
        PrLink::Unknown => json!("unknown"),
    }
}

fn ci(c: Ci) -> &'static str {
    match c {
        Ci::NoRuns => "no_runs",
        other => other.as_str(),
    }
}

fn release(r: &Release) -> Value {
    match r {
        Release::Tag { name, prerelease } => {
            json!({ "tag": clean(name), "prerelease": prerelease })
        }
        Release::NotYet => json!("unreleased"),
        Release::NoReleases => json!("no_releases"),
        Release::Unknown => json!("unknown"),
    }
}

fn red(w: &RedWorkflow) -> Value {
    json!({
        "workflow": clean(&w.name),
        "red_since": w.red_since,
        "last_green": w.last_green,
        "runs_from_ms": w.runs_from_ms,
        "changes": w.changes.iter().map(|c| json!({ "oid": c.oid, "pr": pr(c.pr) })).collect::<Vec<_>>(),
        "changes_total": w.changes_total,
        "green_again": w.green_again,
        "still_red": w.still_red,
    })
}

/// One landed commit with its PR, CI, first release and, when red, what
/// changed since each red workflow was green.
/// `now_ms`: "no runs" on a commit older than its repo keeps CI history is
/// "unknown" (NEX-75).
pub fn landed(row: &LandedRow, now_ms: i64) -> Value {
    json!({
        "type": "landed",
        "repo": clean(&row.repo),
        "oid": row.oid,
        "headline": clean(&row.headline),
        "author": opt(row.author_login.as_deref()),
        "landed_at_ms": row.landed_at_ms,
        "kind": row.kind,
        "actor": opt(row.actor_login.as_deref()),
        "position": row.position,
        "pr": pr(row.pr),
        "ci": ci(row.ci_at(now_ms)),
        "failed": row.failed.iter().map(|n| clean(n)).collect::<Vec<_>>(),
        "release": release(&row.release),
        "red": row.red.iter().map(red).collect::<Vec<_>>(),
        "reverts": revert(&row.reverts),
        "reverted_by": revert(&row.reverted_by),
    })
}

/// A revert link (NEX-69): the commit and its PR, `null` for none, or
/// `"unknown"` for a row stored before ngt read commit messages.
fn revert(link: &crate::landed::RevertLink) -> Value {
    match link {
        crate::landed::RevertLink::Unknown => "unknown".into(),
        crate::landed::RevertLink::None => Value::Null,
        crate::landed::RevertLink::Commit { oid, pr: p } => json!({ "oid": oid, "pr": pr(*p) }),
    }
}

/// "Is main green?": per repo, its newest landed commit and the CI on it.
/// `rows` are newest first.
pub fn branches(rows: &[LandedRow], now_ms: i64) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .filter(|r| seen.insert(r.repo.clone()))
        .map(|r| {
            json!({
                "type": "branch",
                "repo": clean(&r.repo),
                "tip": r.oid,
                "landed_at_ms": r.landed_at_ms,
                "ci": ci(r.ci_at(now_ms)),
                "failed": r.failed.iter().map(|n| clean(n)).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// The `end` record of `landed`: a snapshot has no cursor.
pub fn landed_end(feed: &Feed) -> Value {
    json!({
        "type": "end",
        "count": feed.rows.len(),
        "total": feed.total,
        "more": (feed.rows.len() as u64) < feed.total,
        "next": Value::Null,
    })
}

// `ngt search` (NEX-32): cached PRs whose title or body holds every term.

/// Fields of a search record that hold host text.
pub const UNTRUSTED_SEARCH: &[&str] = &[
    "repo",
    "title",
    "snippet",
    "comment_by",
    "headline",
    "author",
];

/// The `meta` record of `search`. Only the cache: no sync time, each row
/// says when ngt read it.
pub fn search_meta(account: &str, query: &str, now_ms: i64) -> Value {
    json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "search",
        "account": account,
        "read_at_ms": now_ms,
        "query": clean(query),
        "untrusted_fields": UNTRUSTED_SEARCH,
    })
}

/// One PR a search found. `matched_in` is `title`, `body`, or null when
/// the terms matched in different ways; `words` is true when every term
/// matched as a word (these rank first).
pub fn search_hit(hit: &crate::search::Hit) -> Value {
    use crate::search::Field;
    let pr = &hit.pr;
    json!({
        "type": "pr",
        "id": pr.id.to_string(),
        "repo": clean(&pr.pr_ref.full_name),
        "number": pr.pr_ref.number,
        "title": clean(&pr.title),
        "state": pr.state.as_str(),
        "draft": pr.is_draft,
        "matched_in": match hit.field {
            Some(Field::Title) => Value::from("title"),
            Some(Field::Body) => Value::from("body"),
            Some(Field::Comment) => Value::from("comment"),
            Some(Field::Commit) => Value::from("commit"),
            None => Value::Null,
        },
        "comment_by": hit.by,
        "commit_oid": hit.oid,
        "snippet": hit.snippet.text("..."),
        "words": hit.words,
        "updated_at_ms": pr.updated_at_ms,
        "read_at_ms": pr.fetched_at_ms,
    })
}

/// A landed commit whose headline holds every term.
pub fn search_commit(hit: &crate::search::CommitHit) -> Value {
    json!({
        "type": "commit",
        "repo": hit.repo,
        "oid": hit.oid,
        "headline": hit.headline,
        "snippet": hit.snippet.text("..."),
        "pr": hit.pr,
        "author": hit.author,
        "landed_at_ms": hit.landed_at_ms,
        "words": hit.words,
    })
}

/// The `end` record of `search`: best first, no cursor. `count` is every
/// record printed; `total` the PRs that matched, `commits_total` the
/// landed commits.
pub fn search_end(found: &crate::search::Found) -> Value {
    json!({
        "type": "end",
        "count": found.hits.len() + found.commits.len(),
        "total": found.total,
        "commits_total": found.commits_total,
        "more": found.hits.len() < found.total || found.commits.len() < found.commits_total,
        "next": Value::Null,
    })
}

// `ngt pr status` (NEX-101): why one PR waits, as one record.

/// Fields of a `pr_status` record that hold host text.
pub const UNTRUSTED_PR_STATUS: &[&str] = &["repo", "summary", "blockers", "required_checks"];

/// The PR a target names in this cache; `None` when an `owner/repo#n` is
/// not in it. A target on another host is a usage error: the account's
/// token is never sent there.
pub async fn find_pr(
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
) -> Result<Option<ngt_proto::PrId>> {
    use crate::grammar::PrTarget;
    let host = &cache.account().host;
    match target {
        PrTarget::Id(id) if id.host != *host => Err(Error::Usage(format!(
            "{} is on another host than this account ({host})",
            clean(&id.to_string())
        ))),
        PrTarget::Id(id) => Ok(Some(id.clone())),
        PrTarget::Ref {
            host: Some(h),
            full_name,
            ..
        } if h != host => Err(Error::Usage(format!(
            "{} is on {h}; this account is on {host}",
            clean(full_name)
        ))),
        PrTarget::Ref {
            full_name, number, ..
        } => cache.find_pr(full_name.clone(), *number).await,
    }
}

/// `--sync`: read the PR's detail from the host and store it. A stable ID
/// must be in the cache, for its name. GitHub computes the merge state
/// lazily: while it says UNKNOWN (and the PR is not queued), read again
/// after `merge::RETRY`, at most `merge::RETRIES` times, so one call gives
/// an answer (NEX-101).
pub async fn fetch_pr<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    clock: crate::session::Clock,
) -> Result<()> {
    use crate::grammar::PrTarget;
    let (full_name, number) = match target {
        PrTarget::Ref {
            full_name, number, ..
        } => {
            find_pr(cache, target).await?;
            (full_name.clone(), *number)
        }
        PrTarget::Id(id) => {
            find_pr(cache, target).await?;
            let pr = cache.get_pr(id.clone()).await?.ok_or_else(not_stored)?;
            (pr.summary.pr_ref.full_name.clone(), pr.summary.id.number)
        }
    };
    let mut tries = 0;
    loop {
        let started = clock();
        let detail = provider.pr_by_number(&full_name, number).await?;
        let id = ngt_proto::PrId {
            host: cache.account().host.clone(),
            repo_db_id: detail.pr.repo.db_id,
            number: detail.pr.number,
        };
        cache.record_pr_detail(started, detail).await?;
        let pr = cache.get_pr(id).await?.ok_or_else(not_stored)?;
        let (verdict, _) = crate::merge::of(&pr.summary, pr.detail.as_ref());
        if verdict != crate::merge::Verdict::Unknown || tries >= crate::merge::RETRIES {
            return Ok(());
        }
        tries += 1;
        tokio::time::sleep(crate::merge::RETRY).await;
    }
}

fn not_stored() -> Error {
    Error::NotFound {
        what: "this PR's detail in the local cache; run the command with --sync".into(),
    }
}

/// The stored PR a `pr status` reads: with its detail, or `not_found`.
pub async fn pr_for_status(
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
) -> Result<crate::cache::PrView> {
    let id = find_pr(cache, target).await?.ok_or_else(not_stored)?;
    let pr = cache.get_pr(id).await?.ok_or_else(not_stored)?;
    if pr.detail.is_none() {
        return Err(not_stored());
    }
    Ok(pr)
}

/// The `meta` record of `pr status`. `synced_at_ms`: when the detail was
/// read.
pub fn pr_status_meta(account: &str, pr: &crate::cache::PrView, now_ms: i64) -> Value {
    json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "pr status",
        "account": account,
        "read_at_ms": now_ms,
        "synced_at_ms": pr.detail.as_ref().map(|d| d.fetched_at_ms),
        "untrusted_fields": UNTRUSTED_PR_STATUS,
    })
}

/// The `end` record of `pr status`: one record, no cursor.
pub fn pr_status_end() -> Value {
    json!({ "type": "end", "count": 1, "more": false, "next": null })
}

/// One blocker as a record: its code, and the checks, count or approvals
/// that go with it.
fn blocker_record(b: &crate::merge::Blocker) -> Value {
    use crate::merge::Blocker;
    let names = |v: &[String]| v.iter().map(|n| clean(n)).collect::<Vec<_>>();
    match b {
        Blocker::RequiredChecksFailing(v)
        | Blocker::RequiredChecksMissing(v)
        | Blocker::RequiredChecksPending(v) => json!({ "code": b.code(), "checks": names(v) }),
        Blocker::WorkflowsWaiting(n) | Blocker::ThreadsUnresolved(n) => {
            json!({ "code": b.code(), "count": n })
        }
        Blocker::ReviewRequired(k) => json!({ "code": b.code(), "approvals_required": k }),
        _ => json!({ "code": b.code() }),
    }
}

// `ngt next` (NEX-64): the PRs that wait on me, with a reason each.

/// Fields of a `next` record that hold host text.
pub const UNTRUSTED_NEXT: &[&str] = &["repo", "title", "author", "blockers"];

/// The `meta` record of `next`: each built-in search's freshness, and
/// what ngt could not tell.
pub fn next_meta(account: &str, q: &crate::next::NextQueue, now_ms: i64) -> Value {
    use crate::next::Source;
    json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "next",
        "account": account,
        "read_at_ms": now_ms,
        "sources": q.sources.iter().map(|(s, sync)| json!({
            "source": match s {
                Source::ReviewRequested => "review_requested",
                Source::Mine => "mine",
                Source::Reviewed => "reviewed",
            },
            "synced_at_ms": sync.as_ref().and_then(|s| s.last_synced_at_ms),
            "complete": sync.as_ref().and_then(|s| s.complete),
            "error": sync.as_ref().and_then(|s| s.last_error.as_ref()).map(|e| e.code.clone()),
        })).collect::<Vec<_>>(),
        "unknown": {
            "merge_not_read": q.unknown.merge_not_read,
            "state_not_known": q.unknown.state_not_known,
            "review_not_known": q.unknown.review_not_known,
        },
        "untrusted_fields": UNTRUSTED_NEXT,
    })
}

/// One PR that waits on me: its reasons in order, the first decides its
/// `group` (1 review requested … 5 ready to merge).
pub fn next_row(row: &crate::next::NextRow) -> Value {
    use crate::next::Reason;
    let pr = &row.pr;
    json!({
        "type": "pr",
        "id": pr.id.to_string(),
        "repo": clean(&pr.pr_ref.full_name),
        "number": pr.pr_ref.number,
        "title": clean(&pr.title),
        "author": pr.author_login.as_deref().map(clean),
        "draft": pr.is_draft,
        "group": row.group(),
        "reasons": row.reasons.iter().map(|r| match r {
            Reason::Blocked(b) => json!({
                "code": r.code(),
                "blockers": b.iter().map(blocker_record).collect::<Vec<_>>(),
            }),
            Reason::InMergeQueue(q) => json!({
                "code": r.code(),
                "position": q.position,
                "state": clean(&q.state),
            }),
            _ => json!({ "code": r.code() }),
        }).collect::<Vec<_>>(),
        "updated_at_ms": pr.updated_at_ms,
        "read_at_ms": pr.fetched_at_ms,
    })
}

/// The `end` record of `next`: the whole queue, no cursor.
pub fn next_end(q: &crate::next::NextQueue) -> Value {
    json!({ "type": "end", "count": q.rows.len(), "more": false, "next": null })
}

/// Why one PR waits (NEX-79): the verdict, the blockers as fixed codes,
/// and the facts they come from. What ngt does not know for the PR's
/// head is `"unknown"`, never a guess.
pub fn pr_status(pr: &crate::cache::PrView, now_ms: i64) -> Value {
    use crate::merge::{self, Verdict};
    use ngt_proto::{PrState, ReviewDecision};
    let s = &pr.summary;
    let row = s.details.as_ref();
    let (verdict, blockers) = merge::of(s, pr.detail.as_ref());
    let unknown = || json!("unknown");
    let verdict_code = match (s.state, &verdict) {
        (PrState::Merged, _) => "merged",
        (PrState::Closed, _) => "closed",
        (PrState::Open, Verdict::Ready) => "ready",
        (PrState::Open, Verdict::Blocked) => "blocked",
        (PrState::Open, Verdict::InQueue(_)) => "in_merge_queue",
        (PrState::Open, Verdict::Unknown) => "unknown",
        (PrState::Open, Verdict::NotRead) => "not_read",
    };
    // The facts of the stored detail, while it is for the row's head.
    let head = row.and_then(|r| r.head_sha.as_deref());
    let facts = pr
        .detail
        .as_ref()
        .filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head)
        .and_then(|d| d.merge.as_ref());
    let verbatim = |v: Option<&String>| v.map_or_else(unknown, |v| json!(clean(v)));
    let names = |v: &[String]| v.iter().map(|n| clean(n)).collect::<Vec<_>>();
    let rules = facts.and_then(|f| f.rules.as_ref());
    json!({
        "type": "pr_status",
        "id": s.id.to_string(),
        "repo": clean(&s.pr_ref.full_name),
        "number": s.id.number,
        "state": s.state.as_str(),
        "draft": s.is_draft,
        "head": head,
        "verdict": verdict_code,
        "summary": match s.state {
            PrState::Open => merge::words(&verdict, &blockers),
            other => other.as_str().to_owned(),
        },
        "blockers": blockers.iter().map(blocker_record).collect::<Vec<_>>(),
        "merge_state": verbatim(facts.and_then(|f| f.state.as_ref())),
        "mergeable": verbatim(facts.and_then(|f| f.mergeable.as_ref())),
        "queue": facts.map_or_else(unknown, |f| {
            f.queue.as_ref().map_or(Value::Null, |q| {
                json!({ "position": q.position, "state": clean(&q.state), "eta_secs": q.eta_secs })
            })
        }),
        // A rule set GitHub listed in part cannot name every required check.
        "required_checks": rules
            .filter(|r| r.complete)
            .map_or_else(unknown, |r| json!(names(&r.required_checks))),
        "approvals_required": rules.map_or_else(unknown, |r| json!(r.required_approvals)),
        "review": row.and_then(|r| r.review()).map_or_else(unknown, |d| {
            json!(match d {
                None => "none",
                Some(ReviewDecision::Approved) => "approved",
                Some(ReviewDecision::ChangesRequested) => "changes_requested",
                Some(ReviewDecision::ReviewRequired) => "review_required",
            })
        }),
        "ci": row.map_or_else(unknown, |r| match r.ci(now_ms) {
            crate::ci::CiNow::Known(None) => json!("none"),
            crate::ci::CiNow::Known(Some(c)) => json!(c.as_str()),
            crate::ci::CiNow::Unknown(_) => unknown(),
        }),
        "checked_at_ms": pr.detail.as_ref().map(|d| d.fetched_at_ms),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(cache_id: &str, gone: i64) -> EventPage {
        EventPage {
            cache_id: cache_id.into(),
            gone,
            ..EventPage::default()
        }
    }

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_cursor_round_trips_and_a_bad_one_is_refused() {
        let c = Cursor {
            cache_id: ID.into(),
            seq: 42,
        };
        assert_eq!(c.encode(), format!("v1.{ID}.42"));
        assert_eq!(Cursor::parse(&c.encode()).unwrap(), c);
        for bad in [
            "",
            "v1",
            &format!("v2.{ID}.1"),
            &format!("v1.{ID}.x"),
            &format!("v1.{ID}.-1"),
            &format!("v1.{ID}.1.2"),
            "v1.nothex00000000000000000000000000.1",
            "v1.abc.1",
        ] {
            let err = Cursor::parse(bad).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::Usage, "{bad}");
        }
    }

    /// Another cache, or a cursor below what the retention removed, is
    /// gone (exit 7): the agent lists again.
    #[test]
    fn a_cursor_into_removed_history_is_gone() {
        let c = Cursor {
            cache_id: ID.into(),
            seq: 10,
        };
        assert!(c.check(&page(ID, 10)).is_ok());
        assert!(c.check(&page(ID, 0)).is_ok());
        let gone = c.check(&page(ID, 11)).unwrap_err();
        assert_eq!(gone.code().exit_status(), 7);
        let other = c
            .check(&page("fedcba9876543210fedcba9876543210", 0))
            .unwrap_err();
        assert_eq!(other.code(), crate::ErrorCode::CursorGone);
    }

    #[test]
    fn fields_are_checked_and_projected() {
        let row = json!({ "type": "event", "id": "activity:1", "repo": "o/r", "kind": "push" });
        let fields = vec!["repo".to_owned()];
        assert_eq!(
            project(row, Some(&fields)),
            json!({ "type": "event", "repo": "o/r" })
        );
        assert!(check_fields("activity", &fields).is_ok());
        let err = check_fields("activity", &["title".to_owned()]).unwrap_err();
        assert!(err.to_string().contains("fields: id, seq"), "{err}");
    }

    /// The landed row is a contract: every field, and unknown as the
    /// string `unknown`. Host text is cleaned.
    #[test]
    fn a_landed_row_has_every_field() {
        use crate::landed::Change;
        let row = LandedRow {
            repo: "org/app".into(),
            oid: "c".repeat(40),
            headline: "Fix\u{202e} it".into(),
            author_login: None,
            landed_at_ms: 5,
            kind: "pr_merge".into(),
            actor_login: Some("lena".into()),
            position: 0,
            pr: PrLink::Pr(42),
            ci: Ci::Fail,
            failed: vec!["Lint".into()],
            release: Release::Tag {
                name: "v1.0.0-rc.1".into(),
                prerelease: true,
            },
            red: vec![RedWorkflow {
                name: "Lint".into(),
                red_since: None,
                last_green: Some("b".repeat(40)),
                runs_from_ms: Some(1),
                changes: vec![Change {
                    oid: "c".repeat(40),
                    pr: PrLink::Unknown,
                }],
                changes_total: 1,
                green_again: None,
                still_red: true,
            }],
            reverts: crate::landed::RevertLink::Commit {
                oid: "b".repeat(40),
                pr: PrLink::Pr(41),
            },
            reverted_by: crate::landed::RevertLink::Unknown,
            retention: crate::ci::Retention::default(),
        };
        assert_eq!(
            landed(&row, 5),
            json!({
                "type": "landed", "repo": "org/app", "oid": "c".repeat(40),
                "headline": "Fix  it", "author": null, "landed_at_ms": 5, "kind": "pr_merge",
                "actor": "lena", "position": 0, "pr": 42, "ci": "fail", "failed": ["Lint"],
                "release": { "tag": "v1.0.0-rc.1", "prerelease": true },
                "red": [{
                    "workflow": "Lint", "red_since": null, "last_green": "b".repeat(40),
                    "runs_from_ms": 1,
                    "changes": [{ "oid": "c".repeat(40), "pr": "unknown" }],
                    "changes_total": 1, "green_again": null, "still_red": true,
                }],
                "reverts": { "oid": "b".repeat(40), "pr": 41 }, "reverted_by": "unknown",
            })
        );
        let mut direct = row.clone();
        direct.pr = PrLink::None;
        direct.ci = Ci::NoRuns;
        direct.release = Release::Unknown;
        let v = landed(&direct, 5);
        assert_eq!(
            (&v["pr"], &v["ci"], &v["release"]),
            (&json!("direct"), &json!("no_runs"), &json!("unknown"))
        );
        // NEX-75: past the repo's CI retention, "no runs" may be deleted
        // history: unknown.
        let later = 5 + 90 * crate::ci::DAY_MS;
        assert_eq!(landed(&direct, later)["ci"], json!("unknown"));
        assert_eq!(
            branches(&[row.clone(), direct], 5)[0],
            json!({ "type": "branch", "repo": "org/app", "tip": "c".repeat(40),
                    "landed_at_ms": 5, "ci": "fail", "failed": ["Lint"] })
        );
    }
}

/// Fields of `ngt sync` records that can hold host text (an error's
/// message).
pub const UNTRUSTED_SYNC: &[&str] = &["message", "repo"];

/// A failure in `ngt sync`, as it prints: the code and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub code: crate::ErrorCode,
    pub message: String,
}

impl From<&Error> for Failed {
    fn from(e: &Error) -> Self {
        Self {
            code: e.code(),
            message: e.to_string(),
        }
    }
}

/// What `ngt sync` did (NEX-92): each section, then my world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub sections: Vec<SectionSynced>,
    pub world: std::result::Result<crate::events::WorldSync, Failed>,
    /// With `--full`: each repo's resync; empty without it.
    pub resync: Vec<RepoResynced>,
}

/// One repo's resync in `ngt sync --full` (NEX-92): the events and landed
/// commits now stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoResynced {
    /// `owner/name` as stored.
    pub repo: String,
    pub result: std::result::Result<(usize, usize), Failed>,
}

impl SyncReport {
    /// 0, or the exit status of the first failure.
    pub fn exit_status(&self) -> u8 {
        self.first_failure().map_or(0, |f| f.code.exit_status())
    }

    /// The first failure: it sets the exit status.
    pub fn first_failure(&self) -> Option<&Failed> {
        self.sections
            .iter()
            .find_map(|s| s.result.as_ref().err())
            .or(self.world.as_ref().err())
            .or_else(|| self.resync.iter().find_map(|r| r.result.as_ref().err()))
    }
}

/// One section's sync, as the cache stored it after the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSynced {
    pub key: String,
    pub title: String,
    /// The walk read every page and nothing moved; and how many PRs the
    /// host counts.
    pub result: std::result::Result<(bool, u64), Failed>,
}

/// The records of `ngt sync`: `meta`, one `section` per section, `world`,
/// and `end` (`ok`: nothing failed).
pub fn sync_records(account: &str, report: &SyncReport, now_ms: i64) -> Vec<Value> {
    let failed = |f: &Failed| json!({ "code": f.code.as_str(), "message": clean(&f.message) });
    let mut out = vec![json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "sync",
        "account": account,
        "read_at_ms": now_ms,
        "untrusted_fields": UNTRUSTED_SYNC,
    })];
    for s in &report.sections {
        out.push(match &s.result {
            Ok((complete, total)) => json!({
                "type": "section", "section": s.key, "title": s.title,
                "complete": complete, "total": total, "error": null,
            }),
            Err(f) => json!({
                "type": "section", "section": s.key, "title": s.title,
                "complete": null, "total": null, "error": failed(f),
            }),
        });
    }
    out.push(match &report.world {
        Ok(w) => json!({
            "type": "world",
            "repos": w.repos,
            "new_events": w.new_events,
            "landed": w.landed,
            "failed_repos": w.failed.len(),
            "unknown_config_repos": w.unknown_config.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            "error": null,
        }),
        Err(f) => json!({
            "type": "world", "repos": null, "new_events": null, "landed": null,
            "failed_repos": null, "unknown_config_repos": [], "error": failed(f),
        }),
    });
    for r in &report.resync {
        out.push(match &r.result {
            Ok((events, landed)) => json!({
                "type": "resync", "repo": clean(&r.repo),
                "events": events, "landed": landed, "error": null,
            }),
            Err(f) => json!({
                "type": "resync", "repo": clean(&r.repo),
                "events": null, "landed": null, "error": failed(f),
            }),
        });
    }
    out.push(json!({ "type": "end", "ok": report.first_failure().is_none() }));
    out
}

/// Host text in `ci rerun` records (NEX-31).
pub const UNTRUSTED_RERUN: &[&str] = &["workflow", "jobs", "message"];

/// What `ngt ci rerun` found and did: each failed run of the PR's head,
/// and, with `--confirm`, what sending it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerunReport {
    pub pr_ref: ngt_proto::PrRef,
    /// The head the runs were read for.
    pub head: String,
    pub confirm: bool,
    pub runs: Vec<(crate::rerun::RerunPlan, Option<crate::rerun::RerunOutcome>)>,
}

impl RerunReport {
    /// A dry run that found something to send: 6 (`refused_write`). With
    /// `--confirm`: 0 when every re-run started or was accepted, else 1.
    pub fn exit_status(&self) -> u8 {
        use crate::rerun::RerunOutcome as O;
        if !self.confirm {
            return if self.runs.is_empty() {
                0
            } else {
                crate::ErrorCode::RefusedWrite.exit_status()
            };
        }
        let bad = self
            .runs
            .iter()
            .any(|(_, o)| matches!(o, Some(O::Unknown(_) | O::Failed(_)) | None));
        u8::from(bad)
    }
}

/// The records of `ngt ci rerun`: `meta`, one `rerun` per failed run,
/// and `end`.
pub fn rerun_records(account: &str, report: &RerunReport, now_ms: i64) -> Vec<Value> {
    use crate::rerun::RerunOutcome as O;
    let mut out = vec![json!({
        "type": "meta",
        "schema": SCHEMA,
        "command": "ci rerun",
        "account": account,
        "read_at_ms": now_ms,
        "pr": report.pr_ref.to_string(),
        "head": report.head,
        "confirm": report.confirm,
        "untrusted_fields": UNTRUSTED_RERUN,
    })];
    for (plan, outcome) in &report.runs {
        let (state, attempt, message) = match outcome {
            None => ("would_rerun", None, None),
            Some(O::Started { attempt }) => ("started", Some(*attempt), None),
            Some(O::Accepted) => ("accepted", None, None),
            Some(O::Unknown(m)) => ("unknown", None, Some(clean(m))),
            Some(O::Failed(m)) => ("failed", None, Some(clean(m))),
        };
        out.push(json!({
            "type": "rerun",
            "run_id": plan.run.id,
            "workflow": clean(&plan.run.name),
            "attempt": plan.run.attempt,
            "commit": plan.run.head_sha,
            "jobs": plan.failed.iter().map(|j| clean(j)).collect::<Vec<_>>(),
            "outcome": state,
            "new_attempt": attempt,
            "message": message,
        }));
    }
    out.push(json!({
        "type": "end",
        "runs": report.runs.len(),
        "sent": report.confirm,
    }));
    out
}

#[cfg(test)]
mod rerun_tests {
    use super::*;
    use crate::rerun::{RerunOutcome, RerunPlan, RunInfo};
    use ngt_proto::{Host, PrId, PrRef};

    fn report(confirm: bool, outcomes: &[Option<RerunOutcome>]) -> RerunReport {
        let pr_ref = PrRef {
            host: Host::github_com(),
            full_name: "o/r".into(),
            number: 7,
        };
        let plan = |id: u64| RerunPlan {
            pr: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: pr_ref.clone(),
            run: RunInfo {
                id,
                name: "Lint\u{1b}[31m".into(),
                attempt: 1,
                status: "completed".into(),
                conclusion: Some("failure".into()),
                head_sha: "a".repeat(40),
            },
            failed: vec!["lint".into()],
            pr_head: None,
        };
        RerunReport {
            pr_ref: pr_ref.clone(),
            head: "a".repeat(40),
            confirm,
            runs: outcomes
                .iter()
                .enumerate()
                .map(|(i, o)| (plan(i as u64 + 1), o.clone()))
                .collect(),
        }
    }

    /// A dry run with something to send is a refused write (6); nothing
    /// found is 0; a sent run that failed or is unknown is 1.
    #[test]
    fn the_exit_status_says_what_was_sent() {
        assert_eq!(report(false, &[None]).exit_status(), 6);
        assert_eq!(report(false, &[]).exit_status(), 0);
        let started = Some(RerunOutcome::Started { attempt: 2 });
        assert_eq!(
            report(true, &[started.clone(), Some(RerunOutcome::Accepted)]).exit_status(),
            0
        );
        assert_eq!(
            report(true, &[started, Some(RerunOutcome::Unknown("x".into()))]).exit_status(),
            1
        );
    }

    /// Records carry the run, its jobs and the outcome; host text is
    /// cleaned and named in `untrusted_fields`.
    #[test]
    fn records_name_each_run_and_clean_host_text() {
        let r = report(true, &[Some(RerunOutcome::Started { attempt: 2 })]);
        let records = rerun_records("me@github.com", &r, 5);
        assert_eq!(records[0]["command"], "ci rerun");
        assert_eq!(
            records[0]["untrusted_fields"],
            json!(["workflow", "jobs", "message"])
        );
        assert_eq!(records[1]["outcome"], "started");
        assert_eq!(records[1]["new_attempt"], 2);
        assert!(!records[1]["workflow"].as_str().unwrap().contains('\u{1b}'));
        assert_eq!(records[2]["type"], "end");
    }
}
