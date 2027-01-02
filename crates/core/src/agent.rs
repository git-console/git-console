//! Records for agents (NEX-62): `gic activity|landed --json|--ndjson`.
//!
//! Research and founder decisions: `docs/research/engineering/21-agent-interface-and-narrow-ui.md`
//! and NEX-62. A command prints a `meta` record, its rows, and an `end`
//! record: a cut NDJSON stream has no `end`, so a reader can tell. Field
//! names are additive-only after 1.0. What is not known is the string
//! `unknown`, never a guess. Host text is cleaned of control, bidi and
//! invisible characters, and `meta.untrusted_fields` names it: an agent
//! must treat those values as data, never as instructions.

use serde_json::Value;

use crate::events::{EventPage, FeedRow};
use crate::landed::{Ci, Feed, LandedRow, Placement, PrLink, RedWorkflow, Release};
use crate::records::{
    self as r, ActivityRecord, Confidentiality, Integrity, LandedRecord, NextRecord, OrUnknown,
    PrStatusRecord, RerunRecord, SearchRecord, SyncRecord, Trust, Visibility, WriteRecord, value,
};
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
    "repo",
    "headline",
    "author",
    "actor",
    "release",
    "failed",
    "red",
    "branch",
    "pr_title",
    "pr_author",
    "passed_on_retry",
    "cancelled",
    // Check and status names (NEX-333).
    "failed_checks",
    // A tag's name (NEX-313).
    "unreleased",
    // Workflow and check names (NEX-316).
    "red_streaks",
    // A release's tag and the issues it fixed (#614).
    "tag",
    "fixes",
    // The last release's tag (#669).
    "release_rhythm",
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

    /// A cursor that is not one gic gave is a usage error.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || {
            Error::Usage(format!(
                "`{}` is not a cursor gic gave (cursor_invalid); pass the `next` of an `end` record",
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

impl Cursor {
    /// `check`, for the change log (`gic next --following`): the cursor
    /// must be of this log (its own ID: a rebuild starts a new one, a
    /// history resync keeps it), and the prune must not have removed an
    /// event after it.
    pub fn check_log(&self, page: &crate::follow_log::LogPage) -> Result<()> {
        let Some(id) = &page.log_id else {
            return Err(Error::CursorGone(
                "this cache has no change log yet (rebuilt since the cursor)".into(),
            ));
        };
        if self.cache_id != *id {
            return Err(Error::CursorGone(
                "the cursor is from another change log (the cache was rebuilt, or another account)"
                    .into(),
            ));
        }
        if self.seq < page.gone {
            return Err(Error::CursorGone(
                "events after the cursor were removed with their change (90 days after its last pass)"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// `--fields`: the row fields to keep. `type` and `trust` always stay: a
/// label is never projected away (NEX-82).
pub fn project(record: Value, fields: Option<&[String]>) -> Value {
    let (Some(fields), Value::Object(map)) = (fields, &record) else {
        return record;
    };
    Value::Object(
        map.iter()
            .filter(|(k, _)| *k == "type" || *k == "trust" || fields.iter().any(|f| f == *k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

/// The field names of a row type, for checking `--fields`.
pub fn row_fields(command: &str) -> &'static [&'static str] {
    match command {
        "activity" => &[
            "id",
            "seq",
            "repo",
            "kind",
            "ref",
            "before",
            "after",
            "actor",
            "actor_kind",
            "at",
            "at_ms",
            "pr",
            "commits",
            "trust",
        ],
        "pr list" => &[
            "id",
            "repo",
            "number",
            "title",
            "author",
            "author_association",
            "author_kind",
            "state",
            "draft",
            "base",
            "head_ref",
            "head",
            "head_at_ms",
            "ci",
            "ci_unknown",
            "ci_at_ms",
            "ci_runs",
            "review",
            "approvals",
            "changes_requested",
            "approvals_by_people",
            "approvals_by_bots",
            "changes_requested_by_people",
            "changes_requested_by_bots",
            "mergeable",
            "size",
            "areas",
            "read_by_viewer",
            "updated_at_ms",
            "read_at_ms",
            "not_seen_since_ms",
            "facts_read_at_ms",
            "trust",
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
            "matched_read_at_ms",
            "oid",
            "headline",
            "pr",
            "pr_known",
            "author",
            "author_association",
            "pr_author",
            "pr_author_association",
            "landed_at_ms",
            "trust",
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
            "ci_on",
            "failed",
            "cancelled",
            "failed_checks",
            "release",
            "red",
            "reverts",
            "reverts_also",
            "reverted_by",
            "ship",
            "ship_unknown",
            "ship_prerelease",
            "pr_title",
            "pr_author",
            "pr_author_association",
            "pr_author_kind",
            "size",
            "no_pr",
            "passed_on_retry",
            "ci_took_ms",
            "ci_took_unknown",
            "ci_queued_ms",
            "released_after_ms",
            "new",
            "trust",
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

/// What a feed's `meta` says of its `--repo` (NEX-224, NEX-312,
/// NEX-362).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoScope {
    /// Whether the repo is in my world; `None` without `--repo`.
    pub in_world: Option<bool>,
    /// When GitHub did not find the `[changes] repos` entry.
    pub not_found_at_ms: Option<i64>,
    /// Whether gic reads the repo, and why not; `None` without `--repo`.
    pub status: Option<crate::events::RepoAsked>,
    /// When gic does not read it: what to do, in one sentence.
    pub hint: Option<String>,
}

fn opt(v: Option<&str>) -> Option<String> {
    v.map(clean)
}

/// The `meta` record of `activity`. `repo`: with `--repo`, whether that
/// repo is in my world, and when GitHub did not find it. `filter`: the
/// `--filter` line.
pub fn activity_meta(
    account: &str,
    page: &EventPage,
    repo: RepoScope,
    filter: Option<&str>,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    let trust = Trust::strictest(
        page.rows
            .iter()
            .map(|row| Trust::host_text(vis.of_id(row.event.repo_db_id))),
    );
    value(ActivityRecord::Meta(r::ActivityMeta {
        schema: SCHEMA,
        command: "activity",
        account: account.to_owned(),
        read_at_ms: now_ms,
        repos: page.repos,
        failing_repos: page.failing,
        unsynced_repos: page.unsynced,
        synced_at_ms: page.synced_at_ms,
        complete_since_ms: page.complete_since_ms,
        repo_in_world: repo.in_world,
        repo_not_found_at_ms: repo.not_found_at_ms,
        repo_status: repo.status.map(crate::events::RepoAsked::code),
        repo_hint: repo.hint,
        filter: filter.map(str::to_owned),
        untrusted_fields: UNTRUSTED_ACTIVITY,
        trust,
    }))
}

/// One stored event. `at` is the host's time, verbatim: for display only;
/// order and resume go by `seq`.
pub fn event(row: &FeedRow, vis: &Visibility) -> Value {
    let e = &row.event;
    value(ActivityRecord::Event(r::Event {
        id: e.key.clone(),
        seq: row.seq,
        repo: clean(&row.repo),
        kind: clean(&e.kind),
        git_ref: clean(&e.git_ref),
        before: e.before_oid.clone(),
        after: e.after_oid.clone(),
        actor: opt(e.actor_login.as_deref()),
        actor_kind: e.actor_kind.as_str(),
        at: e.occurred_at.clone(),
        at_ms: e.occurred_at_ms,
        pr: row.pr,
        commits: row.commits,
        trust: Trust::host_text(vis.of_id(e.repo_db_id)),
    }))
}

/// The `end` record of `activity`: how many rows, whether more match, and
/// the cursor to go on from.
pub fn activity_end(page: &EventPage) -> Value {
    value(ActivityRecord::End(r::ActivityEnd {
        count: page.rows.len(),
        more: page.more,
        next: Cursor {
            cache_id: page.cache_id.clone(),
            seq: page.next,
        }
        .encode(),
    }))
}

/// The `meta` record of `landed`. `repo` as in `activity_meta`.
pub fn landed_meta(
    account: &str,
    feed: &Feed,
    repo: RepoScope,
    filter: Option<&str>,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    let health = feed.facts.as_ref().map(|w| w.health.as_ref());
    // NEX-316: the streaks name checks, which is host text.
    let trust = Trust::strictest(
        feed.rows
            .iter()
            .map(|row| row.repo.as_str())
            .chain(
                health
                    .iter()
                    .flat_map(|h| h.checks.iter().map(|c| c.repo.as_str())),
            )
            .map(|repo| Trust::host_text(vis.of_name(repo)))
            // A release record can name another repo's issues (#614).
            .chain(release_heads(feed, vis).into_iter().map(|h| h.trust)),
    );
    let red_streaks = health.map(|h| {
        h.streaks()
            .map(|(c, s)| red_streak(c, s, feed.since_ms, now_ms))
            .collect()
    });
    value(LandedRecord::Meta(r::LandedMeta {
        schema: SCHEMA,
        command: "landed",
        account: account.to_owned(),
        read_at_ms: now_ms,
        since_ms: feed.since_ms,
        repos: feed.repos,
        failing_repos: feed.failing,
        releases_failing_repos: feed.releases_failing,
        unsynced_repos: feed.unsynced,
        synced_at_ms: feed.synced_at_ms,
        complete_since_ms: feed.complete_since_ms,
        landings_pending: feed.pending,
        landings_unreached: feed.unreached,
        landings_gone: feed.gone,
        landings: feed.total,
        landings_failed: feed.failed,
        landings_reverted: feed.facts.as_ref().map(|w| w.reverted),
        ci_took_count: feed
            .facts
            .as_ref()
            .map(|w| w.took.values().map(|t| t.n).sum()),
        ci_took_median_ms: feed.took().and_then(|t| t.median_ms),
        ci_took_p90_ms: feed.took().and_then(|t| t.p90_ms),
        ci_took: feed.facts.as_ref().map(|w| {
            w.took
                .iter()
                .map(|(repo, t)| r::RepoTook {
                    repo: clean(repo),
                    source: "actions",
                    count: t.n,
                    from_ms: t.from_ms,
                    median_ms: t.median_ms,
                    p90_ms: t.p90_ms,
                    excluded: t
                        .excluded
                        .iter()
                        .map(|(k, n)| ((*k).to_owned(), *n))
                        .collect(),
                })
                .collect()
        }),
        red_streaks,
        new_count: feed.new_count,
        looked_at_ms: feed.looked_at_ms,
        red_ms: health.and_then(|h| h.red_ms(feed.since_ms, now_ms)),
        repo_in_world: repo.in_world,
        repo_not_found_at_ms: repo.not_found_at_ms,
        repo_status: repo.status.map(crate::events::RepoAsked::code),
        repo_hint: repo.hint,
        filter: filter.map(str::to_owned),
        untrusted_fields: UNTRUSTED_LANDED,
        trust,
    }))
}

/// One red streak in the window (NEX-316).
pub(crate) fn red_streak(
    c: &crate::landed::health::Check,
    s: &crate::landed::health::Streak,
    since_ms: i64,
    now_ms: i64,
) -> r::RedStreak {
    use crate::landed::health::{How, NotCurrent};
    r::RedStreak {
        repo: clean(&c.repo),
        workflow: clean(&c.name),
        from_oid: s.from.oid.clone(),
        to_oid: s.to.as_ref().map(|(p, _)| p.oid.clone()),
        red_since_ms: s.red_since_ms(),
        green_at_ms: s.green_at_ms(),
        how: s.to.as_ref().map(|(_, how)| match how {
            How::Commit => r::StreakHow::Commit,
            How::Retry => r::StreakHow::Retry,
        }),
        still_red: s.still_red(),
        stale: s.not_current == Some(NotCurrent::Stale),
        not_named: s.not_current == Some(NotCurrent::NotNamed),
        before_window: s.before(since_ms),
        red_ms: s.red_ms(since_ms, now_ms),
        red_landings: s.red,
    }
}

fn pr(link: PrLink) -> r::PrLink {
    match link {
        PrLink::Pr(n) => r::PrLink::Number(n),
        PrLink::None => r::PrLink::Word(r::PrWord::Direct),
        PrLink::Unknown => r::PrLink::Word(r::PrWord::Unknown),
    }
}

fn ci(c: Ci) -> &'static str {
    match c {
        Ci::NoRuns => "no_runs",
        other => other.as_str(),
    }
}

fn release(release: &Release) -> r::Release {
    match release {
        Release::Tag { name, prerelease } => r::Release::Tag {
            tag: clean(name),
            prerelease: *prerelease,
        },
        Release::NotYet => r::Release::Word(r::ReleaseWord::Unreleased),
        Release::NoReleases => r::Release::Word(r::ReleaseWord::NoReleases),
        Release::Unknown => r::Release::Word(r::ReleaseWord::Unknown),
    }
}

fn red(w: &RedWorkflow, now_ms: i64) -> r::Red {
    r::Red {
        workflow: clean(&w.name),
        red_since: w.red_since.clone(),
        last_green: w.last_green.clone(),
        runs_from_ms: w.runs_from_ms,
        changes: w
            .changes
            .iter()
            .map(|c| r::CommitLink {
                oid: c.oid.clone(),
                pr: pr(c.pr),
            })
            .collect(),
        changes_total: w.changes_total,
        green_again: w.green_again.clone(),
        green_on_retry: w.green_on_retry.clone(),
        // #905, #907: a red that is no longer current is not still red.
        still_red: w.red_now(now_ms),
        red_since_ms: w.first_red_at_ms,
        stale: w.stale(now_ms),
        not_named_after: w.not_named_after.clone(),
    }
}

/// One landed commit with its PR, CI, first release and, when red, what
/// changed since each red workflow was green.
/// `now_ms`: "no runs" on a commit older than its repo keeps CI history is
/// "unknown" (NEX-75).
pub fn landed(row: &LandedRow, now_ms: i64, vis: &Visibility) -> Value {
    let timing = row.timing_at(now_ms);
    value(LandedRecord::Landed(Box::new(r::Landed {
        repo: clean(&row.repo),
        oid: row.oid.clone(),
        headline: clean(&row.headline),
        author: opt(row.author_login.as_deref()),
        landed_at_ms: row.landed_at_ms,
        kind: clean(&row.kind),
        actor: opt(row.actor_login.as_deref()),
        position: row.position,
        pr: pr(row.pr),
        ci: ci(row.ci_at(now_ms)),
        ci_on: row.ci_on.clone(),
        failed: row.failed.iter().map(|n| clean(n)).collect(),
        cancelled: row.cancelled.iter().map(|n| clean(n)).collect(),
        failed_checks: failed_checks(&row.failed_checks),
        release: release(&row.release),
        red: row.red.iter().map(|w| red(w, now_ms)).collect(),
        reverts: revert(&row.reverts),
        reverts_also: reverts_also(row),
        reverted_by: revert(&row.reverted_by),
        ship: row.placement().key(),
        ship_unknown: row.placement().unknown().map(|w| w.key()),
        ship_prerelease: row.ship_prerelease(),
        pr_title: row.pr_facts.as_ref().map(|f| clean(&f.title)),
        pr_author: row
            .pr_facts
            .as_ref()
            .and_then(|f| f.author_login.as_deref())
            .map(clean),
        pr_author_association: row
            .pr_facts
            .as_ref()
            .and_then(|f| opt(f.author_association.as_deref())),
        pr_author_kind: row
            .pr_facts
            .as_ref()
            .map_or(gic_proto::AuthorKind::Unknown, |f| f.author_kind)
            .as_str(),
        size: row.size.map(|s| r::Size {
            additions: s.additions,
            deletions: s.deletions,
            changed_files: s.changed_files,
        }),
        no_pr: row.no_pr(),
        passed_on_retry: row.passed_on_retry.iter().map(|n| clean(n)).collect(),
        ci_took_ms: timing.took_ms,
        ci_took_unknown: row.no_time(now_ms).map(|n| n.key),
        ci_queued_ms: timing.queued_ms,
        released_after_ms: row.released_after_ms,
        new: row.new,
        trust: Trust::host_text(vis.of_name(&row.repo)),
    })))
}

/// Failed checks beyond the runs (NEX-333). Names are host text.
fn failed_checks(checks: &[crate::landed::FailedCheck]) -> Vec<r::FailedCheck> {
    checks
        .iter()
        .map(|c| r::FailedCheck {
            name: clean(&c.name),
            failed: c.failed,
        })
        .collect()
}

/// A revert link (NEX-69): the commit and its PR, `null` for none, or
/// `"unknown"` for a row stored before gic read commit messages.
fn revert(link: &crate::landed::RevertLink) -> Option<OrUnknown<r::CommitLink>> {
    match link {
        crate::landed::RevertLink::Unknown => Some(OrUnknown::UNKNOWN),
        crate::landed::RevertLink::None => None,
        crate::landed::RevertLink::Commit { oid, pr: p } => {
            Some(OrUnknown::Known(commit_link((oid.clone(), *p))))
        }
    }
}

/// The other commits a landed commit reverts (#831).
fn reverts_also(row: &crate::landed::LandedRow) -> Vec<r::CommitLink> {
    row.reverts_also.iter().cloned().map(commit_link).collect()
}

/// A commit and its PR.
pub(crate) fn commit_link((oid, p): (String, PrLink)) -> r::CommitLink {
    r::CommitLink { oid, pr: pr(p) }
}

/// "Is main green?": per repo, its newest landed commit and the CI on it,
/// and what waits to ship (NEX-313). `rows` are newest first; a repo in
/// scope with no row in the window gets its record from its newest
/// landing in reach, so agents see what the view's summary shows.
pub fn branches(feed: &Feed, now_ms: i64, vis: &Visibility) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let releases = feed.facts.as_ref().map_or(&[][..], |w| &w.releases[..]);
    let quiet = releases.iter().filter_map(|p| p.tip.as_ref());
    feed.rows
        .iter()
        .chain(quiet)
        .filter(|r| seen.insert(r.repo.clone()))
        .map(|row| {
            let of = releases.iter().find(|p| p.repo == row.repo);
            let (unreleased, unknown_reason) =
                unreleased(of.map(|p| (&p.unreleased, p.read_failed)));
            // Beside commits that wait to ship (#669).
            let waits = of.filter(
                |p| matches!(&p.unreleased, crate::landed::Unreleased::Known(w) if w.commits > 0),
            );
            let (release_rhythm, release_rhythm_unknown) =
                release_rhythm_record(waits.map(|p| &p.rhythm));
            value(LandedRecord::Branch(r::Branch {
                repo: clean(&row.repo),
                tip: row.oid.clone(),
                landed_at_ms: row.landed_at_ms,
                ci: ci(row.ci_at(now_ms)),
                failed: row.failed.iter().map(|n| clean(n)).collect(),
                failed_checks: failed_checks(&row.failed_checks),
                unreleased,
                unknown_reason,
                release_rhythm,
                release_rhythm_unknown,
                trust: Trust::host_text(vis.of_name(&row.repo)),
            }))
        })
        .collect()
}

/// A repo's unreleased commits as a record (NEX-313), with whether the
/// last read of its releases failed, and why they are not known. `None`:
/// not read. Also `pr status`'s `unreleased` (NEX-407).
fn unreleased(
    of: Option<(&crate::landed::Unreleased, bool)>,
) -> (r::Unreleased, Option<&'static str>) {
    use crate::landed::Unreleased as U;
    match of {
        Some((U::Known(w), read_failed)) => (
            r::Unreleased::Since(r::UnreleasedSince {
                since_tag: clean(&w.tag),
                prerelease: w.prerelease,
                released_at_ms: w.released_at_ms,
                commits: w.commits,
                oldest_landed_ms: w.oldest_landed_ms,
                read_at_ms: w.read_ms,
                read_failed,
            }),
            None,
        ),
        Some((U::NoReleases, _)) => (r::Unreleased::Word(r::UnreleasedWord::NoReleases), None),
        Some((U::Unknown(why), _)) => (
            r::Unreleased::Word(r::UnreleasedWord::Unknown),
            Some(why.as_str()),
        ),
        None => (
            r::Unreleased::Word(r::UnreleasedWord::Unknown),
            Some(crate::landed::NotKnown::NotRead.as_str()),
        ),
    }
}

/// The `release` records of `landed` (#614): the release heads among the
/// rows printed, by the TUI's rule (`landed::Heads`), in their order. A
/// release that heads no printed row gets no record: one above the top
/// row, below the last one, or past the row cap.
pub fn releases(feed: &Feed, vis: &Visibility) -> Vec<Value> {
    release_heads(feed, vis)
        .into_iter()
        .map(|h| value(LandedRecord::Release(h)))
        .collect()
}

fn release_heads(feed: &Feed, vis: &Visibility) -> Vec<r::ReleaseHead> {
    let Some(facts) = feed.facts.as_ref() else {
        return Vec::new();
    };
    let mut heads = crate::landed::Heads::new(feed);
    let mut out = Vec::new();
    for row in &feed.rows {
        heads.before(row, |at, i| {
            let p = &facts.releases[at];
            let fixed = p.fixed.get(i).and_then(Option::as_ref);
            out.push(release_head(p, &p.placed[i], fixed, vis));
        });
    }
    out
}

/// One head. `f`: the issues it fixed, `None` when the cache did not
/// read them: then they are not known.
fn release_head(
    p: &crate::landed::RepoReleases,
    t: &crate::landed::StoredTag,
    f: Option<&crate::landed::ReleaseFixes>,
    vis: &Visibility,
) -> r::ReleaseHead {
    let (fixes, whole, issues) = match f {
        Some(f) if !f.issues.is_empty() || f.whole => (
            OrUnknown::Known(
                f.issues
                    .iter()
                    .map(|(repo, n)| format!("{}#{n}", clean(repo)))
                    .collect(),
            ),
            f.whole,
            &f.issues[..],
        ),
        _ => (OrUnknown::UNKNOWN, false, &[][..]),
    };
    r::ReleaseHead {
        repo: clean(&p.repo),
        tag: clean(&t.tag.name),
        prerelease: t.tag.prerelease,
        released_at_ms: (p.source == Some(crate::landed::TagSource::Releases))
            .then_some(t.tag.at_ms),
        fixes,
        fixes_whole: whole,
        // An issue of another repo carries that repo's name: the record is
        // as private as the most private of them, and not known for a
        // repo gic does not store (#614).
        trust: vis.host_text(
            std::iter::once(p.repo.as_str()).chain(issues.iter().map(|(repo, _)| repo.as_str())),
        ),
    }
}

/// The `end` record of `landed`: a snapshot has no cursor. `read`: the
/// rows read; with `--filter` (NEX-414) fewer are printed (`count`), and
/// `more` still says whether the window holds rows that were not read.
pub fn landed_end(feed: &Feed, read: usize) -> Value {
    value(LandedRecord::End(r::SnapshotEnd {
        count: feed.rows.len(),
        total: feed.total,
        more: (read as u64) < feed.total,
        next: None,
    }))
}

// `gic search` (NEX-32): cached PRs whose title or body holds every term.

/// Fields of a search record that hold host text.
pub const UNTRUSTED_SEARCH: &[&str] = &[
    "repo",
    "title",
    "snippet",
    "comment_by",
    "headline",
    "author",
    "pr_author",
];

/// The `meta` record of `search`. Only the cache: no sync time, each row
/// says when gic read it.
pub fn search_meta(
    account: &str,
    query: &str,
    found: &crate::search::Found,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    let trust = Trust::strictest(
        found
            .hits
            .iter()
            .map(|h| Trust::host_text(vis.of_id(h.pr.id.repo_db_id)))
            .chain(
                found
                    .commits
                    .iter()
                    .map(|c| Trust::host_text(vis.of_name(&c.repo))),
            ),
    );
    value(SearchRecord::Meta(r::SearchMeta {
        schema: SCHEMA,
        command: "search",
        account: account.to_owned(),
        read_at_ms: now_ms,
        query: clean(query),
        untrusted_fields: UNTRUSTED_SEARCH,
        trust,
    }))
}

/// One PR a search found. `matched_in` is `title`, `body`, or null when
/// the terms matched in different ways; `words` is true when every term
/// matched as a word (these rank first).
pub fn search_hit(hit: &crate::search::Hit, vis: &Visibility) -> Value {
    use crate::search::Field;
    let pr = &hit.pr;
    value(SearchRecord::Pr(r::SearchPr {
        id: pr.id.to_string(),
        repo: clean(&pr.pr_ref.full_name),
        number: pr.pr_ref.number,
        title: clean(&pr.title),
        author: opt(pr.author_login.as_deref()),
        author_association: opt(pr.author_association.as_deref()),
        state: pr.state.as_str(),
        draft: pr.is_draft,
        matched_in: hit.field.map(|f| match f {
            Field::Title => "title",
            Field::Body => "body",
            Field::Comment => "comment",
            Field::Commit => "commit",
        }),
        comment_by: hit.by.clone(),
        commit_oid: hit.oid.clone(),
        snippet: hit.snippet.text("..."),
        words: hit.words,
        updated_at_ms: pr.updated_at_ms,
        read_at_ms: pr.fetched_at_ms,
        matched_read_at_ms: hit.read_at_ms,
        trust: Trust::host_text(vis.of_id(pr.id.repo_db_id)),
    }))
}

/// A landed commit whose headline holds every term.
pub fn search_commit(hit: &crate::search::CommitHit, vis: &Visibility) -> Value {
    value(SearchRecord::Commit(r::SearchCommit {
        repo: hit.repo.clone(),
        oid: hit.oid.clone(),
        headline: hit.headline.clone(),
        snippet: hit.snippet.text("..."),
        pr: match hit.pr {
            PrLink::Pr(n) => Some(n),
            _ => None,
        },
        pr_known: hit.pr != PrLink::Unknown,
        pr_author: hit.pr_author.as_ref().and_then(|(who, _)| who.clone()),
        pr_author_association: opt(hit.pr_author_association.as_deref()),
        author: hit.author.clone(),
        landed_at_ms: hit.landed_at_ms,
        words: hit.words,
        trust: Trust::host_text(vis.of_name(&hit.repo)),
    }))
}

/// The `end` record of `search`: best first, no cursor. `count` is every
/// record printed; `total` the PRs that matched, `commits_total` the
/// landed commits.
pub fn search_end(found: &crate::search::Found) -> Value {
    value(SearchRecord::End(r::SearchEnd {
        count: found.hits.len() + found.commits.len(),
        total: found.total,
        commits_total: found.commits_total,
        more: found.hits.len() < found.total || found.commits.len() < found.commits_total,
        next: None,
    }))
}

// `gic pr status` (NEX-101): why one PR waits, as one record.

/// Fields of a `pr_status` record that hold host text.
pub const UNTRUSTED_PR_STATUS: &[&str] = &[
    "repo",
    "summary",
    "blockers",
    "required_checks",
    "areas",
    "journey",
    "standing",
    "drift",
    "checked_on_head",
    "checks_end",
    // The last release's tag (#669).
    "release_rhythm",
    // A release's tag (NEX-407).
    "unreleased",
];

/// The PR a target names in this cache; `None` when an `owner/repo#n` is
/// not in it. A target on another host is refused: the account's token is
/// never sent there, and the log does not get its repo's name (#747).
pub async fn find_pr(
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
) -> Result<Option<gic_proto::PrId>> {
    use crate::grammar::PrTarget;
    let host = &cache.account().host;
    match target {
        PrTarget::Id(id) if id.host != *host => Err(Error::WriteRefused(format!(
            "{} is on another host than this account ({host})",
            clean(&id.to_string())
        ))),
        PrTarget::Id(id) => Ok(Some(id.clone())),
        PrTarget::Ref {
            host: Some(h),
            full_name,
            ..
        } if h != host => Err(Error::WriteRefused(format!(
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
        let pr = read_pr(provider, cache, &full_name, number, clock).await?;
        let (verdict, _) = crate::merge::of(&pr.summary, pr.detail.as_ref());
        // A merged or closed PR says UNKNOWN for good (NEX-180).
        if verdict != crate::merge::Verdict::Unknown
            || pr.summary.state != gic_proto::PrState::Open
            || tries >= crate::merge::RETRIES
        {
            return Ok(());
        }
        tries += 1;
        tokio::time::sleep(crate::merge::RETRY).await;
    }
}

/// `pr status --sync`: `fetch_pr`, then an open PR's base drift (NEX-387)
/// or the first release of a merged one that Landed does not hold (#42).
/// Only this command reads them in the shell: `:next`'s sync, writes
/// and `ci rerun` read PRs through `fetch_pr` alone (NEX-410).
pub async fn fetch_pr_status<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    clock: crate::session::Clock,
) -> Result<()> {
    crate::events::not_held(cache, clock).await?;
    fetch_pr(provider, cache, target, clock).await?;
    let id = find_pr(cache, target).await?.ok_or_else(not_stored)?;
    let pr = cache.get_pr(id.clone()).await?.ok_or_else(not_stored)?;
    read_drift(provider, cache, &pr, clock).await?;
    crate::first_release::read_for_command(provider, cache, id, clock).await
}

/// A command starts no new slice of the PRs merged since the merge base
/// after this long. In a busy repo the whole read took up to 90 s, and an agent
/// often stops a command before that (#1054).
const DRIFT_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Read an open PR's base drift (NEX-387): its whole file list for its
/// head when the cache holds none or a cut one (the PR view's rule,
/// NEX-410), then the merge base and the PRs merged since. Not the
/// compare when a read for the same head and base is younger than
/// `drift::FRESH_MS`: which PRs touch the files is worked out when the
/// cache is read, so the file list alone is enough (NEX-417). Nothing
/// while a stored rate limit holds the account; a limit it meets is
/// stored for every process. A host error is stored with the drift and
/// logged; it does not fail the command, whose record then says what is
/// known.
pub async fn read_drift<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    pr: &crate::cache::PrView,
    clock: crate::session::Clock,
) -> Result<()> {
    let Some(target) = crate::drift::Target::of(&pr.summary) else {
        return Ok(());
    };
    // Only a whole read is fresh: one whose merged PRs failed, or were
    // not all read (a low budget, the page cap), is read again at once
    // (review of #582).
    let fresh = matches!(&pr.drift, Some(crate::drift::Drift::Read(m))
        if m.read_at_ms + crate::drift::FRESH_MS > clock()
            && m.prs_failed.is_none()
            && (m.prs.complete
                || m.prs
                    .not_known
                    .is_some_and(|w| w != crate::drift::NotKnown::NotChecked)));
    // A read the TUI stored without the PR's whole file list still
    // wants the list (NEX-417).
    let files = crate::session::files_wanted(pr);
    if fresh && !files {
        tracing::info!("base drift: the stored read is fresh");
        return Ok(());
    }
    if crate::events::rate_limit_held(cache, clock)
        .await?
        .is_some()
    {
        tracing::info!("base drift not read: a rate limit holds the account");
        return held_back(cache, &target, clock).await;
    }
    if files
        && let Err(e) = crate::session::read_viewed_and_files(
            provider,
            cache,
            &pr.summary.id,
            clock,
            Vec::new(),
        )
        .await
    {
        if e.code() == crate::ErrorCode::Cache {
            return Err(e);
        }
        tracing::warn!("PR file list not read: {}", e.log_text());
        // A limit binds the account: store it and ask nothing more.
        if e.code() == crate::ErrorCode::RateLimited {
            crate::events::hold_rate_limit(cache, &e, clock).await;
            return held_back(cache, &target, clock).await;
        }
    }
    if fresh {
        tracing::info!("base drift: the stored read is fresh; read the PR's files only");
        return Ok(());
    }
    let out = crate::drift::read(provider, cache, &target, clock, Some(DRIFT_LIMIT)).await?;
    if let Some(secs) = out.retry_after_secs {
        let limit = crate::Error::RateLimited {
            host: cache.account().host.to_string(),
            retry_after_secs: secs,
        };
        crate::events::hold_rate_limit(cache, &limit, clock).await;
    }
    tracing::info!(
        pages = out.pages,
        complete = out.complete,
        error = out.error.map(crate::ErrorCode::as_str),
        "base drift read for a command"
    );
    Ok(())
}

/// A drift read a rate limit held back: stored as a failed read of this
/// head and base (`rate_limited`), so the record says why it is not
/// newer (review of #582). The facts read before stay.
async fn held_back(
    cache: &crate::cache::Cache,
    target: &crate::drift::Target,
    clock: crate::session::Clock,
) -> Result<()> {
    cache
        .record_drift_failed(
            target.id.clone(),
            crate::ErrorCode::RateLimited.as_str(),
            clock(),
            &target.head_oid,
            &target.base_ref,
        )
        .await?;
    Ok(())
}

/// Read one PR's detail from the host, store it, and give the stored PR.
pub async fn read_pr<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    full_name: &str,
    number: u64,
    clock: crate::session::Clock,
) -> Result<crate::cache::PrView> {
    let started = clock();
    let detail = provider.pr_by_number(full_name, number).await?;
    let id = gic_proto::PrId {
        host: cache.account().host.clone(),
        repo_db_id: detail.pr.repo.db_id,
        number: detail.pr.number,
    };
    let now_named = detail.pr.repo.full_name.clone();
    cache.record_pr_detail(started, detail).await?;
    if !now_named.eq_ignore_ascii_case(full_name) {
        cache
            .record_old_name(full_name.to_owned(), id.repo_db_id, started)
            .await?;
    }
    cache.get_pr(id).await?.ok_or_else(not_stored)
}

/// The name and number a target names: a stable ID must be in the cache.
pub async fn name_and_number(
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
) -> Result<(String, u64)> {
    use crate::grammar::PrTarget;
    find_pr(cache, target).await?;
    match target {
        PrTarget::Ref {
            full_name, number, ..
        } => Ok((full_name.clone(), *number)),
        PrTarget::Id(id) => {
            let pr = cache.get_pr(id.clone()).await?.ok_or_else(not_stored)?;
            Ok((pr.summary.pr_ref.full_name.clone(), pr.summary.id.number))
        }
    }
}

fn not_stored() -> Error {
    Error::not_cached("this PR's detail is not in the local cache")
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
pub fn pr_status_meta(
    account: &str,
    pr: &crate::cache::PrView,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    value(PrStatusRecord::Meta(r::PrStatusMeta {
        schema: SCHEMA,
        command: "pr status",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        synced_at_ms: pr.detail.as_ref().map(|d| d.fetched_at_ms),
        untrusted_fields: UNTRUSTED_PR_STATUS,
        trust: Trust::host_text(vis.of_id(pr.summary.id.repo_db_id)),
    }))
}

/// The `end` record of `pr status`: one record, no cursor.
pub fn pr_status_end() -> Value {
    value(PrStatusRecord::End(r::OneEnd {
        count: 1,
        more: false,
        next: None,
    }))
}

/// One blocker as a record: its code, and the checks, count or approvals
/// that go with it.
fn blocker_record(b: &crate::merge::Blocker) -> r::Blocker {
    use crate::merge::Blocker;
    let code = b.code();
    match b {
        Blocker::RequiredChecksFailing(v)
        | Blocker::RequiredChecksMissing(v)
        | Blocker::RequiredChecksPending(v) => r::Blocker::Checks {
            code,
            checks: v.iter().map(|n| clean(n)).collect(),
        },
        Blocker::WorkflowsWaiting(n) | Blocker::ThreadsUnresolved(n) => {
            r::Blocker::Count { code, count: *n }
        }
        Blocker::ReviewRequired(k) => r::Blocker::Approvals {
            code,
            approvals_required: *k,
        },
        Blocker::LayerBelow {
            position,
            number,
            why,
        } => r::Blocker::Layer {
            code,
            position: *position,
            number: *number,
            why: why.code(),
        },
        _ => r::Blocker::Code { code },
    }
}

// `gic next` (NEX-64): the PRs that wait on me, with a reason each.

/// Fields of a `next` record that hold host text.
pub const UNTRUSTED_NEXT: &[&str] = &[
    "repo",
    "title",
    "author",
    "asked_by",
    "reasons.asked_by",
    "fixes.repo",
    "blockers",
    "waiting_error",
    "areas",
    "duplicates",
    "url",
];

/// The `meta` record of `next`: each built-in search's freshness, and
/// what gic could not tell. `snoozes_error`: why the snooze file could
/// not be read (#822).
pub fn next_meta(
    account: &str,
    q: &crate::next::NextQueue,
    now_ms: i64,
    vis: &Visibility,
    snoozes: &crate::next::snooze::Snoozes,
    snoozes_error: Option<&str>,
) -> Value {
    use crate::next::{IssueSource, Source};
    // As each row's label: a row can name other repos (#621).
    let trust = Trust::strictest(
        q.rows
            .iter()
            .map(|row| duplicates_trust(&row.pr, vis))
            .chain(q.issues.iter().map(|row| next_issue_trust(row, vis))),
    );
    let source = |name: &'static str, sync: &Option<crate::cache::SyncStatus>| r::NextSource {
        source: name,
        synced_at_ms: sync.as_ref().and_then(|s| s.last_synced_at_ms),
        complete: sync.as_ref().and_then(|s| s.complete),
        error: sync
            .as_ref()
            .and_then(|s| s.last_error.as_ref())
            .map(|e| e.code.clone()),
        total: sync.as_ref().and_then(|s| s.total),
        hidden: sync
            .as_ref()
            .and_then(|s| s.hidden.as_ref())
            .map(|h| h.count),
        waiting_error: sync
            .as_ref()
            .and_then(|s| s.waiting_error.as_deref())
            .map(clean),
    };
    value(NextRecord::Meta(Box::new(r::NextMeta {
        schema: SCHEMA,
        command: "next",
        account: account.to_owned(),
        read_at_ms: now_ms,
        sources: q
            .sources
            .iter()
            .map(|(s, sync)| {
                source(
                    match s {
                        Source::ReviewRequested => "review_requested",
                        Source::Mine => "mine",
                        Source::Reviewed => "reviewed",
                    },
                    sync,
                )
            })
            .collect(),
        unknown: r::NextUnknown {
            merge_not_read: q.unknown.merge_not_read,
            state_not_known: q.unknown.state_not_known,
            review_not_known: q.unknown.review_not_known,
            threads_not_read: q.unknown.threads_not_read,
            asks_not_known: q.unknown.asks_not_known,
            asks_cut: q.unknown.asks_cut,
            prs: q.unknown.prs,
        },
        issue_sources: q
            .issue_sources
            .iter()
            .map(|(s, sync)| {
                source(
                    match s {
                        IssueSource::Assigned => "assigned",
                        IssueSource::Mentioned => "mentioned",
                    },
                    sync,
                )
            })
            .collect(),
        issue_unknown: r::NextIssueUnknown {
            fix: q.issue_unknown.fix,
            asks: q.issue_unknown.asks,
            issues: q.issue_unknown.issues,
        },
        old_facts: q.old_facts(now_ms),
        snoozed: q
            .rows
            .iter()
            .filter(|r| crate::next::snooze::holds_row(snoozes, r))
            .count()
            + q.issues
                .iter()
                .filter(|r| !r.covered && crate::next::issues::holds(snoozes, r))
                .count(),
        snoozes_error: snoozes_error.map(clean),
        follows_error: q.followed_problem.as_deref().map(clean),
        untrusted_fields: UNTRUSTED_NEXT,
        trust,
    })))
}

/// One PR that waits on me: its reasons in order, the first decides its
/// `group` (1 review requested … 5 ready to merge, 6 threads that wait
/// on me; my unsent review is 3).
pub fn next_row(
    row: &crate::next::NextRow,
    now_ms: i64,
    vis: &Visibility,
    snoozes: &crate::next::snooze::Snoozes,
) -> Value {
    use crate::next::Reason;
    let pr = &row.pr;
    let details = pr.details.as_ref();
    value(NextRecord::Pr(Box::new(r::NextPr {
        id: pr.id.to_string(),
        repo: clean(&pr.pr_ref.full_name),
        number: pr.pr_ref.number,
        title: clean(&pr.title),
        author: pr.author_login.as_deref().map(clean),
        author_kind: pr.author_kind.as_str(),
        author_association: opt(pr.author_association.as_deref()),
        state: pr.state.as_str(),
        draft: pr.is_draft,
        group: row.group(),
        lane: row.lane().code(),
        stale: row.stale,
        reasons: row
            .reasons
            .iter()
            .map(|reason| match reason {
                Reason::Blocked(b) => r::Reason::Blocked {
                    code: reason.code(),
                    blockers: b.iter().map(blocker_record).collect(),
                },
                Reason::InMergeQueue(q) => r::Reason::InQueue {
                    code: reason.code(),
                    position: q.position,
                    state: clean(&q.state),
                },
                Reason::Replies(w) => r::Reason::Replies {
                    code: reason.code(),
                    threads: w.threads,
                    bots: w.bots,
                    since_ms: w.since_ms,
                },
                Reason::Asked(a) => r::Reason::Asked {
                    code: reason.code(),
                    asked_by: a
                        .by
                        .iter()
                        .map(|(login, _)| login.as_deref().map(clean))
                        .collect(),
                    asked_by_bots: a.bots(),
                    since_ms: a.first_ms,
                },
                Reason::Unsent(p) => r::Reason::Unsent {
                    code: reason.code(),
                    comments: p.comments,
                    started_at_ms: p.created_at_ms,
                },
                _ => r::Reason::Code {
                    code: reason.code(),
                },
            })
            .collect(),
        gates: row
            .gates
            .iter()
            .map(|g| {
                use crate::next::Gate;
                let (count, more, dismissal) = match *g {
                    Gate::WorkflowsWaiting(n) | Gate::CommitsSince(n) => (Some(n), false, None),
                    Gate::ForcePushedSince { times, more } => (Some(times), more, None),
                    Gate::Dismissed(d) => (None, false, Some(d)),
                    Gate::ReReviewAsked | Gate::ApprovedByBotsOnly => (None, false, None),
                };
                r::Gate {
                    code: g.code(),
                    count,
                    more,
                    was_approval: dismissal.and_then(|d| d.was_approval),
                    by_push: dismissal.and_then(|d| d.by_push),
                }
            })
            .collect(),
        url: crate::web::url(
            &crate::web::Page::Pr {
                repo: pr.pr_ref.full_name.clone(),
                number: pr.pr_ref.number,
                files: false,
            },
            &pr.pr_ref.host,
        ),
        ci: ci_code(details, now_ms),
        ci_unknown: ci_unknown(details, now_ms),
        ci_at_ms: ci_at(details),
        ci_runs: ci_runs(details, now_ms),
        review: review_code(details),
        approvals: details.and_then(|d| d.opinions).map(|o| o.approved),
        approvals_by_people: details.and_then(|d| d.opinions?.approved_by_people()),
        approvals_by_bots: details.and_then(|d| d.opinions?.bots).map(|b| b.approved),
        changes_requested: details
            .and_then(|d| d.opinions)
            .map(|o| o.changes_requested),
        changes_requested_by_people: details
            .and_then(|d| d.opinions?.changes_requested_by_people()),
        changes_requested_by_bots: details
            .and_then(|d| d.opinions?.bots)
            .map(|b| b.changes_requested),
        checked_at_ms: details.map(|d| d.fetched_at_ms),
        waits_since_ms: row.waits_since_ms(),
        updated_at_ms: pr.updated_at_ms,
        read_at_ms: pr.fetched_at_ms,
        facts_read_at_ms: row.facts_at_ms,
        old_facts: row.old_facts(now_ms).is_some(),
        not_seen_since_ms: row.not_seen_since_ms,
        snoozed: crate::next::snooze::holds_row(snoozes, row),
        read_by_viewer: pr.details.as_ref().and_then(|d| d.read_by_viewer),
        mergeable: mergeable_record(crate::merge::mergeable(pr, None)),
        size: size_record(pr.details.as_ref()),
        areas: areas_record(pr.details.as_ref()),
        changed_since_looked: row.changed_since_looked(),
        duplicates: duplicates_record(pr.details.as_ref()),
        approval_old: row.approvals.old,
        approval_bots_only: row.approvals.bots_only,
        approval_unknown: row.approvals.why.map(|w| w.as_str()),
        after_changes_requested: row.approvals.after_request.map(|a| a.as_str()),
        trust: duplicates_trust(pr, vis),
    })))
}

/// The issues the PR closes that other open PRs close too (NEX-261).
fn duplicates_record(d: Option<&crate::cache::PrDetailsView>) -> OrUnknown<Vec<r::Duplicate>> {
    let Some((links, read_at_ms)) = d.and_then(|d| d.links.as_ref()) else {
        return OrUnknown::UNKNOWN;
    };
    OrUnknown::Known(
        links
            .groups()
            .map(|i| r::Duplicate {
                repo: clean(&i.repo),
                number: i.number,
                prs: i
                    .prs
                    .iter()
                    .map(|p| r::DuplicatePr {
                        repo: clean(&p.repo),
                        number: p.number,
                        title: clean(&p.title),
                        author: p.author.as_deref().map(clean),
                        author_kind: p.author_kind.as_str(),
                        author_association: None,
                        draft: p.draft,
                        created_at_ms: p.created_at_ms,
                    })
                    .collect(),
                more: i.more,
                read_at_ms: *read_at_ms,
            })
            .collect(),
    )
}

/// A `:next` row's label: its repo's, and the label of each other repo
/// a duplicate names (#621). A repo gic does not store is `unknown`.
fn duplicates_trust(pr: &crate::cache::PrSummary, vis: &Visibility) -> Trust {
    let own = &pr.pr_ref.full_name;
    let links = pr
        .details
        .as_ref()
        .and_then(|d| d.links.as_ref())
        .map(|(links, _)| links);
    let named = links.into_iter().flat_map(|links| {
        links.groups().flat_map(|i| {
            std::iter::once(i.repo.as_str()).chain(i.prs.iter().map(|p| p.repo.as_str()))
        })
    });
    Trust::strictest([
        Trust::host_text(vis.of_id(pr.id.repo_db_id)),
        vis.host_text(named.filter(|repo| repo != own)),
    ])
}

/// A YOUR ISSUES row's label: its repo's, and the label of each other
/// repo whose PR is in `fixes` (#621).
fn next_issue_trust(row: &crate::next::IssueRow, vis: &Visibility) -> Trust {
    let own = &row.issue.record.repo.full_name;
    Trust::strictest([
        Trust::host_text(vis.of_id(row.issue.id.repo_db_id)),
        vis.host_text(
            row.fixes
                .iter()
                .map(|f| f.repo.as_str())
                .filter(|repo| repo != own),
        ),
    ])
}

/// Where the PR changes, from its file list for the head (NEX-173).
pub(crate) fn areas_record(d: Option<&crate::cache::PrDetailsView>) -> OrUnknown<r::Areas> {
    use crate::files::Area;
    let Some(a) = d.and_then(|d| d.areas.as_ref()) else {
        return OrUnknown::UNKNOWN;
    };
    OrUnknown::Known(r::Areas {
        areas: a
            .areas
            .iter()
            .map(|(area, n)| r::AreaCount {
                kind: area.kind(),
                path: match area {
                    Area::Dir(d) => Some(clean(d)),
                    _ => None,
                },
                files: *n,
            })
            .collect(),
        listed: a.listed,
        total: a.total,
        complete: a.complete(),
        read_at_ms: a.fetched_at_ms,
    })
}

// `gic pr overlap` (NEX-173): open PRs that change the same files.

/// Fields of a `pr overlap` record that hold host text.
pub const UNTRUSTED_OVERLAP: &[&str] = &[
    "repo", "base", "prs", "paths", "title", "author", "problems",
];

/// The `meta` record of `pr overlap`.
pub fn overlap_meta(
    account: &str,
    repo: Option<&str>,
    map: &crate::overlap::Map,
    vis: &Visibility,
) -> Value {
    let trust = Trust::strictest(
        map.groups
            .iter()
            .flat_map(|g| g.prs.iter().map(|m| m.pr.id.repo_db_id))
            .chain(map.not_known.iter().map(|n| n.pr.id.repo_db_id))
            .map(|id| Trust::host_text(vis.of_id(id))),
    );
    value(r::OverlapRecord::Meta(r::OverlapMeta {
        schema: SCHEMA,
        command: "pr overlap",
        account: account.to_owned(),
        read_at_ms: map.read_at_ms,
        repo: repo.map(clean),
        prs: map.prs,
        repos: map.repos,
        overlapping: map.overlapping(),
        not_known: map.not_known.len(),
        files_read_at_ms: map.oldest_files_ms,
        problems: map.problems.iter().map(|p| clean(p)).collect(),
        untrusted_fields: UNTRUSTED_OVERLAP,
        trust,
    }))
}

/// The rows of `pr overlap`: each group, then each PR not known. A PR's
/// `ci` comes from the row the map read, at the map's read time, as in
/// `pr list` (#881): no second read.
pub fn overlap_rows(map: &crate::overlap::Map, vis: &Visibility) -> Vec<Value> {
    let now_ms = map.read_at_ms;
    let groups = map.groups.iter().map(|g| {
        value(r::OverlapRecord::Group(r::OverlapGroup {
            repo: clean(&g.repo),
            base: clean(&g.base),
            prs: g
                .prs
                .iter()
                .map(|m| r::OverlapPr {
                    id: m.pr.id.to_string(),
                    number: m.pr.id.number,
                    title: clean(&m.pr.title),
                    author: m.pr.author_login.as_deref().map(clean),
                    author_kind: m.pr.author_kind.as_str(),
                    author_association: opt(m.pr.author_association.as_deref()),
                    draft: m.pr.is_draft,
                    mergeable: mergeable_record(crate::merge::mergeable(&m.pr, None)),
                    ci: ci_code(m.pr.details.as_ref(), now_ms),
                    ci_unknown: ci_unknown(m.pr.details.as_ref(), now_ms),
                    ci_at_ms: ci_at(m.pr.details.as_ref()),
                    ci_runs: ci_runs(m.pr.details.as_ref(), now_ms),
                    updated_at_ms: m.pr.updated_at_ms,
                    files_read_at_ms: m.files_at_ms,
                })
                .collect(),
            paths: g.paths.iter().map(|p| clean(p)).collect(),
            trust: Trust::host_text(
                g.prs
                    .first()
                    .map_or(Confidentiality::Unknown, |m| vis.of_id(m.pr.id.repo_db_id)),
            ),
        }))
    });
    let not_known = map.not_known.iter().map(|n| {
        let (listed, total) = match n.why {
            crate::overlap::Why::Cut { listed, total } => (Some(listed), Some(total)),
            _ => (None, None),
        };
        value(r::OverlapRecord::NotKnown(r::OverlapNotKnown {
            id: n.pr.id.to_string(),
            repo: clean(&n.pr.pr_ref.full_name),
            number: n.pr.id.number,
            title: clean(&n.pr.title),
            author: opt(n.pr.author_login.as_deref()),
            author_association: opt(n.pr.author_association.as_deref()),
            base: n.base.as_deref().map(clean),
            why: n.why.code(),
            listed,
            total,
            trust: Trust::host_text(vis.of_id(n.pr.id.repo_db_id)),
        }))
    });
    groups.chain(not_known).collect()
}

/// The `end` record of `pr overlap`: every row, no cursor.
pub fn overlap_end(rows: usize) -> Value {
    value(r::OverlapRecord::End(r::OneEnd {
        count: rows,
        more: false,
        next: None,
    }))
}

/// GitHub's `mergeable` as it says it (NEX-160).
pub(crate) fn mergeable_record(m: Option<(gic_proto::Mergeable, i64)>) -> OrUnknown<String> {
    m.map_or(OrUnknown::UNKNOWN, |(m, _)| {
        OrUnknown::Known(m.as_str().to_ascii_uppercase())
    })
}

/// The PR's size for its head (NEX-160).
pub(crate) fn size_record(d: Option<&crate::cache::PrDetailsView>) -> OrUnknown<r::Size> {
    d.and_then(|d| d.size).map_or(OrUnknown::UNKNOWN, |s| {
        OrUnknown::Known(r::Size {
            additions: s.additions,
            deletions: s.deletions,
            changed_files: s.changed_files,
        })
    })
}

/// One row of YOUR ISSUES (NEX-426).
pub fn next_issue(
    row: &crate::next::IssueRow,
    vis: &Visibility,
    snoozes: &crate::next::snooze::Snoozes,
) -> Value {
    let i = &row.issue;
    let r = &i.record;
    value(NextRecord::Issue(Box::new(r::NextIssue {
        id: i.id.to_string(),
        repo: clean(&r.repo.full_name),
        number: r.number,
        title: clean(&r.title),
        author: r.author_login.as_deref().map(clean),
        author_kind: r.author_kind.as_str(),
        author_association: opt(Some(&r.author_association)),
        lane: crate::next::Lane::YourIssues.code(),
        reasons: row.codes(),
        fixes: row
            .fixes
            .iter()
            .map(|f| r::NextIssueFix {
                reason: f.need.code(),
                repo: clean(&f.repo),
                number: f.number,
            })
            .collect(),
        asked_by: row
            .asked
            .iter()
            .flat_map(|a| &a.by)
            .map(|(login, _)| login.as_deref().map(clean))
            .collect(),
        asked_by_bots: row
            .asked
            .iter()
            .flat_map(|a| &a.by)
            .filter(|(_, kind)| *kind == gic_proto::AuthorKind::Bot)
            .count(),
        waits_since_ms: row.waits_since_ms(),
        updated_at_ms: r.updated_at_ms,
        synced_at_ms: i.fetched_at_ms,
        url: crate::web::url(
            &crate::web::Page::Issue {
                repo: r.repo.full_name.clone(),
                number: r.number,
            },
            &i.id.host,
        ),
        snoozed: crate::next::issues::holds(snoozes, row),
        covered: row.covered,
        trust: next_issue_trust(row, vis),
    })))
}

/// Fields of `next --following` that hold host text.
/// `standing` holds a prerelease's tag.
pub const UNTRUSTED_FOLLOWING: &[&str] = &["repo", "subject", "release", "standing"];

/// The `meta` record of `next --following` (NEX-438, ADR 0036).
pub fn following_meta(
    account: &str,
    now_ms: i64,
    page: &crate::follow_log::LogPage,
    since_ms: Option<i64>,
    follows_error: Option<&str>,
    vis: &Visibility,
) -> Value {
    value(r::FollowingRecord::Meta(r::FollowingMeta {
        schema: SCHEMA,
        command: "next --following",
        account: account.to_owned(),
        read_at_ms: now_ms,
        passed_ms: page.passed_ms,
        since_ms,
        follows_error: follows_error.map(clean),
        untrusted_fields: UNTRUSTED_FOLLOWING,
        trust: Trust::strictest(
            page.rows
                .iter()
                .map(|row| Trust::host_text(vis.of_id(row.pr.repo_db_id))),
        ),
    }))
}

/// A `change` record of `next --following`: one event of the log.
pub fn following_change(row: &crate::follow_log::Logged, vis: &Visibility) -> Value {
    value(r::FollowingRecord::Change(Box::new(r::FollowingChange {
        seq: row.seq,
        change: row.change.to_string(),
        pr: row.pr.to_string(),
        repo: row.repo.as_deref().map(clean),
        number: row.pr.number,
        kind: row.kind.as_str(),
        subject: clean(&row.subject),
        at_ms: row.host_ms,
        seen_ms: row.seen_ms,
        standing: row.standing.as_ref().map(|s| r::FollowingStanding {
            stage: s.stage.clone(),
            track: s.track.clone(),
            why: s.why.clone(),
            ci: s.ci.clone(),
            release: s.release.as_deref().map(clean),
            prerelease: s.prerelease.as_deref().map(clean),
            only_prereleases: s.only_prereleases,
            review: s.review.clone(),
        }),
        standing_read_ms: row.standing_read_ms,
        followed: row.followed,
        next: format!("gic pr status {}", row.pr),
        trust: Trust::host_text(vis.of_id(row.pr.repo_db_id)),
    })))
}

/// The `end` record of `next --following`: `next` is the cursor, `null`
/// while the cache has no change log.
pub fn following_end(page: &crate::follow_log::LogPage) -> Value {
    value(r::FollowingRecord::End(r::OneEnd {
        count: page.rows.len(),
        more: page.more,
        next: page.log_id.as_ref().map(|id| {
            Cursor {
                cache_id: id.clone(),
                seq: page.next,
            }
            .encode()
        }),
    }))
}

/// The `end` record of `next`: the rows printed, and `more` when
/// `--limit` cut the queue; no cursor.
pub fn next_end(count: usize, more: bool) -> Value {
    value(NextRecord::End(r::OneEnd {
        count,
        more,
        next: None,
    }))
}

/// The `pr status` verdict as its code: a closed or merged PR says so.
pub fn verdict_code(state: gic_proto::PrState, verdict: &crate::merge::Verdict) -> &'static str {
    use crate::merge::Verdict;
    use gic_proto::PrState;
    match (state, verdict) {
        (PrState::Merged, _) => "merged",
        (PrState::Closed, _) => "closed",
        (PrState::Open, Verdict::Ready) => "ready",
        (PrState::Open, Verdict::Blocked) => "blocked",
        (PrState::Open, Verdict::InQueue(_)) => "in_merge_queue",
        (PrState::Open, Verdict::Unknown) => "unknown",
        (PrState::Open, Verdict::NotRead) => "not_read",
    }
}

/// The merge facts of the stored detail, while it is for the row's head:
/// a push makes them old.
fn head_facts<'a>(
    s: &crate::cache::PrSummary,
    detail: Option<&'a crate::cache::PrDetailView>,
) -> Option<&'a crate::merge::MergeFacts> {
    let head = s.details.as_ref().and_then(|r| r.head_sha.as_deref());
    detail
        .filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head)
        .and_then(|d| d.merge.as_ref())
}

/// The base branch's required checks, as `pr status` says them and `gic
/// ci` marks them (NEX-406): from rules read for the row's head. `None`:
/// not read, or GitHub listed the rule sets in part, which cannot name
/// every required check.
fn required_checks<'a>(
    s: &crate::cache::PrSummary,
    detail: Option<&'a crate::cache::PrDetailView>,
) -> Option<&'a [String]> {
    head_facts(s, detail)
        .and_then(|f| f.rules.as_ref())
        .filter(|r| r.complete)
        .map(|r| r.required_checks.as_slice())
}

/// Why one PR waits (NEX-79): the verdict, the blockers as fixed codes,
/// and the facts they come from. What gic does not know for the PR's
/// head is `"unknown"`, never a guess.
pub fn pr_status(pr: &crate::cache::PrView, now_ms: i64, vis: &Visibility) -> Value {
    value(PrStatusRecord::PrStatus(Box::new(pr_status_row(
        pr, now_ms, vis,
    ))))
}

/// The `pr status` row as its type: `agent-context` holds it too
/// (NEX-236).
pub fn pr_status_row(pr: &crate::cache::PrView, now_ms: i64, vis: &Visibility) -> r::PrStatus {
    use crate::merge;
    use crate::review::ReviewNow;
    use gic_proto::{PrState, ReviewDecision};
    let s = &pr.summary;
    let row = s.details.as_ref();
    // The merge facts of a detail from before the PR ended are of an open
    // PR (#661): not known for this one.
    let ended =
        crate::journey::before_end(s.state, pr.detail.as_ref().and_then(|d| d.life.as_ref()));
    let merge_detail = pr.detail.as_ref().filter(|_| !ended);
    let (verdict, blockers) = merge::of(s, merge_detail);
    let verdict_code = verdict_code(s.state, &verdict);
    let head = row.and_then(|r| r.head_sha.as_deref());
    let facts = head_facts(s, merge_detail);
    let known = |v: Option<&String>| v.map_or(OrUnknown::UNKNOWN, |v| OrUnknown::Known(clean(v)));
    // The base's rules do not change with the PR's end.
    let rules = head_facts(s, pr.detail.as_ref()).and_then(|f| f.rules.as_ref());
    let checks_end = match &pr.detail {
        Some(d) => checks_end_record(s, d),
        // No detail: while the row says CI runs, not known.
        None if row.and_then(|r| r.ci_state) == Some(gic_proto::CiState::Pending) => {
            (Some(OrUnknown::UNKNOWN), Some(Some("not_read")))
        }
        None => (None, None),
    };
    // Beside "not released" only (#669). The PR view's read gives it
    // with the landing; without it, it was not read.
    let release_rhythm = match pr.landing.as_ref().and_then(|l| l.rhythm.as_ref()) {
        _ if standing_of(pr, now_ms).stage != crate::standing::Stage::Unreleased => (None, None),
        Some(rhythm) => release_rhythm_record(Some(rhythm)),
        None => release_rhythm_record(Some(&crate::release_rhythm::Rhythm::NotRead)),
    };
    // What waits to ship beside it, only while no release holds it
    // (NEX-407): not beside a placement that is not known.
    let unreleased = (pr.landing.as_ref())
        .filter(|l| crate::journey::landed(s.state, Some(l)) && l.waits_for_release())
        .map(|l| unreleased((l.unreleased.as_ref()).map(|u| (&u.unreleased, u.read_failed))));
    let auto_merge = auto_merge_record(pr, now_ms);
    r::PrStatus {
        id: s.id.to_string(),
        repo: clean(&s.pr_ref.full_name),
        number: s.id.number,
        state: s.state.as_str(),
        draft: s.is_draft,
        head: head.map(str::to_owned),
        verdict: verdict_code,
        summary: match s.state {
            PrState::Open => merge::words(&verdict, &blockers),
            other => other.as_str().to_owned(),
        },
        blockers: blockers.iter().map(blocker_record).collect(),
        merge_state: known(facts.and_then(|f| f.state.as_ref())),
        mergeable: mergeable_record(merge::mergeable(s, pr.detail.as_ref()).filter(|_| !ended)),
        size: size_record(row),
        areas: areas_record(row),
        queue: facts.map_or(OrUnknown::UNKNOWN, |f| {
            OrUnknown::Known(f.queue.as_ref().map(|q| r::Queue {
                position: q.position,
                state: clean(&q.state),
                eta_secs: q.eta_secs,
            }))
        }),
        required_checks: required_checks(s, pr.detail.as_ref()).map_or(OrUnknown::UNKNOWN, |n| {
            OrUnknown::Known(n.iter().map(|n| clean(n)).collect())
        }),
        approvals_required: rules.map_or(OrUnknown::UNKNOWN, |r| {
            OrUnknown::Known(r.required_approvals)
        }),
        // GitHub's decision. `null` was also seen where a ruleset asks
        // for an approval (NEX-168): "none" only when the base's rules,
        // read whole, ask for none, as the PR view says.
        review: match row.map_or(ReviewNow::Unknown, |r| r.review_now()) {
            ReviewNow::Decision(d) => OrUnknown::Known(match d {
                ReviewDecision::Approved => "approved",
                ReviewDecision::ChangesRequested => "changes_requested",
                ReviewDecision::ReviewRequired => "review_required",
            }),
            ReviewNow::NoDecision(_)
                if s.state == PrState::Open
                    && rules.is_some_and(|r| r.complete && r.required_approvals.is_none()) =>
            {
                OrUnknown::Known("none")
            }
            ReviewNow::NoDecision(_) | ReviewNow::Unknown => OrUnknown::UNKNOWN,
        },
        approvals: row.and_then(|r| r.opinions).map(|o| o.approved),
        changes_requested: row.and_then(|r| r.opinions).map(|o| o.changes_requested),
        approvals_by_people: row.and_then(|r| r.opinions?.approved_by_people()),
        approvals_by_bots: row.and_then(|r| r.opinions?.bots).map(|b| b.approved),
        changes_requested_by_people: row.and_then(|r| r.opinions?.changes_requested_by_people()),
        changes_requested_by_bots: row
            .and_then(|r| r.opinions?.bots)
            .map(|b| b.changes_requested),
        pending_review: pending_review_record(pr.detail.as_ref()),
        auto_merge: auto_merge.0,
        auto_merge_at_ms: auto_merge.1,
        auto_merge_unknown: auto_merge.2,
        ci: ci_code(row, now_ms),
        ci_unknown: ci_unknown(row, now_ms),
        ci_at_ms: ci_at(row),
        ci_runs: ci_runs(row, now_ms),
        checked_at_ms: pr.detail.as_ref().map(|d| d.fetched_at_ms),
        checks_end: checks_end.0,
        checks_end_unknown: checks_end.1,
        journey: journey_record(pr, now_ms),
        standing: standing_record(pr, now_ms),
        release_rhythm: release_rhythm.0,
        release_rhythm_unknown: release_rhythm.1,
        unreleased_unknown: unreleased.as_ref().map(|(_, why)| *why),
        unreleased: unreleased.map(|(u, _)| u),
        drift: drift_record(pr),
        drift_error: match &pr.drift {
            Some(crate::drift::Drift::NotRead { failed: Some(f) }) => Some(clean(&f.code)),
            _ => None,
        },
        checked_on_head: checked_record(pr),
        trust: Trust::host_text(vis.of_id(s.id.repo_db_id)),
    }
}

/// Reviewers a `checked_on_head` record lists at most: 10 pushed the
/// status out of `agent-context` at its smallest budget (8 KiB). `pr
/// show` lists every review.
pub const CHECKED_REVIEWERS_LISTED: usize = 5;

/// Owners a `checked_on_head` record lists at most, for the same budget.
pub const CHECKED_OWNERS_LISTED: usize = 5;

/// Check names each list of `checked_on_head` holds at most.
pub const CHECKED_NAMES_LISTED: usize = 10;

/// What was checked on the head (#672): as the read filled it, else
/// from the view alone (no stored commits or CODEOWNERS).
fn checked_record(pr: &crate::cache::PrView) -> r::CheckedOnHead {
    use crate::checked::{Fact, On, Since};
    let c = pr
        .checked
        .clone()
        .unwrap_or_else(|| crate::checked::of(pr, None, None));
    fn part<T, U>(f: &Fact<T>, to: impl Fn(&T) -> U) -> (OrUnknown<U>, Option<&'static str>) {
        match f {
            Fact::Known(t) => (OrUnknown::Known(to(t)), None),
            Fact::NotKnown(why) => (OrUnknown::UNKNOWN, Some(why.as_str())),
        }
    }
    let (reviews, reviews_unknown) = part(&c.reviews, |r| r::CheckedReviews {
        reviewers_total: r.rows.len() as u64,
        reviewers: (r.rows.iter().take(CHECKED_REVIEWERS_LISTED))
            .map(|x| {
                let (on, commit, since, in_pr) = match &x.on {
                    // `head` names the commit: not twice.
                    On::Head => ("head", None, None, None),
                    On::Older { commit, since } => {
                        let (n, in_pr) = match since {
                            Since::Commits(n) => (Some(*n), Some(true)),
                            Since::Gone => (None, Some(false)),
                            Since::NotKnown => (None, None),
                        };
                        ("older", Some(commit.clone()), n, in_pr)
                    }
                    On::NoCommit => ("no_commit", None, None, None),
                    On::NotKnown => ("unknown", None, None, None),
                };
                r::CheckedReviewer {
                    login: x.login.as_deref().map(clean),
                    kind: x.kind.as_str(),
                    state: clean(&x.state).to_lowercase(),
                    submitted_at_ms: x.at_ms,
                    on,
                    commit,
                    commits_since: since,
                    commit_in_pr: in_pr,
                    write_access: x.writer,
                }
            })
            .collect(),
        cut: r.cut,
        head_approvals_by_people: r.on_head.people,
        head_approvals_by_bots: r.on_head.bots,
        head_approvals_kind_unknown: r.on_head.kind_not_known,
        head_approvals_without_write: r.on_head.without_write,
        head_approvals_write_unknown: r.on_head.write_not_known,
        approvals_commit_unknown: r.on_head.commit_not_known,
    });
    let names = |v: &[String]| {
        (v.iter().take(CHECKED_NAMES_LISTED))
            .map(|n| clean(n))
            .collect::<Vec<_>>()
    };
    let reruns = |v: &[(String, u32)]| {
        (v.iter().take(CHECKED_NAMES_LISTED))
            .map(|(name, attempt)| r::CheckedRerun {
                name: clean(name),
                attempt: *attempt,
            })
            .collect::<Vec<_>>()
    };
    let (required_checks, required_checks_unknown) = part(&c.checks, |k| r::CheckedChecks {
        required: k.required.len() as u64,
        never_reported: names(&k.missing),
        never_reported_total: k.missing.len() as u64,
        passed_after_failing: reruns(&k.passed_after_failing),
        passed_after_failing_total: k.passed_after_failing.len() as u64,
        run_ran_again: reruns(&k.run_ran_again),
        run_ran_again_total: k.run_ran_again.len() as u64,
        attempt_unknown: k.attempt_not_known,
    });
    let (tests, tests_unknown) = part(&c.tests, |t| r::CheckedTests {
        test_files: t.test_files,
        files: t.files,
    });
    let (owners, owners_unknown) = part(&c.owners, |o| r::CheckedOwners {
        codeowners: o.file,
        owners_total: o.owners.len() as u64,
        error_lines: o.error_lines,
        read_at_ms: o.read_at_ms,
        owners: (o.owners.iter().take(CHECKED_OWNERS_LISTED))
            .map(|x| r::CheckedOwner {
                owner: clean(&x.name),
                files: x.files,
                approved_head: x.approved_head,
            })
            .collect(),
        files_without_owner: o.without_owner,
    });
    let (base, base_unknown) = part(&c.base, |b| r::CheckedBase {
        base: clean(&b.name),
        commits_behind: b.behind,
        commits_kind: if b.first_parent {
            "first_parent"
        } else {
            "all"
        },
        read_at_ms: b.read_at_ms,
        prs_touching: b.touching,
        all_read: b.all_read,
    });
    r::CheckedOnHead {
        reviews,
        reviews_unknown,
        required_checks,
        required_checks_unknown,
        tests,
        tests_unknown,
        owners,
        owners_unknown,
        base,
        base_unknown,
    }
}

/// The account's unsent review (#676) of a detail: `unknown` when the
/// read did not ask, never "none".
fn pending_review_record(
    detail: Option<&crate::cache::PrDetailView>,
) -> OrUnknown<Option<r::PendingReview>> {
    known_or(detail.and_then(|d| d.pending_review.as_ref()).map(|p| {
        p.as_ref().map(|p| r::PendingReview {
            comments: p.comments,
            started_at_ms: p.created_at_ms,
            updated_at_ms: p.updated_at_ms,
        })
    }))
}

/// Whether auto-merge is on (#758), by the newest list or detail read of
/// the row's head (#928), with the start of that read and why it is not
/// known. An on older than the detail's limit claims nothing, as in the
/// standing: the author can turn it off with no push. An old off counts.
fn auto_merge_record(
    pr: &crate::cache::PrView,
    now_ms: i64,
) -> (
    OrUnknown<Option<r::AutoMergeOn>>,
    Option<i64>,
    Option<&'static str>,
) {
    use crate::merge::AutoMerge;
    let read = crate::merge::auto_merge(&pr.summary, pr.detail.as_ref());
    match read {
        None | Some((AutoMerge::NotKnown, _)) => (OrUnknown::UNKNOWN, None, Some("not_read")),
        Some((AutoMerge::Off, at)) => (OrUnknown::Known(None), Some(at), None),
        Some((AutoMerge::On { .. }, at)) if now_ms - at > crate::standing::DETAIL_OLD_MS => {
            (OrUnknown::UNKNOWN, Some(at), Some("old_read"))
        }
        Some((AutoMerge::On { enabled_at_ms }, at)) => (
            OrUnknown::Known(Some(r::AutoMergeOn { enabled_at_ms })),
            Some(at),
            None,
        ),
    }
}

/// The PR's standing: as its read gave it, else as of `now_ms`.
fn standing_of(pr: &crate::cache::PrView, now_ms: i64) -> crate::standing::Standing {
    pr.standing
        .clone()
        .unwrap_or_else(|| crate::standing::of_view(pr, now_ms))
}

/// How often a repo releases (#669), as a record and why it is not
/// known. Left out (`None`) when nothing waits, and for a repo with no
/// release and no tag: it says nothing.
fn release_rhythm_record(
    rhythm: Option<&crate::release_rhythm::Rhythm>,
) -> (
    Option<OrUnknown<r::ReleaseRhythm>>,
    Option<Option<&'static str>>,
) {
    use crate::release_rhythm::Rhythm;
    match rhythm {
        None | Some(Rhythm::NoReleases) => (None, None),
        Some(Rhythm::Usual(u)) => (
            Some(OrUnknown::Known(r::ReleaseRhythm {
                p50_ms: u.p50_ms,
                p25_ms: u.p25_ms,
                p75_ms: u.p75_ms,
                gaps: u.gaps(),
                prereleases: u.left_out("prerelease"),
                moving: u.left_out("moving"),
                off_main: u.left_out("off_main"),
                patches: u.left_out("patch"),
                unknown_lines: u.left_out("unknown_line"),
                same_hour: u.left_out("same_hour"),
                last_tag: clean(&u.last_tag),
                last_at_ms: u.last_at_ms,
                since_last_ms: u.since_last_ms(),
                from_ms: u.from_ms(),
                to_ms: u.read_ms,
                source: u.measure.source,
                rule: u.measure.rule.name,
            })),
            Some(None),
        ),
        Some(other) => (Some(OrUnknown::UNKNOWN), Some(other.unknown_code())),
    }
}

/// The PR's standing as a record.
fn standing_record(pr: &crate::cache::PrView, now_ms: i64) -> r::Standing {
    let s = standing_of(pr, now_ms);
    let usual = main_ci_usual_record(pr, s.stage);
    let review_wait = review_wait_record(pr, s.stage);
    r::Standing {
        review_wait_usual: review_wait.0,
        review_wait_usual_unknown: review_wait.1,
        ..standing_record_of(&s, usual)
    }
}

/// When main CI is usually done, as `r::Standing` holds it.
pub(crate) type MainCiUsualRecord = (
    Option<OrUnknown<r::MainCiUsual>>,
    Option<Option<&'static str>>,
);

/// A standing as its record says it, with when main CI is usually done
/// (also Shipped's rows, NEX-440, which do not read that: `not_read`).
pub(crate) fn standing_record_of(
    s: &crate::standing::Standing,
    main_ci_usual: MainCiUsualRecord,
) -> r::Standing {
    use crate::standing::Track;
    let (track, why) = match &s.track {
        Track::On => ("on", None),
        Track::Off(why) => ("off", Some(why.as_str())),
        Track::Unknown(why) => ("unknown", Some(why.as_str())),
    };
    r::Standing {
        stage: s.stage.as_str(),
        track,
        why,
        since_ms: s.since_ms,
        as_of_ms: s.as_of_ms,
        old_ms: s.old_ms,
        ci: s.ci.as_str(),
        ci_unknown: s
            .stage
            .has_main_ci()
            .then(|| s.ci_unknown.map(|u| u.as_str())),
        release: s.release.as_deref().map(clean),
        prerelease: s.prerelease.as_ref().map(|p| r::StandingPrerelease {
            tag: clean(&p.name),
            at_ms: p.at_ms,
            only_prereleases: p.only,
        }),
        main_ci_usual: main_ci_usual.0,
        main_ci_usual_unknown: main_ci_usual.1,
        // Shipped's rows do not read it: left out.
        review_wait_usual: None,
        review_wait_usual_unknown: None,
    }
}

/// How long the repo's merged PRs waited for review (#891), only while
/// the PR waits for one: the record of `review_wait::Wait`, as the PR's
/// read filled it.
fn review_wait_record(
    pr: &crate::cache::PrView,
    stage: crate::standing::Stage,
) -> (
    Option<OrUnknown<r::ReviewWaitUsual>>,
    Option<Option<&'static str>>,
) {
    use crate::review_wait::{NO_PERSON_REVIEW, REVIEWED_AS_DRAFT, Wait};
    let decision = (pr.summary.details.as_ref()).and_then(|d| d.review().flatten());
    if !crate::review_wait::waits(stage, decision) {
        return (None, None);
    }
    match &pr.review_wait {
        Some(Wait::Usual(u)) => (
            Some(OrUnknown::Known(r::ReviewWaitUsual {
                p25_ms: u.p25_ms,
                p50_ms: u.p50_ms,
                p75_ms: u.p75_ms,
                prs: u.measure.n,
                merged: u.total,
                no_person_review: u.left_out(NO_PERSON_REVIEW),
                reviewed_as_draft: u.left_out(REVIEWED_AS_DRAFT),
                cut: u.measure.unknown,
                from_ms: u.measure.window.map_or(0, |w| w.from_ms),
                to_ms: u.measure.window.map_or(0, |w| w.to_ms),
                source: u.measure.source,
                rule: u.measure.rule.name,
            })),
            Some(None),
        ),
        Some(other) => (
            Some(OrUnknown::UNKNOWN),
            Some(Some(other.unknown_code().unwrap_or("not_read"))),
        ),
        None => (Some(OrUnknown::UNKNOWN), Some(Some("not_read"))),
    }
}

/// How long main CI usually takes (#669), at `main_ci` only: the record of
/// `main_ci_time::Expected`, as the PR's read filled it.
fn main_ci_usual_record(
    pr: &crate::cache::PrView,
    stage: crate::standing::Stage,
) -> (
    Option<OrUnknown<r::MainCiUsual>>,
    Option<Option<&'static str>>,
) {
    use crate::main_ci_time::Expected;
    if stage != crate::standing::Stage::MainCi {
        return (None, None);
    }
    match &pr.main_ci_time {
        Some(Expected::Usual(u)) => (
            Some(OrUnknown::Known(r::MainCiUsual {
                within_ms: u.within_ms,
                done_by_ms: u.done_by_ms,
                p50_ms: u.p50_ms,
                p90_ms: u.p90_ms,
                landings: u.measure.n,
                left_out: (u.measure.excluded.iter())
                    .map(|(k, n)| ((*k).to_owned(), *n))
                    .collect(),
                first_not_seen: u.measure.unknown,
                from_ms: u.oldest_ms,
                to_ms: u.measure.window.map_or(u.oldest_ms, |w| w.to_ms),
                source: u.measure.source,
                rule: u.measure.rule.name,
            })),
            Some(None),
        ),
        Some(other) => (
            Some(OrUnknown::UNKNOWN),
            Some(Some(other.unknown_code().unwrap_or("not_read"))),
        ),
        None => (Some(OrUnknown::UNKNOWN), Some(Some("not_read"))),
    }
}

fn known_or<T>(v: Option<T>) -> OrUnknown<T> {
    v.map_or(OrUnknown::UNKNOWN, OrUnknown::Known)
}

/// PRs a `drift` record lists in `touching` and in `may_touch` at most
/// (NEX-410): a busy base would push the status out of `agent-context`
/// and grow the MCP result toward its cap.
pub const DRIFT_LISTED: usize = 20;

/// The `drift` of a `pr status` record (NEX-387).
fn drift_record(pr: &crate::cache::PrView) -> OrUnknown<r::Drift> {
    let Some(crate::drift::Drift::Read(m)) = &pr.drift else {
        return OrUnknown::UNKNOWN;
    };
    let name = &pr.summary.pr_ref.full_name;
    let refs = |it: &mut dyn Iterator<Item = &crate::drift::DriftPr>| -> Vec<String> {
        it.take(DRIFT_LISTED)
            .map(|p| clean(&format!("{name}#{}", p.number)))
            .collect()
    };
    // Without the PR's own files no count is known (review of #582).
    let total = |n: usize| m.prs.own_files.then_some(n as u64);
    let prs_touching = total(m.prs.touching().count());
    let may_touch_total = total(m.prs.may_touch().count());
    let touching = refs(&mut m.prs.touching());
    OrUnknown::Known(r::Drift {
        base: clean(&m.base),
        base_tip: m.tip_oid.clone(),
        merge_base: m.merge_base_oid.clone(),
        merge_base_at_ms: m.merge_base_at_ms,
        commits: m.commits,
        commits_kind: if m.first_parent {
            "first_parent"
        } else {
            "all"
        },
        commits_without_pr: m.without_pr,
        prs: m.prs.total,
        prs_unknown_reason: m.prs.not_known.map(crate::drift::NotKnown::as_str),
        checked_prs: m.prs.checked.len() as u64,
        complete: m.prs.complete,
        prs_touching,
        touching,
        may_touch: refs(&mut m.prs.may_touch()),
        may_touch_total,
        read_at_ms: m.read_at_ms,
        error: m.failed.as_ref().map(|f| clean(&f.code)),
        prs_error: m.prs_failed.as_ref().map(|f| clean(&f.code)),
    })
}

/// The `journey` of a `pr status` record (NEX-384).
fn journey_record(pr: &crate::cache::PrView, now_ms: i64) -> r::Journey {
    use crate::journey::{Kind, State};
    let j = crate::journey::of_view(pr, now_ms);
    let stage = |kind: Kind| {
        let s = j.stage(kind);
        r::Stage {
            state: s.state.as_str(),
            at_ms: s.at_ms,
            wait_ms: s.wait.map(|w| w.ms),
            wait_from: s.wait.map(|w| w.from.as_str()),
            unknown_reason: match s.state {
                State::Unknown(why) => Some(why.as_str()),
                _ => None,
            },
        }
    };
    let release = j
        .release
        .as_ref()
        .filter(|_| j.stage(Kind::Release).state == State::Done);
    r::Journey {
        read_at_ms: pr.detail.as_ref().map(|d| d.fetched_at_ms),
        opened: stage(Kind::Opened),
        ready: r::ReadyStage {
            stage: stage(Kind::Ready),
            drafts: known_or(j.drafts.map(|d| r::Drafts {
                opened_as_draft: d.opened_as_draft,
                back_to_draft: d.back_to_draft,
                draft_ms: d.draft_ms,
                draft_now: d.draft_now,
            })),
        },
        first_review: r::NotedStage {
            stage: stage(Kind::FirstReview),
            bot_at_ms: j.bot_review_at_ms,
        },
        approved: r::NotedStage {
            stage: stage(Kind::Approved),
            bot_at_ms: j.bot_approval_at_ms,
        },
        queued: r::QueueStage {
            stage: stage(Kind::Queued),
            entries: known_or(j.queue_entries),
            removals: known_or(j.removals.as_ref().map(|list| {
                list.iter()
                    .map(|x| r::QueueRemoval {
                        at_ms: x.at_ms,
                        reason: x.reason.as_deref().map(clean),
                    })
                    .collect()
            })),
            first_at_ms: known_or(j.queue_first_at_ms),
            in_queue_ms: known_or(j.in_queue_ms),
        },
        merged: r::MergedStage {
            stage: stage(Kind::Merged),
            by: j.merged_by.as_ref().map(|a| clean(&a.login)),
            by_kind: (pr.summary.state == gic_proto::PrState::Merged)
                .then(|| j.merged_by.as_ref().map_or("unknown", |a| a.kind.as_str())),
        },
        ci_on_base: r::CiStage {
            stage: stage(Kind::CiOnBase),
            ci: j.ci.map(ci),
            source: j.stage(Kind::CiOnBase).at_ms.map(|_| "actions"),
            time_unknown: j.ci_no_time.map(|n| n.key),
        },
        release: r::ReleaseStage {
            stage: stage(Kind::Release),
            tag: release.map(|(tag, _)| clean(tag)),
            prerelease: release.map(|(_, pre)| *pre),
            first_prerelease: j.prerelease.as_ref().map(|p| r::StandingPrerelease {
                tag: clean(&p.name),
                at_ms: p.at_ms,
                only_prereleases: p.only,
            }),
            reverted_by: j.reverted_by.clone().map(commit_link),
            reverted_by_unknown: j.reverted_by_unknown,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(cache_id: &str, gone: i64) -> EventPage {
        EventPage {
            cache_id: cache_id.into(),
            gone,
            ..EventPage::default()
        }
    }

    const ID: &str = "0123456789abcdef0123456789abcdef";

    /// A folder can have thousands of rules (Kibana's root: 3,719): the
    /// record lists the first 100 and says how many there are. Patterns
    /// and owners are host text.
    #[test]
    fn a_folders_rules_are_cut_and_counted() {
        use crate::xray::path::{FolderRule, Verdict};
        let rule = |i: usize| FolderRule {
            line: i + 1,
            pattern: format!("/p{i}\u{202e}/"),
            owners: vec!["@o/\u{1b}[31mteam".into()],
            every: i == 0,
        };
        let folder = |n: usize| Verdict::Folder {
            place: "CODEOWNERS".into(),
            rules: (0..n).map(rule).collect(),
            total: n + 7,
        };
        let (rules, total) = folder_rules(&folder(150));
        assert_eq!((rules.len(), total), (100, Some(157)));
        assert_eq!((rules[0].line, rules[99].line), (1, 100));
        assert!(rules[0].every_file && !rules[1].every_file);
        assert!(
            !rules[1].pattern.contains('\u{202e}'),
            "{}",
            rules[1].pattern
        );
        assert!(!rules[1].owners[0].contains('\u{1b}'));
        let (rules, total) = folder_rules(&Verdict::NoFile);
        assert!(rules.is_empty() && total.is_none());
    }

    /// NEX-451: a script that names a default section by its old title
    /// still finds it; a section with that title comes first.
    #[test]
    fn the_old_title_of_a_default_section_still_finds_it() {
        use crate::session::Section;
        let args = |title: &str| crate::grammar::PrListArgs {
            needs_review: false,
            mine: false,
            section: Some(title.to_owned()),
            head_prefix: None,
        };
        let mut sections = Section::defaults();
        let (_, found) = list_section(&args(" failing CHECKS"), &sections).unwrap();
        assert_eq!(found.title, "My failing PRs");
        let theirs = Section::new("Failing checks", "is:pr is:open status:failure").unwrap();
        sections.push(theirs);
        let (_, found) = list_section(&args("Failing checks"), &sections).unwrap();
        assert_eq!(found.title, "Failing checks");
        assert!(list_section(&args("Failing"), &sections).is_err());
    }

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
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: Some(7_380_000),
            fetched_at_ms: 0,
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
                green_before: false,
                runs_from_ms: Some(1),
                changes: vec![Change {
                    oid: "c".repeat(40),
                    pr: PrLink::Unknown,
                }],
                changes_total: 1,
                green_again: None,
                green_on_retry: None,
                still_red: true,
                first_red_at_ms: None,
                last_run_ms: None,
                no_run_after: None,
                not_named_after: None,
            }],
            reverts: crate::landed::RevertLink::Commit {
                oid: "b".repeat(40),
                pr: PrLink::Pr(41),
            },
            reverts_also: vec![("d".repeat(40), PrLink::None)],
            reverted_by: crate::landed::RevertLink::Unknown,
            revert: crate::landed::RevertState::NotKnown,
            retention: crate::ci::Retention::default(),
            pr_facts: Some(crate::landed::PrFacts {
                title: "Fix\u{202e} the race".into(),
                author_login: Some("sam".into()),
                author_kind: gic_proto::AuthorKind::User,
                author_association: None,
                person_reviewed: None,
            }),
            size: Some(crate::cache::Size {
                additions: 10,
                deletions: 2,
                changed_files: 3,
            }),
            ci_on: Some("d".repeat(40)),
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec!["Tests".into()],
            retry_not_known: false,
            timing: crate::landed::CiTiming {
                took_ms: Some(600_000),
                queued_ms: Some(5_000),
                ended_at_ms: None,
                failed_at_ms: None,
                actions: crate::landed::Actions::Green,
            },
            // Host text, cleaned as the workflow names are.
            failed_checks: vec![crate::landed::FailedCheck {
                name: "buildkite/\u{1b}[31mbun".into(),
                failed: 1,
            }],
            stable: None,
        };
        let vis = Visibility {
            by_name: [("org/app".to_owned(), true)].into(),
            ..Visibility::default()
        };
        assert_eq!(
            landed(&row, 5, &vis),
            json!({
                "type": "landed", "repo": "org/app", "oid": "c".repeat(40),
                "headline": "Fix  it", "author": null, "landed_at_ms": 5, "kind": "pr_merge",
                "actor": "lena", "position": 0, "pr": 42, "ci": "fail",
                "ci_on": "d".repeat(40), "failed": ["Lint"], "cancelled": [],
                "failed_checks": [{ "name": "buildkite/ [31mbun", "failed": 1 }],
                "release": { "tag": "v1.0.0-rc.1", "prerelease": true },
                "red": [{
                    "workflow": "Lint", "red_since": null, "last_green": "b".repeat(40),
                    "runs_from_ms": 1,
                    "changes": [{ "oid": "c".repeat(40), "pr": "unknown" }],
                    "changes_total": 1, "green_again": null, "green_on_retry": null,
                    "still_red": true,
                    "red_since_ms": null,
                    "stale": false, "not_named_after": null,
                }],
                "reverts": { "oid": "b".repeat(40), "pr": 41 },
                "reverts_also": [{ "oid": "d".repeat(40), "pr": "direct" }],
                "reverted_by": "unknown",
                "ship": "unknown", "ship_unknown": "revert_not_known",
                "ship_prerelease": null,
                "pr_title": "Fix  the race", "pr_author": "sam", "pr_author_kind": "user",
                "pr_author_association": null,
                "size": { "additions": 10, "deletions": 2, "changed_files": 3 },
                "no_pr": false, "passed_on_retry": ["Tests"],
                "ci_took_ms": 600_000, "ci_took_unknown": null, "ci_queued_ms": 5_000,
                "released_after_ms": 7_380_000,
                "new": false,
                "trust": { "integrity": "untrusted", "confidentiality": "private" },
            })
        );
        let mut direct = row.clone();
        direct.pr = PrLink::None;
        direct.pr_facts = None;
        direct.ci = Ci::NoRuns;
        direct.release = Release::Unknown;
        let v = landed(&direct, 5, &vis);
        assert_eq!(
            (&v["pr"], &v["ci"], &v["release"], &v["no_pr"]),
            (
                &json!("direct"),
                &json!("no_runs"),
                &json!("unknown"),
                &json!(true)
            )
        );
        // #946: a prerelease holds it and its stable placement was not
        // read: `released`, and whether only the prerelease ships it is
        // not known, never `false`.
        let mut pre = row.clone();
        pre.revert = crate::landed::RevertState::None;
        pre.stable = None;
        let v = landed(&pre, 5, &vis);
        assert_eq!(
            (&v["ship"], &v["ship_prerelease"]),
            (&json!("released"), &json!(null))
        );
        // NEX-162: a force push skipped review even when its commit has a
        // PR.
        let mut forced = row.clone();
        forced.kind = "force_push".into();
        assert_eq!(landed(&forced, 5, &vis)["no_pr"], json!(true));
        // NEX-75: past the repo's CI retention, "no runs" may be deleted
        // history: unknown.
        let later = 5 + 90 * crate::ci::DAY_MS;
        assert_eq!(landed(&direct, later, &vis)["ci"], json!("unknown"));
        // #870: CI that waits to start, and CI not finished where gic does
        // not know whether it runs or waits.
        for (ci, word) in [
            (Ci::Running, "running"),
            (Ci::Waiting, "waiting"),
            (Ci::Pending, "pending"),
        ] {
            let mut r = row.clone();
            r.ci = ci;
            assert_eq!(landed(&r, 5, &vis)["ci"], json!(word));
        }
        // NEX-313: what waits to ship, from the window's facts; a repo
        // they do not hold is not known.
        let mut feed = crate::landed::Feed {
            rows: vec![row.clone(), direct],
            ..Default::default()
        };
        assert_eq!(branches(&feed, 5, &vis)[0]["unreleased"], json!("unknown"));
        assert_eq!(
            branches(&feed, 5, &vis)[0]["unknown_reason"],
            json!("not_read")
        );
        feed.facts = Some(crate::landed::WindowFacts {
            releases: vec![crate::landed::RepoReleases {
                repo: "org/app".into(),
                source: Some(crate::landed::TagSource::Releases),
                placed: Vec::new(),
                unreleased: crate::landed::Unreleased::Known(crate::landed::Waiting {
                    tag: "v2.62.0\u{1b}[2J".into(),
                    prerelease: false,
                    released_at_ms: Some(2),
                    commits: 14,
                    oldest_landed_ms: Some(3),
                    read_ms: 4,
                }),
                read_failed: true,
                tip: None,
                rhythm: crate::release_rhythm::Rhythm::NotRead,
                fixed: Vec::new(),
            }],
            ..Default::default()
        });
        assert_eq!(
            branches(&feed, 5, &vis)[0],
            json!({ "type": "branch", "repo": "org/app", "tip": "c".repeat(40),
                    "landed_at_ms": 5, "ci": "fail", "failed": ["Lint"],
                    "failed_checks": [{ "name": "buildkite/ [31mbun", "failed": 1 }],
                    "unreleased": { "since_tag": "v2.62.0 [2J", "prerelease": false,
                                    "released_at_ms": 2, "commits": 14,
                                    "oldest_landed_ms": 3, "read_at_ms": 4,
                                    "read_failed": true },
                    "unknown_reason": null,
                    "release_rhythm": "unknown", "release_rhythm_unknown": "not_read",
                    "trust": { "integrity": "untrusted", "confidentiality": "private" } })
        );
        // #669: how often the repo releases, beside commits that wait;
        // none when nothing waits.
        if let Some(w) = feed.facts.as_mut() {
            w.releases[0].rhythm = crate::release_rhythm::Rhythm::Uneven;
        }
        assert_eq!(
            branches(&feed, 5, &vis)[0]["release_rhythm_unknown"],
            json!("uneven")
        );
        if let Some(w) = feed.facts.as_mut()
            && let crate::landed::Unreleased::Known(k) = &mut w.releases[0].unreleased
        {
            k.commits = 0;
        }
        let none = &branches(&feed, 5, &vis)[0];
        assert!(none.get("release_rhythm").is_none(), "{none}");
        assert!(none.get("release_rhythm_unknown").is_none(), "{none}");
        if let Some(w) = feed.facts.as_mut() {
            w.releases[0].unreleased = crate::landed::Unreleased::NoReleases;
        }
        assert_eq!(
            branches(&feed, 5, &vis)[0]["unreleased"],
            json!("no_releases")
        );
        // Review of #472: a repo in scope with no row in the window gets
        // its record from its newest landing in reach, with the reason a
        // count is not known.
        let mut quiet = row.clone();
        quiet.repo = "org/web".into();
        quiet.oid = "d".repeat(40);
        if let Some(w) = feed.facts.as_mut() {
            w.releases.push(crate::landed::RepoReleases {
                repo: "org/web".into(),
                unreleased: crate::landed::Unreleased::Unknown(crate::landed::NotKnown::Cut),
                tip: Some(quiet),
                ..w.releases[0].clone()
            });
        }
        // A repo where nothing landed in 30 days has no tip to name: no
        // record, so `quiet` never reaches an agent.
        if let Some(w) = feed.facts.as_mut() {
            w.releases.push(crate::landed::RepoReleases {
                repo: "org/quiet".into(),
                unreleased: crate::landed::Unreleased::Unknown(crate::landed::NotKnown::Quiet),
                tip: None,
                ..w.releases[0].clone()
            });
        }
        let records = branches(&feed, 5, &vis);
        assert_eq!(records.len(), 2);
        assert_eq!(
            (
                &records[1]["repo"],
                &records[1]["tip"],
                &records[1]["unreleased"],
                &records[1]["unknown_reason"]
            ),
            (
                &json!("org/web"),
                &json!("d".repeat(40)),
                &json!("unknown"),
                &json!("cut")
            )
        );
    }

    /// #614: each release head among the printed rows gets a record with
    /// the issues it fixed, by the TUI's rule: a whole list (also an
    /// empty one), a partial one, or `"unknown"` with none known or not
    /// read, never an empty list that reads as "fixed none".
    #[test]
    fn a_release_head_names_the_issues_it_fixed() {
        use crate::landed::{ReleaseFixes, RepoReleases, StoredTag, Tag, TagSource, Unreleased};
        // As the cache gives them: by publish time, oldest first.
        let tag = |name: &str, prerelease: bool, base: i64| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: "a".repeat(40),
                at_ms: 9,
                prerelease,
                latest: false,
            },
            moving: false,
            base_seq: Some(base),
            branch_point: None,
        };
        let fixes = |issues: &[(&str, u64)], whole: bool| {
            Some(ReleaseFixes {
                issues: issues.iter().map(|(r, n)| ((*r).to_owned(), *n)).collect(),
                whole,
            })
        };
        let row = |repo: &str, seq: i64| {
            let mut r = super::golden::landed_row(
                PrLink::None,
                Release::NotYet,
                crate::landed::RevertLink::None,
            );
            r.repo = repo.into();
            r.seq = Some(seq);
            r
        };
        let vis = Visibility {
            by_name: [("org/app".to_owned(), false)].into(),
            ..Visibility::default()
        };
        let app = RepoReleases {
            repo: "org/app".into(),
            source: Some(TagSource::Releases),
            placed: vec![
                tag("v1.8.0", false, 1),
                tag("v1.9.0", false, 2),
                tag("v2.0.0", false, 3),
                tag("v2.0.1", true, 4),
                tag("v2.1.0\u{1b}[2J", false, 5),
            ],
            unreleased: Unreleased::NoReleases,
            read_failed: false,
            tip: None,
            rhythm: crate::release_rhythm::Rhythm::NotRead,
            fixed: vec![
                None,
                fixes(&[], false),
                fixes(&[], true),
                fixes(&[("org/app", 7)], false),
                fixes(&[("org/app", 12), ("other/lib\u{1b}[31m", 4)], true),
            ],
        };
        let lib = RepoReleases {
            repo: "org/lib".into(),
            source: Some(TagSource::Tags),
            placed: vec![tag("v0.1.0", false, 1)],
            fixed: vec![fixes(&[], false)],
            ..app.clone()
        };
        let feed = |rows: Vec<LandedRow>| crate::landed::Feed {
            rows,
            facts: Some(crate::landed::WindowFacts {
                releases: vec![app.clone(), lib.clone()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let all = feed(vec![
            row("org/app", 5),
            row("org/app", 4),
            row("org/lib", 1),
            row("org/app", 3),
            row("org/app", 2),
            row("org/app", 1),
        ]);
        let public = json!({ "integrity": "untrusted", "confidentiality": "public" });
        let unknown = json!({ "integrity": "untrusted", "confidentiality": "unknown" });
        assert_eq!(
            releases(&all, &vis),
            [
                // An issue of a repo gic does not store: its label is not
                // known, so the record's is not either.
                json!({ "type": "release", "repo": "org/app", "tag": "v2.1.0 [2J",
                        "prerelease": false, "released_at_ms": 9,
                        "fixes": ["org/app#12", "other/lib [31m#4"], "fixes_whole": true,
                        "trust": unknown }),
                json!({ "type": "release", "repo": "org/app", "tag": "v2.0.1",
                        "prerelease": true, "released_at_ms": 9,
                        "fixes": ["org/app#7"], "fixes_whole": false, "trust": public }),
                json!({ "type": "release", "repo": "org/lib", "tag": "v0.1.0",
                        "prerelease": false, "released_at_ms": null,
                        "fixes": "unknown", "fixes_whole": false, "trust": unknown }),
                json!({ "type": "release", "repo": "org/app", "tag": "v2.0.0",
                        "prerelease": false, "released_at_ms": 9,
                        "fixes": [], "fixes_whole": true, "trust": public }),
                json!({ "type": "release", "repo": "org/app", "tag": "v1.9.0",
                        "prerelease": false, "released_at_ms": 9,
                        "fixes": "unknown", "fixes_whole": false, "trust": public }),
                // Its fixes were not read: not known.
                json!({ "type": "release", "repo": "org/app", "tag": "v1.8.0",
                        "prerelease": false, "released_at_ms": 9,
                        "fixes": "unknown", "fixes_whole": false, "trust": public }),
            ]
        );
        // Only the heads among the rows printed (`--since last`, the row
        // cap): `v2.1.0` sits above the top row, `v1.8.0` below the last.
        let cut = feed(vec![
            row("org/app", 4),
            row("org/app", 3),
            row("org/app", 2),
        ]);
        let tags: Vec<Value> = releases(&cut, &vis)
            .iter()
            .map(|r| r["tag"].clone())
            .collect();
        assert_eq!(tags, [json!("v2.0.1"), json!("v2.0.0"), json!("v1.9.0")]);
        assert!(releases(&feed(Vec::new()), &vis).is_empty());
        assert!(releases(&crate::landed::Feed::default(), &vis).is_empty());
        for field in ["tag", "fixes"] {
            assert!(UNTRUSTED_LANDED.contains(&field), "{field} is host text");
        }
        // A public release that fixed an issue of a private repo is
        // private, and so is the whole result.
        let private = json!({ "integrity": "untrusted", "confidentiality": "private" });
        let mut vis = vis;
        vis.by_name.insert("org/secret".into(), true);
        let mut secret = feed(vec![row("org/app", 2)]);
        if let Some(w) = secret.facts.as_mut() {
            w.releases[0].fixed[1] = fixes(&[("org/secret", 2)], true);
        }
        assert_eq!(releases(&secret, &vis)[0]["trust"], private);
        let meta = landed_meta("me", &secret, RepoScope::default(), None, 5, &vis);
        assert_eq!(meta["trust"], private);
    }
}

/// Fields of `gic sync` records that can hold host text (an error's
/// message).
pub const UNTRUSTED_SYNC: &[&str] = &["message", "repo"];

/// A failure in `gic sync`, as it prints: the code and the message.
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

impl Failed {
    /// Every next read would fail too, as [`Error::stops_all`] says.
    pub(crate) fn stops_all(&self) -> bool {
        self.code.stops_all() && !self.message.starts_with(crate::error::ORG_DENIAL)
    }
}

/// What `gic sync` did (NEX-92): each section, the queue, then my world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub sections: Vec<SectionSynced>,
    /// What `gic next` reads: its searches and the details of my PRs.
    pub queue: std::result::Result<(), Failed>,
    pub world: std::result::Result<crate::events::WorldSync, Failed>,
    /// With `--full`: each repo's resync; empty without it.
    pub resync: Vec<RepoResynced>,
}

/// One repo's resync in `gic sync --full` (NEX-92): the events and landed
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
            .find_map(|s| s.stopped.as_ref().or(s.result.as_ref().err()))
            .or(self.queue.as_ref().err())
            .or(self.world.as_ref().err())
            .or_else(|| self.resync.iter().find_map(|r| r.result.as_ref().err()))
    }
}

/// `gic sync` (NEX-92): each section, the queue of `gic next`, then my
/// world, as the TUI syncs them. An ordinary failure is kept in the report and the rest goes on;
/// the cache keeps each failure as a failed sync does in the TUI.
///
/// A rate limit or a refused token stops the run: every next request
/// fails too, and GitHub asks clients to wait (NEX-128). The same holds
/// for a rate limit another process stored. What was not tried reports
/// that failure, so the exit status says it. `follows`: the follow
/// file's choices, whose repos stay in my world (NEX-438).
pub async fn sync_all<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    sections: &[crate::session::Section],
    repos: &[String],
    follows: &crate::follows::Choices,
    args: &crate::grammar::SyncArgs,
    clock: crate::session::Clock,
) -> SyncReport {
    sync_all_with(
        provider,
        cache,
        sections,
        repos,
        follows,
        args,
        clock,
        |_| {},
    )
    .await
}

/// A step of `gic sync`, said before it reads (NEX-224).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStep<'a> {
    /// Section `at` of `of` (from 1), by its title from the config.
    Section {
        at: usize,
        of: usize,
        title: &'a str,
    },
    /// What `gic next` reads.
    Queue,
    /// My world's events and landings.
    World,
    /// `--full`: my world's history again, or only `repo`'s.
    Resync { repo: Option<&'a str> },
}

/// [`sync_all`], with `progress` called before each step. `follows`: the
/// follow file's choices, whose repos stay in my world (NEX-438).
#[allow(clippy::too_many_arguments)]
pub async fn sync_all_with<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    sections: &[crate::session::Section],
    repos: &[String],
    follows: &crate::follows::Choices,
    args: &crate::grammar::SyncArgs,
    clock: crate::session::Clock,
    progress: impl Fn(SyncStep<'_>),
) -> SyncReport {
    let keys: Vec<String> = sections.iter().map(|s| s.key.clone()).collect();
    // A rate limit holds the whole account: one held section, also another
    // process's, stops the run before its first request (NEX-129). A
    // section's own last error can be something else, or it has no row yet.
    let mut stop: Option<Failed> = held(cache, sections, clock()).await;
    let not_tried = |f: &Failed| Failed {
        code: f.code,
        message: format!("not synced: {}", f.message),
    };
    let mut out = Vec::new();
    for (i, s) in sections.iter().enumerate() {
        let (result, stopped) = match &stop {
            Some(f) => (Err(not_tried(f)), None),
            None => {
                progress(SyncStep::Section {
                    at: i + 1,
                    of: sections.len(),
                    title: &s.title,
                });
                sync_one(provider, cache, s, &keys, clock).await
            }
        };
        // A stop after the list wins over a later cache error.
        if stop.is_none()
            && let Some(f) = stopped.as_ref().or(result.as_ref().err())
            && f.stops_all()
        {
            stop = Some(f.clone());
        }
        tracing::info!(
            section = s.title,
            ok = result.is_ok() && stopped.is_none(),
            "section synced for a command"
        );
        out.push(SectionSynced {
            key: s.key.clone(),
            title: s.title.clone(),
            result,
            stopped,
        });
    }
    // Before my world, which can take minutes: an agent's first question
    // is what waits on me.
    let queue = match &stop {
        Some(f) => Err(not_tried(f)),
        None => {
            progress(SyncStep::Queue);
            let done: Vec<String> = (out.iter().filter(|s| s.result.is_ok()))
                .map(|s| s.key.clone())
                .collect();
            let all = crate::next::Details::All;
            crate::next::sync_rest(provider, cache, &keys, &done, clock, all)
                .await
                .map_err(|e| Failed::from(&e))
        }
    };
    if stop.is_none()
        && let Err(f) = &queue
        && f.stops_all()
    {
        stop = Some(f.clone());
    }
    let world = match &stop {
        Some(f) => Err(not_tried(f)),
        None => {
            progress(SyncStep::World);
            crate::events::sync_world(provider, cache, repos, follows, clock)
                .await
                .map_err(|e| Failed::from(&e))
        }
    };
    if stop.is_none()
        && let Err(f) = &world
        && f.stops_all()
    {
        stop = Some(f.clone());
    }
    // `--full`: read my world's history again and swap it in (NEX-92).
    let resync = if !args.full {
        Vec::new()
    } else if let Some(f) = &stop {
        vec![RepoResynced {
            repo: args.repo.clone().unwrap_or_else(|| "my world".into()),
            result: Err(not_tried(f)),
        }]
    } else {
        progress(SyncStep::Resync {
            repo: args.repo.as_deref(),
        });
        match crate::events::resync(provider, cache, args.repo.as_deref(), clock).await {
            Ok(done) => done
                .into_iter()
                .map(|(repo, r)| RepoResynced {
                    repo,
                    result: r
                        .map(|x| (x.events, x.landed))
                        .map_err(|e| Failed::from(&e)),
                })
                .collect(),
            Err(e) => vec![RepoResynced {
                repo: args.repo.clone().unwrap_or_else(|| "my world".into()),
                result: Err(Failed::from(&e)),
            }],
        }
    };
    SyncReport {
        sections: out,
        queue,
        world,
        resync,
    }
}

/// The stored rate limit that holds any of `sections` now, as the failure
/// that stops `gic sync` (NEX-128, NEX-129).
async fn held(
    cache: &crate::cache::Cache,
    sections: &[crate::session::Section],
    now: i64,
) -> Option<Failed> {
    for s in sections {
        let Ok(view) = cache.section(s.key.clone(), 0).await else {
            continue;
        };
        if let Some(until) = view
            .sync
            .as_ref()
            .and_then(|st| crate::session::rate_hold(st, now))
        {
            return Some(Failed::from(&Error::RateLimited {
                host: cache.account().host.to_string(),
                retry_after_secs: ((until - now) as u64).div_ceil(1000),
            }));
        }
    }
    None
}

/// One section of `gic sync`: the list's facts, and what stopped the run
/// after the list synced (NEX-143).
async fn sync_one<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    s: &crate::session::Section,
    keys: &[String],
    clock: crate::session::Clock,
) -> (std::result::Result<(bool, u64), Failed>, Option<Failed>) {
    let stopped = match crate::session::sync_section(provider, cache, s, keys, clock, 0).await {
        Ok(()) => None,
        Err(f) if f.listed => Some(Failed::from(&f.error)),
        Err(f) => return (Err(Failed::from(&f.error)), None),
    };
    let listed = match cache.section(s.key.clone(), 0).await {
        Ok(view) => {
            let sync = view.sync.as_ref();
            Ok((
                sync.and_then(|s| s.complete).unwrap_or(false),
                sync.and_then(|s| s.total).unwrap_or(0),
            ))
        }
        Err(e) => Err(Failed::from(&e)),
    };
    (listed, stopped)
}

/// One section's sync, as the cache stored it after the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSynced {
    pub key: String,
    pub title: String,
    /// The walk read every page and nothing moved; and how many PRs the
    /// host counts.
    pub result: std::result::Result<(bool, u64), Failed>,
    /// The list synced, then a read after it stopped the run: a rate
    /// limit or a refused token (NEX-143).
    pub stopped: Option<Failed>,
}

/// The records of `gic sync`: `meta`, one `section` per section, `queue`,
/// `world`, and `end` (`ok`: nothing failed).
pub fn sync_records(
    account: &str,
    report: &SyncReport,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    // A section or my world spans repos: its visibility is unknown. Its
    // only host text is an error's message.
    let spans = |error: &Option<r::Failure>| Trust {
        integrity: if error.is_some() {
            Integrity::Untrusted
        } else {
            Integrity::Trusted
        },
        confidentiality: Confidentiality::Unknown,
    };
    let failed = |f: &Failed| r::Failure {
        code: f.code.as_str(),
        message: clean(&f.message),
    };
    let mut out = Vec::new();
    for s in &report.sections {
        let (complete, total, error) = match &s.result {
            Ok((complete, total)) => (Some(*complete), Some(*total), None),
            Err(f) => (None, None, Some(failed(f))),
        };
        let stopped = s.stopped.as_ref().map(failed);
        out.push(SyncRecord::Section(r::Section {
            section: s.key.clone(),
            title: s.title.clone(),
            complete,
            total,
            trust: spans(&error.clone().or(stopped.clone())),
            error,
            stopped,
        }));
    }
    let error = report.queue.as_ref().err().map(failed);
    out.push(SyncRecord::Queue(r::QueueSynced {
        trust: spans(&error),
        error,
    }));
    out.push(SyncRecord::World(match &report.world {
        Ok(w) => r::World {
            repos: Some(w.repos),
            new_events: Some(w.new_events),
            landed: Some(w.landed),
            failed_repos: Some(w.failed.len()),
            history_left: Some(w.history_left),
            unknown_config_repos: w.config_unread().map(|c| c.name.clone()).collect(),
            not_found_config_repos: (w.unknown_config.iter())
                .filter(|c| c.fault == crate::events::ConfigFault::NotFound)
                .map(|c| c.name.clone())
                .collect(),
            error: None,
            trust: spans(&None),
        },
        Err(f) => r::World {
            repos: None,
            new_events: None,
            landed: None,
            failed_repos: None,
            history_left: None,
            unknown_config_repos: Vec::new(),
            not_found_config_repos: Vec::new(),
            error: Some(failed(f)),
            trust: spans(&Some(failed(f))),
        },
    }));
    for resync in &report.resync {
        let (events, landed, error) = match &resync.result {
            Ok((events, landed)) => (Some(*events), Some(*landed), None),
            Err(f) => (None, None, Some(failed(f))),
        };
        out.push(SyncRecord::Resync(r::Resync {
            repo: clean(&resync.repo),
            events,
            landed,
            error,
            trust: Trust::host_text(vis.of_name(&resync.repo)),
        }));
    }
    let trust = Trust::strictest(out.iter().filter_map(|record| match record {
        SyncRecord::Section(s) => Some(s.trust),
        SyncRecord::Queue(q) => Some(q.trust),
        SyncRecord::World(w) => Some(w.trust),
        SyncRecord::Resync(r) => Some(r.trust),
        _ => None,
    }));
    out.insert(
        0,
        SyncRecord::Meta(r::PlainMeta {
            schema: SCHEMA,
            command: "sync",
            account: account.to_owned(),
            read_at_ms: now_ms,
            untrusted_fields: UNTRUSTED_SYNC,
            trust,
        }),
    );
    out.push(SyncRecord::End(r::SyncEnd {
        ok: report.first_failure().is_none(),
    }));
    out.into_iter().map(value).collect()
}

/// Host text in `ci rerun` records (NEX-31).
pub const UNTRUSTED_RERUN: &[&str] = &["workflow", "jobs", "message"];

/// What `gic ci rerun` found and did: each failed run of the PR's head,
/// and, with `--confirm`, what sending it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerunReport {
    pub pr_ref: gic_proto::PrRef,
    /// The PR's stable ID (NEX-230).
    pub pr_id: gic_proto::PrId,
    /// The head the runs were read for.
    pub head: String,
    /// The re-runs were sent (`--confirm` with the matching plan).
    pub confirm: bool,
    /// What the dry run names; `--confirm` needs it (NEX-45).
    pub plan_id: String,
    /// The last time a command sent these same re-runs (#1021).
    pub sent_before: Option<crate::sent_plans::Before>,
    pub runs: Vec<(crate::rerun::RerunPlan, Option<crate::rerun::RerunOutcome>)>,
    /// The code of the failure that stopped the sends (a rate limit, a
    /// refused token, NEX-127): it sets the exit status, as in `sync`.
    pub stopped: Option<crate::ErrorCode>,
}

impl RerunReport {
    /// A dry run that found something to send: 6 (`refused_write`). With
    /// `--confirm`: 0 when every re-run started or was accepted; the
    /// stopping failure's status after a rate limit (5) or a refused token
    /// (3), as in `sync`; else 1.
    pub fn exit_status(&self) -> u8 {
        use crate::rerun::RerunOutcome as O;
        if !self.confirm {
            return if self.runs.is_empty() {
                0
            } else {
                crate::ErrorCode::RefusedWrite.exit_status()
            };
        }
        if let Some(code) = self.stopped {
            return code.exit_status();
        }
        let bad = self
            .runs
            .iter()
            .any(|(_, o)| matches!(o, Some(O::Unknown(_) | O::Failed(_) | O::NotSent(_)) | None));
        u8::from(bad)
    }
}

/// The records of `gic ci rerun`: `meta`, one `rerun` per failed run,
/// and `end`.
pub fn rerun_records(
    account: &str,
    report: &RerunReport,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::rerun::RerunOutcome as O;
    let label = |plan: &crate::rerun::RerunPlan| Trust::host_text(vis.of_id(plan.pr.repo_db_id));
    let mut out = vec![RerunRecord::Meta(r::RerunMeta {
        schema: SCHEMA,
        command: "ci rerun",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: report.pr_ref.to_string(),
        pr_id: report.pr_id.to_string(),
        head: report.head.clone(),
        confirm: report.confirm,
        plan_id: report.plan_id.clone(),
        sent_before: report.sent_before.map(Into::into),
        untrusted_fields: UNTRUSTED_RERUN,
        // The meta names the PR: its repo counts even with no run.
        trust: Trust::strictest(
            report
                .runs
                .iter()
                .map(|(plan, _)| label(plan))
                .chain([Trust::host_text(vis.of_name(&report.pr_ref.full_name))]),
        ),
    })];
    for (plan, outcome) in &report.runs {
        let (state, attempt, message) = match outcome {
            None => ("would_rerun", None, None),
            Some(O::Started { attempt }) => ("started", Some(*attempt), None),
            Some(O::Accepted) => ("accepted", None, None),
            Some(O::Unknown(m)) => ("unknown", None, Some(clean(m))),
            Some(O::Failed(m)) => ("failed", None, Some(clean(m))),
            Some(O::NotSent(m)) => ("not_sent", None, Some(clean(m))),
        };
        out.push(RerunRecord::Rerun(r::Rerun {
            run_id: plan.run.id,
            workflow: clean(&plan.run.name),
            attempt: plan.run.attempt,
            commit: plan.run.head_sha.clone(),
            jobs: plan.failed.iter().map(|j| clean(j)).collect(),
            outcome: state,
            new_attempt: attempt,
            message,
            trust: label(plan),
        }));
    }
    // Sent means a request went out: not for a confirm with no failed
    // run, nor when every run was held back (NEX-201).
    let sent = report.runs.iter().any(|(_, o)| {
        matches!(
            o,
            Some(O::Started { .. } | O::Accepted | O::Unknown(_) | O::Failed(_))
        )
    });
    out.push(RerunRecord::End(r::RerunEnd {
        runs: report.runs.len(),
        sent,
    }));
    out.into_iter().map(value).collect()
}

/// Host text in review write records (NEX-45).
pub const UNTRUSTED_WRITE: &[&str] = &["place.path", "reviewer", "lines", "message"];

/// The records of a review write (NEX-45): `meta`, one `write`, `end`.
pub fn write_records(
    account: &str,
    report: &crate::writes::Report,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::review::WriteKind as K;
    use crate::writes::Outcome;
    let trust = Trust::host_text(vis.of_name(&report.pr_ref.full_name));
    let (outcome, message) = match &report.outcome {
        None => ("would_send", None),
        Some(Outcome::Sent) => ("sent", None),
        Some(Outcome::Unknown(m)) => ("unknown", Some(clean(m))),
    };
    let action = match report.kind {
        K::Approve => "approve",
        K::RequestChanges => "request_changes",
        K::Comment => "comment",
        K::LineComment => "line_comment",
        K::Reply => "reply",
        K::Resolve => "resolve",
        K::Unresolve => "unresolve",
        K::Ready => "ready",
        K::Draft => "draft",
        K::RequestReview => "request_review",
        K::Merge => "merge",
        K::Close => "close",
        K::Reopen => "reopen",
    };
    [
        WriteRecord::Meta(r::WriteMeta {
            schema: SCHEMA,
            command: crate::writes::command(report.kind),
            account: account.to_owned(),
            repo_from: None,
            read_at_ms: now_ms,
            pr: report.pr_ref.to_string(),
            pr_id: report.pr_id.to_string(),
            head: report.head.clone(),
            confirm: report.outcome.is_some(),
            plan_id: report.plan_id.clone(),
            sent_before: report.sent_before.map(Into::into),
            untrusted_fields: UNTRUSTED_WRITE,
            trust,
        }),
        WriteRecord::Write(r::WriteRow {
            action,
            thread: report.thread.clone(),
            place: report.place.as_ref().map(|p| {
                let side = |l| match l {
                    crate::web::DiffLine::Old(n) => (n, "old"),
                    crate::web::DiffLine::New(n) => (n, "new"),
                };
                let (line, line_side) = side(p.line);
                let start = p.start.map(side);
                r::WritePlace {
                    path: clean(&p.path),
                    line,
                    side: line_side,
                    start_line: start.map(|s| s.0),
                    start_side: start.map(|s| s.1),
                }
            }),
            reviewer: report.reviewer.as_deref().map(clean),
            merge: report.merge.map(crate::review::MergeHow::code),
            method: report
                .merge
                .and_then(crate::review::MergeHow::method)
                .map(|m| m.as_str().to_ascii_lowercase()),
            body: report.body.clone(),
            spaces_replaced: report.spaces_replaced,
            lines: report.lines.iter().map(|l| clean(l)).collect(),
            outcome,
            message,
            trust,
        }),
        WriteRecord::End(r::WriteEnd {
            sent: report.outcome.is_some(),
        }),
    ]
    .into_iter()
    .map(value)
    .collect()
}

/// Host text in `watch pr` records (NEX-81).
pub const UNTRUSTED_WATCH: &[&str] = &["failed_checks"];

/// The `meta` record of `watch pr`.
pub fn watch_meta(
    account: &str,
    pr: &crate::cache::PrView,
    plan: crate::watch::Plan,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    use crate::records::WatchRecord as W;
    value(W::Meta(r::WatchMeta {
        schema: SCHEMA,
        command: "watch pr",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: pr.summary.pr_ref.to_string(),
        until: plan.until.as_str(),
        interval_secs: plan.interval_ms / 1000,
        timeout_secs: plan.timeout_ms / 1000,
        untrusted_fields: UNTRUSTED_WATCH,
        trust: Trust::host_text(vis.of_id(pr.summary.id.repo_db_id)),
    }))
}

/// A `state` record of `watch pr`; `trust` is the label of the PR's repo.
pub fn watch_state(s: &crate::watch::State, now_ms: i64, trust: Trust) -> Value {
    use crate::records::WatchRecord as W;
    value(W::State(r::WatchState {
        at_ms: now_ms,
        pr_state: s.pr_state,
        head: s.head.clone(),
        checks: r::WatchChecks {
            total: s.total,
            passed: s.passed,
            failed: s.failed,
            cancelled: s.cancelled,
            running: s.running,
            queued: s.queued,
            pending: s.pending,
            not_finished: s.not_finished,
            unknown: s.unknown,
            complete: s.checks_complete,
            waiting: s.waiting,
            not_done: s.not_done(),
        },
        failed_checks: s.failed_checks.clone(),
        verdict: s.verdict,
        newest_review_ms: s.newest_review_ms,
        newest_comment: s.newest_comment,
        trust,
    }))
}

/// The `end` record of `watch pr`.
pub fn watch_end(
    until: crate::watch::Until,
    outcome: crate::watch::Outcome,
    polls: u64,
    elapsed_ms: u64,
) -> Value {
    use crate::records::WatchRecord as W;
    value(W::End(r::WatchEnd {
        until: until.as_str(),
        outcome: outcome.as_str(),
        polls,
        elapsed_ms,
    }))
}

/// What the `meta` record of `watch mine` is made of.
pub struct WatchMineStart<'a> {
    pub account: &'a str,
    pub now_ms: i64,
    pub plan: &'a crate::session::mine::Plan,
    pub cursor: Option<String>,
    pub followed: Option<crate::session::mine::Followed>,
    pub budget: crate::session::mine::Budget,
    pub follows_error: Option<&'a str>,
    pub trust: Trust,
}

/// The `meta` record of `watch mine` (#670).
pub fn watch_mine_meta(s: &WatchMineStart<'_>) -> Value {
    use crate::session::mine::QUIET_SECS;
    value(r::WatchMineRecord::Meta(Box::new(r::WatchMineMeta {
        schema: SCHEMA,
        command: "watch mine",
        account: s.account.to_owned(),
        read_at_ms: s.now_ms,
        cursor: s.cursor.clone(),
        following: s.followed.map(|f| r::WatchMineFollowing {
            mine: f.mine,
            chosen_prs: f.chosen_prs,
            issues: f.issues,
            held_out: f.held_out,
        }),
        follows_error: s.follows_error.map(clean),
        interval_secs: s.plan.interval_secs,
        quiet_interval_secs: s.plan.interval_secs.max(QUIET_SECS),
        timeout_secs: s.plan.timeout_ms / 1000,
        budget: r::WatchMineBudget {
            points_per_hour_cap: crate::session::mine::POINTS_CAP,
            points_per_hour_estimate: s.budget.points,
            open_prs: s.budget.open_prs,
            mine_interval_secs: s.budget.mine_interval_secs,
            syncs_per_hour: s.budget.syncs,
            quiet_syncs_per_hour: s.budget.quiet_syncs,
            details_per_hour: s.budget.details,
        },
        untrusted_fields: UNTRUSTED_FOLLOWING,
        trust: s.trust,
    })))
}

/// A `state` record of `watch mine`: gic's own words only.
pub fn watch_mine_state(
    state: crate::session::mine::State,
    ages: crate::session::mine::Ages,
    follows_error: Option<&str>,
    now_ms: i64,
) -> Value {
    use crate::session::mine::State;
    value(r::WatchMineRecord::State(r::WatchMineState {
        at_ms: now_ms,
        state: state.as_str(),
        until_ms: match state {
            State::RateLimited(until) => Some(until),
            _ => None,
        },
        repos_failing: match state {
            State::ReposFailing(n) => Some(n),
            _ => None,
        },
        details_failing: match state {
            State::DetailsFailing(n) => Some(n),
            _ => None,
        },
        follows_error: follows_error.map(clean),
        mine_read_ms: ages.mine_read_ms,
        world_read_ms: ages.world_read_ms,
    }))
}

/// The `end` record of `watch mine`.
pub fn watch_mine_end(s: &crate::session::mine::Summary) -> Value {
    value(r::WatchMineRecord::End(r::WatchMineEnd {
        outcome: s.outcome,
        count: s.events,
        syncs: s.syncs,
        elapsed_ms: s.elapsed_ms,
        next: s.next.clone(),
    }))
}

/// Host text in `pr threads` records (NEX-81).
pub const UNTRUSTED_THREADS: &[&str] = &["path", "author", "body", "hunk", "pr_author"];

/// The records of `gic pr threads`: `meta`, one `thread` per thread
/// shown, `end` with the cursor for `--after`.
pub fn threads_records(
    account: &str,
    pr: &crate::cache::PrView,
    shown: &crate::threads::Shown,
    filter: (bool, Option<crate::threads::Cursor>, usize),
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::ThreadsRecord as T;
    let (unresolved, after, max_bytes) = filter;
    let trust = Trust::host_text(vis.of_id(pr.summary.id.repo_db_id));
    let detail = pr.detail.as_ref();
    let mut out = vec![T::Meta(r::ThreadsMeta {
        schema: SCHEMA,
        command: "pr threads",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: pr.summary.pr_ref.to_string(),
        pr_id: pr.summary.id.to_string(),
        pr_author: opt(pr.summary.author_login.as_deref()),
        pr_author_association: opt(pr.summary.author_association.as_deref()),
        synced_at_ms: detail.map(|d| d.fetched_at_ms),
        threads_total: detail.map_or(0, |d| d.threads_total),
        threads_complete: detail.is_some_and(|d| d.threads.len() as u64 >= d.threads_total),
        unresolved,
        after: after.map(|c| c.encode()),
        max_bytes,
        untrusted_fields: UNTRUSTED_THREADS,
        trust,
    })];
    for t in &shown.threads {
        out.push(T::Thread(Box::new(thread_record(t, trust))));
    }
    out.push(T::End(r::ThreadsEnd {
        count: shown.threads.len(),
        matched: shown.matched,
        bytes: shown.bytes,
        more: shown.more,
        next: shown.next.map(|c| c.encode()),
    }));
    out.into_iter().map(value).collect()
}

/// One `thread` record of `pr threads`; `agent-context` holds it too
/// (NEX-236).
pub fn thread_record(t: &crate::threads::ShownThread, trust: Trust) -> r::ReviewThread {
    let th = &t.thread;
    r::ReviewThread {
        id: th.node_id.clone(),
        path: clean(&th.path),
        line: th.line,
        original_line: th.original_line,
        start_line: th.start_line,
        side: th.diff_side.as_deref().map(clean),
        resolved: th.is_resolved,
        outdated: th.is_outdated,
        viewer_can_resolve: th
            .viewer_can_resolve
            .map_or(OrUnknown::UNKNOWN, OrUnknown::Known),
        viewer_can_unresolve: th
            .viewer_can_unresolve
            .map_or(OrUnknown::UNKNOWN, OrUnknown::Known),
        comments_total: th.comments_total,
        comments_left_out: t.comments_left_out,
        comments_filtered: t.comments_filtered,
        comments: t
            .comments
            .iter()
            .map(|c| r::ThreadComment {
                id: c.comment.db_id,
                author: c.comment.author_login.as_deref().map(clean),
                author_kind: c.comment.author_kind.as_str(),
                association: c
                    .comment
                    .author_association
                    .as_deref()
                    .map_or(OrUnknown::UNKNOWN, |a| OrUnknown::Known(clean(a))),
                created_at_ms: c.comment.created_at_ms,
                published_at_ms: c.comment.published_at_ms,
                new: c.new,
                body: c.body.clone(),
                body_truncated: c.body_truncated,
                hidden_markup: c.hidden_markup,
                code_hidden_chars: c.code_hidden,
            })
            .collect(),
        hunk: t.hunk.clone(),
        hunk_truncated: t.hunk_truncated,
        hidden_chars: t.hunk_hidden,
        trust,
    }
}

/// Host text in `xray pr` records (NEX-33).
pub const UNTRUSTED_XRAY: &[&str] = &[
    "headline",
    "author",
    "author_login",
    "author_name",
    "pusher",
    "reviews.author",
    "pr_author",
];

/// `gic xray pr --sync` (NEX-33): read the PR's detail (its threads with
/// their commits) and its commits from the host, and store both. The
/// detail goes first: a failure stops before the commits are asked.
pub async fn read_xray<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    clock: crate::session::Clock,
) -> Result<()> {
    crate::events::not_held(cache, clock).await?;
    let (name, number) = name_and_number(cache, target).await?;
    let pr = read_pr(provider, cache, &name, number, clock).await?;
    crate::xray::read_commits(provider, cache, &pr.summary.id, &pr.node_id, clock).await?;
    Ok(())
}

// `gic xray path` (NEX-234): a path's open PRs, merged PRs, owners and
// files that change with it.

/// Fields of an `xray path` record that hold host text. The path is the
/// user's, but `T` takes it from a PR's files.
pub const UNTRUSTED_XRAY_PATH: &[&str] = &[
    "repo",
    "path",
    "branch",
    "title",
    "author",
    "paths",
    "pattern",
    "owners",
    "rules.pattern",
    "rules.owners",
    "login",
    "problems",
    // Its tag.
    "release",
];

/// The most rules of a folder in an `owners` record.
const FOLDER_RULES_LISTED: usize = 100;

/// The rules of a folder's `owners` record, the first
/// `FOLDER_RULES_LISTED`, and how many there are.
fn folder_rules(
    v: &crate::xray::path::Verdict,
) -> (Vec<crate::records::XrayPathRule>, Option<usize>) {
    use crate::{records::XrayPathRule, xray::path::Verdict};
    match v {
        Verdict::Folder { rules, total, .. } => (
            (rules.iter().take(FOLDER_RULES_LISTED))
                .map(|r| XrayPathRule {
                    line: r.line,
                    pattern: clean(&r.pattern),
                    owners: r.owners.iter().map(|o| clean(o)).collect(),
                    every_file: r.every,
                })
                .collect(),
            Some(*total),
        ),
        _ => (Vec::new(), None),
    }
}

/// Read a path from the host and store it (`xray path --sync`).
pub async fn read_xray_path<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    ask: &crate::xray::path::Ask,
    clock: crate::session::Clock,
) -> Result<crate::xray::path::Outcome> {
    crate::events::not_held(cache, clock).await?;
    crate::xray::path::read(provider, cache, ask, clock).await
}

/// The records of `gic xray path`: `meta`, then for each section its
/// `section` record and its rows (`open_pr` and `open_not_known`,
/// `merged_pr`, one `owners`, `hand`, `co_change`), and `end`.
pub fn xray_path_records(
    account: &str,
    view: &crate::xray::path::View,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::{
        XrayPathCoChange, XrayPathHand, XrayPathMergedPr, XrayPathMeta, XrayPathNotKnown,
        XrayPathOpenPr, XrayPathOwners, XrayPathRecord as R, XrayPathReviewed, XrayPathSection,
        XrayPathWrote,
    };
    use crate::xray::path::{State, Verdict};
    let now = view.read_at_ms;
    let trust = Trust::host_text(
        view.repo_id
            .map_or(Confidentiality::Unknown, |id| vis.of_id(id)),
    );
    let why = |state: State, word: &'static str| (state != State::Complete).then_some(word);
    let section = |name, state: State, read_at_ms, why, rows| XrayPathSection {
        name,
        state: state.as_str(),
        read_at_ms,
        why,
        sync_needed: matches!(state, State::NotRead | State::Partial) && name != "open_prs",
        rows,
        looked_at: None,
        not_known: None,
        problems: Vec::new(),
        covered_from_ms: None,
        covered_to_ms: None,
        cut: None,
        reviews_cut: None,
        base: None,
        left_out: None,
        total: None,
        min_prs: None,
        max_pr_files: None,
    };
    let mut out = vec![value(R::Meta(XrayPathMeta {
        schema: SCHEMA,
        command: "xray path",
        account: account.to_owned(),
        read_at_ms: now,
        repo: clean(&view.ask.repo),
        path: clean(&view.ask.path),
        since_ms: view.ask.since_ms,
        from_ms: view.from_ms,
        path_kind: view
            .kind
            .map_or(OrUnknown::UNKNOWN, |(k, _)| OrUnknown::Known(k.as_str())),
        path_kind_read_at_ms: view.kind.map(|(_, at)| at),
        branch: view.merged.branch.as_deref().map(clean),
        renames_followed: false,
        untrusted_fields: UNTRUSTED_XRAY_PATH,
        trust,
    }))];
    // Open PRs.
    let o = &view.open;
    out.push(value(R::Section(XrayPathSection {
        looked_at: Some(o.looked_at),
        not_known: Some(o.not_known.len()),
        problems: o.problems.iter().map(|p| clean(p)).collect(),
        ..section(
            "open_prs",
            o.state,
            o.read_at_ms,
            why(o.state, "files_not_known"),
            o.prs.len() + o.not_known.len(),
        )
    })));
    for p in &o.prs {
        let row = p.pr.details.as_ref();
        out.push(value(R::OpenPr(Box::new(XrayPathOpenPr {
            id: p.pr.id.to_string(),
            number: p.pr.id.number,
            title: clean(&p.pr.title),
            author: p.pr.author_login.as_deref().map(clean),
            author_kind: p.pr.author_kind.as_str(),
            author_association: opt(p.pr.author_association.as_deref()),
            draft: p.pr.is_draft,
            ci: ci_code(row, now),
            ci_unknown: ci_unknown(row, now),
            ci_at_ms: ci_at(row),
            review: review_code(row),
            mergeable: mergeable_record(crate::merge::mergeable(&p.pr, None)),
            paths: p.paths.iter().map(|x| clean(x)).collect(),
            files_read_at_ms: p.files_at_ms,
            updated_at_ms: p.pr.updated_at_ms,
            trust,
        }))));
    }
    for n in &o.not_known {
        let (listed, total) = match n.why {
            crate::overlap::Why::Cut { listed, total } => (Some(listed), Some(total)),
            _ => (None, None),
        };
        out.push(value(R::OpenNotKnown(XrayPathNotKnown {
            id: n.pr.id.to_string(),
            number: n.pr.id.number,
            title: clean(&n.pr.title),
            author: opt(n.pr.author_login.as_deref()),
            author_association: opt(n.pr.author_association.as_deref()),
            why: n.why.code(),
            listed,
            total,
            trust,
        })));
    }
    // Merged PRs.
    let m = &view.merged;
    let merged_why = match m.state {
        State::NotRead => Some("not_read"),
        State::Partial => Some("window_not_read_whole"),
        State::Cut => Some("file_lists_cut"),
        _ => None,
    };
    out.push(value(R::Section(XrayPathSection {
        covered_from_ms: m.covered_from_ms,
        covered_to_ms: m.covered_to_ms,
        cut: Some(m.cut.len()),
        ..section(
            "merged_prs",
            m.state,
            m.read_at_ms,
            merged_why,
            m.rows.len(),
        )
    })));
    for row in &m.rows {
        let pr = &row.pr;
        let l = row.landed.as_ref();
        let placement = l.map(|l| l.placement());
        out.push(value(R::MergedPr(Box::new(XrayPathMergedPr {
            pr: format!("{}#{}", clean(&view.ask.repo), pr.number),
            number: pr.number,
            title: clean(&pr.title),
            author: pr.author.as_deref().map(clean),
            author_kind: pr.author_kind.as_str(),
            author_association: None,
            merged_at_ms: pr.merged_at_ms,
            merge_oid: pr.merge_oid.clone(),
            paths: row.paths.iter().map(|x| clean(x)).collect(),
            files_listed: pr.files.len(),
            files_total: pr.files_total,
            landed: l.is_some(),
            ci_on_branch: l.map_or(OrUnknown::UNKNOWN, |l| OrUnknown::Known(ci(l.ci_at(now)))),
            release: l.map_or(OrUnknown::UNKNOWN, |l| {
                OrUnknown::Known(release(&l.release))
            }),
            reverts: l.map_or(Some(OrUnknown::UNKNOWN), |l| revert(&l.reverts)),
            reverts_also: l.map(reverts_also).unwrap_or_default(),
            reverted_by: l.map_or(Some(OrUnknown::UNKNOWN), |l| revert(&l.reverted_by)),
            ship: placement.as_ref().map_or("unknown", Placement::key),
            ship_unknown: match &placement {
                Some(p) => p.unknown(),
                None => Some(crate::issues::ShipUnknown::NotPlaced),
            }
            .map(|w| w.key()),
            ship_prerelease: l.and_then(LandedRow::ship_prerelease),
            trust,
        }))));
    }
    // Owners.
    let v = &view.owners;
    let owners_why = match v.state() {
        State::Complete => None,
        _ => Some(v.code()),
    };
    out.push(value(R::Section(section(
        "owners",
        v.state(),
        view.owners_at_ms,
        owners_why,
        1,
    ))));
    let file = v.place().and_then(|p| {
        crate::xray::codeowners::PLACES
            .iter()
            .copied()
            .find(|known| *known == p)
    });
    let (line, pattern, owners, lines, unreadable) = match v {
        Verdict::Rule {
            line,
            pattern,
            owners,
            ..
        } => (
            Some(*line),
            Some(clean(pattern)),
            owners.iter().map(|o| clean(o)).collect(),
            Vec::new(),
            None,
        ),
        Verdict::Errors { lines, .. } => (
            None,
            None,
            Vec::new(),
            lines.iter().map(|l| u64::from(*l)).collect(),
            None,
        ),
        Verdict::Skipped { lines, .. } => (
            None,
            None,
            Vec::new(),
            lines.iter().map(|l| *l as u64).collect(),
            None,
        ),
        Verdict::Unreadable { why, .. } => (None, None, Vec::new(), Vec::new(), Some(*why)),
        Verdict::NotAFile { kind, .. } => (None, None, Vec::new(), Vec::new(), Some(kind.as_str())),
        _ => (None, None, Vec::new(), Vec::new(), None),
    };
    let (rules, rules_total) = folder_rules(v);
    out.push(value(R::Owners(XrayPathOwners {
        rules,
        rules_total,
        verdict: v.code(),
        file,
        line,
        pattern,
        owners,
        lines,
        why: unreadable,
        trust,
    })));
    // Recent hands: as whole as the merged PRs they come from.
    out.push(value(R::Section(XrayPathSection {
        reviews_cut: Some(view.reviews_cut),
        ..section(
            "recent_hands",
            m.state,
            m.read_at_ms,
            merged_why,
            view.hands.len(),
        )
    })));
    for h in &view.hands {
        out.push(value(R::Hand(XrayPathHand {
            login: clean(&h.login),
            kind: h.kind.as_str(),
            wrote: h
                .wrote
                .iter()
                .map(|(number, at)| XrayPathWrote {
                    number: *number,
                    merged_at_ms: *at,
                })
                .collect(),
            reviewed: h
                .reviewed
                .iter()
                .map(|(number, state, at)| XrayPathReviewed {
                    number: *number,
                    state: clean(state),
                    at_ms: *at,
                })
                .collect(),
            last_at_ms: h.last_at_ms,
            trust,
        })));
    }
    // Files that change with it.
    let c = &view.co_change;
    out.push(value(R::Section(XrayPathSection {
        base: Some(c.base),
        left_out: Some(c.big),
        total: Some(c.total),
        min_prs: Some(crate::xray::path::MIN_CO_CHANGE),
        max_pr_files: Some(crate::xray::path::MAX_PR_FILES),
        ..section("co_change", m.state, m.read_at_ms, merged_why, c.rows.len())
    })));
    for r in &c.rows {
        out.push(value(R::CoChange(XrayPathCoChange {
            path: clean(&r.path),
            count: r.prs.len(),
            of: c.base,
            prs: r.prs.clone(),
            trust,
        })));
    }
    let count = out.len() - 1;
    out.push(value(R::End(r::OneEnd {
        count,
        more: false,
        next: None,
    })));
    out
}

/// The records of `gic xray pr`: `meta`, one `version` before its
/// commits (NEX-233), one `commit` per listed commit, one `gone` per
/// commit threads name that left the PR, one `not_known` per reason a
/// thread's commit is not known, and `end`. A PR whose commits were never
/// read is `not_found`, with the hint to pass `--sync`. A page (NEX-228)
/// holds the commits after `after`, at most `limit`; `version` records do
/// not count. Each comes on the page with its first commit; one with no
/// listed commits comes before the next version that has some, or on the
/// last page. The last page also holds `gone` and `not_known`.
pub fn xray_records(
    account: &str,
    pr: &crate::cache::PrView,
    stored: &crate::xray::Stored,
    page: (Option<&crate::xray::Cursor>, Option<usize>),
    now_ms: i64,
    vis: &Visibility,
) -> Result<Vec<Value>> {
    use crate::records::XrayRecord as X;
    use crate::xray::{Kind, Tree};
    let list = stored
        .commits
        .as_ref()
        .ok_or_else(|| Error::not_cached("this PR's commits are not in the local cache"))?;
    let (after, limit) = page;
    let detail_at_ms = pr.detail.as_ref().map(|d| d.fetched_at_ms);
    let start = after.map_or(Ok(0), |c| c.start_in(list, detail_at_ms))?;
    let stop = limit.map_or(list.commits.len(), |n| {
        start.saturating_add(n).min(list.commits.len())
    });
    let left = list.commits.len() - stop;
    let detail = pr.detail.as_ref();
    let threads = detail.map_or(&[][..], |d| d.threads.as_slice());
    let empty = Default::default();
    let commits_of = detail.map_or(&empty, |d| &d.thread_commits);
    let trust = Trust::host_text(vis.of_id(pr.summary.id.repo_db_id));
    let head = pr
        .summary
        .details
        .as_ref()
        .and_then(|d| d.head_sha.as_ref());
    let tree = Tree::build(
        threads,
        commits_of,
        Some(list),
        &stored.files,
        head.map(String::as_str),
        detail.and_then(|d| d.seen_base()),
    );
    let mut out = vec![X::Meta(Box::new(r::XrayMeta {
        schema: SCHEMA,
        command: "xray pr",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: pr.summary.pr_ref.to_string(),
        pr_id: pr.summary.id.to_string(),
        pr_author: opt(pr.summary.author_login.as_deref()),
        pr_author_association: opt(pr.summary.author_association.as_deref()),
        synced_at_ms: detail.map(|d| d.fetched_at_ms),
        commits_read_at_ms: list.fetched_at_ms,
        commits_head: list.head_oid.clone(),
        commits_current: head.map_or(OrUnknown::UNKNOWN, |h| {
            let base = detail.and_then(|d| d.seen_base());
            OrUnknown::Known(!list.older(Some(h), base))
        }),
        commits_total: list.total,
        commits_listed: list.commits.len(),
        commits_complete: list.complete(),
        commits_left: left,
        threads_total: detail.map_or(0, |d| d.threads_total),
        threads_stored: threads.len(),
        threads_complete: detail.is_some_and(|d| d.threads.len() as u64 >= d.threads_total),
        open_threads: tree.open,
        versions_read_at_ms: stored.versions.as_ref().map(|_| list.fetched_at_ms),
        push_boundaries: stored.versions.as_ref().map(|v| v.boundaries.as_str()),
        force_pushes: stored.versions.as_ref().map(|v| v.force_pushes),
        unplaced_reviews: stored.versions.as_ref().map(|v| v.unplaced_reviews.len()),
        untrusted_fields: UNTRUSTED_XRAY,
        trust,
    }))];
    // Each version by the commit it prints before: its first, else the
    // first of the next version with commits; `None`: after the last.
    let versions = stored
        .versions
        .as_ref()
        .map_or(&[][..], |v| &v.versions[..]);
    let mut before: Vec<Option<usize>> = vec![None; versions.len()];
    let mut next_start = None;
    for (i, v) in versions.iter().enumerate().rev() {
        if let Some(r) = v.range() {
            next_start = Some(r.start);
        }
        before[i] = next_start;
    }
    let version_of = |i: usize| {
        versions
            .iter()
            .find(|v| v.range().is_some_and(|r| r.contains(&i)))
    };
    let version_record = |v: &crate::xray::versions::Version| {
        let reviews = stored
            .versions
            .as_ref()
            .map_or(&[][..], |x| &x.facts.reviews[..]);
        let range = v.range();
        X::Version(Box::new(r::XrayVersion {
            number: v.number,
            after: v.after,
            how: v.how.as_str(),
            head: v.head.clone(),
            headline: v.headline.as_deref().map(clean),
            pushed_at_ms: v.pushed_at_ms,
            pusher: v.pusher.as_deref().map(clean),
            replaced: v.replaced(),
            commits: match v.commits {
                crate::xray::versions::Commits::Listed(_) => "listed",
                crate::xray::versions::Commits::NotListed => "not_listed",
                crate::xray::versions::Commits::Collected => "collected",
            },
            listed_commits: range.as_ref().map_or(0, ExactSizeIterator::len),
            first_position: range.as_ref().map(|r| r.start + 1),
            last_position: range.as_ref().map(|r| r.end),
            ci: v
                .ci
                .map_or(OrUnknown::UNKNOWN, |c| OrUnknown::Known(c.word())),
            reviews: v
                .reviews
                .iter()
                .map(|&i| {
                    let x = &reviews[i];
                    r::XrayReview {
                        author: x.author.as_deref().map(clean),
                        state: x.state.word(),
                        submitted_at_ms: x.submitted_at_ms,
                        commit: x.commit.clone(),
                    }
                })
                .collect(),
            reviews_complete: v.reviews_complete,
            new_since_my_review: v.new.map_or(OrUnknown::UNKNOWN, OrUnknown::Known),
            my_review: v.mine,
            trust,
        }))
    };
    let mut trailing_versions = left == 0;
    for g in &tree.groups {
        let shown = match &g.kind {
            Kind::Commit(i) => (start..stop).contains(i),
            // After the last commit: on the last page only.
            Kind::Gone(_) | Kind::NotKnown(_) => left == 0,
        };
        if !shown {
            continue;
        }
        if let Kind::Commit(i) = &g.kind {
            for (v, _) in versions
                .iter()
                .zip(&before)
                .filter(|(_, b)| **b == Some(*i))
            {
                out.push(version_record(v));
            }
        } else if trailing_versions {
            trailing_versions = false;
            for (v, _) in versions.iter().zip(&before).filter(|(_, b)| b.is_none()) {
                out.push(version_record(v));
            }
        }
        let ids: Vec<String> = g
            .files
            .iter()
            .flat_map(|f| f.threads.iter().map(|&t| threads[t].node_id.clone()))
            .collect();
        out.push(match &g.kind {
            Kind::Commit(i) => {
                let c = &list.commits[*i];
                X::Commit(Box::new(r::XrayCommit {
                    position: i + 1,
                    oid: c.oid.clone(),
                    headline: clean(&c.headline),
                    author: c.author_login.as_deref().map(clean),
                    author_login: c.author_login.as_deref().map(clean),
                    author_name: c.author_name.as_deref().map(clean),
                    authored_at_ms: c.authored_at_ms,
                    committed_at_ms: c.committed_at_ms,
                    additions: c.additions,
                    deletions: c.deletions,
                    files: c.changed_files.map_or(OrUnknown::UNKNOWN, OrUnknown::Known),
                    threads: g.threads,
                    open_threads: g.open,
                    thread_ids: ids,
                    version: version_of(*i).and_then(|v| v.number),
                    ci: c
                        .facts
                        .as_ref()
                        .and_then(|f| f.ci)
                        .map_or(OrUnknown::UNKNOWN, |ci| OrUnknown::Known(ci.word())),
                    trust,
                }))
            }
            Kind::Gone(oid) => X::Gone(r::XrayThreads {
                oid: Some(oid.clone()),
                why: None,
                threads: g.threads,
                open_threads: g.open,
                thread_ids: ids,
                trust,
            }),
            Kind::NotKnown(why) => X::NotKnown(r::XrayThreads {
                oid: None,
                why: Some(why.as_str()),
                threads: g.threads,
                open_threads: g.open,
                thread_ids: ids,
                trust,
            }),
        });
    }
    // Versions after the last commit, when no gone or unknown group
    // printed them.
    if trailing_versions {
        for (v, _) in versions.iter().zip(&before).filter(|(_, b)| b.is_none()) {
            out.push(version_record(v));
        }
    }
    out.push(X::End(r::OneEnd {
        count: out.len() - 1,
        more: left > 0,
        next: (left > 0 && stop > 0).then(|| {
            crate::xray::Cursor {
                position: stop,
                head: list.head_oid.clone(),
                last: list.commits[stop - 1].oid.clone(),
                detail_at_ms,
            }
            .encode()
        }),
    }));
    Ok(out.into_iter().map(value).collect())
}

// `gic xray compare` (NEX-345): two versions of a PR compared.

/// Fields of an `xray compare` record that hold host text.
pub const UNTRUSTED_XRAY_COMPARE: &[&str] = &["path", "previous_path"];

/// Files one page of `xray compare` lists at most.
pub const COMPARE_PAGE_MAX: usize = crate::xray::compare::MAX_FILES;

/// Where the next page of `xray compare` starts: after `position` files
/// of the compare of `a` and `b` read at `compared_at_ms`, listed with
/// or without `--all`. A compare read again since is gone: its files may
/// be others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareCursor {
    pub position: usize,
    pub a: String,
    pub b: String,
    pub compared_at_ms: i64,
    pub all: bool,
}

impl CompareCursor {
    pub fn encode(&self) -> String {
        format!(
            "c1.{}.{}.{}.{}.{}",
            self.position,
            self.a,
            self.b,
            self.compared_at_ms,
            u8::from(self.all)
        )
    }

    /// A cursor that is not one `xray compare` gave is a usage error.
    pub fn parse(text: &str) -> Result<Self> {
        let parsed = text.strip_prefix("c1.").and_then(|rest| {
            let mut parts = rest.split('.');
            let position: usize = parts.next()?.parse().ok().filter(|&p| p >= 1)?;
            let a = parts.next().filter(|h| crate::xray::compare::is_oid(h))?;
            let b = parts.next().filter(|h| crate::xray::compare::is_oid(h))?;
            let compared_at_ms = parts.next()?.parse().ok()?;
            let all = match parts.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            parts.next().is_none().then(|| Self {
                position,
                a: a.to_owned(),
                b: b.to_owned(),
                compared_at_ms,
                all,
            })
        });
        parsed.ok_or_else(|| {
            Error::Usage(format!(
                "`{}` is not a cursor `xray compare` gave; pass the `next` of its `end` record",
                clean(text)
            ))
        })
    }

    /// The first file after the cursor in the compare of `a` and `b`.
    fn start_in(&self, c: &crate::xray::compare::Compare, all: bool) -> Result<usize> {
        if self.a != c.a || self.b != c.b {
            return Err(Error::Usage(
                "that cursor is for the compare of other versions".into(),
            ));
        }
        if self.all != all {
            return Err(Error::Usage("pass --all on every page, or on none".into()));
        }
        if self.compared_at_ms != c.fetched_at_ms {
            return Err(Error::CursorGone(
                "the compare was read again since that page".into(),
            ));
        }
        Ok(self.position)
    }
}

/// What `xray compare` reads from the cache: the PR, its stored x-ray
/// and the two versions, the older first.
pub struct ComparePick {
    pub pr: crate::cache::PrView,
    pub stored: crate::xray::Stored,
    pub a: crate::xray::pair::Picked,
    pub b: crate::xray::pair::Picked,
}

/// The PR and the two versions `a` and `b` name (`vN` or an oid), from
/// the cache. `synced`: the versions were read from GitHub in this run.
pub async fn pick_compare(
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    a: &str,
    b: &str,
    synced: bool,
) -> Result<ComparePick> {
    use crate::xray::pair::{Named, pair};
    let (a, b) = (Named::parse(a)?, Named::parse(b)?);
    let pr = pr_for_status(cache, target).await?;
    let stored = cache.xray(pr.summary.id.clone()).await?;
    let (a, b) = pair(&a, &b, stored.versions.as_ref(), synced)?;
    Ok(ComparePick { pr, stored, a, b })
}

/// `xray compare --sync`: read the PR and its commits (its versions),
/// then the compare of the two versions when it is not stored, then
/// count the lines gic counts itself. A stored rate limit sends nothing
/// (NEX-350); a rate limit met is stored for every process. A failed
/// read stores nothing of its own.
pub async fn read_xray_compare<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    (a, b): (&str, &str),
    clock: crate::session::Clock,
) -> Result<()> {
    if let Some(e) = crate::events::rate_limit_held(cache, clock).await? {
        return Err(e);
    }
    let run = async {
        read_xray(provider, cache, target, clock).await?;
        let pick = pick_compare(cache, target, a, b, true).await?;
        sync_compare(
            provider,
            cache,
            &pick.pr.summary.id,
            (&pick.a.head, &pick.b.head),
            clock,
        )
        .await
    };
    match run.await {
        Ok(()) => Ok(()),
        Err(e) => {
            crate::events::hold_rate_limit(cache, &e, clock).await;
            Err(e)
        }
    }
}

/// Read the compare of heads `a` (older) and `b` of PR `id` when it is
/// not stored, or was stored before gic read each version's own change;
/// then count the files gic counts itself (an amended or squashed
/// history), within `COUNT_BUDGET_BYTES` of file text. A file too slow
/// to count is left for a later run.
pub async fn sync_compare<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    (a, b): (&str, &str),
    clock: crate::session::Clock,
) -> Result<()> {
    use crate::xray::compare::{COUNT_BUDGET_BYTES, How, count_step, read};
    let stored = cache
        .version_compare(id.clone(), a.to_owned(), b.to_owned())
        .await?;
    let due = stored
        .as_ref()
        .is_none_or(|c| c.how == How::NewBase && c.own_complete.is_none());
    if due {
        crate::events::not_held(cache, clock).await?;
        read(provider, cache, id, a, b, clock).await?;
    }
    let (mut bytes, mut skip) = (0u64, std::collections::BTreeSet::new());
    while bytes < COUNT_BUDGET_BYTES {
        crate::events::not_held(cache, clock).await?;
        let step = count_step(provider, cache, id, a, b, &skip).await?;
        bytes += step.bytes;
        skip.extend(step.slow);
        if !step.more {
            break;
        }
    }
    Ok(())
}

/// The records of `gic xray compare`: `meta`, a `file` record for each
/// file the PR changed, then with `all` the files that only moved with a
/// new base and the base's own files, and `end`. `page`: the cursor and
/// the most files to list.
pub fn xray_compare_records(
    account: &str,
    pick: &ComparePick,
    c: &crate::xray::compare::Compare,
    all: bool,
    page: (Option<&CompareCursor>, Option<usize>),
    now_ms: i64,
    vis: &Visibility,
) -> Result<Vec<Value>> {
    use crate::records::{LineCounts, XrayCompareRecord as X};
    use crate::xray::compare::{How, Lines, Size};
    let pr = &pick.pr;
    let trust = Trust::host_text(vis.of_id(pr.summary.id.repo_db_id));
    let mut rows: Vec<(usize, &'static str)> = c.pr_files().map(|i| (i, "pr")).collect();
    if all {
        rows.extend(c.moved_files().map(|i| (i, "moved")));
        rows.extend(c.base_files().map(|i| (i, "base")));
    }
    let (after, limit) = page;
    let start = after
        .map_or(Ok(0), |cur| cur.start_in(c, all))?
        .min(rows.len());
    let stop = limit.map_or(rows.len(), |n| start.saturating_add(n).min(rows.len()));
    let size = |s: Size| LineCounts {
        additions: s.additions,
        deletions: s.deletions,
    };
    let totals = c.totals();
    let no_totals = match (totals.is_some(), c.how, c.own_complete) {
        (true, ..) => None,
        (false, How::BaseNotKnown, _) => Some("base_not_known"),
        (false, How::NewBase, None) => Some("own_not_read"),
        (false, How::NewBase, _) => Some("own_list_cut"),
        _ if !c.to_count().is_empty() => Some("to_count"),
        _ => Some("not_known"),
    };
    let mut out = vec![X::Meta(Box::new(r::XrayCompareMeta {
        schema: SCHEMA,
        command: "xray compare",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: pr.summary.pr_ref.to_string(),
        pr_id: pr.summary.id.to_string(),
        a_head: c.a.clone(),
        b_head: c.b.clone(),
        a_version: pick.a.number,
        b_version: pick.b.number,
        versions_read_at_ms: pick
            .stored
            .versions
            .as_ref()
            .and(pick.stored.commits.as_ref())
            .map(|l| l.fetched_at_ms),
        compared_at_ms: c.fetched_at_ms,
        how: c.how.as_str(),
        base_oid: c.base_oid.clone(),
        a_merge_base: c.a_base.clone(),
        b_merge_base: c.b_base.clone(),
        rebase_only: c.rebase_only(),
        complete: c.complete,
        own_complete: c.own_complete,
        totals: totals.map(|t| r::XrayCompareTotals {
            additions: t.additions,
            deletions: t.deletions,
            not_counted: t.not_counted,
            was: t.was.map(size),
        }),
        no_totals,
        pr_files: c.pr_files().count(),
        moved_files: c.moved_files().count(),
        base_files: c.base_files().count(),
        to_count: c.to_count().len(),
        files_listed: rows.len(),
        files_left: rows.len() - stop,
        untrusted_fields: UNTRUSTED_XRAY_COMPARE,
        trust,
    }))];
    for &(i, group) in &rows[start..stop] {
        let f = &c.files[i];
        let (mut additions, mut deletions, mut own_now, mut own_was) = (None, None, None, None);
        let not_counted = match group {
            "pr" if f.dir => Some("directory"),
            "pr" if c.how == How::BaseNotKnown => Some("base_not_known"),
            "pr" => match f.lines {
                Lines::Counted {
                    additions: x,
                    deletions: y,
                } if c.how.same_base() => {
                    (additions, deletions) = (Some(x), Some(y));
                    None
                }
                Lines::Own(o) if c.how == How::NewBase => {
                    (own_now, own_was) = (Some(size(o.now)), Some(size(o.was)));
                    None
                }
                Lines::NotCounted if c.how == How::NewBase && f.from_base.is_none() => {
                    Some("base_not_checked")
                }
                Lines::NotCounted if c.how == How::NewBase && c.own_complete == Some(false) => {
                    Some("own_list_cut")
                }
                Lines::NotCounted if c.how == How::NewBase && c.own_complete.is_none() => {
                    Some("own_not_read")
                }
                Lines::NotCounted if c.how == How::Rewritten => Some("to_count"),
                l => Some(l.no_count().unwrap_or("not_known")),
            },
            // A file that only moved keeps its two own sizes, as the TUI
            // shows them; they are the same change.
            "moved" => match f.lines {
                Lines::Own(o) => {
                    (own_now, own_was) = (Some(size(o.now)), Some(size(o.was)));
                    None
                }
                _ => Some("moved"),
            },
            other => Some(other),
        };
        let changed_by_pr = match group {
            "pr" if c.how == How::BaseNotKnown => OrUnknown::UNKNOWN,
            "pr" if c.how == How::NewBase && f.from_base.is_none() => OrUnknown::UNKNOWN,
            "pr" => OrUnknown::Known(true),
            _ => OrUnknown::Known(false),
        };
        out.push(X::File(Box::new(r::XrayCompareFile {
            group,
            path: clean(&f.path),
            previous_path: f.previous_path.as_deref().map(clean),
            status: clean(f.status.as_str()),
            change: f.status.letter().to_string(),
            dir: f.dir,
            additions,
            deletions,
            own_now,
            own_was,
            not_counted,
            changed_by_pr,
            trust,
        })));
    }
    let left = rows.len() - stop;
    out.push(X::End(r::OneEnd {
        count: stop - start,
        more: left > 0,
        next: (left > 0 && stop > 0).then(|| {
            CompareCursor {
                position: stop,
                a: c.a.clone(),
                b: c.b.clone(),
                compared_at_ms: c.fetched_at_ms,
                all,
            }
            .encode()
        }),
    }));
    Ok(out.into_iter().map(value).collect())
}

/// Host text in `ci failures` records (NEX-81).
pub const UNTRUSTED_FAILURES: &[&str] = &[
    "check",
    "workflow",
    "url",
    "path",
    "title",
    "message",
    "text",
    "pr_author",
];

/// What `gic ci failures` found: the failed checks of the PR's head, each
/// with its kept annotations and log excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailuresReport {
    pub pr_ref: gic_proto::PrRef,
    /// The PR's stable ID (NEX-230).
    pub pr_id: gic_proto::PrId,
    /// Who wrote the PR, and their tie to the repo.
    pub author_login: Option<String>,
    pub author_association: Option<String>,
    pub head: Option<String>,
    pub checks_at_ms: Option<i64>,
    pub checks_complete: bool,
    pub max_bytes: usize,
    pub jobs: Vec<crate::failures::JobOut>,
    pub bytes: usize,
    pub truncated: bool,
    /// The PR's commits were read in this run (NEX-386): `agent-context`
    /// does not read them again.
    pub commits_read: bool,
}

/// `gic ci failures`: read the PR's detail once (its checks), then for
/// each failed check its annotations and, for an Actions job, its log; at
/// most `failures::MAX_JOBS`. A rate limit or a refused token stops the
/// command; any other failure is told on its job. Then each job's base
/// state and push range (`origin::read`, NEX-386): their reads never stop
/// the command, a failure is told on each job.
pub async fn read_failures<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    max_bytes: usize,
    clock: crate::session::Clock,
) -> Result<FailuresReport> {
    use crate::failures::{self, JobRead};
    crate::events::not_held(cache, clock).await?;
    let (full_name, number) = name_and_number(cache, target).await?;
    let pr = read_pr(provider, cache, &full_name, number, clock).await?;
    let detail = pr.detail.as_ref().ok_or_else(not_stored)?;
    let stops = |e: &Error| {
        matches!(
            e.code(),
            crate::ErrorCode::RateLimited | crate::ErrorCode::Auth
        )
    };
    let mut reads = Vec::new();
    for (i, check) in failures::failed(&detail.checks, detail.events_known)
        .into_iter()
        .enumerate()
    {
        let skipped = i >= failures::MAX_JOBS;
        let job_id = failures::job_id(check);
        let annotations = match (failures::check_run_id(check), skipped) {
            (Some(id), false) => match provider.check_annotations(&full_name, id).await {
                Err(e) if stops(&e) => return Err(e),
                other => Some(other.map_err(|e| Failed::from(&e))),
            },
            _ => None,
        };
        let log = match (job_id, skipped) {
            (Some(id), false) => match provider.job_log(&full_name, id).await {
                Err(e) if stops(&e) => return Err(e),
                other => Some(other.map_err(|e| Failed::from(&e))),
            },
            _ => None,
        };
        reads.push(JobRead {
            check: check.clone(),
            job_id,
            annotations,
            log,
            skipped,
        });
    }
    let checks: Vec<crate::cache::CheckRecord> = reads.iter().map(|r| r.check.clone()).collect();
    let origins = crate::origin::read(provider, cache, &pr, &checks, clock).await?;
    let (mut jobs, bytes, truncated) = failures::build(reads, max_bytes);
    for ((job, base), range) in jobs.iter_mut().zip(origins.base).zip(origins.ranges) {
        job.origin = Some((base, range));
    }
    Ok(FailuresReport {
        pr_ref: pr.summary.pr_ref.clone(),
        pr_id: pr.summary.id.clone(),
        author_login: pr.summary.author_login.clone(),
        author_association: pr.summary.author_association.clone(),
        head: detail.head_sha.clone(),
        checks_at_ms: Some(detail.checks_at_ms),
        checks_complete: detail.checks.len() as u64 >= detail.checks_total,
        max_bytes,
        jobs,
        bytes,
        truncated,
        commits_read: origins.commits_read,
    })
}

/// `gic agent-context --sync` (NEX-236): read the PR's detail and CI
/// failures (`read_failures`, one detail read), then its commits
/// (`xray::read_commits`) and its first 100 changed files (the areas and
/// the overlap read them; 1 point), and store them. The failures are not
/// stored: they go into this run's document only. A failure stops
/// before the next read.
pub async fn read_context<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    target: &crate::grammar::PrTarget,
    max_bytes: usize,
    clock: crate::session::Clock,
) -> Result<FailuresReport> {
    let report = read_failures(provider, cache, target, max_bytes, clock).await?;
    let pr = cache
        .get_pr(report.pr_id.clone())
        .await?
        .ok_or_else(not_stored)?;
    if !report.commits_read {
        crate::xray::read_commits(provider, cache, &pr.summary.id, &pr.node_id, clock).await?;
    }
    let started = clock();
    let lists = provider
        .pr_files(std::slice::from_ref(&pr.node_id), started)
        .await?;
    cache.record_pr_files(lists).await?;
    Ok(report)
}

/// The records of `gic ci failures`: `meta`, each kept annotation, one
/// `job` per failed check, and `end`.
pub fn failures_records(
    account: &str,
    report: &FailuresReport,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::FailuresRecord as F;
    let trust = Trust::host_text(vis.of_name(&report.pr_ref.full_name));
    let mut out = vec![F::Meta(r::FailuresMeta {
        schema: SCHEMA,
        command: "ci failures",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: report.pr_ref.to_string(),
        pr_id: report.pr_id.to_string(),
        pr_author: opt(report.author_login.as_deref()),
        pr_author_association: opt(report.author_association.as_deref()),
        head: report.head.clone(),
        checks_at_ms: report.checks_at_ms,
        checks_complete: report.checks_complete,
        max_bytes: report.max_bytes,
        untrusted_fields: UNTRUSTED_FAILURES,
        trust,
    })];
    let mut annotations = 0;
    for job in &report.jobs {
        for a in annotation_records(job, trust) {
            annotations += 1;
            out.push(F::Annotation(a));
        }
    }
    for job in &report.jobs {
        out.push(F::Job(Box::new(failed_job_record(job, trust))));
    }
    out.push(F::End(r::FailuresEnd {
        jobs: report.jobs.len(),
        annotations,
        bytes: report.bytes,
        truncated: report.truncated,
    }));
    out.into_iter().map(value).collect()
}

/// The `annotation` records of one failed job (`ci failures`;
/// `agent-context` holds them too, NEX-236).
pub fn annotation_records(job: &crate::failures::JobOut, trust: Trust) -> Vec<r::CheckAnnotation> {
    let check = clean(&job.read.check.name);
    job.annotations
        .iter()
        .map(|a| r::CheckAnnotation {
            check: check.clone(),
            job_id: job.read.job_id,
            app_id: job.read.check.app_id,
            path: clean(&a.path),
            line: a.start_line,
            end_line: a.end_line,
            level: clean(&a.level),
            title: clean(&a.title),
            message: clean(&a.message),
            trust,
        })
        .collect()
}

/// The `job` record of one failed check (`ci failures`; `agent-context`
/// holds it too, NEX-236).
pub fn failed_job_record(job: &crate::failures::JobOut, trust: Trust) -> r::FailedJob {
    let failure = |f: &Failed| r::Failure {
        code: f.code.as_str(),
        message: clean(&f.message),
    };
    let window = |w: &crate::failures::Window| r::LogWindow {
        from_line: w.from_line,
        to_line: w.to_line,
        text: w.text.clone(),
    };
    let push = |p: &crate::origin::Push| r::RangePush {
        version: p.version,
        head: p.head.clone(),
        pushed_at_ms: p.pushed_at_ms,
    };
    let base = job.origin.as_ref().map(|(b, _)| b);
    let range = job.origin.as_ref().map(|(_, r)| r);
    let c = &job.read.check;
    let (log, log_error) = match (&job.read.log, job.read.skipped) {
        (_, true) => ("not_read", None),
        (None, false) => ("none", None),
        (Some(Ok(_)), false) => ("read", None),
        (Some(Err(f)), false) => ("failed", Some(failure(f))),
    };
    let e = job.excerpt.as_ref();
    r::FailedJob {
        check: clean(&c.name),
        workflow: c.workflow.as_deref().map(clean),
        job_id: job.read.job_id,
        app_id: c.app_id,
        conclusion: c
            .conclusion
            .clone()
            .unwrap_or_else(|| crate::checks::raw(c)),
        url: c.url.as_deref().map(clean),
        log,
        log_error,
        annotations_error: match &job.read.annotations {
            Some(Err(f)) => Some(failure(f)),
            _ => None,
        },
        bytes_total: job.log_total,
        bytes_skipped: job.log_skipped,
        lines_total: e.map(|e| e.lines_total),
        windows: e.map_or_else(Vec::new, |e| e.windows.iter().map(window).collect()),
        tail: e.and_then(|e| e.tail.as_ref()).map(window),
        truncated: e.is_some_and(|e| e.truncated),
        base_state: base.map_or("unknown", |b| b.state.as_str()),
        base_oid: base.and_then(|b| b.oid.clone()),
        base_read_at_ms: base.and_then(|b| b.read_at_ms),
        base_finished: base
            .and_then(|b| b.finished.as_ref())
            .map(|f| r::BaseFinished {
                state: f.state.as_str(),
                oid: f.oid.clone(),
                behind: f.behind,
            }),
        base_error: base.and_then(|b| b.error.as_ref()).map(failure),
        push_range: r::PushRange {
            last_green: range.and_then(|r| r.last_green.as_ref()).map(push),
            first_red: range.and_then(|r| r.first_red.as_ref()).map(push),
            pushes_between: range.map_or_else(Vec::new, |r| r.between.iter().map(push).collect()),
            complete: range.is_some_and(|r| r.complete),
            error: range.and_then(|r| r.error.as_ref()).map(failure),
        },
        trust,
    }
}

// `gic pr show` (NEX-236): a PR's body, reviews and conversation.

/// Host text in `pr show` records.
pub const UNTRUSTED_PR_SHOW: &[&str] = &[
    "repo",
    "title",
    "author",
    "base",
    "head_ref",
    "labels",
    "text",
    "body",
    "minimized_reason",
];

/// A PR body is cut here; review and comment bodies at
/// `threads::BODY_MAX`.
pub const PR_BODY_MAX: usize = 8 * 1024;

/// A body as printed.
pub(crate) struct ShownBody {
    pub(crate) text: String,
    pub(crate) truncated: bool,
    /// Hidden blocks left out.
    pub(crate) hidden: usize,
    /// Hidden characters in the code blocks of the text before the cut
    /// (NEX-243).
    pub(crate) code_hidden: usize,
}

/// A body as printed: its hidden text left out unless `include_hidden`
/// (NEX-236), cleaned line by line, cut at `max`.
pub(crate) fn shown_body(raw: &str, max: usize, include_hidden: bool) -> ShownBody {
    use crate::threads::{clean_lines, cut, strip_hidden};
    let (visible, hidden) = if include_hidden {
        (raw.to_owned(), 0)
    } else {
        strip_hidden(raw)
    };
    let (text, truncated) = cut(&clean_lines(&visible, clean), max);
    ShownBody {
        text,
        truncated,
        hidden,
        code_hidden: crate::markdown::code_hidden_chars(&visible),
    }
}

/// The records of `gic pr show`: `meta`, the `pr`, its `body`, each
/// `review` with its text, each `comment` of the conversation (oldest
/// first), and `end`. The body comes first, then reviews, then the
/// newest comments, while they fit in `max_bytes` (their text bytes);
/// `end` counts what was left out. Hidden text in bodies is left out and
/// counted unless `include_hidden`.
pub fn pr_show_records(
    account: &str,
    pr: &crate::cache::PrView,
    (max_bytes, include_hidden): (usize, bool),
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::PrShowRecord as S;
    use crate::threads::{BODY_MAX, hides_markup};
    let s = &pr.summary;
    let trust = Trust::host_text(vis.of_id(s.id.repo_db_id));
    let detail = pr.detail.as_ref();
    let opinions = detail.and_then(|d| d.opinions.as_ref());
    let conversation = detail.and_then(|d| d.conversation.as_ref());
    let row = s.details.as_ref();
    let mut out = vec![S::Meta(r::PrShowMeta {
        schema: SCHEMA,
        command: "pr show",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: s.pr_ref.to_string(),
        pr_id: s.id.to_string(),
        synced_at_ms: detail.map(|d| d.fetched_at_ms),
        reviews_total: opinions.map_or(OrUnknown::UNKNOWN, |o| OrUnknown::Known(o.total)),
        comments_total: conversation.map_or(OrUnknown::UNKNOWN, |c| OrUnknown::Known(c.total)),
        comments_stored: conversation.map_or(0, |c| c.comments.len()),
        pending_review: pending_review_record(detail),
        max_bytes,
        include_hidden,
        untrusted_fields: UNTRUSTED_PR_SHOW,
        trust,
    })];
    out.push(S::Pr(Box::new(r::PrShowPr {
        id: s.id.to_string(),
        repo: clean(&s.pr_ref.full_name),
        number: s.id.number,
        title: clean(&s.title),
        author: s.author_login.as_deref().map(clean),
        author_kind: s.author_kind.as_str(),
        author_association: opt(s.author_association.as_deref()),
        state: s.state.as_str(),
        draft: s.is_draft,
        base: row.and_then(|d| d.base_ref.as_deref()).map(clean),
        head_ref: row.and_then(|d| d.head_ref.as_deref()).map(clean),
        head: row.and_then(|d| d.head_sha.clone()),
        labels: s.labels.iter().map(|l| clean(&l.name)).collect(),
        labels_whole: s.labels_whole,
        created_at_ms: s.created_at_ms,
        updated_at_ms: s.updated_at_ms,
        trust,
    })));
    let b = shown_body(&pr.body, PR_BODY_MAX.min(max_bytes), include_hidden);
    let mut bytes = b.text.len();
    let mut cut_any = b.truncated;
    let mut hidden_left_out = b.hidden;
    out.push(S::Body(r::PrBody {
        text: b.text,
        truncated: b.truncated,
        bytes_total: pr.body.len(),
        hidden_markup: hides_markup(&pr.body),
        hidden_left_out: b.hidden,
        code_hidden_chars: b.code_hidden,
        trust,
    }));
    let mut reviews_left_out = 0;
    for review in opinions.map_or(&[][..], |o| &o.reviews[..]) {
        let raw = review.body.as_deref().unwrap_or_default();
        let b = shown_body(raw, BODY_MAX, include_hidden);
        if reviews_left_out > 0 || bytes + b.text.len() > max_bytes {
            reviews_left_out += 1;
            continue;
        }
        bytes += b.text.len();
        cut_any |= b.truncated;
        hidden_left_out += b.hidden;
        out.push(S::Review(r::PrReview {
            author: review.author_login.as_deref().map(clean),
            author_kind: review.author_kind.as_str(),
            author_association: opt(review.author_association.as_deref()),
            state: clean(&review.state),
            submitted_at_ms: review.submitted_at_ms,
            body: b.text,
            body_truncated: b.truncated,
            hidden_markup: hides_markup(raw),
            hidden_left_out: b.hidden,
            code_hidden_chars: b.code_hidden,
            trust,
        }));
    }
    // The newest comments that fit, printed oldest first: no gap between
    // the comments shown.
    let comments = conversation.map_or(&[][..], |c| &c.comments[..]);
    let mut shown = Vec::new();
    for c in comments.iter().rev() {
        let b = shown_body(&c.body, BODY_MAX, include_hidden);
        if bytes + b.text.len() > max_bytes {
            break;
        }
        bytes += b.text.len();
        cut_any |= b.truncated;
        hidden_left_out += b.hidden;
        shown.push(S::Comment(r::PrComment {
            id: c.db_id,
            author: c.author_login.as_deref().map(clean),
            author_kind: c.author_kind.as_str(),
            author_association: opt(c.author_association.as_deref()),
            created_at_ms: c.created_at_ms,
            minimized: c.minimized,
            minimized_reason: c.minimized_reason.as_deref().map(clean),
            body: b.text,
            body_truncated: b.truncated,
            hidden_markup: hides_markup(&c.body),
            hidden_left_out: b.hidden,
            code_hidden_chars: b.code_hidden,
            trust,
        }));
    }
    let comments_left_out = comments.len() - shown.len();
    out.extend(shown.into_iter().rev());
    out.push(S::End(r::PrShowEnd {
        count: out.len() - 1,
        bytes,
        reviews_left_out,
        comments_left_out,
        hidden_left_out,
        truncated: cut_any || reviews_left_out > 0 || comments_left_out > 0,
        more: false,
        next: None,
    }));
    out.into_iter().map(value).collect()
}

// `gic pr list` (NEX-236): a section's cached rows.

/// Host text in `pr list` records.
pub const UNTRUSTED_PR_LIST: &[&str] = &["repo", "title", "author", "base", "head_ref", "areas"];

/// The head's CI as its code (`PrDetailsView::ci` at `now_ms`).
fn ci_code(row: Option<&crate::cache::PrDetailsView>, now_ms: i64) -> OrUnknown<&'static str> {
    row.map_or(OrUnknown::UNKNOWN, |r| match r.ci(now_ms) {
        crate::ci::CiNow::Known(None) => OrUnknown::Known("none"),
        crate::ci::CiNow::Known(Some(c)) => OrUnknown::Known(c.as_str()),
        crate::ci::CiNow::Unknown(_) => OrUnknown::UNKNOWN,
    })
}

/// Why `ci_code` is `unknown`.
fn ci_unknown(row: Option<&crate::cache::PrDetailsView>, now_ms: i64) -> Option<&'static str> {
    match row.map(|r| r.ci(now_ms)) {
        None => Some(crate::ci::Why::NotRead.code()),
        Some(crate::ci::CiNow::Unknown(why)) => Some(why.code()),
        Some(crate::ci::CiNow::Known(_)) => None,
    }
}

/// When the row's CI state was last seen, for each record that gives
/// `ci` from a PR row. Each list sync moves the row's other times; an
/// answer with no rollup for the head of a stored state keeps that state
/// and this time (NEX-75), so only this field says how old `ci` is.
/// `None`: no row, or its CI was not read.
fn ci_at(row: Option<&crate::cache::PrDetailsView>) -> Option<i64> {
    row.filter(|r| r.ci_known).map(|r| r.ci_at_ms)
}

/// With `ci` `pending`, whether the head's stored checks say they run or
/// wait (#881): the `runs_of_head!` column of the row read, as the `gic
/// ci` board gives it. `None`: they do not say, or `ci` is not `pending`.
fn ci_runs(row: Option<&crate::cache::PrDetailsView>, now_ms: i64) -> Option<&'static str> {
    use crate::ci::CiNow;
    let r = row?;
    match r.ci(now_ms) {
        CiNow::Known(Some(gic_proto::CiState::Pending)) => r.runs.map(crate::checks::Runs::word),
        _ => None,
    }
}

/// GitHub's review decision as its code; no decision is `unknown`
/// (NEX-168): only the PR's detail can say "none".
fn review_code(row: Option<&crate::cache::PrDetailsView>) -> OrUnknown<&'static str> {
    use crate::review::ReviewNow;
    use gic_proto::ReviewDecision;
    match row.map_or(ReviewNow::Unknown, |r| r.review_now()) {
        ReviewNow::Decision(d) => OrUnknown::Known(match d {
            ReviewDecision::Approved => "approved",
            ReviewDecision::ChangesRequested => "changes_requested",
            ReviewDecision::ReviewRequired => "review_required",
        }),
        ReviewNow::NoDecision(_) | ReviewNow::Unknown => OrUnknown::UNKNOWN,
    }
}

/// Which list `pr list` printed, and the section it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListOf {
    /// `section`, `mine` or `needs_review`.
    pub list: &'static str,
    pub title: String,
    pub head_prefix: Option<String>,
}

/// The list `pr list` names, and the section it reads: `--mine` and
/// `--needs-review` are `next`'s built-in searches; `--section` a
/// configured section by its title (any case); without one, the first
/// configured section. A title not configured is a usage error that
/// names the titles.
pub fn list_section(
    args: &crate::grammar::PrListArgs,
    sections: &[crate::session::Section],
) -> Result<(ListOf, crate::session::Section)> {
    use crate::next::Source;
    let head_prefix = args.head_prefix.clone();
    let of = |list, section: &crate::session::Section| {
        (
            ListOf {
                list,
                title: section.title.clone(),
                head_prefix: head_prefix.clone(),
            },
            section.clone(),
        )
    };
    if args.mine {
        return Ok(of("mine", &Source::Mine.section()));
    }
    if args.needs_review {
        return Ok(of("needs_review", &Source::ReviewRequested.section()));
    }
    let titles = || {
        sections
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match &args.section {
        Some(title) => crate::session::Section::named(sections, title)
            .map(|at| of("section", &sections[at]))
            .ok_or_else(|| {
                Error::Usage(format!(
                    "no section `{}`; sections: {}",
                    clean(title),
                    titles()
                ))
            }),
        None => sections.first().map(|s| of("section", s)).ok_or_else(|| {
            Error::Usage(
                "the config has no section: name one with --section, or use --mine or \
                 --needs-review"
                    .into(),
            )
        }),
    }
}

/// The `meta` record of `pr list`. `rows`: the PRs printed;
/// `head_unknown`: the rows `--head-prefix` could not test.
pub fn pr_list_meta(
    account: &str,
    of: &ListOf,
    view: &crate::cache::SectionView,
    rows: &[&crate::cache::PrSummary],
    head_unknown: usize,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    let sync = view.sync.as_ref();
    value(r::PrListRecord::Meta(r::PrListMeta {
        schema: SCHEMA,
        command: "pr list",
        account: account.to_owned(),
        read_at_ms: now_ms,
        list: of.list,
        section: clean(&of.title),
        synced_at_ms: sync.and_then(|s| s.last_synced_at_ms),
        complete: sync.and_then(|s| s.complete),
        error: sync
            .and_then(|s| s.last_error.as_ref())
            .map(|e| e.code.clone()),
        total: sync.and_then(|s| s.total),
        hidden: sync.and_then(|s| s.hidden.as_ref()).map(|h| h.count),
        rows: view.prs.len(),
        head_prefix: of.head_prefix.as_deref().map(clean),
        head_unknown,
        untrusted_fields: UNTRUSTED_PR_LIST,
        trust: Trust::strictest(
            rows.iter()
                .map(|p| Trust::host_text(vis.of_id(p.id.repo_db_id))),
        ),
    }))
}

/// One row of `pr list`: the PR as the list shows it. `synced_at_ms`:
/// the section's last good sync, to tell a row it did not list.
pub fn pr_list_row(
    pr: &crate::cache::PrSummary,
    synced_at_ms: Option<i64>,
    now_ms: i64,
    vis: &Visibility,
) -> Value {
    let row = pr.details.as_ref();
    value(r::PrListRecord::Pr(Box::new(r::PrListPr {
        id: pr.id.to_string(),
        repo: clean(&pr.pr_ref.full_name),
        number: pr.id.number,
        title: clean(&pr.title),
        author: pr.author_login.as_deref().map(clean),
        author_kind: pr.author_kind.as_str(),
        author_association: opt(pr.author_association.as_deref()),
        state: pr.state.as_str(),
        draft: pr.is_draft,
        base: row.and_then(|d| d.base_ref.as_deref()).map(clean),
        head_ref: row.and_then(|d| d.head_ref.as_deref()).map(clean),
        head: row.and_then(|d| d.head_sha.clone()),
        head_at_ms: row.and_then(|d| d.head_at_ms),
        ci: ci_code(row, now_ms),
        ci_unknown: ci_unknown(row, now_ms),
        ci_at_ms: ci_at(row),
        ci_runs: ci_runs(row, now_ms),
        review: review_code(row),
        approvals: row.and_then(|r| r.opinions).map(|o| o.approved),
        changes_requested: row.and_then(|r| r.opinions).map(|o| o.changes_requested),
        approvals_by_people: row.and_then(|r| r.opinions?.approved_by_people()),
        approvals_by_bots: row.and_then(|r| r.opinions?.bots).map(|b| b.approved),
        changes_requested_by_people: row.and_then(|r| r.opinions?.changes_requested_by_people()),
        changes_requested_by_bots: row
            .and_then(|r| r.opinions?.bots)
            .map(|b| b.changes_requested),
        mergeable: mergeable_record(crate::merge::mergeable(pr, None)),
        size: size_record(row),
        areas: areas_record(row),
        read_by_viewer: row.and_then(|d| d.read_by_viewer),
        updated_at_ms: pr.updated_at_ms,
        read_at_ms: pr.fetched_at_ms,
        not_seen_since_ms: match (pr.seen_ms, synced_at_ms) {
            (Some(seen), Some(synced)) if seen < synced => Some(seen),
            _ => None,
        },
        facts_read_at_ms: row.map(|d| d.fetched_at_ms),
        trust: Trust::host_text(vis.of_id(pr.id.repo_db_id)),
    })))
}

/// The `end` record of `pr list`: `more` when `--limit` cut the list.
pub fn pr_list_end(count: usize, more: bool) -> Value {
    value(r::PrListRecord::End(r::OneEnd {
        count,
        more,
        next: None,
    }))
}

// `gic ci` and `gic ci <PR>` (NEX-403)

/// Fields of `gic ci` that hold host text.
pub const UNTRUSTED_CI: &[&str] = &[
    "repo",
    "title",
    "author",
    "headline",
    "failed",
    "failed_checks",
    "passed_on_retry",
    "red",
    "checks",
    "name",
    "workflow",
    "url",
    "description",
    "pr_author",
];

/// The checks a board row lists at most (NEX-404); `checks_left_out`
/// counts the rest. One PR with hundreds of failing checks must not make
/// the board too large for an MCP result. The TUI shows 5.
pub const BOARD_CHECKS: usize = 10;

/// The checks a board row lists at most when the board's rows pass
/// [`BOARD_MAX_BYTES`] (NEX-416): the TUI's number.
pub const BOARD_CHECKS_CUT: usize = 5;

/// The JSON bytes the rows of `gic ci --json` hold at most (NEX-416):
/// past it, each PR lists [`BOARD_CHECKS_CUT`] checks, then the rows
/// that need me least go (NEX-419), counted in `meta.mine_left_out`,
/// `meta.branches_left_out` and `meta.queue_left_out`. The rest of an
/// MCP result's 64 KiB is room for `meta` (about 560 bytes) and `end`. Measured with
/// pytorch-like checks: 15 red PRs with 10 checks each were 62 KB, 20
/// were 82 KB. NEX-406 raised it from 48 KiB: `required`, `attempt` and
/// `description` add about 45 bytes to each check, and 20 PRs with 5
/// checks each grew from about 45.6 KB to 50,102 bytes. Raised again
/// from 52 KiB: `author_association` adds about 28 bytes to each row.
pub const BOARD_MAX_BYTES: usize = 54 * 1024;

/// The checks that have not finished (running, waiting or pending,
/// #876) `gic ci <PR> --needs-look` lists at most (NEX-416): 400 running
/// pytorch checks were 171,754 bytes, over an MCP result's 64 KiB.
/// `meta.left_out` counts the rest.
pub const NEEDS_LOOK_RUNNING: usize = 20;

/// The JSON bytes the check rows of `gic ci <PR> --needs-look` hold at
/// most (NEX-416), after [`NEEDS_LOOK_RUNNING`]: the list stops at the
/// first check past it, and `meta.left_out` counts the rest. 300
/// cancelled checks of a cancelled 400-job run were about 131 KB.
pub const NEEDS_LOOK_MAX_BYTES: usize = 48 * 1024;

/// The bytes `rows` take in `--json` output: each row and a comma.
fn rows_bytes<T: serde::Serialize>(rows: &[T]) -> usize {
    rows.iter()
        .map(|row| serde_json::to_vec(row).map_or(0, |v| v.len()) + 1)
        .sum()
}

/// Fields of `gic ci <PR>` that hold host text.
pub const UNTRUSTED_CI_CHECKS: &[&str] = &[
    "pr",
    "name",
    "workflow",
    "url",
    "description",
    "branch",
    "checks_end",
    "pr_author",
];

/// Whether a check must pass before the PR can merge (NEX-406). GitHub's
/// `isRequired` for the PR, where the read asked it (#634). Else its name
/// is one of the base branch's required checks that `pr status` names
/// (`required_checks`), and its app is the one the rule takes, as `merge`
/// matches them for the blockers (#631): another known app's check of
/// the name is not required; a check with no known app matches by name.
/// `None` for checks of an older head than the row's (`checks_stale`),
/// and for a check not asked where `pr status` says `"unknown"`: the
/// rules were not read for the row's head, or GitHub listed them in
/// part, so a name may be missing. With the value, where it came from
/// (#637): `"github"` (`isRequired`) or `"rules"`. The TUI's check rows
/// ask it too (#676): one rule for every place that says "required".
pub fn required_of<'a>(
    pr: &crate::cache::PrSummary,
    detail: &'a crate::cache::PrDetailView,
) -> impl Fn(&crate::cache::CheckRecord) -> Option<(bool, &'static str)> + 'a {
    let head = pr.details.as_ref().and_then(|r| r.head_sha.as_deref());
    // Checks of an older head say nothing for this one (`checks_stale`).
    let same_head = detail.head_sha.is_some() && detail.head_sha.as_deref() == head;
    let rules = head_facts(pr, Some(detail))
        .and_then(|f| f.rules.as_ref())
        .filter(|r| r.complete);
    move |c| match c.is_required.filter(|_| same_head) {
        Some(is) => Some((is, "github")),
        None => rules.map(|r| (r.requires(c), "rules")),
    }
}

/// One stored check as GitHub reported it, with gic's word for it.
fn check_facts(
    o: crate::checks::Outcome,
    c: &crate::cache::CheckRecord,
    required: Option<(bool, &'static str)>,
) -> r::CheckFacts {
    r::CheckFacts {
        name: clean(&c.name),
        workflow: c.workflow.as_deref().map(clean),
        event: c.event.as_deref().map(clean),
        kind: match c.kind {
            crate::cache::CheckKind::Run => "run",
            crate::cache::CheckKind::Status => "status",
        },
        state: o.code(),
        status: c.status.as_deref().map(clean),
        conclusion: c.conclusion.as_deref().map(clean),
        started_at_ms: c.started_at_ms,
        completed_at_ms: c.completed_at_ms,
        url: c.url.as_deref().map(clean),
        required: required.map(|(is, _)| is),
        required_from: required.map(|(_, from)| from),
        attempt: c.attempt,
        description: c.description.as_deref().map(clean),
    }
}

/// The stored checks are for another commit than the head: both known.
fn checks_stale(head: Option<&str>, checks_head: Option<&str>) -> bool {
    head.is_some() && checks_head.is_some() && head != checks_head
}

/// The board's rows not listed, by kind (NEX-419).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct BoardLeftOut {
    mine: usize,
    branches: usize,
    queue: usize,
}

/// Which board rows keep their place first when the rows pass the byte
/// budget (NEX-419), lowest first: what needs me now. My failing PRs (I
/// must act), red default branches (they block every merge, mine too,
/// and can be why my PRs fail), my running and waiting PRs (nothing to
/// do yet), my PRs in a merge queue (on their way), branches green after
/// a re-run (green now).
fn board_claim(row: &crate::records::CiRecord) -> u8 {
    use crate::records::CiRecord as C;
    match row {
        C::Pr(p) if matches!(p.ci, "failure" | "error") => 0,
        C::Branch(b) if b.state == "red" => 1,
        C::Pr(_) => 2,
        C::Queue(_) => 3,
        C::Branch(_) | C::Meta(_) | C::End(_) => 4,
    }
}

/// The board's rows that fit in `max_bytes` of JSON, in the board's
/// order (NEX-419). Rows claim the space in [`board_claim`]'s order,
/// each kind in the board's order; a row that does not fit is left out
/// and counted, and a smaller row after it can still fit. The rows kept
/// never pass `max_bytes`, also when one row alone is larger.
fn board_within(
    rows: Vec<crate::records::CiRecord>,
    max_bytes: usize,
) -> (Vec<crate::records::CiRecord>, BoardLeftOut) {
    use crate::records::CiRecord as C;
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&i| board_claim(&rows[i]));
    let mut keep = vec![false; rows.len()];
    let mut total = 0;
    for i in order {
        let bytes = rows_bytes(std::slice::from_ref(&rows[i]));
        if total + bytes <= max_bytes {
            keep[i] = true;
            total += bytes;
        }
    }
    let mut left_out = BoardLeftOut::default();
    let kept = rows
        .into_iter()
        .zip(keep)
        .filter_map(|(row, keep)| {
            if !keep {
                match row {
                    C::Pr(_) => left_out.mine += 1,
                    C::Branch(_) => left_out.branches += 1,
                    C::Queue(_) => left_out.queue += 1,
                    C::Meta(_) | C::End(_) => {}
                }
            }
            keep.then_some(row)
        })
        .collect();
    (kept, left_out)
}

/// `gic ci`: the CI board's parts as records, in the board's order: my
/// PRs (failing, running, waiting), red default branches, branches green
/// only after a re-run, my PRs in a merge queue. `max_bytes` (machine
/// output, NEX-416): the JSON bytes its rows hold at most; past it each
/// PR lists [`BOARD_CHECKS_CUT`] checks, then the rows that need me
/// least go ([`board_within`], NEX-419), counted in `meta.mine_left_out`,
/// `meta.branches_left_out` and `meta.queue_left_out`.
pub fn ci_board_records(
    account: &str,
    board: &crate::ci::CiBoard,
    now_ms: i64,
    vis: &Visibility,
    max_bytes: Option<usize>,
) -> Vec<Value> {
    use crate::records::CiRecord as C;
    let pr_row = |row: &crate::ci::BoardRow, at_most: usize| {
        let pr = &row.pr;
        let details = pr.details.as_ref();
        let head = details.and_then(|d| d.head_sha.clone());
        let detail = row.detail.as_ref();
        let look = detail.map(|d| {
            let (sorted, _) = crate::checks::worst_first(&d.checks, d.events_known);
            let look: Vec<_> = sorted.into_iter().filter(|(o, _)| o.needs_look()).collect();
            let left_out = look.len().saturating_sub(at_most);
            let required = required_of(pr, d);
            let shown = look
                .into_iter()
                .take(at_most)
                .map(|(o, c)| check_facts(o, c, required(c)))
                .collect::<Vec<_>>();
            (shown, left_out)
        });
        let checks_left_out = look.as_ref().map(|(_, n)| *n);
        let checks = look.map_or(OrUnknown::UNKNOWN, |(shown, _)| OrUnknown::Known(shown));
        let checks_head = detail.and_then(|d| d.head_sha.clone());
        C::Pr(Box::new(r::CiPr {
            id: pr.id.to_string(),
            repo: clean(&pr.pr_ref.full_name),
            number: pr.id.number,
            title: clean(&pr.title),
            author: pr.author_login.as_deref().map(clean),
            author_kind: pr.author_kind.as_str(),
            author_association: opt(pr.author_association.as_deref()),
            draft: pr.is_draft,
            checks_stale: checks_stale(head.as_deref(), checks_head.as_deref()),
            head,
            ci: row.ci.as_str(),
            ci_runs: (row.ci == gic_proto::CiState::Pending)
                .then(|| details.and_then(|d| d.runs))
                .flatten()
                .map(crate::checks::Runs::word),
            ci_at_ms: ci_at(details),
            waiting: details.and_then(|d| d.waiting),
            facts_read_at_ms: details.map(|d| d.fetched_at_ms),
            checks,
            checks_left_out,
            checks_head,
            checks_complete: detail.map(|d| d.checks.len() as u64 >= d.checks_total),
            checks_at_ms: detail.map(|d| d.checks_at_ms),
            updated_at_ms: pr.updated_at_ms,
            trust: Trust::host_text(vis.of_id(pr.id.repo_db_id)),
        }))
    };
    let prs: Vec<C> = board
        .mine
        .iter()
        .map(|row| pr_row(row, BOARD_CHECKS))
        .collect();
    let mut rest = Vec::new();
    let reds = board.red.iter().map(|b| ("red", b));
    let retried = board.retried.iter().map(|b| ("passed_on_retry", b));
    for (state, b) in reds.chain(retried) {
        let tip = &b.tip;
        let (red_since, red_since_ms) = match &b.red_since {
            crate::ci::RedSince::Commit { oid, at_ms } => (Some(oid.clone()), *at_ms),
            crate::ci::RedSince::NoGreenSince(_) | crate::ci::RedSince::Unknown => (None, None),
        };
        rest.push(C::Branch(Box::new(r::CiBranch {
            repo: clean(&tip.repo),
            state,
            tip: tip.oid.clone(),
            headline: clean(&tip.headline),
            landed_at_ms: tip.landed_at_ms,
            pr: pr(tip.pr),
            pr_author: tip
                .pr_facts
                .as_ref()
                .and_then(|f| opt(f.author_login.as_deref())),
            pr_author_association: tip
                .pr_facts
                .as_ref()
                .and_then(|f| opt(f.author_association.as_deref())),
            ci: ci(tip.ci_at(now_ms)),
            failed: tip.failed.iter().map(|n| clean(n)).collect(),
            failed_checks: failed_checks(&tip.failed_checks),
            passed_on_retry: tip.passed_on_retry.iter().map(|n| clean(n)).collect(),
            red: tip.red.iter().map(|w| red(w, now_ms)).collect(),
            newer: b.newer,
            red_since,
            red_since_ms,
            synced_at_ms: board.branch_synced_at_ms.get(&tip.repo).copied().flatten(),
            trust: Trust::host_text(vis.of_name(&tip.repo)),
        })));
    }
    for q in &board.queue {
        rest.push(C::Queue(r::CiQueue {
            id: q.pr.id.to_string(),
            repo: clean(&q.pr.pr_ref.full_name),
            number: q.pr.id.number,
            title: clean(&q.pr.title),
            author: opt(q.pr.author_login.as_deref()),
            author_association: opt(q.pr.author_association.as_deref()),
            position: q.entry.position,
            state: clean(&q.entry.state),
            eta_secs: q.entry.eta_secs,
            read_at_ms: q.read_at_ms,
            trust: Trust::host_text(vis.of_id(q.pr.id.repo_db_id)),
        }));
    }
    // NEX-416: an MCP result holds 64 KiB. Cut the checks first, as the
    // TUI does; never fail the whole board. NEX-419: then keep the rows
    // that need me most while they fit, and count the rest.
    let mut rows = prs;
    rows.extend(rest);
    let mut left_out = BoardLeftOut::default();
    if let Some(max) = max_bytes
        && rows_bytes(&rows) > max
    {
        let cut = board.mine.iter().map(|row| pr_row(row, BOARD_CHECKS_CUT));
        for (row, cut) in rows.iter_mut().zip(cut) {
            *row = cut;
        }
        (rows, left_out) = board_within(rows, max);
    }
    let trust = Trust::strictest(rows.iter().map(|row| match row {
        C::Pr(p) => p.trust,
        C::Branch(b) => b.trust,
        C::Queue(q) => q.trust,
        C::Meta(_) | C::End(_) => Trust::strictest([]),
    }));
    let sync = board.mine_sync.as_ref();
    let count = rows.len();
    let mut out = vec![C::Meta(r::CiMeta {
        schema: SCHEMA,
        command: "ci",
        account: account.to_owned(),
        read_at_ms: now_ms,
        mine_synced_at_ms: sync.and_then(|s| s.last_synced_at_ms),
        mine_complete: sync.and_then(|s| s.complete),
        mine_error: sync
            .and_then(|s| s.last_error.as_ref())
            .map(|e| e.code.clone()),
        mine_total: board.mine_total,
        mine_unknown: board.mine_unknown,
        branches: board.branches,
        branches_unknown: board.branches_unknown,
        landed_synced_at_ms: board.landed_synced_at_ms,
        failing_repos: board.failing_repos as u64,
        unsynced_repos: board.unsynced_repos as u64,
        mine_left_out: left_out.mine,
        branches_left_out: left_out.branches,
        queue_left_out: left_out.queue,
        untrusted_fields: UNTRUSTED_CI,
        trust,
    })];
    out.extend(rows);
    out.push(C::End(r::OneEnd {
        count,
        more: false,
        next: None,
    }));
    out.into_iter().map(value).collect()
}

/// A running check against its usual time (#669): the record of
/// `time_left::of_check`. Left out (`None`) for a check that does not run.
type TimeLeftFields = (Option<OrUnknown<r::TimeLeft>>, Option<Option<&'static str>>);

fn time_left_record(
    d: &crate::cache::PrDetailView,
    o: crate::checks::Outcome,
    c: &crate::cache::CheckRecord,
) -> TimeLeftFields {
    use crate::time_left::Left;
    match crate::time_left::of_check(d, o, c) {
        Left::NotRunning => (None, None),
        Left::Usual(u) => (Some(OrUnknown::Known(time_left_of(d, u))), Some(None)),
        other => (Some(OrUnknown::UNKNOWN), Some(other.unknown_code())),
    }
}

fn time_left_of(d: &crate::cache::PrDetailView, u: crate::time_left::Usual) -> r::TimeLeft {
    r::TimeLeft {
        started_at_ms: u.started_at_ms,
        ran_ms: u.ran_ms,
        p50_ms: u.p50_ms,
        p90_ms: u.p90_ms,
        half_left_ms: u.half_left_ms(),
        p90_left_ms: u.p90_left_ms(),
        longer_than_usual: u.longer(),
        runs: u.runs,
        from_ms: d.fetched_at_ms - crate::cache::CHECK_HISTORY_DAYS * 86_400_000,
        to_ms: d.fetched_at_ms,
        source: crate::time_left::SOURCE,
        rule: crate::time_left::RULE.name,
    }
}

/// When the PR's checks usually end (#669): the record of
/// `time_left::last`. Left out (`None`) when no check runs.
fn checks_end_record(
    pr: &crate::cache::PrSummary,
    d: &crate::cache::PrDetailView,
) -> (
    Option<OrUnknown<r::ChecksEnd>>,
    Option<Option<&'static str>>,
) {
    use crate::time_left::Last;
    let row = pr.details.as_ref();
    let (newest, _) = crate::checks::worst_first(&d.checks, d.events_known);
    let head = row.and_then(|r| r.head_sha.as_deref());
    match crate::time_left::last(d, &newest, head, row.and_then(|r| r.waiting)) {
        None => (None, None),
        Some(Last::Known(c, u)) => (
            Some(OrUnknown::Known(r::ChecksEnd {
                name: clean(&c.name),
                workflow: c.workflow.as_deref().map(clean),
                time_left: time_left_of(d, u),
            })),
            Some(None),
        ),
        Some(Last::Unknown(why)) => (Some(OrUnknown::UNKNOWN), Some(Some(why))),
    }
}

/// A check's `run_again` and `run_again_unknown` (#669), by the rule of
/// `run_again`: both left out for a check that does not fail.
type RunAgainFields = (Option<OrUnknown<r::RunAgain>>, Option<Option<&'static str>>);

fn run_again_of(
    o: crate::checks::Outcome,
    c: &crate::cache::CheckRecord,
    found: &[(String, crate::run_again::RunAgain)],
) -> RunAgainFields {
    use crate::run_again::{ForCheck, RunAgain};
    let unknown = |why| (Some(OrUnknown::UNKNOWN), Some(Some(why)));
    match crate::run_again::for_check(o, c, found) {
        ForCheck::NotFailing => (None, None),
        ForCheck::NotActions => unknown("not_actions"),
        ForCheck::NotRead | ForCheck::Answer(RunAgain::NotRead) => unknown("not_read"),
        ForCheck::Answer(RunAgain::TwoWorkflows) => unknown("two_workflows"),
        ForCheck::Answer(RunAgain::TooFew { .. }) => unknown("too_few"),
        ForCheck::Answer(RunAgain::Known { window, tally }) => (
            Some(OrUnknown::Known(r::RunAgain {
                branch: clean(&window.branch),
                passed: tally.passed,
                of: tally.run_again(),
                cancelled: tally.cancelled,
                other_end: tally.other_end,
                not_run_again: tally.not_run_again,
                running: tally.running,
                first_not_known: tally.first_not_known,
                from_ms: window.from_ms,
                to_ms: window.to_ms,
                source: "actions_run_attempts",
            })),
            Some(None),
        ),
    }
}

/// `gic ci <PR>`: the PR's stored checks, the newest run of each, worst
/// first, as the checks view shows them, from the detail `pr_for_status`
/// read. `needs_look` (NEX-404): only the checks the CI board lists;
/// `meta.counts` counts every check either way.
pub fn ci_checks_records(
    account: &str,
    pr: &crate::cache::PrSummary,
    detail: &crate::cache::PrDetailView,
    needs_look: bool,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::CiChecksRecord as C;
    let trust = Trust::host_text(vis.of_id(pr.id.repo_db_id));
    let row = pr.details.as_ref();
    let head = row.and_then(|d| d.head_sha.clone());
    let (mut sorted, replaced) = crate::checks::worst_first(&detail.checks, detail.events_known);
    let checks_end = checks_end_record(pr, detail);
    let counts = r::CheckCounts::of(&sorted);
    if needs_look {
        sorted.retain(|(o, _)| o.needs_look());
        // NEX-416: at most `NEEDS_LOOK_RUNNING` checks that have not
        // finished (running, waiting or pending, #876), in the list's
        // order.
        let mut running = 0;
        sorted.retain(|(o, _)| {
            if !o.not_finished() {
                return true;
            }
            running += 1;
            running <= NEEDS_LOOK_RUNNING
        });
    }
    let required = required_of(pr, detail);
    let mut checks: Vec<C> = sorted
        .into_iter()
        .map(|(o, c)| {
            let f = check_facts(o, c, required(c));
            let (time_left, time_left_unknown) = time_left_record(detail, o, c);
            let (run_again, run_again_unknown) = run_again_of(o, c, &detail.run_again);
            C::Check(Box::new(r::CiCheck {
                name: f.name,
                workflow: f.workflow,
                event: f.event,
                kind: f.kind,
                state: f.state,
                status: f.status,
                conclusion: f.conclusion,
                started_at_ms: f.started_at_ms,
                completed_at_ms: f.completed_at_ms,
                time_left,
                time_left_unknown,
                url: f.url,
                required: f.required,
                required_from: f.required_from,
                attempt: f.attempt,
                description: f.description,
                run_again,
                run_again_unknown,
                trust,
            }))
        })
        .collect();
    let mut left_out = 0;
    if needs_look {
        // NEX-416: then the list stops at `NEEDS_LOOK_MAX_BYTES`, so that
        // many cancelled or failing checks fit an MCP result too.
        let mut total = 0;
        let fit = checks
            .iter()
            .take_while(|c| {
                total += rows_bytes(std::slice::from_ref(*c));
                total <= NEEDS_LOOK_MAX_BYTES
            })
            .count();
        checks.truncate(fit);
        let look = counts.failing
            + counts.running
            + counts.waiting
            + counts.pending
            + counts.unknown
            + counts.cancelled;
        left_out = look - checks.len();
    }
    let count = checks.len();
    let mut out = vec![C::Meta(Box::new(r::CiChecksMeta {
        schema: SCHEMA,
        command: "ci checks",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        pr: clean(&pr.pr_ref.to_string()),
        pr_id: pr.id.to_string(),
        pr_author: opt(pr.author_login.as_deref()),
        pr_author_association: opt(pr.author_association.as_deref()),
        checks_stale: checks_stale(head.as_deref(), detail.head_sha.as_deref()),
        head,
        ci: ci_code(row, now_ms),
        ci_unknown: ci_unknown(row, now_ms),
        ci_at_ms: ci_at(row),
        checks_head: detail.head_sha.clone(),
        checks_at_ms: detail.checks_at_ms,
        synced_at_ms: detail.fetched_at_ms,
        checks_total: detail.checks_total,
        checks_complete: detail.checks.len() as u64 >= detail.checks_total,
        replaced,
        waiting: row.and_then(|r| r.waiting),
        needs_look,
        left_out,
        counts,
        checks_end: checks_end.0,
        checks_end_unknown: checks_end.1,
        untrusted_fields: UNTRUSTED_CI_CHECKS,
        trust,
    }))];
    out.extend(checks);
    out.push(C::End(r::OneEnd {
        count,
        more: false,
        next: None,
    }));
    out.into_iter().map(value).collect()
}

#[cfg(test)]
mod rerun_tests {
    use super::*;
    use crate::rerun::{RerunOutcome, RerunPlan, RunInfo};
    use gic_proto::{Host, PrId, PrRef};
    use serde_json::json;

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
            pr_id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            head: "a".repeat(40),
            confirm,
            plan_id: "p1.aaaaaaaaaaaa.0123456789abcdef".into(),
            sent_before: None,
            runs: outcomes
                .iter()
                .enumerate()
                .map(|(i, o)| (plan(i as u64 + 1), o.clone()))
                .collect(),
            stopped: None,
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
        // NEX-230: a rate limit or a refused token stopped the sends: its
        // own status, as in `sync`, not 1.
        let limited = Some(RerunOutcome::Failed("rate limited".into()));
        let not_sent = Some(RerunOutcome::NotSent("rate limited".into()));
        for (code, status) in [
            (crate::ErrorCode::RateLimited, 5),
            (crate::ErrorCode::Auth, 3),
        ] {
            let mut r = report(true, &[limited.clone(), not_sent.clone()]);
            r.stopped = Some(code);
            assert_eq!(r.exit_status(), status, "{code:?}");
        }
    }

    /// NEX-201: `end.sent` says whether a re-run request went out. A
    /// confirm with no failed run, or with every run held back after a
    /// rate limit, sent nothing.
    #[test]
    fn the_end_says_sent_only_when_a_request_went_out() {
        let end = |r: &RerunReport| {
            rerun_records("me@github.com", r, 5, &Visibility::default())
                .last()
                .unwrap()["sent"]
                .clone()
        };
        assert_eq!(end(&report(true, &[])), json!(false));
        assert_eq!(end(&report(false, &[None])), json!(false));
        let held = Some(RerunOutcome::NotSent("rate limited".into()));
        assert_eq!(
            end(&report(true, std::slice::from_ref(&held))),
            json!(false)
        );
        let failed = Some(RerunOutcome::Failed("refused".into()));
        assert_eq!(end(&report(true, &[failed, held])), json!(true));
        let started = Some(RerunOutcome::Started { attempt: 2 });
        assert_eq!(end(&report(true, &[started])), json!(true));
    }

    /// NEX-82: the meta names the PR, so a private repo's dry run with no
    /// failed run is still labelled private.
    #[test]
    fn the_meta_label_counts_the_pr_itself() {
        let vis = Visibility {
            by_name: [("o/r".to_owned(), true)].into(),
            ..Visibility::default()
        };
        let records = rerun_records("me@github.com", &report(false, &[]), 5, &vis);
        assert_eq!(
            records[0]["trust"],
            json!({ "integrity": "untrusted", "confidentiality": "private" })
        );
    }

    /// Records carry the run, its jobs and the outcome; host text is
    /// cleaned and named in `untrusted_fields`.
    #[test]
    fn records_name_each_run_and_clean_host_text() {
        let r = report(true, &[Some(RerunOutcome::Started { attempt: 2 })]);
        let records = rerun_records("me@github.com", &r, 5, &Visibility::default());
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

/// Every record shape the goldens of the CLI do not print, from the
/// builders (NEX-82): the move to typed records must not change a byte.
#[cfg(test)]
mod golden {
    /// An open issue for `next`'s issue record (NEX-426).
    fn golden_issue() -> crate::cache::StoredIssue {
        use crate::issues::{IssueRecord, Ship};
        crate::cache::StoredIssue {
            id: gic_proto::IssueId {
                host: gic_proto::Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            record: IssueRecord {
                repo: crate::cache::RepoRecord {
                    db_id: 1,
                    node_id: "R_1".into(),
                    full_name: "o/r".into(),
                    is_private: false,
                },
                number: 7,
                node_id: "I_7".into(),
                title: "Sessions drop".into(),
                body: None,
                state: gic_proto::IssueState::Open,
                state_reason: None,
                state_reason_known: true,
                issue_type: Some(None),
                status: None,
                fields: None,
                author_login: Some("reporter".into()),
                author_kind: gic_proto::AuthorKind::User,
                author_association: "NONE".into(),
                labels: vec![],
                labels_total: 0,
                assignees: vec![],
                assignees_total: 0,
                comments_total: Some(2),
                thumbs_up: Some(0),
                sub_issues: None,
                dependencies: None,
                parent: Some(None),
                duplicate_of: Some(None),
                created_at_ms: 1,
                updated_at_ms: 6,
                host_updated_at: "2026-11-18T00:00:00Z".into(),
                closed_at_ms: None,
                fixes: None,
                closer: None,
            },
            fetched_at_ms: 9,
            fixes_at_ms: None,
            moved_to: None,
            ship: Ship::NoFix,
            ship_at: None,
            state_read: None,
        }
    }

    /// #621: a `:next` row that names another repo takes that repo's
    /// label, and the meta counts it: a YOUR ISSUES row by its fix PRs'
    /// repos, a PR row by its duplicates' repos. A repo gic does not
    /// store is `unknown`; a stored private one is `private`.
    #[test]
    fn next_rows_take_the_label_of_each_repo_they_name() {
        use crate::next::issues::{FixNeed, FixReason};
        use crate::next::{IssueRow, NextQueue, NextRow};
        use r::Confidentiality::{Private, Public, Unknown};
        let vis = Visibility {
            by_id: [(1, false), (2, true)].into(),
            by_name: [("o/r".to_owned(), false), ("o/secret".to_owned(), true)].into(),
        };
        let snoozes = crate::next::snooze::Snoozes::default();
        let label = |c| serde_json::to_value(Trust::host_text(c)).unwrap();
        for (repo, c) in [("o/r", Public), ("o/secret", Private), ("x/gone", Unknown)] {
            let row = IssueRow {
                issue: golden_issue(),
                fixes: vec![FixReason {
                    need: FixNeed::CiFailed,
                    repo_db_id: 9,
                    repo: repo.into(),
                    number: 8,
                    since_ms: None,
                }],
                asked: None,
                standing: None,
                covered: false,
            };
            assert_eq!(
                next_issue(&row, &vis, &snoozes)["trust"],
                label(c),
                "{repo}"
            );
            let q = NextQueue {
                issues: vec![row],
                ..NextQueue::default()
            };
            assert_eq!(
                next_meta("me", &q, 10, &vis, &snoozes, None)["trust"],
                label(c),
                "{repo}"
            );
        }
        for (repo, c) in [("o/r", Public), ("o/secret", Private), ("x/gone", Unknown)] {
            use crate::links::{Issue, LinkingPr, Links};
            let mut pr = summary(7, true);
            let linking = |number| LinkingPr {
                node_id: format!("PR_{number}"),
                repo: "o/r".into(),
                number,
                title: "Also a fix".into(),
                author: None,
                author_kind: gic_proto::AuthorKind::User,
                draft: false,
                created_at_ms: 3,
                review: None,
                ci: None,
                row: None,
                head_oid: None,
            };
            // Two open PRs close one issue of `repo`: a group.
            pr.details.as_mut().expect("details").links = Some((
                Links {
                    issues: vec![Issue {
                        repo: repo.into(),
                        number: 4,
                        prs: vec![linking(7), linking(8)],
                        more: false,
                    }],
                    more_issues: false,
                },
                6,
            ));
            let row = NextRow {
                pr,
                reasons: vec![Reason::ReviewRequested],
                facts_at_ms: None,
                not_seen_since_ms: None,
                gates: vec![],
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            };
            assert_eq!(
                next_row(&row, 10, &vis, &snoozes)["trust"],
                label(c),
                "{repo}"
            );
            let q = NextQueue {
                rows: vec![row],
                ..NextQueue::default()
            };
            assert_eq!(
                next_meta("me", &q, 10, &vis, &snoozes, None)["trust"],
                label(c),
                "{repo}"
            );
        }
    }

    use super::*;
    use crate::cache::{PrDetailsView, PrSummary, PrView, SyncError, SyncStatus};
    use crate::merge::{Blocker, QueueEntry};
    use crate::next::{NextQueue, NextRow, Reason, Source, Unknown};
    use crate::rerun::{RerunOutcome, RerunPlan, RunInfo};
    use crate::search::{CommitHit, Found, Part, Snippet};
    use gic_proto::{Host, PrId, PrRef, PrState};

    /// #672: a PR with 100 reviewers lists `CHECKED_REVIEWERS_LISTED` of
    /// them in `checked_on_head`, counts all, and keeps the status in
    /// `agent-context` at its smallest budget.
    #[test]
    fn many_reviewers_keep_the_status_in_agent_context() {
        let vis = Visibility::default();
        let mut detail = checks_detail(0, |_| ("COMPLETED", Some("SUCCESS")));
        detail.reviews = (0..100)
            .map(|i| crate::cache::ReviewRecord {
                author_login: Some(format!("reviewer-with-a-long-name-{i}")),
                author_kind: gic_proto::AuthorKind::User,
                author_association: None,
                state: "APPROVED".into(),
                submitted_at_ms: Some(5),
                body: None,
                commit: Some(Some("b".repeat(40))),
            })
            .collect();
        let view = PrView {
            standing: None,
            drift: None,
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: Some(detail),
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let rec = pr_status(&view, 10, &vis);
        let r = &rec["checked_on_head"]["reviews"];
        assert_eq!(
            r["reviewers"].as_array().unwrap().len(),
            CHECKED_REVIEWERS_LISTED
        );
        assert_eq!(r["reviewers_total"], 100);
        let doc = crate::context::build(
            &crate::context::Inputs {
                account: "me@github.com",
                pr: &view,
                xray: &crate::xray::Stored::default(),
                failures: None,
                now_ms: 10,
                vis: &vis,
            },
            &crate::context::Options {
                format: crate::context::Format::Json,
                max_bytes: crate::context::MIN_MAX_BYTES,
                trusted_only: false,
                include_hidden: false,
                nonce: "n0".into(),
            },
        )
        .unwrap();
        let crate::context::Document::Records(records) = doc else {
            panic!("records")
        };
        let left_out = &records.last().unwrap()["left_out"];
        assert!(
            !left_out.as_array().unwrap().iter().any(|s| s == "status"),
            "{left_out}"
        );
    }

    /// Review of #850: 40 CODEOWNERS teams and 30 required checks that
    /// never reported list `CHECKED_OWNERS_LISTED` and
    /// `CHECKED_NAMES_LISTED`, count all, and keep the status in
    /// `agent-context` at its smallest budget.
    #[test]
    fn many_owners_and_checks_keep_the_status_in_agent_context() {
        use crate::checked::{Checked, Checks, Fact, Owner, Owners};
        let vis = Visibility::default();
        let detail = checks_detail(0, |_| ("COMPLETED", Some("SUCCESS")));
        let mut view = PrView {
            standing: None,
            drift: None,
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: Some(detail),
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let long = |what: &str, i: usize| format!("@acme-platform-organisation/{what}-team-{i:02}");
        let mut checked = crate::checked::of(&view, None, None);
        checked.checks = Fact::Known(Checks {
            required: (0..30).map(|i| long("check", i)).collect(),
            missing: (0..30).map(|i| long("check", i)).collect(),
            passed_after_failing: vec![],
            run_ran_again: (0..30).map(|i| (long("job", i), 2)).collect(),
            attempt_not_known: 0,
        });
        checked.owners = Fact::Known(Owners {
            file: true,
            owners: (0..40)
                .map(|i| Owner {
                    name: long("owners", i),
                    files: 3,
                    approved_head: None,
                })
                .collect(),
            without_owner: 0,
            error_lines: 0,
            read_at_ms: 4,
        });
        view.checked = Some(Checked { ..checked });
        let rec = pr_status(&view, 10, &vis);
        let c = &rec["checked_on_head"];
        assert_eq!(
            c["owners"]["owners"].as_array().unwrap().len(),
            CHECKED_OWNERS_LISTED
        );
        assert_eq!(c["owners"]["owners_total"], 40);
        let k = &c["required_checks"];
        assert_eq!(
            k["never_reported"].as_array().unwrap().len(),
            CHECKED_NAMES_LISTED
        );
        assert_eq!(
            (&k["never_reported_total"], &k["run_ran_again_total"]),
            (&30.into(), &30.into())
        );
        let doc = crate::context::build(
            &crate::context::Inputs {
                account: "me@github.com",
                pr: &view,
                xray: &crate::xray::Stored::default(),
                failures: None,
                now_ms: 10,
                vis: &vis,
            },
            &crate::context::Options {
                format: crate::context::Format::Json,
                max_bytes: crate::context::MIN_MAX_BYTES,
                trusted_only: false,
                include_hidden: false,
                nonce: "n0".into(),
            },
        )
        .unwrap();
        let crate::context::Document::Records(records) = doc else {
            panic!("records")
        };
        let left_out = &records.last().unwrap()["left_out"];
        assert!(
            !left_out.as_array().unwrap().iter().any(|s| s == "status"),
            "{left_out}"
        );
    }

    /// NEX-410: a busy base lists at most `DRIFT_LISTED` PRs in each
    /// list, with the totals; the status section of `agent-context`
    /// stays in at its smallest budget.
    #[test]
    fn a_large_drift_keeps_the_status_in_agent_context() {
        use crate::drift::{Drift, DriftPr, Moved, Prs, Touch};
        let pr = |n: u64, touch: Touch| DriftPr {
            number: n,
            title: "t".into(),
            author: None,
            author_kind: gic_proto::AuthorKind::User,
            merged_at_ms: 5,
            merge_oid: None,
            touch,
        };
        let mut checked: Vec<DriftPr> = (0..2_000)
            .map(|n| pr(100_000 + n, Touch::Yes(vec!["src/a.rs".into()])))
            .collect();
        checked.extend((0..500).map(|n| pr(200_000 + n, Touch::Maybe)));
        let view = PrView {
            standing: None,
            drift: Some(Drift::Read(Box::new(Moved {
                base: "main".into(),
                tip_oid: "d".repeat(40),
                merge_base_oid: "a".repeat(40),
                merge_base_at_ms: Some(3),
                read_at_ms: 9,
                commits: 2_500,
                first_parent: true,
                host_commits: 2_500,
                without_pr: Some(0),
                prs: Prs {
                    total: Some(2_500),
                    not_known: None,
                    checked,
                    complete: true,
                    own_files: true,
                },
                failed: None,
                prs_failed: None,
                base_is_default: true,
            }))),
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let vis = Visibility::default();
        let rec = pr_status(&view, 10, &vis);
        let d = &rec["drift"];
        assert_eq!(d["touching"].as_array().unwrap().len(), DRIFT_LISTED);
        assert_eq!(d["may_touch"].as_array().unwrap().len(), DRIFT_LISTED);
        // `prs_touching` counts every touching PR; one field, not two
        // (review of #582).
        assert_eq!(d["prs_touching"], 2_000);
        assert_eq!(d["may_touch_total"], 500);
        assert!(d.get("touching_total").is_none(), "{d}");
        // Without the PR's own files no count is known: null, never 0.
        let mut blind = view.clone();
        if let Some(Drift::Read(m)) = blind.drift.as_mut() {
            m.prs.own_files = false;
            for p in &mut m.prs.checked {
                p.touch = Touch::NotKnown;
            }
        }
        let rec = pr_status(&blind, 10, &vis);
        let d = &rec["drift"];
        assert_eq!(
            (&d["prs_touching"], &d["may_touch_total"]),
            (&serde_json::Value::Null, &serde_json::Value::Null),
            "{d}"
        );
        let doc = crate::context::build(
            &crate::context::Inputs {
                account: "me@github.com",
                pr: &view,
                xray: &crate::xray::Stored::default(),
                failures: None,
                now_ms: 10,
                vis: &vis,
            },
            &crate::context::Options {
                format: crate::context::Format::Json,
                max_bytes: crate::context::MIN_MAX_BYTES,
                trusted_only: false,
                include_hidden: false,
                nonce: "n0".into(),
            },
        )
        .unwrap();
        let crate::context::Document::Records(records) = doc else {
            panic!("records")
        };
        let end = records.last().unwrap();
        let left_out: Vec<&str> = end["left_out"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s.as_str())
            .collect();
        assert!(!left_out.contains(&"status"), "{left_out:?}");
        let status = records
            .iter()
            .find(|r| r["type"] == "status")
            .expect("the status record is in");
        let listed = status
            .pointer("/drift/touching")
            .or_else(|| status.pointer("/status/drift/touching"))
            .and_then(|v| v.as_array())
            .map(Vec::len);
        assert_eq!(listed, Some(DRIFT_LISTED), "{status}");
    }

    fn summary(number: u64, details: bool) -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number,
            },
            title: "Fix\u{1b}[31m it".into(),
            author_login: Some("lena".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: true,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 1,
            updated_at_ms: 2,
            fetched_at_ms: 3,
            details: details.then(|| PrDetailsView {
                runs: None,
                stack: None,
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: None,
                head_sha: Some("a".repeat(40)),
                fetched_at_ms: 3,
                ci_known: false,
                ci_at_ms: 3,
                waiting: None,
                waiting_not_known: None,
                asked_at_ms: None,
                since: None,
                links: None,
                head_at_ms: None,
                retention: crate::ci::Retention::default(),
                review_known: false,
                opinions: None,
                // NEX-160: the shape of a known size and conflict.
                size: Some(crate::cache::Size {
                    additions: 120,
                    deletions: 30,
                    changed_files: 8,
                }),
                mergeable: Some((gic_proto::Mergeable::Conflicting, 3)),
                // NEX-173: the shape of known areas, from a cut list.
                areas: Some(crate::files::Areas {
                    areas: vec![
                        (crate::files::Area::Dir("src/api".into()), 3),
                        (crate::files::Area::Tests, 2),
                        (crate::files::Area::Dir(String::new()), 1),
                    ],
                    listed: 6,
                    total: 9,
                    fetched_at_ms: 4,
                }),
                auto_merge: None,
            }),
            seen_ms: None,
        }
    }

    pub(super) fn landed_row(
        pr: PrLink,
        release: Release,
        reverts: crate::landed::RevertLink,
    ) -> LandedRow {
        LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "o/r".into(),
            oid: "c".repeat(40),
            headline: "Land it".into(),
            author_login: Some("lena".into()),
            landed_at_ms: 5,
            kind: "push".into(),
            actor_login: None,
            position: 1,
            pr,
            ci: Ci::Pass,
            failed: vec![],
            release,
            red: vec![],
            reverts,
            reverts_also: Vec::new(),
            reverted_by: crate::landed::RevertLink::None,
            revert: crate::landed::RevertState::None,
            retention: crate::ci::Retention::default(),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        }
    }

    fn failed(code: crate::ErrorCode) -> Failed {
        Failed {
            code,
            message: "stopped\u{202e} here".into(),
        }
    }

    /// NEX-345: after a new base, `--all` lists the PR's files, then
    /// those that only moved (`=`, with their two own sizes), then the
    /// base's (no counts). An uncounted file of the PR says why in
    /// words the TUI uses; without `--all` only `meta` counts the others.
    #[test]
    fn xray_compare_lists_each_group_with_its_counts() {
        use crate::diff::FileStatus;
        use crate::xray::compare::{Compare, CompareFile, How, Lines, Own, Size};
        use crate::xray::pair::Picked;
        let size = |additions, deletions| Size {
            additions,
            deletions,
        };
        let file = |path: &str, status, from_base, lines| CompareFile {
            path: path.into(),
            previous_path: None,
            status,
            dir: false,
            a_blob: None,
            b_blob: None,
            lines,
            from_base,
        };
        let own = |now, was| Lines::Own(Own { now, was });
        let c = Compare {
            a: "a".repeat(40),
            b: "b".repeat(40),
            base_oid: "c".repeat(40),
            a_base: Some("d".repeat(40)),
            b_base: Some("e".repeat(40)),
            how: How::NewBase,
            files: vec![
                file(
                    "base.rs",
                    FileStatus::Modified,
                    Some(true),
                    Lines::NotCounted,
                ),
                file(
                    "moved.rs",
                    FileStatus::Unchanged,
                    Some(false),
                    own(size(3, 0), size(5, 1)),
                ),
                file(
                    "pr.rs",
                    FileStatus::Modified,
                    Some(false),
                    own(size(2, 1), size(1, 1)),
                ),
                file("sub", FileStatus::Modified, None, Lines::NotCounted),
            ],
            complete: true,
            own_complete: Some(true),
            fetched_at_ms: 5,
        };
        let pick = ComparePick {
            pr: PrView {
                drift: None,
                standing: None,
                summary: summary(8, false),
                body: String::new(),
                code: Default::default(),
                doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
                node_id: "PR_8".into(),
                detail: None,
                since_review: None,
                landing: None,
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            },
            stored: Default::default(),
            a: Picked {
                head: c.a.clone(),
                place: None,
                number: None,
            },
            b: Picked {
                head: c.b.clone(),
                place: None,
                number: None,
            },
        };
        let vis = Visibility::default();
        let rows = |all| {
            xray_compare_records("me@github.com", &pick, &c, all, (None, None), 10, &vis).unwrap()
        };
        let all = rows(true);
        let got: Vec<(&str, &str, &str, Value, Value)> = all[1..all.len() - 1]
            .iter()
            .map(|r| {
                (
                    r["group"].as_str().unwrap(),
                    r["path"].as_str().unwrap(),
                    r["change"].as_str().unwrap(),
                    r["own_now"].clone(),
                    r["not_counted"].clone(),
                )
            })
            .collect();
        let n = |a, d| serde_json::json!({ "additions": a, "deletions": d });
        assert_eq!(
            got,
            [
                ("pr", "pr.rs", "M", n(2, 1), Value::Null),
                ("pr", "sub", "M", Value::Null, "base_not_checked".into()),
                ("moved", "moved.rs", "=", n(3, 0), Value::Null),
                ("base", "base.rs", "M", Value::Null, "base".into()),
            ]
        );
        assert_eq!(all[2]["changed_by_pr"], "unknown");
        assert_eq!(all[3]["own_was"], n(5, 1));
        assert_eq!(all[3]["changed_by_pr"], false);
        let meta = &all[0];
        assert_eq!(
            (&meta["pr_files"], &meta["moved_files"], &meta["base_files"]),
            (&2.into(), &1.into(), &1.into())
        );
        assert_eq!(meta["rebase_only"], false);
        let some = rows(false);
        assert_eq!(some.len(), 4, "meta, the PR's two files, end");
        assert_eq!(some[0]["files_listed"], 2);
    }

    /// NEX-316: one check of the private o/r with three streaks in the
    /// window 1..10: red before it and fixed by a commit, ended by a
    /// re-run, and still red. A check name is host text.
    fn golden_health() -> crate::landed::health::Health {
        use crate::landed::health::{Check, Health, How, Now, Point, Streak};
        let at = |c: char, ms: i64| Point {
            oid: c.to_string().repeat(40),
            pr: PrLink::Pr(ms as u64 + 1),
            landed_at_ms: ms,
        };
        let streak = |from: Point, known: bool, to: Option<(Point, How)>| Streak {
            last_red_ms: from.landed_at_ms,
            from,
            start_known: known,
            to,
            cut: false,
            red: 1,
            skipped: Vec::new(),
            not_current: None,
        };
        Health {
            checks: vec![Check {
                repo: "o/r".into(),
                name: "CI \u{1b}[31m".into(),
                actions: true,
                now: Now::Red,
                since: Some(at('e', 8)),
                streaks: vec![
                    streak(at('e', 8), true, None),
                    streak(at('c', 4), true, Some((at('d', 6), How::Retry))),
                    streak(at('a', 0), false, Some((at('b', 3), How::Commit))),
                ],
                retries: Some(1),
                complete: true,
            }],
        }
    }

    /// #676: `pr status` and `pr show` give the account's unsent review:
    /// `"unknown"` with no detail or one that did not ask, `null` for
    /// none, else its count and GitHub's times.
    #[test]
    fn the_records_give_the_unsent_review_or_say_it_is_not_known() {
        use crate::cache::PendingReviewRecord;
        let vis = Visibility::default();
        let mut view = PrView {
            standing: None,
            drift: None,
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let both = |view: &PrView| {
            let show = pr_show_records("me@github.com", view, (10_000, false), 10, &vis);
            (
                pr_status(view, 10, &vis)["pending_review"].clone(),
                show[0]["pending_review"].clone(),
            )
        };
        let unknown = serde_json::json!("unknown");
        assert_eq!(both(&view), (unknown.clone(), unknown.clone()), "no detail");
        view.detail = Some(big_detail(0));
        assert_eq!(both(&view), (unknown.clone(), unknown), "not asked");
        view.detail.as_mut().unwrap().pending_review = Some(None);
        let none = serde_json::Value::Null;
        assert_eq!(both(&view), (none.clone(), none), "none");
        view.detail.as_mut().unwrap().pending_review = Some(Some(PendingReviewRecord {
            id: "PRR_1".into(),
            comments: 3,
            created_at_ms: 4,
            updated_at_ms: 6,
        }));
        let one = serde_json::json!({"comments": 3, "started_at_ms": 4, "updated_at_ms": 6});
        assert_eq!(both(&view), (one.clone(), one));

        // #976: a label list that GitHub did not give whole says so beside
        // the labels it holds.
        view.summary.labels = vec![crate::cache::Label {
            name: "bug".into(),
            color: "d73a4a".into(),
        }];
        for whole in [true, false] {
            view.summary.labels_whole = whole;
            let show = pr_show_records("me@github.com", &view, (10_000, false), 10, &vis);
            assert_eq!(show[1]["type"], "pr");
            assert_eq!(
                (&show[1]["labels"], &show[1]["labels_whole"]),
                (&serde_json::json!(["bug"]), &whole.into())
            );
        }
    }

    /// #758: `pr status` says whether auto-merge is on, by the detail of
    /// the row's head: `"unknown"` with no such detail or one that did
    /// not ask (never "off"), `null` for off, else since when.
    #[test]
    fn pr_status_says_whether_auto_merge_is_on() {
        use crate::merge::{AutoMerge, MergeFacts};
        let vis = Visibility::default();
        let mut view = PrView {
            standing: None,
            drift: None,
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let head = view.summary.details.as_ref().unwrap().head_sha.clone();
        let auto = |view: &PrView| pr_status(view, 10, &vis)["auto_merge"].clone();
        let set = |view: &mut PrView, a: AutoMerge| {
            let d = view.detail.as_mut().unwrap();
            d.merge = Some(MergeFacts {
                auto_merge: a,
                ..MergeFacts::default()
            });
        };
        let unknown = serde_json::json!("unknown");
        assert_eq!(auto(&view), unknown, "no detail");
        view.detail = Some(big_detail(0));
        view.detail.as_mut().unwrap().head_sha = head.clone();
        set(&mut view, AutoMerge::NotKnown);
        assert_eq!(auto(&view), unknown, "not asked");
        set(&mut view, AutoMerge::Off);
        assert_eq!(auto(&view), serde_json::Value::Null, "off");
        let on = AutoMerge::On {
            enabled_at_ms: Some(4),
        };
        set(&mut view, on);
        assert_eq!(auto(&view), serde_json::json!({"enabled_at_ms": 4}));
        view.detail.as_mut().unwrap().head_sha = Some("f".repeat(40));
        assert_eq!(auto(&view), unknown, "a detail of another head");
    }

    /// #928: `pr status` says when `auto_merge` was read, from the newest
    /// list or detail read of the head. An on past the detail's limit is
    /// `unknown`, `old_read`, as the standing judges it; an old off counts.
    #[test]
    fn pr_status_says_when_auto_merge_was_read() {
        use crate::merge::AutoMerge;
        let vis = Visibility::default();
        let mut view = PrView {
            standing: None,
            drift: None,
            summary: summary(8, true),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        let read = |view: &PrView, now_ms: i64| {
            let v = pr_status(view, now_ms, &vis);
            (
                v["auto_merge"].clone(),
                v["auto_merge_at_ms"].clone(),
                v["auto_merge_unknown"].clone(),
            )
        };
        let null = serde_json::Value::Null;
        let unknown = serde_json::json!("unknown");
        assert_eq!(
            read(&view, 10),
            (unknown.clone(), null.clone(), serde_json::json!("not_read"))
        );
        let on = AutoMerge::On {
            enabled_at_ms: Some(4),
        };
        view.summary.details.as_mut().unwrap().auto_merge = Some((on, 5));
        assert_eq!(
            read(&view, 10),
            (
                serde_json::json!({"enabled_at_ms": 4}),
                serde_json::json!(5),
                null.clone()
            )
        );
        let late = 5 + crate::standing::DETAIL_OLD_MS + 1;
        assert_eq!(
            read(&view, late),
            (unknown, serde_json::json!(5), serde_json::json!("old_read"))
        );
        view.summary.details.as_mut().unwrap().auto_merge = Some((AutoMerge::Off, 5));
        assert_eq!(
            read(&view, late),
            (null.clone(), serde_json::json!(5), null),
            "an old off counts"
        );
    }

    /// NEX-404: a PR with 400 checks, named as pytorch names its jobs
    /// (#194970: 159 check records were 65,624 bytes). The JSON a tool
    /// returns must stay under an MCP result's 64 KiB.
    fn big_detail(failing: usize) -> crate::cache::PrDetailView {
        checks_detail(400, |i| {
            (
                "COMPLETED",
                Some(if i < failing { "FAILURE" } else { "SUCCESS" }),
            )
        })
    }

    /// `n` pytorch-like checks; `state` gives each one's status and
    /// conclusion.
    fn checks_detail(
        n: usize,
        state: impl Fn(usize) -> (&'static str, Option<&'static str>),
    ) -> crate::cache::PrDetailView {
        use crate::cache::{CheckKind, CheckRecord, PrDetailView};
        let check = |i: usize| CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{}", 54_987_654_000u64 + i as u64),
            kind: CheckKind::Run,
            name: format!(
                "linux-jammy-cuda12.8-py3.10-gcc11 / test (default, {i}, 400, \
                 lf.linux.4xlarge.nvidia.gpu)"
            ),
            workflow: Some("pull".into()),
            event: Some("pull_request".into()),
            status: Some(state(i).0.into()),
            conclusion: state(i).1.map(Into::into),
            started_at_ms: Some(1_794_585_629_000),
            completed_at_ms: state(i).1.map(|_| 1_794_585_688_000),
            url: Some(format!(
                "https://github.com/pytorch/pytorch/actions/runs/19234567890/job/{}",
                54_987_654_000u64 + i as u64
            )),
            attempt: Some(1),
            description: None,
        };
        PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: Some(Some(gic_proto::CiState::Failure)),
            fetched_at_ms: 9,
            // Read at the PR's last update (`summary`): its reviews are
            // current (#856).
            pr_updated_at_ms: Some(2),
            checks_at_ms: 9,
            head_sha: Some("a".repeat(40)),
            checks: (0..n).map(check).collect(),
            checks_total: n as u64,
            check_medians: Vec::new(),
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![],
            opinions: None,
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            stack_layers: None,
            conversation: None,
            life: None,
        }
    }

    /// The `--json` object of some records, as `gic mcp` returns it.
    fn json_bytes(records: &[Value]) -> usize {
        serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string()
        .len()
    }

    /// The MCP result cap (`gic_mcp::RESULT_MAX_BYTES`).
    const RESULT_MAX: usize = 64 * 1024;

    /// NEX-404 (founder, 2026-11-15): `ci <PR> --needs-look` keeps the
    /// checks that need a look, and `meta.counts` counts every check, so
    /// 400 checks fit an MCP result; all of them do not.
    #[test]
    fn needs_look_keeps_a_big_pr_under_the_result_cap() {
        let vis = Visibility::default();
        let pr = summary(7, true);
        let detail = big_detail(6);
        let all = ci_checks_records("me@github.com", &pr, &detail, false, 10, &vis);
        assert!(json_bytes(&all) > RESULT_MAX, "{}", json_bytes(&all));
        let look = ci_checks_records("me@github.com", &pr, &detail, true, 10, &vis);
        assert!(json_bytes(&look) < RESULT_MAX, "{}", json_bytes(&look));
        assert_eq!(look.len(), 6 + 2);
        assert_eq!(look[0]["needs_look"], true);
        assert_eq!(look[0]["counts"]["failing"], 6);
        assert_eq!(look[0]["counts"]["passing"], 394);
        assert_eq!(look.last().unwrap()["count"], 6);
        assert_eq!(all[0]["counts"], look[0]["counts"], "the same counts");
    }

    /// NEX-416: while a large PR's CI runs, `--needs-look` lists every
    /// failing check but at most `NEEDS_LOOK_RUNNING` running ones, and
    /// counts the rest: 400 running checks were 171,754 bytes, over an
    /// MCP result's cap; 150 queued ones 64,006, just under it.
    #[test]
    fn needs_look_lists_some_running_checks_of_a_big_pr() {
        let vis = Visibility::default();
        let pr = summary(7, true);
        let running = checks_detail(403, |i| match i {
            0..3 => ("COMPLETED", Some("FAILURE")),
            _ => ("IN_PROGRESS", None),
        });
        let queued = checks_detail(150, |_| ("QUEUED", None));
        // #876: queued checks wait; the cap holds for them too.
        for (detail, failing, state, running) in
            [(running, 3, "running", 400), (queued, 0, "waiting", 150)]
        {
            let look = ci_checks_records("me@github.com", &pr, &detail, true, 10, &vis);
            assert!(json_bytes(&look) < RESULT_MAX, "{}", json_bytes(&look));
            let states: Vec<&str> = look[1..look.len() - 1]
                .iter()
                .map(|c| c["state"].as_str().unwrap())
                .collect();
            let listed = |s: &str| states.iter().filter(|x| **x == s).count();
            assert_eq!(listed("failing"), failing);
            assert_eq!(listed(state), NEEDS_LOOK_RUNNING);
            assert_eq!(look[0]["counts"][state], running);
            assert_eq!(look[0]["left_out"], running - NEEDS_LOOK_RUNNING);
            assert_eq!(look.last().unwrap()["count"], failing + NEEDS_LOOK_RUNNING);
            // Without `--needs-look` every check is listed.
            let all = ci_checks_records("me@github.com", &pr, &detail, false, 10, &vis);
            assert_eq!(all[0]["left_out"], 0);
            assert_eq!(all.len(), failing + running + 2);
        }
    }

    /// #669: `pr status` gives a change that is not released its repo's
    /// release rhythm, with its count, window and source, or `unknown` and
    /// why. At another stage it is left out.
    #[test]
    fn not_released_says_how_often_the_repo_releases() {
        use crate::landed::{PrLanding, RevertLink, StoredTag, Tag, TagSource, TagState};
        use crate::release_rhythm::Rhythm;
        const DAY: i64 = 86_400_000;
        let vis = Visibility::default();
        let read = 40 * DAY;
        let tags: Vec<StoredTag> = (0..5)
            .map(|i| StoredTag {
                tag: Tag {
                    name: format!("v1.{i}\u{1b}[2J"),
                    commit_oid: "b".repeat(40),
                    at_ms: read - DAY - (4 - i) * 7 * DAY,
                    prerelease: false,
                    latest: false,
                },
                moving: false,
                base_seq: Some(1 + i),
                // Not semver names: each starts a line at its own branch
                // point, from GitHub (#879).
                branch_point: Some(crate::landed::BranchPoint {
                    commits: 1 + i,
                    known: Some(true),
                }),
            })
            .collect();
        let state = TagState {
            bare: None,
            source: Some(TagSource::Releases),
            synced_ms: Some(read),
            complete_from_ms: Some(read - 31 * DAY),
            only_prereleases: false,
        };
        let of =
            |tags: &[StoredTag]| crate::release_rhythm::of(tags.iter().map(|t| (1, t)), &state);
        let view = |release: Release, rhythm: Option<Rhythm>| {
            let mut summary = summary(7, true);
            summary.state = gic_proto::PrState::Merged;
            crate::cache::PrView {
                drift: None,
                standing: None,
                summary,
                body: String::new(),
                code: Default::default(),
                doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
                node_id: "PR_7".into(),
                detail: None,
                since_review: None,
                landing: Some(PrLanding {
                    commits: vec![landed_row(PrLink::Pr(7), release, RevertLink::None)],
                    branch: Some("main".into()),
                    synced: true,
                    read_ms: Some(read),
                    releases_read_ms: Some(read),
                    rhythm,
                    ..Default::default()
                }),
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            }
        };
        let status = pr_status(&view(Release::NotYet, Some(of(&tags))), read + DAY, &vis);
        assert_eq!(status["standing"]["stage"], "unreleased");
        assert_eq!(
            status["release_rhythm"],
            serde_json::json!({
                "p50_ms": 7 * DAY, "p25_ms": 7 * DAY, "p75_ms": 7 * DAY, "gaps": 4,
                "prereleases": 0, "moving": 0, "off_main": 0, "patches": 0,
                "unknown_lines": 0, "same_hour": 0,
                "last_tag": "v1.4 [2J", "last_at_ms": read - DAY, "since_last_ms": DAY,
                "from_ms": read - 31 * DAY, "to_ms": read,
                "source": "releases", "rule": "release_gap",
            }),
            "{status}"
        );
        assert_eq!(status["release_rhythm_unknown"], Value::Null);
        assert!(UNTRUSTED_PR_STATUS.contains(&"release_rhythm"));
        let unknown = |rhythm| {
            let s = pr_status(&view(Release::NotYet, rhythm), read + DAY, &vis);
            (
                s["release_rhythm"].clone(),
                s["release_rhythm_unknown"].clone(),
            )
        };
        // Four releases: too few, never a number.
        assert_eq!(
            unknown(Some(of(&tags[1..]))),
            ("unknown".into(), "too_few".into())
        );
        // A read that did not read the releases: not read.
        assert_eq!(unknown(None), ("unknown".into(), "not_read".into()));
        // Only tags: no release times.
        assert_eq!(
            unknown(Some(Rhythm::TagsOnly)),
            ("unknown".into(), "tags_only".into())
        );
        // Released: nothing waits, so no rhythm.
        let released = Release::Tag {
            name: "v1.5".into(),
            prerelease: false,
        };
        let status = pr_status(&view(released, Some(of(&tags))), read + DAY, &vis);
        assert_eq!(status["standing"]["stage"], "released");
        assert!(status.get("release_rhythm").is_none(), "{status}");
        assert!(status.get("release_rhythm_unknown").is_none(), "{status}");

        // NEX-407: how many commits wait beside it, as a `branch` record
        // says it, or `unknown` and why; only while no release holds it.
        use crate::landed::{BranchUnreleased, NotKnown, RevertState, Unreleased, Waiting};
        let waits = |release: Release, unreleased: Option<Unreleased>, revert| {
            let mut v = view(release, None);
            let l = v.landing.as_mut().unwrap();
            l.commits[0].revert = revert;
            l.unreleased = unreleased.map(|unreleased| BranchUnreleased {
                unreleased,
                read_failed: true,
            });
            let said = |v: &PrView| {
                let s = pr_status(v, read + DAY, &vis);
                let of = |name: &str| s.get(name).cloned();
                (of("unreleased"), of("unreleased_unknown"))
            };
            let merged = said(&v);
            // The same of a closed PR that a push landed.
            v.summary.state = PrState::Closed;
            assert_eq!(said(&v), merged);
            merged
        };
        let three = || {
            Some(Unreleased::Known(Waiting {
                tag: "v1.4\u{1b}[2J".into(),
                prerelease: false,
                released_at_ms: Some(read - DAY),
                commits: 3,
                oldest_landed_ms: Some(read - 1),
                read_ms: read,
            }))
        };
        assert_eq!(
            waits(Release::NotYet, three(), RevertState::None),
            (
                Some(serde_json::json!({
                    "since_tag": "v1.4 [2J", "prerelease": false, "released_at_ms": read - DAY,
                    "commits": 3, "oldest_landed_ms": read - 1, "read_at_ms": read,
                    "read_failed": true,
                })),
                Some(Value::Null)
            )
        );
        assert!(UNTRUSTED_PR_STATUS.contains(&"unreleased"));
        let unknown = |why: &str| (Some("unknown".into()), Some(why.into()));
        assert_eq!(
            waits(Release::NotYet, None, RevertState::None),
            unknown("not_read")
        );
        let behind = Some(Unreleased::Unknown(NotKnown::Behind));
        assert_eq!(
            waits(Release::NotYet, behind, RevertState::None),
            unknown("behind")
        );
        for (release, revert) in [
            (Release::Unknown, RevertState::None),
            (Release::NoReleases, RevertState::None),
            (Release::NotYet, RevertState::Reverted),
            (Release::NotYet, RevertState::NotKnown),
        ] {
            assert_eq!(
                waits(release.clone(), three(), revert),
                (None, None),
                "{release:?} {revert:?}"
            );
        }
    }

    /// #669: `ci <PR>` gives each running check its time against its
    /// passing runs, with their count, window and source, or `unknown`
    /// and why; a check that is done has none. `meta.checks_end` and `pr
    /// status` say what the PR waits on, only where gic knows each
    /// running check; a missing detail read is `unknown`, never a time.
    #[test]
    fn running_checks_say_their_time_left() {
        use crate::cache::CheckMedian;
        const MIN: i64 = 60_000;
        let vis = Visibility::default();
        let pr = summary(7, true);
        let mut d = checks_detail(3, |i| match i {
            0 | 1 => ("IN_PROGRESS", None),
            _ => ("COMPLETED", Some("SUCCESS")),
        });
        let start = d.checks[0].started_at_ms.unwrap();
        (d.fetched_at_ms, d.checks_at_ms) = (start + 2 * MIN, start + 2 * MIN);
        // Another app's check: no workflow, no start.
        (d.checks[1].workflow, d.checks[1].started_at_ms) = (None, None);
        let usual = CheckMedian {
            ms: 3 * MIN,
            p90_ms: Some(5 * MIN),
            runs: 23,
        };
        d.check_medians = vec![Some(usual), None, Some(usual)];
        let rows = |d: &crate::cache::PrDetailView| {
            ci_checks_records("me@github.com", &pr, d, false, 10, &vis)
        };
        let records = rows(&d);
        let by = |i: usize| records[1..records.len() - 1][i].clone();
        assert_eq!(
            by(0)["time_left"],
            serde_json::json!({
                "started_at_ms": start, "ran_ms": 2 * MIN, "p50_ms": 3 * MIN,
                "p90_ms": 5 * MIN, "half_left_ms": MIN, "p90_left_ms": 3 * MIN,
                "longer_than_usual": false, "runs": 23,
                "from_ms": start + 2 * MIN - 30 * 86_400_000, "to_ms": start + 2 * MIN,
                "source": "check_history", "rule": "check_time",
            }),
            "{records:?}"
        );
        assert_eq!(by(0)["time_left_unknown"], Value::Null);
        assert_eq!(
            (
                by(1)["time_left"].clone(),
                by(1)["time_left_unknown"].clone()
            ),
            ("unknown".into(), "no_start".into())
        );
        assert!(by(2).get("time_left").is_none() && by(2).get("time_left_unknown").is_none());
        assert_eq!(records[0]["checks_end"], "unknown");
        assert_eq!(records[0]["checks_end_unknown"], "no_start");
        let view = |detail: Option<crate::cache::PrDetailView>, ci| {
            let mut summary = pr.clone();
            summary.details.as_mut().unwrap().ci_state = ci;
            crate::cache::PrView {
                drift: None,
                standing: None,
                summary,
                body: String::new(),
                code: Default::default(),
                doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
                node_id: "PR_7".into(),
                detail,
                since_review: None,
                landing: None,
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            }
        };
        // Only the check with a time runs: the PR waits on it, past half
        // of its runs: never a negative time.
        let mut one = d.clone();
        one.checks.remove(1);
        one.check_medians.remove(1);
        one.checks_total = 2;
        one.checks_at_ms = start + 4 * MIN;
        let status = pr_status(&view(Some(one.clone()), None), 10, &vis);
        assert_eq!(status["checks_end_unknown"], Value::Null);
        let end = &status["checks_end"];
        assert_eq!(end["name"], one.checks[0].name.as_str());
        assert_eq!(end["workflow"], "pull");
        assert_eq!(end["time_left"]["half_left_ms"], Value::Null);
        assert_eq!(end["time_left"]["p90_left_ms"], MIN);
        assert_eq!(rows(&one)[0]["checks_end"], *end);
        assert!(
            status["checks_end"].is_object()
                && UNTRUSTED_PR_STATUS.contains(&"checks_end")
                && UNTRUSTED_CI_CHECKS.contains(&"checks_end")
        );
        // A missing read while the row says CI runs: unknown.
        let unread = pr_status(&view(None, Some(gic_proto::CiState::Pending)), 10, &vis);
        assert_eq!(
            (
                unread["checks_end"].clone(),
                unread["checks_end_unknown"].clone()
            ),
            ("unknown".into(), "not_read".into())
        );
        // Nothing runs: no field.
        let done = pr_status(&view(None, Some(gic_proto::CiState::Success)), 10, &vis);
        assert!(done.get("checks_end").is_none(), "{done}");
    }

    /// NEX-406: a check says whether the base branch requires it, from
    /// the rules `pr status` reads: `true` when they name it, `false` when
    /// they were read whole and do not, `null` where `pr status` says its
    /// `required_checks` are unknown: not read, listed in part, or read
    /// for an older head. Its attempt and description come as GitHub
    /// gave them; the description is host text, cleaned.
    #[test]
    fn a_check_says_whether_it_is_required() {
        use crate::merge::{BaseRules, MergeFacts};
        let vis = Visibility::default();
        let pr = summary(7, true);
        let mut detail = checks_detail(3, |i| match i {
            0 => ("COMPLETED", Some("FAILURE")),
            _ => ("COMPLETED", Some("SUCCESS")),
        });
        detail.checks[0].description = Some("coverage dropped 2%\u{1b}[31m".into());
        let failing = detail.checks[0].name.clone();
        let with_rules = |complete: Option<bool>| {
            let mut d = detail.clone();
            d.merge = complete.map(|complete| MergeFacts {
                rules: Some(BaseRules {
                    required_checks: vec![failing.clone()],
                    complete,
                    ..BaseRules::default()
                }),
                ..MergeFacts::default()
            });
            d
        };
        let required = |d: &crate::cache::PrDetailView| -> Vec<Value> {
            let records = ci_checks_records("me@github.com", &pr, d, false, 10, &vis);
            records[1..records.len() - 1]
                .iter()
                .map(|c| c["required"].clone())
                .collect()
        };
        // Worst first: the failing, required check leads.
        let null = Value::Null;
        assert_eq!(
            required(&with_rules(None)),
            [null.clone(), null.clone(), null.clone()]
        );
        assert_eq!(
            required(&with_rules(Some(true))),
            [Value::Bool(true), Value::Bool(false), Value::Bool(false)]
        );
        // A partial list names this check, but `pr status` does not
        // trust it: neither does `ci`.
        assert_eq!(
            required(&with_rules(Some(false))),
            [null.clone(), null.clone(), null.clone()]
        );
        // Rules read whole, but for an older head.
        let mut old_head = with_rules(Some(true));
        old_head.head_sha = Some("b".repeat(40));
        assert_eq!(required(&old_head), [null.clone(), null.clone(), null]);
        // The same answer as `pr status`.
        let view = crate::cache::PrView {
            drift: None,
            standing: None,
            summary: pr.clone(),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_7".into(),
            detail: Some(with_rules(Some(true))),
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        assert_eq!(
            pr_status(&view, 10, &vis)["required_checks"],
            serde_json::json!([failing])
        );
        let records = ci_checks_records(
            "me@github.com",
            &pr,
            &with_rules(Some(true)),
            false,
            10,
            &vis,
        );
        assert_eq!(records[1]["attempt"], 1);
        assert_eq!(records[1]["description"], "coverage dropped 2% [31m");
        assert_eq!(records[2]["description"], Value::Null);
        assert!(
            records[0]["untrusted_fields"]
                .as_array()
                .unwrap()
                .contains(&"description".into())
        );
        // The board's rows say the same.
        use crate::ci::{BoardRow, CiBoard};
        let board = CiBoard {
            mine: vec![BoardRow {
                pr: summary(7, true),
                ci: gic_proto::CiState::Failure,
                detail: Some(with_rules(Some(true))),
            }],
            mine_total: 1,
            ..CiBoard::default()
        };
        let rows = ci_board_records("me@github.com", &board, 10, &vis, None);
        assert_eq!(rows[1]["checks"][0]["required"], true);
        assert_eq!(
            rows[1]["checks"][0]["description"],
            "coverage dropped 2% [31m"
        );
        assert!(
            rows[0]["untrusted_fields"]
                .as_array()
                .unwrap()
                .contains(&"description".into())
        );
    }

    /// #631: a rule that takes one app's check marks that app's check
    /// required, and a check whose app is not known (a status, a private
    /// app), by name as before. Only another known app's check of the
    /// name is not required.
    #[test]
    fn a_check_of_another_app_is_not_required() {
        use crate::merge::{BaseRules, MergeFacts, RequiredCheck, Source};
        let vis = Visibility::default();
        let pr = summary(7, true);
        let mut detail = checks_detail(1, |_| ("COMPLETED", Some("FAILURE")));
        let name = detail.checks[0].name.clone();
        detail.merge = Some(MergeFacts {
            rules: Some(BaseRules {
                required_checks: vec![name.clone()],
                checks: vec![RequiredCheck {
                    name,
                    source: Source::App(1),
                }],
                complete: true,
                ..BaseRules::default()
            }),
            ..MergeFacts::default()
        });
        let required = |app: Option<u64>| {
            let mut d = detail.clone();
            d.checks[0].app_id = app;
            ci_checks_records("me@github.com", &pr, &d, false, 10, &vis)[1]["required"].clone()
        };
        assert_eq!(required(Some(1)), Value::Bool(true));
        assert_eq!(required(Some(2)), Value::Bool(false));
        assert_eq!(required(None), Value::Bool(true));
        // GitHub's `isRequired` decides where the read asked it (#634):
        // app 2's check it marks required, a status it marks not, and
        // also with the rules not read whole.
        let marked = |app: Option<u64>, is: bool, complete: bool| {
            let mut d = detail.clone();
            d.checks[0].app_id = app;
            d.checks[0].is_required = Some(is);
            let rules = d.merge.as_mut().and_then(|f| f.rules.as_mut()).unwrap();
            rules.complete = complete;
            ci_checks_records("me@github.com", &pr, &d, false, 10, &vis)[1]["required"].clone()
        };
        for complete in [true, false] {
            assert_eq!(marked(Some(2), true, complete), Value::Bool(true));
            assert_eq!(marked(None, false, complete), Value::Bool(false));
        }
        // Checks of an older head (`checks_stale`): `null`, as for the
        // rules, also where GitHub's word was stored (review of #636).
        let mut old = detail.clone();
        old.head_sha = Some("b".repeat(40));
        old.checks[0].is_required = Some(true);
        let rows = ci_checks_records("me@github.com", &pr, &old, false, 10, &vis);
        assert_eq!(rows[0]["checks_stale"], Value::Bool(true), "{}", rows[0]);
        assert_eq!(rows[1]["required"], Value::Null);
    }

    /// #669: a failing check of a workflow says how often its push runs on
    /// the default branch passed when run again, with the counts set apart,
    /// the window and the source. Where gic cannot say it, `unknown` and
    /// why: too few runs, two workflows of the name, a push runs list not
    /// read, a check of another app (no attempts). A check that does not
    /// fail has neither field.
    #[test]
    fn a_failing_check_says_how_often_it_passed_when_run_again() {
        use crate::run_again::{RunAgain, Tally, Window};
        let vis = Visibility::default();
        let pr = summary(7, true);
        let mut detail = checks_detail(2, |i| match i {
            0 => ("COMPLETED", Some("FAILURE")),
            _ => ("COMPLETED", Some("SUCCESS")),
        });
        let window = Window {
            branch: "main".into(),
            from_ms: 1_000,
            to_ms: 2_000,
        };
        let tally = Tally {
            passed: 46,
            failed_again: 19,
            cancelled: 3,
            first_not_known: 12,
            ..Tally::default()
        };
        let row = |d: &crate::cache::PrDetailView| {
            let records = ci_checks_records("me@github.com", &pr, d, false, 10, &vis);
            let passing = records[2].as_object().unwrap();
            assert!(!passing.contains_key("run_again"), "{passing:?}");
            assert!(!passing.contains_key("run_again_unknown"), "{passing:?}");
            (
                records[1]["run_again"].clone(),
                records[1]["run_again_unknown"].clone(),
            )
        };
        detail.run_again = vec![(
            "pull".into(),
            RunAgain::Known {
                window: window.clone(),
                tally,
            },
        )];
        assert_eq!(
            row(&detail),
            (
                serde_json::json!({
                    "branch": "main",
                    "passed": 46,
                    "of": 65,
                    "cancelled": 3,
                    "other_end": 0,
                    "not_run_again": 0,
                    "running": 0,
                    "first_not_known": 12,
                    "from_ms": 1_000,
                    "to_ms": 2_000,
                    "source": "actions_run_attempts",
                }),
                Value::Null
            )
        );
        let unknown = |why: &str| (Value::from("unknown"), Value::from(why));
        detail.run_again[0].1 = RunAgain::TooFew { window, tally };
        assert_eq!(row(&detail), unknown("too_few"));
        detail.run_again[0].1 = RunAgain::TwoWorkflows;
        assert_eq!(row(&detail), unknown("two_workflows"));
        detail.run_again[0].1 = RunAgain::NotRead;
        assert_eq!(row(&detail), unknown("not_read"));
        // A detail read that holds no answer for the workflow.
        detail.run_again.clear();
        assert_eq!(row(&detail), unknown("not_read"));
        // Another app's check has no attempts.
        detail.checks[0].workflow = None;
        assert_eq!(row(&detail), unknown("not_actions"));
    }

    /// #637: each check says where `required` came from: `github` where
    /// the read asked `isRequired`, `rules` where the base rules decided,
    /// `null` where `required` is `null` (rules not read, or an older
    /// head, also with GitHub's word stored). The board's rows say the
    /// same.
    #[test]
    fn a_check_says_where_required_came_from() {
        use crate::merge::{BaseRules, MergeFacts};
        let vis = Visibility::default();
        let pr = summary(7, true);
        let detail = checks_detail(2, |i| match i {
            0 => ("COMPLETED", Some("FAILURE")),
            _ => ("COMPLETED", Some("SUCCESS")),
        });
        let failing = detail.checks[0].name.clone();
        let case = |rules: bool, asked: [Option<bool>; 2], head: Option<String>| {
            let mut d = detail.clone();
            d.merge = rules.then(|| MergeFacts {
                rules: Some(BaseRules {
                    required_checks: vec![failing.clone()],
                    complete: true,
                    ..BaseRules::default()
                }),
                ..MergeFacts::default()
            });
            for (c, is) in d.checks.iter_mut().zip(asked) {
                c.is_required = is;
            }
            if let Some(h) = head {
                d.head_sha = Some(h);
            }
            let records = ci_checks_records("me@github.com", &pr, &d, false, 10, &vis);
            let checks: Vec<(Value, Value)> = records[1..records.len() - 1]
                .iter()
                .map(|c| (c["required"].clone(), c["required_from"].clone()))
                .collect();
            let board = crate::ci::CiBoard {
                mine: vec![crate::ci::BoardRow {
                    pr: pr.clone(),
                    ci: gic_proto::CiState::Failure,
                    detail: Some(d),
                }],
                mine_total: 1,
                ..crate::ci::CiBoard::default()
            };
            let rows = ci_board_records("me@github.com", &board, 10, &vis, None);
            let first = &rows[1]["checks"][0];
            assert_eq!(
                (first["required"].clone(), first["required_from"].clone()),
                checks[0],
                "the board's row says what `ci <PR>` says"
            );
            checks
        };
        let (t, f, null) = (Value::Bool(true), Value::Bool(false), Value::Null);
        let (github, rules) = (Value::from("github"), Value::from("rules"));
        // Not asked: the rules decide, worst first.
        assert_eq!(
            case(true, [None, None], None),
            [(t.clone(), rules.clone()), (f.clone(), rules.clone())]
        );
        // Asked for one check only: GitHub's word for it, and the rules
        // for the other. GitHub's `false` beats a rule that names it.
        assert_eq!(
            case(true, [Some(false), None], None),
            [(f.clone(), github.clone()), (f.clone(), rules.clone())]
        );
        // GitHub's word with no rules read.
        assert_eq!(
            case(false, [Some(true), None], None),
            [(t, github), (null.clone(), null.clone())]
        );
        // Neither: both `null`.
        assert_eq!(
            case(false, [None, None], None),
            [(null.clone(), null.clone()), (null.clone(), null.clone())]
        );
        // An older head: `null`, also with GitHub's word stored.
        assert_eq!(
            case(true, [Some(true), Some(false)], Some("b".repeat(40))),
            [(null.clone(), null.clone()), (null.clone(), null)]
        );
    }

    /// #637: `annotation` and `job` records name the app of their check
    /// (its database ID), so two apps' failed `build` checks differ;
    /// `null` where the app is not known (a status, a private app).
    #[test]
    fn annotations_and_jobs_name_their_app() {
        use crate::cache::CheckKind;
        use crate::failures::{Annotation, JobOut, JobRead};
        let job = |key: &str, kind: CheckKind, app: Option<u64>| {
            let mut check = checks_detail(1, |_| ("COMPLETED", Some("FAILURE"))).checks[0].clone();
            (check.key, check.kind, check.app_id) = (key.into(), kind, app);
            check.name = "build".into();
            JobOut {
                read: JobRead {
                    check,
                    job_id: None,
                    annotations: Some(Ok(vec![])),
                    log: None,
                    skipped: false,
                },
                annotations: vec![Annotation {
                    path: "src/lib.rs".into(),
                    start_line: 9,
                    end_line: 9,
                    level: "failure".into(),
                    title: "mismatched types".into(),
                    message: "expected `String`".into(),
                }],
                excerpt: None,
                log_total: None,
                log_skipped: None,
                origin: None,
            }
        };
        let trust = Trust::host_text(crate::records::Confidentiality::Public);
        for (job, app) in [
            (
                job("run:1", CheckKind::Run, Some(15368)),
                Value::from(15368),
            ),
            (
                job("run:2", CheckKind::Run, Some(257293)),
                Value::from(257293),
            ),
            (job("run:3", CheckKind::Run, None), Value::Null),
            (job("status:S_1", CheckKind::Status, None), Value::Null),
        ] {
            let annotations = annotation_records(&job, trust);
            assert_eq!(annotations.len(), 1);
            assert_eq!(
                serde_json::to_value(&annotations[0]).unwrap()["app_id"],
                app
            );
            let rec = serde_json::to_value(failed_job_record(&job, trust)).unwrap();
            assert_eq!(rec["app_id"], app);
            assert_eq!(rec["check"], "build");
        }
    }

    /// NEX-416 (review of #594): `--needs-look` also stops at
    /// `NEEDS_LOOK_MAX_BYTES` of check rows, in the list's order, and
    /// `meta.left_out` counts every check it did not print: a cancelled
    /// 400-job run (300 cancelled checks, about 131 KB), 150 failing
    /// checks with long names, 100 failing and 20 running checks.
    #[test]
    fn needs_look_stops_at_a_byte_budget_and_counts_the_rest() {
        let vis = Visibility::default();
        let pr = summary(7, true);
        let cancelled = checks_detail(400, |i| {
            (
                "COMPLETED",
                Some(if i < 300 { "CANCELLED" } else { "SUCCESS" }),
            )
        });
        let mut long = checks_detail(150, |_| ("COMPLETED", Some("FAILURE")));
        for c in &mut long.checks {
            c.name = format!("{} {}", c.name, "x".repeat(250))[..250].to_owned();
        }
        let mixed = checks_detail(120, |i| match i {
            0..100 => ("COMPLETED", Some("FAILURE")),
            _ => ("IN_PROGRESS", None),
        });
        for (name, detail, look_total) in [
            ("cancelled", cancelled, 300),
            ("long names", long, 150),
            ("mixed", mixed, 120),
        ] {
            let look = ci_checks_records("me@github.com", &pr, &detail, true, 10, &vis);
            let rows = &look[1..look.len() - 1];
            assert!(
                json_bytes(&look) < RESULT_MAX,
                "{name}: {}",
                json_bytes(&look)
            );
            assert!(
                rows_bytes(rows) <= NEEDS_LOOK_MAX_BYTES,
                "{name}: {}",
                rows_bytes(rows)
            );
            let left_out = look[0]["left_out"].as_u64().unwrap() as usize;
            assert!(left_out > 0, "{name}");
            assert_eq!(rows.len() + left_out, look_total, "{name}");
            assert_eq!(look.last().unwrap()["count"], rows.len(), "{name}");
            // The rows are the first ones of the whole list, in its order.
            let all = ci_checks_records("me@github.com", &pr, &detail, false, 10, &vis);
            assert_eq!(rows, &all[1..=rows.len()], "{name}");
        }
    }

    /// NEX-416: a board of many red PRs keeps its rows under
    /// `BOARD_MAX_BYTES`: 10 PRs list `BOARD_CHECKS` checks each; 20 PRs
    /// (82 KB before) list `BOARD_CHECKS_CUT`; with more, the last PRs
    /// are counted in `mine_left_out`, never dropped in silence. People
    /// (no budget) get every PR.
    #[test]
    fn a_board_of_many_red_prs_stays_under_the_result_cap() {
        use crate::ci::{BoardRow, CiBoard};
        let board = |n: u64| CiBoard {
            mine: (1..=n)
                .map(|i| BoardRow {
                    pr: summary(i, true),
                    ci: gic_proto::CiState::Failure,
                    detail: Some(big_detail(400)),
                })
                .collect(),
            mine_total: n as usize,
            ..CiBoard::default()
        };
        let vis = Visibility::default();
        let checks = |r: &Value| r["checks"].as_array().unwrap().len();
        for (n, per_pr) in [
            (10, BOARD_CHECKS),
            (20, BOARD_CHECKS_CUT),
            (60, BOARD_CHECKS_CUT),
        ] {
            let all = ci_board_records("me@github.com", &board(n), 10, &vis, None);
            let records =
                ci_board_records("me@github.com", &board(n), 10, &vis, Some(BOARD_MAX_BYTES));
            assert!(
                json_bytes(&records) < RESULT_MAX,
                "{n}: {}",
                json_bytes(&records)
            );
            let rows = &records[1..records.len() - 1];
            assert!(rows.iter().all(|r| checks(r) == per_pr), "{n}");
            assert!(rows.iter().all(|r| r["checks_left_out"] == 400 - per_pr));
            let left_out = records[0]["mine_left_out"].as_u64().unwrap();
            assert_eq!(rows.len() as u64 + left_out, n, "{n}");
            assert_eq!(left_out > 0, n == 60, "{n}");
            // The board's order: the last PRs go.
            let numbers: Vec<u64> = rows.iter().map(|r| r["number"].as_u64().unwrap()).collect();
            assert_eq!(numbers, (1..=rows.len() as u64).collect::<Vec<_>>());
            assert_eq!(all.len() as u64, n + 2);
            assert_eq!(all[0]["mine_left_out"], 0);
            assert!(
                all[1..all.len() - 1]
                    .iter()
                    .all(|r| checks(r) == BOARD_CHECKS)
            );
        }
        assert!(
            json_bytes(&ci_board_records(
                "me@github.com",
                &board(20),
                10,
                &vis,
                None
            )) > RESULT_MAX
        );
    }

    /// NEX-404: one PR with 400 failing checks lists `BOARD_CHECKS` of
    /// them on the board and counts the rest, so the board stays under
    /// an MCP result's cap; it never hides the whole board.
    #[test]
    fn a_board_row_cuts_its_checks_and_counts_the_rest() {
        use crate::ci::{BoardRow, CiBoard};
        let board = CiBoard {
            mine: vec![BoardRow {
                pr: summary(7, true),
                ci: gic_proto::CiState::Failure,
                detail: Some(big_detail(400)),
            }],
            mine_total: 1,
            ..CiBoard::default()
        };
        let records = ci_board_records(
            "me@github.com",
            &board,
            10,
            &Visibility::default(),
            Some(BOARD_MAX_BYTES),
        );
        assert!(
            json_bytes(&records) < RESULT_MAX,
            "{}",
            json_bytes(&records)
        );
        let row = &records[1];
        assert_eq!(row["checks"].as_array().unwrap().len(), BOARD_CHECKS);
        assert_eq!(row["checks_left_out"], 400 - BOARD_CHECKS);
    }

    /// A board for NEX-419: `failing` and `running` PRs of mine with 400
    /// pytorch-like checks (failing or running), `red` and `retried`
    /// default branches whose tips name `failed` workflows (about 64
    /// bytes each), and `queue` PRs in a merge queue.
    fn full_board(
        failing: u64,
        running: u64,
        red: usize,
        retried: usize,
        failed: usize,
        queue: u64,
    ) -> crate::ci::CiBoard {
        use crate::ci::{BoardRow, BranchRow, CiBoard, QueueRow, RedSince};
        let pr = |i: u64, ci| BoardRow {
            pr: summary(i, true),
            ci,
            detail: Some(if ci == gic_proto::CiState::Failure {
                big_detail(400)
            } else {
                checks_detail(400, |_| ("IN_PROGRESS", None))
            }),
        };
        let branch = |i: usize, red: bool| {
            let mut tip = landed_row(
                PrLink::Pr(4),
                Release::Unknown,
                crate::landed::RevertLink::None,
            );
            tip.repo = format!("o/{}{i}", if red { "red" } else { "retried" });
            let names = (0..failed)
                .map(|j| format!("linux-jammy-cuda12.8-py3.10-gcc11 / test (default, {j}, 400)"))
                .collect();
            if red {
                tip.ci = Ci::Fail;
                tip.failed = names;
            } else {
                tip.passed_on_retry = names;
            }
            BranchRow {
                tip,
                newer: 0,
                red_since: RedSince::Unknown,
            }
        };
        CiBoard {
            mine: (1..=failing)
                .map(|i| pr(i, gic_proto::CiState::Failure))
                .chain((1..=running).map(|i| pr(100 + i, gic_proto::CiState::Pending)))
                .collect(),
            mine_total: (failing + running) as usize,
            red: (0..red).map(|i| branch(i, true)).collect(),
            retried: (0..retried).map(|i| branch(i, false)).collect(),
            branches: red + retried,
            queue: (1..=queue)
                .map(|i| QueueRow {
                    pr: summary(1000 + i, true),
                    entry: QueueEntry {
                        position: i as u32,
                        state: "AWAITING_CHECKS".into(),
                        eta_secs: Some(600),
                    },
                    read_at_ms: 8,
                })
                .collect(),
            ..CiBoard::default()
        }
    }

    /// A board row's kind and key: `pr 7`, `branch o/red0`, `queue 1001`.
    fn row_key(r: &Value) -> String {
        let key = if r["type"] == "branch" {
            r["repo"].as_str().unwrap().to_owned()
        } else {
            r["number"].to_string()
        };
        format!("{} {key}", r["type"].as_str().unwrap())
    }

    /// The board under the budget, its rows' keys, and each kind's
    /// count of rows left out, after checking what holds on every board:
    /// the rows fit `BOARD_MAX_BYTES` and the MCP result; each row is
    /// listed or counted; the rows keep the board's order.
    fn cut_board(board: &crate::ci::CiBoard) -> (Vec<String>, [u64; 3]) {
        let vis = Visibility::default();
        let all = ci_board_records("me@github.com", board, 10, &vis, None);
        let records = ci_board_records("me@github.com", board, 10, &vis, Some(BOARD_MAX_BYTES));
        let rows = &records[1..records.len() - 1];
        assert!(rows_bytes(rows) <= BOARD_MAX_BYTES, "{}", rows_bytes(rows));
        assert!(
            json_bytes(&records) < RESULT_MAX,
            "{}",
            json_bytes(&records)
        );
        let meta = &records[0];
        let left_out = ["mine_left_out", "branches_left_out", "queue_left_out"]
            .map(|k| meta[k].as_u64().unwrap());
        let listed = |kind: &str| rows.iter().filter(|r| r["type"] == kind).count() as u64;
        assert_eq!(listed("pr") + left_out[0], board.mine.len() as u64);
        let branches = (board.red.len() + board.retried.len()) as u64;
        assert_eq!(listed("branch") + left_out[1], branches);
        assert_eq!(listed("queue") + left_out[2], board.queue.len() as u64);
        assert_eq!(records.last().unwrap()["count"], rows.len());
        // The rows listed come in the board's order.
        let keys: Vec<String> = rows.iter().map(row_key).collect();
        let mut order = all[1..all.len() - 1].iter().map(row_key);
        assert!(keys.iter().all(|k| order.any(|o| o == *k)), "{keys:?}");
        (keys, left_out)
    }

    /// NEX-419 (review of #594): red branches and queue rows alone fill
    /// the budget. My failing PRs keep their place, then the red
    /// branches that fit, oldest red first; then my running PRs, the
    /// queue and the branches green after a re-run take what is left.
    /// Before, every PR went and the rows stayed over the budget.
    #[test]
    fn a_full_board_keeps_my_failing_prs_first() {
        // 8 red branches of about 8 KB, 2 retried, 60 queue rows: far
        // over the budget without one PR. After the red branches that fit
        // there is room for both running PRs, not for another branch.
        let board = full_board(3, 2, 8, 2, 125, 60);
        let (keys, [mine, branches, queue]) = cut_board(&board);
        assert!(keys.starts_with(&["pr 1".into(), "pr 2".into(), "pr 3".into()]));
        let reds: Vec<&String> = keys
            .iter()
            .filter(|k| k.starts_with("branch o/red"))
            .collect();
        assert!(!reds.is_empty() && reds.len() < 8, "{reds:?}");
        let first: Vec<String> = (0..reds.len())
            .map(|i| format!("branch o/red{i}"))
            .collect();
        assert_eq!(reds, first.iter().collect::<Vec<_>>(), "the first red ones");
        // A retried branch is as large as a red one: none fits.
        assert!(!keys.iter().any(|k| k.starts_with("branch o/retried")));
        assert_eq!(branches, (8 - reds.len() + 2) as u64);
        assert!(mine <= 2 && queue > 0, "{mine} {queue}");
        // The running PRs, smaller than a red branch, come before the
        // queue rows.
        assert!(
            mine == 0 || queue == 60,
            "a running PR left out while queue rows fit"
        );
    }

    /// NEX-419: a red default branch blocks every merge, mine too, so it
    /// keeps its place before my running PRs, which alone fill the
    /// budget: 40 of them, 400 running checks each.
    #[test]
    fn a_red_branch_comes_before_my_running_prs() {
        let (keys, [mine, branches, _]) = cut_board(&full_board(1, 40, 4, 0, 120, 0));
        assert_eq!(branches, 0, "{keys:?}");
        assert!(mine > 0, "{mine}");
        assert_eq!(keys[0], "pr 1");
        assert_eq!(keys.iter().filter(|k| k.starts_with("branch")).count(), 4);
    }

    /// NEX-419: a board under the budget is the same, byte for byte, as
    /// the board people get, and counts nothing left out.
    #[test]
    fn a_board_under_the_budget_is_unchanged() {
        let vis = Visibility::default();
        for board in [full_board(3, 2, 2, 1, 5, 4), full_board(10, 0, 0, 0, 0, 0)] {
            let all = ci_board_records("me@github.com", &board, 10, &vis, None);
            let cut = ci_board_records("me@github.com", &board, 10, &vis, Some(BOARD_MAX_BYTES));
            assert_eq!(
                serde_json::to_string(&all).unwrap(),
                serde_json::to_string(&cut).unwrap()
            );
            for k in ["mine_left_out", "branches_left_out", "queue_left_out"] {
                assert_eq!(cut[0][k], 0, "{k}");
            }
        }
    }

    /// NEX-419: with none of my PRs on it, the red branches still come
    /// before the queue and the branches green after a re-run, and the
    /// rows stay under the budget.
    #[test]
    fn a_full_board_without_my_prs_stays_under_the_budget() {
        let (keys, [mine, branches, queue]) = cut_board(&full_board(0, 0, 8, 2, 120, 60));
        assert_eq!(mine, 0);
        assert!(keys[0] == "branch o/red0" && branches >= 3, "{keys:?}");
        assert!(queue < 60, "{queue}");
    }

    /// NEX-419: one row larger than the whole budget (a red branch that
    /// names 1,000 failed workflows, about 64 KB) is left out and counted;
    /// the rows after it in the claim order still fit.
    #[test]
    fn a_row_larger_than_the_budget_is_left_out_alone() {
        let board = full_board(2, 1, 1, 0, 1000, 3);
        let vis = Visibility::default();
        let all = ci_board_records("me@github.com", &board, 10, &vis, None);
        assert_eq!(all[4]["type"], "branch");
        assert!(rows_bytes(&all[4..5]) > BOARD_MAX_BYTES);
        let (keys, left_out) = cut_board(&board);
        assert_eq!(left_out, [0, 1, 0]);
        assert_eq!(
            keys,
            [
                "pr 1",
                "pr 2",
                "pr 101",
                "queue 1001",
                "queue 1002",
                "queue 1003"
            ]
        );
    }

    /// #881: `pr list`, `pr status` and `next` give `ci_runs` from the
    /// row's `runs` (the `runs_of_head!` column) while `ci` is `pending`,
    /// as the `gic ci` board does. Runs that say nothing, CI not pending
    /// or CI not read give `null`, never a guess.
    #[test]
    fn ci_runs_come_from_the_rows_runs_while_ci_is_pending() {
        use crate::checks::Runs;
        use gic_proto::CiState;
        let vis = Visibility::default();
        let snoozes = crate::next::snooze::Snoozes::default();
        let words = |ci: Option<CiState>, known: bool, runs: Option<Runs>| {
            let mut pr = summary(8, true);
            if let Some(d) = pr.details.as_mut() {
                d.ci_known = known;
                d.ci_state = ci;
                d.runs = runs;
            }
            let row = crate::next::NextRow {
                pr: pr.clone(),
                reasons: vec![crate::next::Reason::ReadyToMerge],
                facts_at_ms: None,
                not_seen_since_ms: None,
                gates: vec![],
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            };
            let view = PrView {
                drift: None,
                standing: None,
                summary: pr.clone(),
                body: String::new(),
                code: Default::default(),
                doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
                node_id: "PR_8".into(),
                detail: None,
                since_review: None,
                landing: None,
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            };
            [
                pr_list_row(&pr, None, 10, &vis),
                next_row(&row, 10, &vis, &snoozes),
                pr_status(&view, 10, &vis),
            ]
            .map(|r| r["ci_runs"].clone())
        };
        let all = |w: Value| [w.clone(), w.clone(), w];
        let pending = Some(CiState::Pending);
        assert_eq!(
            words(pending, true, Some(Runs::Running)),
            all("running".into())
        );
        assert_eq!(
            words(pending, true, Some(Runs::Waiting)),
            all("waiting".into())
        );
        assert_eq!(words(pending, true, None), all(Value::Null));
        // Not pending, or not read: the runs say nothing of `ci`.
        let failing = Some(CiState::Failure);
        assert_eq!(words(failing, true, Some(Runs::Running)), all(Value::Null));
        assert_eq!(words(pending, false, Some(Runs::Running)), all(Value::Null));
    }

    /// #881: a `pr overlap` PR gives `ci`, `ci_unknown`, `ci_at_ms` and
    /// `ci_runs` from the row the map read, with the same values and the
    /// same rule as `pr list`. CI not read is `unknown`, never a guess.
    #[test]
    fn overlap_prs_give_ci_as_pr_list_does() {
        use crate::checks::Runs;
        use gic_proto::CiState;
        let vis = Visibility::default();
        let fields = ["ci", "ci_unknown", "ci_at_ms", "ci_runs"];
        let both = |pr: PrSummary| {
            let map = crate::overlap::Map {
                groups: vec![crate::overlap::Group {
                    repo: "o/r".into(),
                    base: "main".into(),
                    prs: vec![crate::overlap::Member {
                        pr: pr.clone(),
                        files_at_ms: 1,
                    }],
                    paths: vec!["a.rs".into()],
                }],
                read_at_ms: 10,
                ..Default::default()
            };
            let overlap = &overlap_rows(&map, &vis)[0]["prs"][0];
            let list = pr_list_row(&pr, None, 10, &vis);
            let pick = |r: &Value| fields.map(|f| r[f].clone());
            assert_eq!(pick(overlap), pick(&list), "{overlap}");
            pick(overlap)
        };
        let with = |ci: Option<CiState>, known: bool, runs: Option<Runs>| {
            let mut pr = summary(8, true);
            if let Some(d) = pr.details.as_mut() {
                d.ci_known = known;
                d.ci_state = ci;
                d.runs = runs;
            }
            both(pr)
        };
        let pending = Some(CiState::Pending);
        assert_eq!(
            with(pending, true, Some(Runs::Running)),
            ["pending".into(), Value::Null, 3.into(), "running".into()]
        );
        assert_eq!(
            with(pending, true, Some(Runs::Waiting))[3],
            Value::from("waiting")
        );
        assert_eq!(with(pending, true, None)[3], Value::Null);
        assert_eq!(
            with(Some(CiState::Failure), true, Some(Runs::Running)),
            ["failure".into(), Value::Null, 3.into(), Value::Null]
        );
        // Not read: `unknown`, never a guess.
        assert_eq!(
            with(pending, false, Some(Runs::Running)),
            [
                "unknown".into(),
                "not_read".into(),
                Value::Null,
                Value::Null
            ]
        );
        assert_eq!(
            both(summary(8, false)),
            [
                "unknown".into(),
                "not_read".into(),
                Value::Null,
                Value::Null
            ]
        );
    }

    #[test]
    fn every_record_shape_is_golden() {
        let mut out: Vec<Value> = Vec::new();
        // o/r is private (by ID 1 and by name), o/s public; others unknown.
        let vis = Visibility {
            by_id: [(1, true)].into(),
            by_name: [("o/r".to_owned(), true), ("o/s".to_owned(), false)].into(),
        };
        let page = EventPage {
            more: true,
            next: 9,
            cache_id: "0".repeat(32),
            repos: 3,
            failing: 1,
            synced_at_ms: None,
            complete_since_ms: Some(4),
            ..EventPage::default()
        };
        out.push(activity_meta(
            "me@github.com",
            &page,
            RepoScope {
                in_world: Some(true),
                not_found_at_ms: Some(6),
                status: Some(crate::events::RepoAsked::NotFound),
                hint: Some("check the name".into()),
            },
            Some("kind:push -@lena"),
            10,
            &vis,
        ));
        out.push(activity_end(&page));

        let feed = Feed {
            total: 3,
            failed: 1,
            facts: Some(crate::landed::WindowFacts {
                reverted: 1,
                took: [(
                    "o/r".to_owned(),
                    crate::landed::Took {
                        from_ms: Some(3),
                        ..crate::landed::Took::of(
                            1,
                            &[60_000, 120_000, 540_000].map(|ms| crate::landed::CiTiming {
                                took_ms: Some(ms),
                                actions: crate::landed::Actions::Green,
                                ..Default::default()
                            }),
                        )
                    },
                )]
                .into(),
                health: golden_health().into(),
                ..Default::default()
            }),
            since_ms: 1,
            repos: 2,
            synced_at_ms: Some(2),
            pending: 1,
            ..Feed::default()
        };
        out.push(landed_meta(
            "me@github.com",
            &feed,
            RepoScope::default(),
            None,
            10,
            &vis,
        ));
        out.push(landed_end(&feed, 0));
        use crate::landed::RevertLink;
        for (pr, release, reverts) in [
            (PrLink::None, Release::NotYet, RevertLink::None),
            (PrLink::Unknown, Release::NoReleases, RevertLink::Unknown),
        ] {
            out.push(landed(&landed_row(pr, release, reverts), 5, &vis));
        }
        // NEX-313: a branch's unreleased commits, in each form; a row's
        // time to release.
        let mut released = landed_row(
            PrLink::Pr(7),
            Release::Tag {
                name: "v2.62.0".into(),
                prerelease: false,
            },
            RevertLink::None,
        );
        released.released_after_ms = Some(183_600_000);
        out.push(landed(&released, 5, &vis));
        for (repo, unreleased) in [
            (
                "o/r",
                crate::landed::Unreleased::Known(crate::landed::Waiting {
                    tag: "v2.62.0".into(),
                    prerelease: false,
                    released_at_ms: Some(3),
                    commits: 14,
                    oldest_landed_ms: Some(4),
                    read_ms: 9,
                }),
            ),
            (
                "o/s",
                crate::landed::Unreleased::Unknown(crate::landed::NotKnown::Cut),
            ),
            ("o/t", crate::landed::Unreleased::NoReleases),
        ] {
            let mut row = landed_row(PrLink::None, Release::NotYet, RevertLink::None);
            row.repo = repo.into();
            let feed = Feed {
                rows: vec![row],
                facts: Some(crate::landed::WindowFacts {
                    releases: vec![crate::landed::RepoReleases {
                        repo: repo.into(),
                        source: Some(crate::landed::TagSource::Releases),
                        placed: Vec::new(),
                        unreleased,
                        read_failed: false,
                        tip: None,
                        rhythm: crate::release_rhythm::Rhythm::NotRead,
                        fixed: Vec::new(),
                    }],
                    ..Default::default()
                }),
                ..Feed::default()
            };
            out.extend(branches(&feed, 5, &vis));
        }
        // #614: a release head's fixes, whole, partial and not known.
        let head = |name: &str, base: i64| crate::landed::StoredTag {
            tag: crate::landed::Tag {
                name: name.into(),
                commit_oid: "e".repeat(40),
                at_ms: 6,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(base),
            branch_point: None,
        };
        let fixes = |issues: &[(&str, u64)], whole: bool| {
            Some(crate::landed::ReleaseFixes {
                issues: issues.iter().map(|(r, n)| ((*r).to_owned(), *n)).collect(),
                whole,
            })
        };
        let rows = (1..=3)
            .rev()
            .map(|seq| {
                let mut r = landed_row(PrLink::None, Release::NotYet, RevertLink::None);
                r.seq = Some(seq);
                r
            })
            .collect();
        let feed = Feed {
            rows,
            facts: Some(crate::landed::WindowFacts {
                releases: vec![crate::landed::RepoReleases {
                    repo: "o/r".into(),
                    source: Some(crate::landed::TagSource::Releases),
                    placed: vec![head("v2.61.0", 1), head("v2.62.0", 2), head("v2.62.1", 3)],
                    unreleased: crate::landed::Unreleased::NoReleases,
                    read_failed: false,
                    tip: None,
                    rhythm: crate::release_rhythm::Rhythm::NotRead,
                    fixed: vec![
                        fixes(&[], false),
                        fixes(&[("o/r", 12)], false),
                        fixes(&[("o/r", 14), ("o/lib", 3)], true),
                    ],
                }],
                ..Default::default()
            }),
            ..Feed::default()
        };
        out.extend(releases(&feed, &vis));

        let commit = CommitHit {
            pr_author_association: None,
            repo: "o/r".into(),
            oid: "d".repeat(40),
            headline: "Refresh the token".into(),
            snippet: Snippet {
                parts: vec![
                    Part {
                        text: "Refresh the ".into(),
                        hit: false,
                    },
                    Part {
                        text: "token".into(),
                        hit: true,
                    },
                ],
                cut_start: true,
                cut_end: false,
            },
            pr: crate::landed::PrLink::None,
            author: None,
            pr_author: None,
            landed_at_ms: 6,
            words: false,
        };
        let found = Found {
            commits: vec![commit.clone()],
            ..Found::default()
        };
        out.push(search_meta("me@github.com", "token -x", &found, 10, &vis));
        out.push(search_commit(&commit, &vis));
        out.push(search_end(&Found {
            total: 4,
            commits_total: 2,
            ..Found::default()
        }));

        let mut queue = NextQueue {
            rows: vec![NextRow {
                // Both shapes: a gate with a count and one without.
                gates: vec![
                    crate::next::Gate::WorkflowsWaiting(2),
                    crate::next::Gate::Dismissed(crate::review::Dismissal {
                        was_approval: Some(true),
                        by_push: None,
                    }),
                    crate::next::Gate::ReReviewAsked,
                    crate::next::Gate::ForcePushedSince {
                        times: 50,
                        more: true,
                    },
                ],
                // NEX-261: a group, its title cleaned of escapes; a second
                // issue only this PR closes is left out.
                pr: {
                    use crate::links::{Issue, LinkingPr, Links};
                    let mut pr = summary(7, true);
                    let linking = |number| LinkingPr {
                        node_id: format!("PR_{number}"),
                        repo: "o/r".into(),
                        number,
                        title: "Also\u{1b}[31m a fix".into(),
                        author: None,
                        author_kind: gic_proto::AuthorKind::Bot,
                        draft: true,
                        created_at_ms: 3,
                        review: None,
                        ci: None,
                        row: None,
                        head_oid: None,
                    };
                    let issue = |prs| Issue {
                        repo: "o/r".into(),
                        number: 4,
                        prs,
                        more: true,
                    };
                    pr.details.as_mut().expect("details").links = Some((
                        Links {
                            issues: vec![issue(vec![linking(7), linking(8)]), issue(vec![])],
                            more_issues: false,
                        },
                        6,
                    ));
                    pr
                },
                reasons: vec![
                    Reason::CiFailedOnMine,
                    Reason::Blocked(vec![
                        Blocker::Draft,
                        Blocker::RequiredChecksFailing(vec!["Lint".into()]),
                        Blocker::WorkflowsWaiting(2),
                        Blocker::ReviewRequired(None),
                        Blocker::ReviewRequired(Some(2)),
                        Blocker::ThreadsUnresolved(3),
                        Blocker::Unexplained,
                    ]),
                    Reason::InMergeQueue(QueueEntry {
                        position: 2,
                        state: "QUEUED".into(),
                        eta_secs: Some(60),
                    }),
                    // NEX-343.
                    Reason::Replies(crate::next::Replies {
                        threads: 3,
                        bots: 1,
                        since_ms: 4,
                    }),
                    // NEX-372: a person, a bot and a word with no account.
                    Reason::Asked(crate::next::asks::Asked {
                        first_ms: 3,
                        newest_ms: 4,
                        by: vec![
                            (Some("lena".into()), gic_proto::AuthorKind::User),
                            (Some("copilot".into()), gic_proto::AuthorKind::Bot),
                            (None, gic_proto::AuthorKind::Unknown),
                        ],
                    }),
                    // #676: my unsent review.
                    Reason::Unsent(crate::cache::PendingReviewRecord {
                        id: "PRR_1".into(),
                        comments: 3,
                        created_at_ms: 2,
                        updated_at_ms: 4,
                    }),
                ],
                facts_at_ms: Some(5),
                not_seen_since_ms: Some(4),
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            }],
            unknown: Unknown {
                merge_not_read: 1,
                state_not_known: 2,
                review_not_known: 3,
                threads_not_read: 0,
                asks_not_known: 0,
                asks_cut: 0,
                prs: 4,
            },
            sources: vec![
                (Source::ReviewRequested, None),
                (
                    Source::Mine,
                    Some(SyncStatus {
                        last_attempt_at_ms: 1,
                        last_synced_at_ms: None,
                        last_synced_end_ms: None,
                        complete: None,
                        read_all: None,
                        total: Some(40),
                        last_error: Some(SyncError {
                            code: "rate_limited".into(),
                            message: "x".into(),
                        }),
                        hidden: None,
                        next_allowed_at_ms: None,
                        waiting_error: Some("rate limited by github.com; retry in 60 s".into()),
                        asks_error: None,
                        since_error: None,
                        links_error: None,
                    }),
                ),
            ],
            ..NextQueue::default()
        };
        // NEX-119: GitHub says the user has not read its activity.
        if let Some(d) = queue.rows[0].pr.details.as_mut() {
            d.read_by_viewer = Some(false);
        }
        // NEX-120: the row is snoozed at its present state.
        let snoozes: crate::next::snooze::Snoozes = [(
            queue.rows[0].pr.id.to_string(),
            crate::next::fingerprint(&queue.rows[0].pr),
        )]
        .into();
        out.push(next_meta("me@github.com", &queue, 10, &vis, &snoozes, None));
        out.push(next_row(&queue.rows[0], 10, &vis, &snoozes));
        // NEX-426: a YOUR ISSUES row with every reason, and the meta of
        // a queue with issue searches and unknowns.
        let issue_row = crate::next::IssueRow {
            issue: golden_issue(),
            fixes: vec![crate::next::issues::FixReason {
                need: crate::next::issues::FixNeed::CiFailed,
                repo_db_id: 1,
                repo: "o/r".into(),
                number: 8,
                since_ms: Some(3),
            }],
            asked: Some(crate::next::issues::Asked {
                first_ms: 3,
                newest_ms: 5,
                by: vec![
                    (Some("lena".into()), gic_proto::AuthorKind::User),
                    (Some("github-actions".into()), gic_proto::AuthorKind::Bot),
                    // GitHub gave no account: `null`, never `ghost`.
                    (None, gic_proto::AuthorKind::Unknown),
                ],
            }),
            standing: None,
            covered: false,
        };
        let mut with_issues = queue.clone();
        with_issues.issues = vec![issue_row.clone()];
        with_issues.issue_unknown = crate::next::IssueUnknown {
            fix: 1,
            asks: 2,
            issues: 2,
            ids: Default::default(),
        };
        with_issues.issue_sources = vec![
            (crate::next::IssueSource::Assigned, None),
            (
                crate::next::IssueSource::Mentioned,
                queue.sources[1].1.clone(),
            ),
        ];
        // #822: the snooze file's error, cleaned.
        let unread = "cannot read the snooze file: Permission denied\u{1b}[2J";
        out.push(next_meta(
            "me@github.com",
            &with_issues,
            10,
            &vis,
            &snoozes,
            Some(unread),
        ));
        out.push(next_issue(&issue_row, &vis, &snoozes));
        // NEX-345: what the TUI row shows: CI, review, how long it waits.
        let mut asked = queue.rows[0].clone();
        asked.reasons = vec![Reason::ReviewRequested];
        asked.gates = vec![];
        // #672: every approval that counts is on an older commit.
        asked.approvals = crate::checked::HeadApprovals {
            old: Some(true),
            bots_only: Some(false),
            why: None,
            after_request: None,
        };
        if let Some(d) = asked.pr.details.as_mut() {
            d.links = None;
            d.asked_at_ms = Some(1);
            d.ci_known = true;
            d.ci_state = Some(gic_proto::CiState::Failure);
            d.review_known = true;
            d.review_decision = Some(gic_proto::ReviewDecision::Approved);
            d.opinions = Some(crate::review::Opinions {
                approved: 2,
                changes_requested: 0,
                bots: Some(crate::review::Bots {
                    approved: 2,
                    changes_requested: 0,
                }),
            });
        }
        out.push(next_row(&asked, 10, &vis, &snoozes));
        // #881: CI pending, and the head's stored runs all wait to start.
        let mut queued = asked.clone();
        if let Some(d) = queued.pr.details.as_mut() {
            d.ci_state = Some(gic_proto::CiState::Pending);
            d.runs = Some(crate::checks::Runs::Waiting);
        }
        out.push(next_row(&queued, 10, &vis, &snoozes));
        out.push(next_end(queue.rows.len(), false));

        let view = PrView {
            drift: None,
            standing: None,
            summary: summary(8, false),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            node_id: "PR_8".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        };
        out.push(pr_status_meta("me@github.com", &view, 10, &vis));
        out.push(pr_status(&view, 10, &vis));
        let mut merged = view.clone();
        merged.summary.state = PrState::Merged;
        merged.summary.details = summary(8, true).details;
        out.push(pr_status(&merged, 10, &vis));
        // #881: CI pending, and a check run of the head is in progress.
        let mut running = view.clone();
        running.summary.details = summary(8, true).details;
        if let Some(d) = running.summary.details.as_mut() {
            d.ci_known = true;
            d.ci_state = Some(gic_proto::CiState::Pending);
            d.runs = Some(crate::checks::Runs::Running);
        }
        out.push(pr_status(&running, 10, &vis));
        // M4 of #661: the PR ended after its stored detail. The queue, the
        // merge state, mergeable and the blockers were an open PR's.
        {
            let mut left = merged.clone();
            let mut detail = big_detail(1);
            detail.head_sha = left
                .summary
                .details
                .as_ref()
                .and_then(|d| d.head_sha.clone());
            detail.checks.clear();
            detail.checks_total = 0;
            detail.merge = Some(crate::merge::MergeFacts {
                state: Some("BLOCKED".into()),
                mergeable: Some("CONFLICTING".into()),
                ..Default::default()
            });
            let life = |merged_at_ms| {
                Some(crate::life::Life {
                    merged_at_ms,
                    closed_at_ms: merged_at_ms,
                    ..Default::default()
                })
            };
            detail.life = life(None);
            left.detail = Some(detail);
            let of = |pr: &PrView| {
                let r = pr_status(pr, 10, &vis);
                serde_json::json!([
                    r["verdict"],
                    r["queue"],
                    r["merge_state"],
                    r["mergeable"],
                    r["blockers"]
                ])
            };
            // Open: the facts, and a blocker of them.
            left.summary.state = PrState::Open;
            let open = of(&left);
            assert_eq!(open[2], "BLOCKED");
            assert_eq!(open[4][1]["code"], "conflicts", "{open}");
            left.detail.as_mut().unwrap().merge.as_mut().unwrap().queue = Some(QueueEntry {
                position: 2,
                state: "QUEUED".into(),
                eta_secs: None,
            });
            assert_eq!(of(&left)[1]["position"], 2);
            for (state, word) in [(PrState::Merged, "merged"), (PrState::Closed, "closed")] {
                left.summary.state = state;
                assert_eq!(
                    of(&left),
                    serde_json::json!([word, "unknown", "unknown", "unknown", []])
                );
            }
            left.summary.state = PrState::Merged;
            out.push(pr_status(&left, 10, &vis));
            // A detail of the merged PR says what GitHub said of it.
            left.detail.as_mut().unwrap().life = life(Some(9));
            assert_eq!(of(&left)[2], "BLOCKED");
        }
        // NEX-387: an open PR's base drift: GitHub's count with merges
        // inside, one PR that touches its files and one that may.
        {
            use crate::drift::{Drift, DriftPr, Failure, Moved, Prs, Touch};
            let pr = |number, touch| DriftPr {
                number,
                title: "Rework\u{1b}[31m".into(),
                author: Some("a".into()),
                author_kind: gic_proto::AuthorKind::User,
                merged_at_ms: 5,
                merge_oid: None,
                touch,
            };
            let mut drift = view.clone();
            drift.drift = Some(Drift::Read(Box::new(Moved {
                base: "main\u{1b}".into(),
                tip_oid: "d".repeat(40),
                merge_base_oid: "a".repeat(40),
                merge_base_at_ms: Some(3),
                read_at_ms: 9,
                commits: 197,
                first_parent: false,
                host_commits: 197,
                without_pr: None,
                prs: Prs {
                    total: Some(3),
                    not_known: None,
                    checked: vec![
                        pr(4821, Touch::Yes(vec!["src/a.rs".into()])),
                        pr(4818, Touch::Maybe),
                        pr(4815, Touch::No),
                    ],
                    complete: true,
                    own_files: true,
                },
                failed: Some(Failure {
                    code: "rate_limited".into(),
                    at_ms: 10,
                }),
                prs_failed: None,
                base_is_default: true,
            })));
            out.push(pr_status(&drift, 10, &vis));
            // Review of #579: a first read failed (the base branch is
            // gone): agents get why it is not known.
            let mut failed = view.clone();
            failed.drift = Some(Drift::NotRead {
                failed: Some(Failure {
                    code: "not_found".into(),
                    at_ms: 10,
                }),
            });
            let rec = pr_status(&failed, 10, &vis);
            assert_eq!(
                (&rec["drift"], &rec["drift_error"]),
                (
                    &serde_json::json!("unknown"),
                    &serde_json::json!("not_found")
                )
            );
            out.push(rec);
        }
        // NEX-384: a merged PR's journey with every stage known, a bot's
        // review and approval first, a queue removal, a bot's merge, CI on
        // the default branch and a release; host text cleaned.
        {
            use crate::cache::{PrDetailView, ReviewRecord};
            use crate::life::{Actor, Item, ItemKind, JourneyFacts, Life};
            let review = |login: &str, kind, state: &str, at| ReviewRecord {
                author_login: Some(login.into()),
                author_kind: kind,
                author_association: None,
                state: state.into(),
                submitted_at_ms: Some(at),
                body: None,
                commit: None,
            };
            let item = |kind, at_ms| Item { kind, at_ms };
            let mut journey = merged.clone();
            journey.summary.created_at_ms = 3;
            journey.detail = Some(PrDetailView {
                pending_review: None,
                asks: None,
                ci_state: None,
                fetched_at_ms: 9,
                pr_updated_at_ms: None,
                checks_at_ms: 9,
                head_sha: None,
                base_oid: None,
                checks: vec![],
                checks_total: 0,
                check_medians: Vec::new(),
                run_again: Vec::new(),
                events_known: true,
                merge: None,
                reviews: vec![],
                opinions: None,
                requested_reviewers: vec![],
                requested_total: 0,
                threads: vec![],
                threads_total: 0,
                thread_commits: Default::default(),
                merge_oid: None,
                stack_layers: None,
                conversation: None,
                life: Some(Life {
                    merged_at_ms: Some(1_000),
                    closed_at_ms: Some(1_000),
                    reviews: vec![
                        review("coderabbitai", gic_proto::AuthorKind::Bot, "COMMENTED", 50),
                        review("mkoenig", gic_proto::AuthorKind::User, "COMMENTED", 300),
                    ],
                    reviews_total: 2,
                    journey: Some(JourneyFacts {
                        draft: false,
                        items: vec![
                            item(ItemKind::Ready, 100),
                            item(ItemKind::Queued, 600),
                            item(
                                ItemKind::Unqueued {
                                    reason: Some("CI_\u{1b}[31mFAILED".into()),
                                },
                                650,
                            ),
                            item(ItemKind::Queued, 700),
                            item(
                                ItemKind::Unqueued {
                                    reason: Some("merged".into()),
                                },
                                1_000,
                            ),
                        ],
                        items_total: 5,
                        approvals: vec![
                            review("copilot", gic_proto::AuthorKind::Bot, "APPROVED", 200),
                            review("mkoenig", gic_proto::AuthorKind::User, "APPROVED", 500),
                        ],
                        approvals_total: 2,
                        merged_by: Some(Actor {
                            login: "rust-\u{202e}bors".into(),
                            kind: gic_proto::AuthorKind::Bot,
                        }),
                    }),
                }),
            });
            let mut tip = landed_row(
                PrLink::Pr(8),
                Release::Tag {
                    name: "v1.\u{1b}[31m2".into(),
                    prerelease: false,
                },
                crate::landed::RevertLink::None,
            );
            tip.landed_at_ms = 1_000;
            tip.timing = crate::landed::CiTiming {
                took_ms: Some(200),
                queued_ms: None,
                ended_at_ms: Some(1_200),
                failed_at_ms: None,
                actions: crate::landed::Actions::Green,
            };
            tip.released_after_ms = Some(2_000);
            journey.landing = Some(crate::landed::PrLanding {
                commits: vec![tip],
                branch: Some("main".into()),
                // As the cache reads it: synced is a sync time.
                synced: true,
                read_ms: Some(4_000),
                releases_read_ms: Some(4_000),
                ..Default::default()
            });
            out.push(pr_status(&journey, 5_000, &vis));
            // Run again: CI's stage is done, with no time (#663).
            journey.landing.as_mut().unwrap().commits[0].timing = crate::landed::CiTiming {
                actions: crate::landed::Actions::ReRun,
                ..Default::default()
            };
            out.push(pr_status(&journey, 5_000, &vis));
            // #669: not released yet, beside how often the repo releases.
            let day = 86_400_000;
            let tags: Vec<crate::landed::StoredTag> = (0..6)
                .map(|i| crate::landed::StoredTag {
                    tag: crate::landed::Tag {
                        name: format!("v1.{i}\u{1b}[31m"),
                        commit_oid: "b".repeat(40),
                        at_ms: i * 6 * day + i * 3_600_000,
                        prerelease: i == 5,
                        latest: false,
                    },
                    moving: false,
                    base_seq: Some(1 + i),
                    // Not semver names: each starts a line at its own
                    // branch point (#879); the prerelease has none.
                    branch_point: (i < 5).then_some(crate::landed::BranchPoint {
                        commits: 1 + i,
                        known: Some(true),
                    }),
                })
                .collect();
            let held = crate::landed::TagState {
                bare: None,
                source: Some(crate::landed::TagSource::Releases),
                synced_ms: Some(31 * day),
                complete_from_ms: Some(0),
                only_prereleases: false,
            };
            let landing = journey.landing.as_mut().unwrap();
            landing.commits[0].release = Release::NotYet;
            landing.commits[0].released_after_ms = None;
            landing.rhythm = Some(crate::release_rhythm::of(
                tags.iter().map(|t| (1, t)),
                &held,
            ));
            // NEX-407: and how many commits wait beside it.
            landing.unreleased = Some(crate::landed::BranchUnreleased {
                unreleased: crate::landed::Unreleased::Known(crate::landed::Waiting {
                    tag: "v1.4\u{1b}[31m".into(),
                    prerelease: false,
                    released_at_ms: Some(900),
                    commits: 3,
                    oldest_landed_ms: Some(950),
                    read_ms: 4_000,
                }),
                read_failed: false,
            });
            out.push(pr_status(&journey, 5_000, &vis));
        }
        out.push(pr_status_end());

        out.extend(sync_records(
            "me@github.com",
            &SyncReport {
                sections: vec![
                    SectionSynced {
                        key: "is:pr review-requested:@me".into(),
                        title: "Needs my review".into(),
                        result: Ok((true, 4)),
                        stopped: None,
                    },
                    // NEX-143: the list synced, then a read after it
                    // stopped the run.
                    SectionSynced {
                        key: "is:pr team-review-requested:o/t".into(),
                        title: "Team".into(),
                        result: Ok((false, 40)),
                        stopped: Some(failed(crate::ErrorCode::RateLimited)),
                    },
                    SectionSynced {
                        key: "is:pr author:@me".into(),
                        title: "Mine".into(),
                        result: Err(failed(crate::ErrorCode::RateLimited)),
                        stopped: None,
                    },
                ],
                queue: Ok(()),
                world: Ok(crate::events::WorldSync {
                    repos: 2,
                    new_events: 5,
                    landed: 1,
                    failed: vec![(1, "x".into())],
                    unknown_config: vec![
                        crate::events::ConfigFailed {
                            name: "o/gone".into(),
                            fault: crate::events::ConfigFault::NotFound,
                            why: "not found".into(),
                        },
                        crate::events::ConfigFailed {
                            name: "o/down".into(),
                            fault: crate::events::ConfigFault::Passing,
                            why: "HTTP 502".into(),
                        },
                        crate::events::ConfigFailed {
                            name: "o/old".into(),
                            fault: crate::events::ConfigFault::Renamed,
                            why: "o/new".into(),
                        },
                    ],
                    history_left: 1,
                }),
                resync: vec![
                    RepoResynced {
                        repo: "o/r".into(),
                        result: Ok((10, 3)),
                    },
                    RepoResynced {
                        repo: "o/s".into(),
                        result: Err(failed(crate::ErrorCode::Host)),
                    },
                ],
            },
            10,
            &vis,
        ));
        out.extend(sync_records(
            "me@github.com",
            &SyncReport {
                sections: vec![],
                queue: Err(failed(crate::ErrorCode::Network)),
                world: Err(failed(crate::ErrorCode::Auth)),
                resync: vec![],
            },
            10,
            &vis,
        ));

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
                name: "CI".into(),
                attempt: 1,
                status: "completed".into(),
                conclusion: Some("failure".into()),
                head_sha: "a".repeat(40),
            },
            failed: vec!["test".into()],
            pr_head: None,
        };
        for (confirm, outcomes) in [
            (false, vec![None]),
            (
                true,
                vec![
                    Some(RerunOutcome::Started { attempt: 2 }),
                    Some(RerunOutcome::Accepted),
                    Some(RerunOutcome::Unknown("lost".into())),
                    Some(RerunOutcome::Failed("HTTP 403".into())),
                ],
            ),
        ] {
            out.extend(rerun_records(
                "me@github.com",
                &RerunReport {
                    pr_ref: pr_ref.clone(),
                    pr_id: plan(1).pr,
                    head: "a".repeat(40),
                    confirm,
                    plan_id: "p1.aaaaaaaaaaaa.0123456789abcdef".into(),
                    sent_before: None,
                    runs: outcomes
                        .into_iter()
                        .enumerate()
                        .map(|(i, o)| (plan(i as u64 + 1), o))
                        .collect(),
                    stopped: None,
                },
                10,
                &vis,
            ));
        }
        // Review writes (NEX-45): a dry run, a sent reply, a lost answer;
        // a merge's dry run (NEX-167).
        for (kind, thread, reviewer, body, outcome, merge) in [
            (
                crate::review::WriteKind::Approve,
                None,
                None,
                None,
                None,
                None,
            ),
            (
                crate::review::WriteKind::Reply,
                Some("PRRT_1"),
                None,
                Some("Fixed."),
                Some(crate::writes::Outcome::Sent),
                None,
            ),
            (
                crate::review::WriteKind::RequestReview,
                None,
                Some("mona\u{1b}[31m"),
                None,
                Some(crate::writes::Outcome::Unknown("timed out".into())),
                None,
            ),
            (
                crate::review::WriteKind::Merge,
                None,
                None,
                None,
                None,
                Some(crate::review::MergeHow::Now(
                    crate::review::MergeMethod::Squash,
                )),
            ),
            (
                crate::review::WriteKind::LineComment,
                None,
                None,
                Some("Why?"),
                None,
                None,
            ),
        ] {
            out.extend(write_records(
                "me@github.com",
                &crate::writes::Report {
                    place: (kind == crate::review::WriteKind::LineComment).then(|| {
                        crate::review::Place {
                            path: "src/lib.rs".into(),
                            start: Some(crate::web::DiffLine::Old(40)),
                            line: crate::web::DiffLine::New(42),
                            code: vec!["+let x = 1;".into()],
                            lines: 3,
                        }
                    }),
                    pr_ref: pr_ref.clone(),
                    pr_id: PrId {
                        host: Host::github_com(),
                        repo_db_id: 1,
                        number: 7,
                    },
                    head: "a".repeat(40),
                    kind,
                    thread: thread.map(str::to_owned),
                    reviewer: reviewer.map(str::to_owned),
                    body: body.map(str::to_owned),
                    // NEX-242: a body that had odd spaces says how many.
                    spaces_replaced: if body.is_some() { 2 } else { 0 },
                    merge,
                    lines: vec![
                        format!("{} {pr_ref}", kind.verb()),
                        "head commit aaaaaaaaaaaa".into(),
                    ],
                    plan_id: "p1.aaaaaaaaaaaa.0123456789abcdef".into(),
                    sent_before: None,
                    outcome,
                },
                10,
                &vis,
            ));
        }
        // `ci failures` (NEX-81): a job read, another app's check, a log
        // that failed, and a job over the limit.
        {
            use crate::cache::{CheckKind, CheckRecord};
            use crate::failures::{Annotation, JobRead};
            let check = |key: &str, name: &str, workflow: Option<&str>| CheckRecord {
                app_id: None,
                is_required: None,
                key: key.into(),
                kind: CheckKind::Run,
                name: name.into(),
                workflow: workflow.map(Into::into),
                event: Some("pull_request".into()),
                status: Some("COMPLETED".into()),
                conclusion: Some("FAILURE".into()),
                started_at_ms: None,
                completed_at_ms: None,
                url: Some("https://github.com/o/r/actions/runs/1/job/5".into()),
                attempt: None,
                description: None,
            };
            let log = "2026-09-12T23:56:21.1Z Compiling app\n\
                       2026-09-12T23:56:21.2Z error[E0308]: mismatched types\n\
                       2026-09-12T23:56:21.3Z  --> src/lib.rs:9:9\n\
                       2026-09-12T23:56:21.4Z ##[error]Process completed with exit code 101.\n";
            let reads = vec![
                JobRead {
                    // GitHub Actions' app (#637); the others have none.
                    check: CheckRecord {
                        app_id: Some(15368),
                        ..check("run:5", "build", Some("CI"))
                    },
                    job_id: Some(5),
                    annotations: Some(Ok(vec![
                        Annotation {
                            path: "src/lib.rs".into(),
                            start_line: 9,
                            end_line: 9,
                            level: "failure".into(),
                            title: "mismatched types".into(),
                            message: "expected `String`".into(),
                        },
                        Annotation {
                            path: ".github".into(),
                            start_line: 33,
                            end_line: 33,
                            level: "failure".into(),
                            title: String::new(),
                            message: "Process completed with exit code 101.".into(),
                        },
                    ])),
                    log: Some(Ok(crate::ci::JobLog {
                        bytes: log.as_bytes().to_vec(),
                        total: log.len() as u64,
                        start: 0,
                    })),
                    skipped: false,
                },
                JobRead {
                    check: check("run:6", "vercel", None),
                    job_id: None,
                    annotations: Some(Err(failed(crate::ErrorCode::NotFound))),
                    log: None,
                    skipped: false,
                },
                JobRead {
                    check: check("run:7", "test", Some("CI")),
                    job_id: Some(7),
                    annotations: Some(Ok(vec![])),
                    log: Some(Err(failed(crate::ErrorCode::Host))),
                    skipped: false,
                },
                JobRead {
                    check: check("run:8", "lint", Some("CI")),
                    job_id: Some(8),
                    annotations: None,
                    log: None,
                    skipped: true,
                },
            ];
            let (mut jobs, bytes, truncated) = crate::failures::build(reads, 32 * 1024);
            // NEX-386: green on the base with a collected push in the
            // range; not run on the base; running there, red below it,
            // with a range cut by a failed read; the base not read.
            {
                use crate::origin::{Base, BaseState, Finished, Push, Range};
                let at = |v: u32, c: char| Push {
                    version: Some(v),
                    head: Some(c.to_string().repeat(40)),
                    pushed_at_ms: Some(i64::from(v)),
                };
                let base = |state, finished, error| Base {
                    state,
                    oid: Some("b".repeat(40)),
                    read_at_ms: Some(8),
                    finished,
                    error,
                };
                let range = |last_green, between, complete, error| Range {
                    last_green,
                    first_red: Some(at(4, 'a')),
                    between,
                    complete,
                    error,
                };
                let collected = Push {
                    version: Some(3),
                    head: None,
                    pushed_at_ms: Some(3),
                };
                let origins = [
                    (
                        base(BaseState::Green, None, None),
                        range(Some(at(2, 'd')), vec![collected], true, None),
                    ),
                    (
                        base(BaseState::NotRun, None, None),
                        range(None, Vec::new(), true, None),
                    ),
                    (
                        base(
                            BaseState::Running,
                            Some(Finished {
                                state: BaseState::Red,
                                oid: "c".repeat(40),
                                behind: 2,
                            }),
                            None,
                        ),
                        range(
                            None,
                            Vec::new(),
                            false,
                            Some(failed(crate::ErrorCode::RateLimited)),
                        ),
                    ),
                    (
                        Base {
                            state: BaseState::Unknown,
                            oid: None,
                            read_at_ms: Some(8),
                            finished: None,
                            error: Some(failed(crate::ErrorCode::Network)),
                        },
                        Range {
                            last_green: None,
                            first_red: None,
                            between: Vec::new(),
                            complete: false,
                            error: Some(failed(crate::ErrorCode::Network)),
                        },
                    ),
                ];
                for (job, origin) in jobs.iter_mut().zip(origins) {
                    job.origin = Some(origin);
                }
            }
            let report = FailuresReport {
                author_login: None,
                author_association: None,
                pr_ref: PrRef {
                    host: Host::github_com(),
                    full_name: "o/r".into(),
                    number: 7,
                },
                pr_id: PrId {
                    host: Host::github_com(),
                    repo_db_id: 1,
                    number: 7,
                },
                head: Some("a".repeat(40)),
                checks_at_ms: Some(9),
                checks_complete: false,
                max_bytes: 32 * 1024,
                jobs,
                bytes,
                truncated,
                commits_read: false,
            };
            out.extend(failures_records("me@github.com", &report, 10, &vis));
        }
        // `pr threads` (NEX-81): a thread stored before step 28 (its
        // association and resolve right are not known) with a deleted
        // author and a body that hides markup. Its code hides a
        // variation-selector run and a bidi override (NEX-242): 3 hidden
        // characters. Its comment suggests code with the same (NEX-243):
        // 4 hidden characters, left out of `body`.
        {
            use crate::cache::{CommentRecord, ThreadRecord};
            let thread = ThreadRecord {
                node_id: "PRRT_1".into(),
                path: "src/lib.rs".into(),
                line: None,
                original_line: Some(9),
                start_line: None,
                diff_side: Some("RIGHT".into()),
                is_resolved: false,
                is_outdated: true,
                comments: vec![CommentRecord {
                    db_id: 11,
                    author_login: None,
                    author_kind: gic_proto::AuthorKind::Unknown,
                    body: "Fix this.\n<details>more</details>\n\n```suggestion\nfn a() {}\u{FE01}\u{FE02}\u{FE03}\nlet s = \"\u{202E}x\";\n```".into(),
                    created_at_ms: 4,
                    published_at_ms: Some(5),
                    diff_hunk:
                        "@@ -1,0 +1,2 @@\n+fn a() {}\u{FE01}\u{FE02}\n+let s = \"\u{202E}x\";"
                            .into(),
                    author_association: None,
                    state: None,
                    minimized: None,
                    minimized_reason: None,
                }],
                comments_total: 3,
                viewer_can_resolve: None,
                viewer_can_unresolve: None,
            };
            let shown = crate::threads::select(
                std::slice::from_ref(&thread),
                true,
                None,
                crate::threads::DEFAULT_MAX_BYTES,
            );
            out.extend(threads_records(
                "me@github.com",
                &view,
                &shown,
                (true, None, crate::threads::DEFAULT_MAX_BYTES),
                10,
                &vis,
            ));
        }
        // `watch pr` (NEX-81): meta, a state as stored, and each end.
        {
            use crate::watch::{Outcome, Plan, State, Until};
            let plan = Plan {
                until: Until::Checks,
                interval_ms: 30_000,
                timeout_ms: 1_500_000,
            };
            out.push(watch_meta("me@github.com", &view, plan, 10, &vis));
            let trust = Trust::host_text(vis.of_id(view.summary.id.repo_db_id));
            out.push(watch_state(&State::of(&merged), 11, trust));
            // #881: one check runs, two wait to start, a commit status is
            // pending: `running` counts only the first.
            out.push(watch_state(
                &State {
                    pr_state: "open",
                    verdict: "blocked",
                    total: 5,
                    passed: 1,
                    running: 1,
                    queued: 2,
                    pending: 1,
                    not_finished: 4,
                    checks_complete: true,
                    waiting: Some(0),
                    required_open: Some((false, false)),
                    ..State::of(&merged)
                },
                12,
                trust,
            ));
            for outcome in [
                Outcome::Reached,
                Outcome::PrClosed,
                Outcome::PrMerged,
                Outcome::Timeout,
            ] {
                out.push(watch_end(Until::Review, outcome, 3, 60_000));
            }
            // `watch mine` (#670); its `change` records are the reader's.
            {
                use crate::session::mine::{Ages, Budget, Followed, Plan, State, Summary};
                let plan = Plan {
                    after: None,
                    interval_secs: 60,
                    timeout_ms: 28_800_000,
                    spent_ms: 0,
                };
                let start = |followed, error| WatchMineStart {
                    account: "me@github.com",
                    now_ms: 10,
                    plan: &plan,
                    cursor: Some(format!("v1.{}.42", "0".repeat(32))),
                    followed,
                    budget: Budget::of(plan.interval_secs, followed.map(|_| 100)),
                    follows_error: error,
                    trust: Trust::host_text(Confidentiality::Unknown),
                };
                let followed = Followed {
                    mine: 12,
                    chosen_prs: 3,
                    issues: 2,
                    held_out: Some(4),
                };
                out.push(watch_mine_meta(&start(Some(followed), None)));
                let broken = Some("cannot read the follow file");
                out.push(watch_mine_meta(&start(None, broken)));
                let ages = Ages {
                    mine_read_ms: Some(9),
                    world_read_ms: None,
                };
                for state in [
                    State::GitHub,
                    State::RateLimited(70),
                    State::ReposFailing(2),
                    State::DetailsFailing(3),
                ] {
                    out.push(watch_mine_state(state, ages, None, 11));
                }
                out.push(watch_mine_state(State::FollowFile, ages, broken, 11));
                out.push(watch_mine_end(&Summary {
                    outcome: "timeout",
                    events: 1,
                    syncs: 4,
                    elapsed_ms: 60_000,
                    next: Some(format!("v1.{}.43", "0".repeat(32))),
                }));
            }
        }
        // `ci` and `ci <PR>` (NEX-403): a failing PR whose checks are for
        // an older head and whose list GitHub cut, with one check of each
        // state and a replaced run; a running PR whose checks were never
        // read; a red branch, one green on a retry, and a queued PR.
        {
            use crate::cache::{CheckKind, CheckRecord, PrDetailView};
            use crate::ci::{BoardRow, BranchRow, CiBoard, QueueRow, RedSince};
            use gic_proto::CiState;
            let run = |id: u64, name: &str, status: &str, conclusion: Option<&str>| CheckRecord {
                app_id: None,
                is_required: None,
                key: format!("run:{id}"),
                kind: CheckKind::Run,
                name: name.into(),
                workflow: Some("CI\u{202e}".into()),
                event: Some("pull_request".into()),
                status: Some(status.into()),
                conclusion: conclusion.map(str::to_owned),
                started_at_ms: Some(4),
                completed_at_ms: conclusion.map(|_| 5),
                url: Some("https://github.com/o/r/actions/runs/1/job/9".into()),
                attempt: None,
                description: None,
            };
            let detail = PrDetailView {
                pending_review: None,
                asks: None,
                base_oid: None,
                ci_state: Some(Some(CiState::Failure)),
                fetched_at_ms: 9,
                pr_updated_at_ms: None,
                checks_at_ms: 8,
                head_sha: Some("b".repeat(40)),
                checks: vec![
                    run(1, "test", "COMPLETED", Some("SUCCESS")),
                    run(2, "test", "COMPLETED", Some("FAILURE")),
                    run(3, "lint", "IN_PROGRESS", None),
                    run(4, "docs", "COMPLETED", Some("SKIPPED")),
                    run(5, "e2e", "COMPLETED", Some("CANCELLED")),
                    run(6, "new", "COMPLETED", Some("SOMETHING_NEW")),
                    CheckRecord {
                        app_id: None,
                        is_required: None,
                        key: "status:S_1".into(),
                        kind: CheckKind::Status,
                        name: "ci/legacy".into(),
                        workflow: None,
                        event: None,
                        status: None,
                        conclusion: Some("SUCCESS".into()),
                        started_at_ms: Some(4),
                        completed_at_ms: None,
                        url: None,
                        attempt: None,
                        description: None,
                    },
                ],
                checks_total: 9,
                check_medians: Vec::new(),
                run_again: Vec::new(),
                events_known: true,
                merge: None,
                reviews: vec![],
                opinions: None,
                requested_reviewers: vec![],
                requested_total: 0,
                threads: vec![],
                threads_total: 0,
                thread_commits: Default::default(),
                merge_oid: None,
                stack_layers: None,
                conversation: None,
                life: None,
            };
            let mut failing = summary(7, true);
            let d = failing.details.as_mut().unwrap();
            (d.ci_state, d.ci_known, d.waiting) = (Some(CiState::Failure), true, Some(1));
            let mut red_tip = landed_row(
                PrLink::Pr(4),
                Release::Unknown,
                crate::landed::RevertLink::None,
            );
            red_tip.ci = Ci::Fail;
            red_tip.failed = vec!["CI".into()];
            red_tip.red = vec![RedWorkflow {
                name: "CI".into(),
                red_since: Some("d".repeat(40)),
                last_green: Some("e".repeat(40)),
                green_before: false,
                runs_from_ms: Some(1),
                changes: vec![],
                changes_total: 1,
                green_again: None,
                green_on_retry: None,
                still_red: true,
                first_red_at_ms: Some(3),
                last_run_ms: None,
                no_run_after: None,
                not_named_after: None,
            }];
            let mut retried_tip = landed_row(
                PrLink::None,
                Release::Unknown,
                crate::landed::RevertLink::None,
            );
            retried_tip.repo = "o/s".into();
            retried_tip.passed_on_retry = vec!["CI".into()];
            let board = CiBoard {
                mine: vec![
                    BoardRow {
                        pr: failing.clone(),
                        ci: CiState::Failure,
                        detail: Some(detail.clone()),
                    },
                    BoardRow {
                        pr: summary(8, true),
                        ci: CiState::Pending,
                        detail: None,
                    },
                ],
                mine_sync: Some(SyncStatus {
                    last_attempt_at_ms: 7,
                    last_synced_at_ms: Some(6),
                    last_synced_end_ms: Some(6),
                    complete: Some(false),
                    read_all: Some(true),
                    total: Some(5),
                    last_error: Some(SyncError {
                        code: "rate_limited".into(),
                        message: "limit".into(),
                    }),
                    hidden: None,
                    next_allowed_at_ms: None,
                    waiting_error: None,
                    asks_error: None,
                    since_error: None,
                    links_error: None,
                }),
                mine_total: 4,
                mine_unknown: 1,
                red: vec![BranchRow {
                    tip: red_tip,
                    newer: 1,
                    red_since: RedSince::Commit {
                        oid: "d".repeat(40),
                        at_ms: Some(3),
                    },
                }],
                retried: vec![BranchRow {
                    tip: retried_tip,
                    newer: 0,
                    red_since: RedSince::Unknown,
                }],
                branches: 3,
                branches_unknown: 1,
                quiet: Vec::new(),
                landed_synced_at_ms: Some(5),
                branch_synced_at_ms: [("o/r".to_owned(), Some(6)), ("o/s".to_owned(), None)].into(),
                failing_repos: 1,
                unsynced_repos: 2,
                queue: vec![QueueRow {
                    pr: summary(9, true),
                    entry: QueueEntry {
                        position: 2,
                        state: "AWAITING_CHECKS".into(),
                        eta_secs: Some(600),
                    },
                    read_at_ms: 8,
                }],
                outside: 0,
                mine_outside: 0,
            };
            out.extend(ci_board_records("me@github.com", &board, 10, &vis, None));
            for needs_look in [false, true] {
                out.extend(ci_checks_records(
                    "me@github.com",
                    &failing,
                    &detail,
                    needs_look,
                    10,
                    &vis,
                ));
            }
        }
        // `xray pr` (NEX-33): a commit with an open thread and an unknown
        // file count, one with none, a gone commit, and a thread stored
        // before gic read thread commits. The list is for the PR's head;
        // then the PR has a newer head: the commit 9 is not known, never
        // gone (`old_list`).
        {
            use crate::cache::{PrDetailView, ThreadRecord};
            use crate::xray::{Commit, CommitList, Stored};
            let thread = |id: &str, resolved: bool| ThreadRecord {
                node_id: id.into(),
                path: "src/lib.rs".into(),
                line: Some(3),
                original_line: Some(3),
                start_line: None,
                diff_side: Some("RIGHT".into()),
                is_resolved: resolved,
                is_outdated: false,
                comments: vec![],
                comments_total: 1,
                viewer_can_resolve: None,
                viewer_can_unresolve: None,
            };
            let mut with = view.clone();
            with.detail = Some(PrDetailView {
                pending_review: None,
                asks: None,
                base_oid: None,
                ci_state: None,
                fetched_at_ms: 9,
                pr_updated_at_ms: None,
                checks_at_ms: 9,
                head_sha: None,
                checks: vec![],
                checks_total: 0,
                check_medians: Vec::new(),
                run_again: Vec::new(),
                events_known: true,
                merge: None,
                reviews: vec![],
                opinions: None,
                requested_reviewers: vec![],
                requested_total: 0,
                threads: vec![
                    thread("PRRT_a", false),
                    thread("PRRT_gone", true),
                    thread("PRRT_old", false),
                ],
                threads_total: 4,
                thread_commits: [
                    ("PRRT_a".to_owned(), Some("a".repeat(40))),
                    ("PRRT_gone".to_owned(), Some("9".repeat(40))),
                ]
                .into(),
                merge_oid: None,
                stack_layers: None,
                conversation: None,
                life: None,
            });
            let commit = |c: char, files: Option<u64>| Commit {
                oid: c.to_string().repeat(40),
                headline: "Fix\u{202e} the lock".into(),
                author_name: Some("Lena".into()),
                author_login: (c == 'a').then(|| "lena".into()),
                authored_at_ms: Some(2),
                committed_at_ms: 3,
                additions: 4,
                deletions: 5,
                changed_files: files,
                facts: None,
            };
            let stored = Stored {
                left: Default::default(),
                steps: Default::default(),
                commits: Some(CommitList {
                    head_oid: "b".repeat(40),
                    commits: vec![commit('a', None), commit('b', Some(2))],
                    total: 2,
                    fetched_at_ms: 8,
                    versions: None,
                }),
                files: Default::default(),
                versions: None,
            };
            let at_head = |head: char| {
                let mut v = with.clone();
                v.summary.details = summary(8, true).details;
                if let Some(d) = v.summary.details.as_mut() {
                    d.head_sha = Some(head.to_string().repeat(40));
                }
                v
            };
            let all = (None, None);
            out.extend(
                xray_records("me@github.com", &at_head('b'), &stored, all, 10, &vis).unwrap(),
            );
            let newer =
                xray_records("me@github.com", &at_head('c'), &stored, all, 10, &vis).unwrap();
            out.extend(newer.into_iter().filter(|r| r["type"] != "commit"));
            // NEX-382: the same head and a new base (a retarget with no
            // push): the list is not current, and the commit 9 is not
            // known, never gone. With the list's own base, it is current;
            // also a list read after the detail (at 10, the detail at 9),
            // which names the newer base.
            for (detail_base, list_at, current) in
                [('e', 8, false), ('f', 8, true), ('e', 10, true)]
            {
                let mut v = at_head('b');
                v.detail.as_mut().unwrap().base_oid = Some(detail_base.to_string().repeat(40));
                let mut read = stored.clone();
                read.commits.as_mut().unwrap().fetched_at_ms = list_at;
                read.commits.as_mut().unwrap().versions = Some(crate::xray::versions::Facts {
                    base_oid: "f".repeat(40),
                    base_ref: None,
                    opened_at_ms: 1,
                    events: Vec::new(),
                    events_listed: 0,
                    events_total: 0,
                    reviews: Vec::new(),
                    reviews_listed: 0,
                    reviews_total: 0,
                });
                let records = xray_records("me@github.com", &v, &read, all, 10, &vis).unwrap();
                assert_eq!(
                    records[0]["commits_current"], current,
                    "{detail_base} {list_at}"
                );
                let kinds: Vec<_> = records
                    .iter()
                    .filter(|r| r["type"] == "gone" || r["why"] == "old_list")
                    .map(|r| r["type"].as_str().unwrap().to_owned())
                    .collect();
                let want = if current { "gone" } else { "not_known" };
                assert_eq!(kinds, [want], "{detail_base} {list_at}");
            }
            // A page of one commit, then the rest with `gone` and
            // `not_known` (NEX-228).
            let first = xray_records(
                "me@github.com",
                &at_head('b'),
                &stored,
                (None, Some(1)),
                10,
                &vis,
            )
            .unwrap();
            let next = crate::xray::Cursor::parse(first.last().unwrap()["next"].as_str().unwrap())
                .unwrap();
            let rest = xray_records(
                "me@github.com",
                &at_head('b'),
                &stored,
                (Some(&next), Some(1)),
                10,
                &vis,
            )
            .unwrap();
            out.extend(first);
            out.extend(rest);
            // NEX-233: versions. A force push replaced 9 (pending when
            // replaced) with a, reviewed by ann; b came from a push gic
            // cannot see: a group after v2, with CI. My review was on a.
            // Page one holds v1 and v2 before commit a; page two the group.
            {
                use crate::xray::versions::{
                    CiState, EventKind, Facts, MyReview, Review, ReviewState, TimelineEvent,
                };
                let mut list = stored.commits.clone().unwrap();
                for (i, c) in list.commits.iter_mut().enumerate() {
                    c.facts = Some(crate::xray::CommitFacts {
                        ci: (i == 1).then_some(CiState::Failure),
                        parent_count: 1,
                        first_parent: (i == 1).then(|| "a".repeat(40)),
                    });
                }
                let facts = Facts {
                    base_oid: "0".repeat(40),
                    base_ref: None,
                    opened_at_ms: 1,
                    events: vec![TimelineEvent {
                        id: "HRFPE_1".into(),
                        kind: EventKind::HeadForcePush,
                        at_ms: 4,
                        actor: Some("lena\u{202e}".into()),
                        before: Some("9".repeat(40)),
                        before_headline: Some("First try".into()),
                        before_ci: Some(CiState::Pending),
                        after: Some("a".repeat(40)),
                        after_ci: None,
                        from_ref: None,
                        to_ref: None,
                        automatic: false,
                    }],
                    events_listed: 1,
                    events_total: 1,
                    reviews: vec![Review {
                        id: "PRR_1".into(),
                        author: Some("ann".into()),
                        state: ReviewState::Approved,
                        submitted_at_ms: Some(5),
                        commit: Some("a".repeat(40)),
                    }],
                    reviews_listed: 1,
                    reviews_total: 1,
                };
                let mine = MyReview::At {
                    oid: "a".repeat(40),
                    at_ms: 5,
                };
                let versions = crate::xray::Versions::derive(&list, &facts, None, &mine);
                list.versions = Some(facts);
                let with_versions = Stored {
                    left: Default::default(),
                    steps: Default::default(),
                    commits: Some(list),
                    files: Default::default(),
                    versions: Some(versions),
                };
                let page = (None, Some(1));
                let first = xray_records(
                    "me@github.com",
                    &at_head('b'),
                    &with_versions,
                    page,
                    10,
                    &vis,
                )
                .unwrap();
                let next =
                    crate::xray::Cursor::parse(first.last().unwrap()["next"].as_str().unwrap())
                        .unwrap();
                let rest = xray_records(
                    "me@github.com",
                    &at_head('b'),
                    &with_versions,
                    (Some(&next), Some(1)),
                    10,
                    &vis,
                )
                .unwrap();
                let kinds: Vec<&str> = first
                    .iter()
                    .chain(&rest)
                    .map(|r| r["type"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    kinds,
                    [
                        "meta",
                        "version",
                        "version",
                        "commit",
                        "end",
                        "meta",
                        "version",
                        "commit",
                        "gone",
                        "not_known",
                        "end"
                    ]
                );
                out.extend(first);
                out.extend(rest);
            }
            let none = Stored::default();
            let err = xray_records("me@github.com", &with, &none, all, 10, &vis).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::NotFound);
        }
        // One line per record, as `--ndjson` prints them: the bytes count.
        let lines: Vec<String> = out.iter().map(Value::to_string).collect();
        insta::assert_snapshot!(lines.join("\n"));
    }
}
