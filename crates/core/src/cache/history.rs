//! What the history file takes from the cache (ADR 0037): one repo's
//! landed commits as the landed feed reads them, the first attempts of
//! their push runs, and the hours read whole. The history thread runs it
//! on its own read-only connection (`connect`), never on the cache's
//! threads: a view never waits behind it.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use super::read;
use crate::history_file::{First, Landing, RepoRows};
use crate::landed::{Actions, Placement, RevertLink, RevertState, RunList};
use crate::main_ci_time::{FirstAttempts, PushRun};
use crate::{Error, Result};

/// A read-only connection to the cache at `path`. It never creates the
/// file: with no cache there is nothing to keep.
pub(crate) fn connect(path: &Path) -> Result<Connection> {
    if !path.exists() {
        return Err(Error::not_cached(
            "there is no local cache for this account yet",
        ));
    }
    super::connect_reader(path)
}

/// The repos with a landed sync that ended well at least once.
pub(crate) fn repos(conn: &Connection) -> Result<Vec<u64>> {
    conn.prepare_cached(
        "SELECT repo_db_id FROM landed_sync WHERE last_success_ms IS NOT NULL ORDER BY 1",
    )
    .and_then(|mut s| {
        s.query_map([], |r| r.get::<_, i64>(0))?
            .map(|r| r.map(i64::unsigned_abs))
            .collect::<rusqlite::Result<Vec<_>>>()
    })
    .map_err(|e| Error::cache("read the repos for the history file", e))
}

/// Repo `repo_db_id`'s rows for the history file, as of `now_ms`: its
/// landed commits in `landed::REACH` (at most `MAX_FEED_LIMIT`, the
/// newest), and the hours of that window read whole. `None`: the repo has
/// no landed sync that ended well.
pub(crate) fn rows(conn: &Connection, repo_db_id: u64, now_ms: i64) -> Result<Option<RepoRows>> {
    rows_up_to(conn, repo_db_id, now_ms, crate::landed::MAX_FEED_LIMIT)
}

/// `rows`, with at most `limit` landed commits, the newest. When the
/// limit cuts the feed, only the hours after the oldest commit's hour
/// are read whole here: the commits of the hours before are not in the
/// rows, so those hours stay unknown.
pub(super) fn rows_up_to(
    conn: &Connection,
    repo_db_id: u64,
    now_ms: i64,
    limit: usize,
) -> Result<Option<RepoRows>> {
    let repo = super::write::to_i64(repo_db_id, "repo ID")?;
    let name: Option<String> = conn
        .prepare_cached(
            "SELECT r.full_name FROM landed_sync s JOIN repos r ON r.repo_db_id = s.repo_db_id
             WHERE s.repo_db_id = ?1 AND s.last_success_ms IS NOT NULL",
        )
        .and_then(|mut s| s.query_row([repo], |r| r.get(0)).optional())
        .map_err(|e| Error::cache("read a repo for the history file", e))?;
    let Some(name) = name else {
        return Ok(None);
    };
    let reach = crate::landed::REACH;
    let since_ms = now_ms - i64::try_from(reach.as_millis()).unwrap_or(i64::MAX);
    let filter = crate::landed::Filter {
        repo: Some(name),
        since: crate::events::Since::Ago(reach),
        limit,
    };
    let window = read::Window {
        since_ms: Some(since_ms),
        after: None,
        marks: BTreeMap::new(),
        now_ms,
        people: None,
    };
    let feed = read::landed_feed(conn, &filter, &window, &[repo_db_id], limit, true)?;
    let (runs, list) = match read::push_runs(conn, repo_db_id)? {
        Some((runs, list)) => (runs, Some(list)),
        None => (Vec::new(), None),
    };
    let mut by_commit: HashMap<&str, Vec<&PushRun>> = HashMap::new();
    for r in &runs {
        by_commit.entry(r.head_sha.as_str()).or_default().push(r);
    }
    let landed_at: HashMap<&str, i64> = feed
        .rows
        .iter()
        .map(|r| (r.oid.as_str(), r.landed_at_ms))
        .collect();
    let landings = feed
        .rows
        .iter()
        .filter(|r| r.repo_db_id == repo_db_id)
        .map(|r| {
            let own = by_commit.get(r.oid.as_str());
            let first = match (&r.ci_on, own, list) {
                (Some(_), _, _) => First::PushTip,
                (None, Some(own), Some(list)) => {
                    let push = RunList {
                        start_ms: list.start_ms,
                        read_ms: list.read_ms,
                    };
                    match FirstAttempts::of(own, push, list.retention, now_ms) {
                        FirstAttempts::Running => ran(Actions::Running),
                        FirstAttempts::NotSeen => First::NotSeen,
                        FirstAttempts::Ran(t) => First::Ran {
                            actions: t.actions,
                            took_ms: t.took_ms,
                            ended_at_ms: t.ended_at_ms,
                            queued_ms: t.queued_ms,
                        },
                    }
                }
                // No push run of its own in the window. The feed's rule
                // counts runs of every event but the merge queue's: only
                // the reasons it gives with no such run at all hold for
                // the push runs too. A run of another event (a scheduled
                // or a code scanning run) says nothing of a push run, so
                // the rest are not known, never its green or failed.
                _ => ran(match r.timing_at(now_ms).actions {
                    a @ (Actions::None
                    | Actions::NotReached
                    | Actions::NotSettled
                    | Actions::Queue
                    | Actions::Expired) => a,
                    _ => Actions::NoTime,
                }),
            };
            let attempts = own.and_then(|runs| runs.iter().map(|r| r.attempt).max());
            let placement = Placement::of(r.revert, &r.release);
            let reverted_at_ms = match &r.reverted_by {
                RevertLink::Commit { oid, .. } => landed_at.get(oid.as_str()).copied(),
                RevertLink::None | RevertLink::Unknown => None,
            };
            Landing {
                repo_db_id,
                oid: r.oid.clone(),
                landed_at_ms: r.landed_at_ms,
                kind: r.kind.clone(),
                position: r.position,
                pr: r.pr,
                author_kind: r.pr_facts.as_ref().map(|f| f.author_kind),
                // As the feed shows it: "no runs" on a commit older than
                // its repo keeps CI history is not known (NEX-75).
                ci: r.ci_at(now_ms),
                ci_on_tip: r.ci_on.is_some(),
                first,
                attempts,
                ship: placement.key(),
                prerelease: r.ship_prerelease(),
                released_at_ms: r.released_after_ms.map(|after| r.landed_at_ms + after),
                reverted_at_ms,
                drop_revert: drop_revert(r.revert, &r.reverted_by, &placement, r.seq.is_some()),
                // Off the chain with no rewrite: not known (#987).
                gone: match (r.rewritten, r.seq) {
                    (true, _) => Some(true),
                    (false, Some(_)) => Some(false),
                    (false, None) => None,
                },
            }
        })
        .collect();
    // The feed is newest first: a cut one holds every commit after its
    // oldest's hour, and maybe not all of that hour's.
    let cut_before = (feed.rows.len() >= limit)
        .then(|| feed.rows.iter().map(|r| r.landed_at_ms).min())
        .flatten()
        .map(|oldest| oldest.div_euclid(crate::landed::HOUR_MS) + 1);
    let mut hours_read = hours_read(&feed);
    if let Some(from) = cut_before {
        hours_read.retain(|h| *h >= from);
    }
    Ok(Some(RepoRows {
        repo_db_id,
        landings,
        hours_read,
    }))
}

