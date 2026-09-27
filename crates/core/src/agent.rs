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
                "the cursor is from another cache (rebuilt, or another account)".into(),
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