/// Whether new facts put a stored revert of a change in doubt (#987).
/// They can only where the stored chain holds the change (`on_chain`): it
/// then holds every commit after it, and so each revert. Then no commit
/// that reverts it is a fact, where its place is known, and "whether a
/// later commit undid it is not known" is a new commit's doubt. Off the
/// chain, both can mean that the cache lost the revert: a repo with no
/// releases has a known place there too.
fn drop_revert(
    revert: RevertState,
    by: &RevertLink,
    placement: &Placement,
    on_chain: bool,
) -> bool {
    match revert {
        RevertState::RevertReverted => true,
        RevertState::UndoneNotKnown => on_chain,
        _ => on_chain && *by == RevertLink::None && placement.unknown().is_none(),
    }
}

/// A first attempt with no time.
fn ran(actions: Actions) -> First {
    First::Ran {
        actions,
        took_ms: None,
        ended_at_ms: None,
        queued_ms: None,
    }
}

/// The hours of the feed's window that were read whole (NEX-262's rule).
/// The first and the newest hour are left out: the window cuts the first,
/// and the newest can still get landings.
fn hours_read(feed: &crate::landed::Feed) -> Vec<i64> {
    let Some(facts) = &feed.facts else {
        return Vec::new();
    };
    let hours = &facts.hours;
    let first = hours.first_ms.div_euclid(crate::landed::HOUR_MS);
    let n = hours.hours.len();
    hours
        .hours
        .iter()
        .enumerate()
        .filter(|(i, h)| *i > 0 && *i + 1 < n && h.read)
        .map(|(i, _)| first + i as i64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landed::{PrLink, Release};

    /// #987: only new facts take a stored revert from the history, never
    /// a fact the cache lost.
    #[test]
    fn a_revert_is_dropped_only_on_new_facts() {
        let by = RevertLink::Commit {
            oid: "a".repeat(40),
            pr: PrLink::None,
        };
        let drops = |revert: RevertState, by: &RevertLink, release: Release, on_chain: bool| {
            drop_revert(revert, by, &Placement::of(revert, &release), on_chain)
        };
        let none = RevertLink::None;
        // Nothing reverts it, and the chain holds every commit after it.
        assert!(drops(RevertState::None, &none, Release::NotYet, true));
        assert!(drops(RevertState::None, &none, Release::NoReleases, true));
        // Off the chain so may its revert be, also with no releases.
        assert!(!drops(RevertState::None, &none, Release::Unknown, false));
        assert!(!drops(RevertState::None, &none, Release::NoReleases, false));
        // A message not read could name it.
        let unread = RevertLink::Unknown;
        assert!(!drops(RevertState::None, &unread, Release::NotYet, true));
        // The revert stands, or was itself reverted.
        assert!(!drops(RevertState::Reverted, &by, Release::NotYet, true));
        assert!(drops(
            RevertState::RevertReverted,
            &by,
            Release::NotYet,
            true
        ));
        // A new commit may have undone it, or the chain lost it.
        let undone = RevertState::UndoneNotKnown;
        assert!(drops(undone, &by, Release::NotYet, true));
        assert!(!drops(undone, &by, Release::Unknown, false));
    }
}
