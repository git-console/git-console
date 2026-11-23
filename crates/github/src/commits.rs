//! A PR's commits and one commit's files, for `:xray pr` (NEX-33).
//!
//! Commits: one GraphQL query per 100, by the PR's node ID; GitHub lists
//! at most 250. Measured on ratatui/ratatui#1997 (2026-10-23): 1 point,
//! 0.8 s for 8 commits. Every page names the PR's head and the count: a
//! push while the pages are read fails the read instead of mixing two
//! lists. A commit's files: REST `commits/{sha}`, 300 files a page, at
//! most 3,000 (GitHub's cap).
//!
//! Versions (NEX-233): each commit's CI rollup and parents, and on the
//! first page only (`$first`) the PR's base, its creation, its force
//! pushes and base changes, and its newest 100 reviews: one snapshot,
//! one head check. Timed 2026-10-24, 8 interleaved runs, medians (with
//! `gh`'s own start): first page 2.16 s against 1.68 s before on a
//! 797-commit nixpkgs PR (3 pages: 6.3 s against 4.8 s), 1.61 s against
//! 1.40 s on a 566-commit kubernetes PR, 0.74 s against 0.59 s on
//! ratatui#1997. `timelineItems.totalCount` ignores `itemTypes`: the
//! count of the kinds asked is `filteredCount`.

use ngt_core::diff::FileStatus;
use ngt_core::xray::versions::{CiState, EventKind, Facts, Review, ReviewState, TimelineEvent};
use ngt_core::xray::{
    COMMIT_FILE_PAGES, COMMIT_PAGE, Commit, CommitFacts, CommitFile, CommitFiles, CommitList,
    LineCounts, MAX_COMMIT_FILES, MAX_COMMITS,
};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::since::is_oid;
use crate::time::parse_ms;

pub const QUERY: &str = include_str!("commits.graphql");

#[derive(Debug, Deserialize)]
pub(crate) struct Data {
    node: Option<Node>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    head_ref_oid: Option<String>,
    commits: Option<Page>,
    // First page only.
    base_ref_oid: Option<String>,
    base_ref_name: Option<String>,
    created_at: Option<String>,
    timeline_items: Option<Timeline>,
    reviews: Option<Reviews>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    filtered_count: u64,
    nodes: Vec<Option<TimelineNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimelineNode {
    #[serde(rename = "__typename")]
    typename: String,
    id: String,
    created_at: String,
    actor: Option<User>,
    before_commit: Option<EventCommit>,
    after_commit: Option<EventCommit>,
    // A base change by hand only.
    previous_ref_name: Option<String>,
    current_ref_name: Option<String>,
    // GitHub's own base change only.
    old_base: Option<String>,
    new_base: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventCommit {
    oid: String,
    message_headline: Option<String>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviews {
    total_count: u64,
    nodes: Vec<Option<ReviewNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    id: String,
    state: String,
    submitted_at: Option<String>,
    author: Option<User>,
    commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parents {
    total_count: u64,
    nodes: Vec<Option<Oid>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    total_count: u64,
    page_info: PageInfo,
    nodes: Vec<Option<CommitNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: GqlCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCommit {
    oid: String,
    message_headline: String,
    committed_date: String,
    authored_date: Option<String>,
    additions: u64,
    deletions: u64,
    changed_files_if_available: Option<u64>,
    author: Option<GitActor>,
    parents: Option<Parents>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct GitActor {
    name: Option<String>,
    user: Option<User>,
}

#[derive(Debug, Deserialize)]
struct User {
    login: String,
}

/// One page as read: the head it names, GitHub's count, the commits, the
/// cursor of the next page, and on the first page what it tells about
/// versions.
#[derive(Debug)]
struct Read {
    head: String,
    total: u64,
    commits: Vec<Commit>,
    next: Option<String>,
    versions: Option<Facts>,
}

fn bad(client_host: &str, what: &str) -> Error {
    Error::Host {
        host: client_host.to_owned(),
        message: format!("the commit list answer has no valid {what}"),
    }
}

/// An oid GitHub gave, checked and in lower case.
fn oid(host: &str, oid: &str, what: &str) -> Result<String> {
    if is_oid(oid) {
        Ok(oid.to_ascii_lowercase())
    } else {
        Err(bad(host, what))
    }
}

/// A login, or `None` for an empty one.
fn login(user: Option<User>) -> Option<String> {
    user.map(|u| u.login).filter(|l| !l.is_empty())
}

/// GitHub's rollup state; a word ngt does not know is not known.
fn ci(rollup: Option<Rollup>) -> Option<CiState> {
    rollup.and_then(|r| CiState::parse(&r.state))
}

/// What the first page tells about versions (NEX-233). Each part was
/// asked for: a missing one fails the read.
fn read_versions(
    host: &str,
    base: Option<String>,
    base_ref: Option<String>,
    created: Option<String>,
    timeline: Option<Timeline>,
    reviews: Option<Reviews>,
) -> Result<Facts> {
    let base_oid = oid(host, base.as_deref().unwrap_or_default(), "base commit")?;
    let opened_at_ms = created
        .as_deref()
        .and_then(parse_ms)
        .ok_or_else(|| bad(host, "creation time"))?;
    let timeline = timeline.ok_or_else(|| bad(host, "timeline"))?;
    let mut events = Vec::with_capacity(timeline.nodes.len());
    let events_listed = timeline.nodes.len() as u64;
    for n in timeline.nodes {
        let n = n.ok_or_else(|| bad(host, "timeline event"))?;
        let automatic = n.typename == "AutomaticBaseChangeSucceededEvent";
        let kind = match n.typename.as_str() {
            "HeadRefForcePushedEvent" => EventKind::HeadForcePush,
            "BaseRefChangedEvent" | "AutomaticBaseChangeSucceededEvent" => EventKind::BaseChange,
            "BaseRefForcePushedEvent" => EventKind::BaseForcePush,
            _ => return Err(bad(host, "timeline event kind")),
        };
        if n.id.is_empty() {
            return Err(bad(host, "timeline event ID"));
        }
        let at_ms = parse_ms(&n.created_at).ok_or_else(|| bad(host, "timeline event time"))?;
        let head = kind == EventKind::HeadForcePush;
        let (before, before_headline, before_ci) = match n.before_commit {
            Some(c) => (
                Some(oid(host, &c.oid, "force-push commit")?),
                c.message_headline.filter(|_| head),
                ci(c.status_check_rollup).filter(|_| head),
            ),
            None => (None, None, None),
        };
        let (after, after_ci) = match n.after_commit {
            Some(c) => (
                Some(oid(host, &c.oid, "force-push commit")?),
                ci(c.status_check_rollup).filter(|_| head),
            ),
            None => (None, None),
        };
        // A branch name GitHub leaves out or empties is not known
        // (NEX-401).
        let base = kind == EventKind::BaseChange;
        let named = |n: Option<String>| n.filter(|n| base && !n.is_empty());
        events.push(TimelineEvent {
            id: n.id,
            kind,
            at_ms,
            actor: login(n.actor),
            before,
            before_headline,
            before_ci,
            after,
            after_ci,
            from_ref: named(n.previous_ref_name.or(n.old_base)),
            to_ref: named(n.current_ref_name.or(n.new_base)),
            automatic,
        });
    }
    let reviews = reviews.ok_or_else(|| bad(host, "reviews"))?;
    let reviews_listed = reviews.nodes.len() as u64;
    let mut kept = Vec::with_capacity(reviews.nodes.len());
    for r in reviews.nodes {
        let r = r.ok_or_else(|| bad(host, "review"))?;
        // A draft is not given yet; a state new to ngt says nothing.
        let Some(state) = ReviewState::parse(&r.state) else {
            continue;
        };
        if r.id.is_empty() {
            return Err(bad(host, "review ID"));
        }
        kept.push(Review {
            id: r.id,
            author: login(r.author),
            state,
            submitted_at_ms: r.submitted_at.as_deref().and_then(parse_ms),
            commit: r
                .commit
                .map(|c| oid(host, &c.oid, "review commit"))
                .transpose()?,
        });
    }
    Ok(Facts {
        base_oid,
        // Host text; empty or left out: not known (NEX-427).
        base_ref: base_ref.filter(|n| !n.is_empty()),
        opened_at_ms,
        events_listed,
        events_total: timeline.filtered_count.max(events_listed),
        events,
        reviews: kept,
        reviews_listed,
        reviews_total: reviews.total_count.max(reviews_listed),
    })
}

fn read_page(host: &str, data: Data, first: bool) -> Result<Read> {
    let node = data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.typename != "PullRequest" {
        return Err(bad(host, "pull request"));
    }
    let head = node
        .head_ref_oid
        .filter(|h| is_oid(h))
        .ok_or_else(|| bad(host, "head commit"))?
        .to_ascii_lowercase();
    let page = node.commits.ok_or_else(|| bad(host, "commits"))?;
    let mut commits = Vec::with_capacity(page.nodes.len());
    for n in page.nodes {
        // A commit GitHub left out would shift every later one: the
        // read fails, the stored list stays.
        let c = n.ok_or_else(|| bad(host, "commit"))?.commit;
        if !is_oid(&c.oid) {
            return Err(bad(host, "commit oid"));
        }
        let committed = parse_ms(&c.committed_date).ok_or_else(|| bad(host, "commit time"))?;
        let authored = c.authored_date.as_deref().and_then(parse_ms);
        let (name, author_login) = match c.author {
            Some(a) => (a.name, login(a.user)),
            None => (None, None),
        };
        let parents = c.parents.ok_or_else(|| bad(host, "commit parents"))?;
        let first_parent = match parents.nodes.first() {
            Some(Some(p)) => Some(oid(host, &p.oid, "parent commit")?),
            Some(None) => return Err(bad(host, "parent commit")),
            None if parents.total_count > 0 => return Err(bad(host, "parent commit")),
            None => None,
        };
        commits.push(Commit {
            oid: c.oid.to_ascii_lowercase(),
            headline: c.message_headline,
            author_name: name,
            author_login,
            authored_at_ms: authored,
            committed_at_ms: committed,
            additions: c.additions,
            deletions: c.deletions,
            changed_files: c.changed_files_if_available,
            facts: Some(CommitFacts {
                ci: ci(c.status_check_rollup),
                parent_count: parents.total_count,
                first_parent,
            }),
        });
    }
    let next = match (page.page_info.has_next_page, page.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(c)) if !c.is_empty() => Some(c),
        (true, _) => return Err(bad(host, "next-page cursor")),
    };
    let versions = if first {
        Some(read_versions(
            host,
            node.base_ref_oid,
            node.base_ref_name,
            node.created_at,
            node.timeline_items,
            node.reviews,
        )?)
    } else {
        None
    };
    Ok(Read {
        head,
        total: page.total_count,
        commits,
        next,
        versions,
    })
}

/// Every page of a PR's commits, oldest first, up to `MAX_COMMITS`.
pub async fn pr_commits(client: &Client, node_id: &str, started_ms: i64) -> Result<CommitList> {
    let host = client.host().to_string();
    let mut list: Option<CommitList> = None;
    let mut after: Option<String> = None;
    for _ in 0..MAX_COMMITS.div_ceil(COMMIT_PAGE) {
        let first = list.is_none();
        let answer = client
            .graphql::<Data>(
                QUERY,
                serde_json::json!({ "id": node_id, "after": after, "first": first }),
            )
            .await?;
        let mut page = read_page(&host, answer.data, first)?;
        let l = list.get_or_insert_with(|| CommitList {
            head_oid: page.head.clone(),
            commits: Vec::new(),
            total: page.total,
            fetched_at_ms: started_ms,
            versions: page.versions.take(),
        });
        if l.head_oid != page.head || l.total != page.total {
            return Err(Error::Host {
                host,
                message: "the PR changed while its commits were read; try again".into(),
            });
        }
        l.commits.extend(page.commits);
        match page.next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    let list = list.ok_or_else(|| bad(&host, "commits"))?;
    if list.commits.len() as u64 > list.total {
        return Err(bad(&host, "commit count"));
    }
    Ok(list)
}

/// The list of one recorded answer of one page (`{"data": …}`), for
/// tests that store real answers in a cache.
pub fn from_answer(answer: &str, started_ms: i64) -> Result<CommitList> {
    let v: serde_json::Value =
        serde_json::from_str(answer).map_err(|e| Error::Internal(format!("not JSON: {e}")))?;
    let data: Data = serde_json::from_value(v["data"].clone())
        .map_err(|e| Error::Internal(format!("not a commit-list answer: {e}")))?;
    let page = read_page("github.com", data, true)?;
    Ok(CommitList {
        head_oid: page.head,
        commits: page.commits,
        total: page.total,
        fetched_at_ms: started_ms,
        versions: page.versions,
    })
}

#[derive(Debug, Deserialize)]
struct RestCommit {
    sha: String,
    files: Option<Vec<RestFile>>,
}

#[derive(Debug, Deserialize)]
struct RestFile {
    filename: String,
    status: String,
    additions: u64,
    deletions: u64,
    previous_filename: Option<String>,
    /// GitHub's patch, kept for commit steps (NEX-258); none for a binary
    /// or a diff too large to show.
    patch: Option<String>,
}

/// The files of one commit: every page, up to GitHub's cap. A list that
/// reaches the cap is cut: GitHub may stop there without saying so.
pub async fn commit_files(
    client: &Client,
    full_name: &str,
    oid: &str,
    started_ms: i64,
) -> Result<CommitFiles> {
    let name = crate::files::checked_name(full_name)?;
    if !is_oid(oid) {
        return Err(Error::Internal(format!("`{oid}` is not a commit oid")));
    }
    let host = client.host().to_string();
    let mut files = Vec::new();
    let mut complete = false;
    for page in 1..=COMMIT_FILE_PAGES {
        let (commit, next) = client
            .rest_get::<RestCommit>(&format!("/repos/{name}/commits/{oid}?page={page}"))
            .await?;
        if !commit.sha.eq_ignore_ascii_case(oid) {
            return Err(Error::Host {
                host,
                message: "GitHub answered with another commit".into(),
            });
        }
        let batch = commit.files.ok_or_else(|| Error::Host {
            host: host.clone(),
            message: "the commit answer has no file list".into(),
        })?;
        files.extend(batch.into_iter().map(|f| {
            let counted = crate::compare::counted(f.patch.is_some(), f.additions, f.deletions);
            CommitFile {
                lines: counted.then_some(LineCounts {
                    additions: f.additions,
                    deletions: f.deletions,
                }),
                path: f.filename,
                previous_path: f.previous_filename.filter(|p| !p.is_empty()),
                status: FileStatus::parse(&f.status),
                patch: f.patch,
            }
        }));
        if !next {
            complete = true;
            break;
        }
    }
    if files.len() >= MAX_COMMIT_FILES {
        files.truncate(MAX_COMMIT_FILES);
        complete = false;
    }
    if files.iter().any(|f| f.path.is_empty()) {
        return Err(Error::Host {
            host,
            message: "the commit answer has a file without a name".into(),
        });
    }
    Ok(CommitFiles {
        files,
        complete,
        fetched_at_ms: started_ms,
        patches: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(json: &str) -> Data {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    /// ratatui/ratatui#1997 (2026-10-23): 8 commits, oldest first, each
    /// with its author, times, size and file count; the head is the last.
    #[test]
    fn a_real_commit_list_is_read() {
        let page = read_page(
            "github.com",
            data(include_str!(
                "../tests/fixtures/pr_commits_ratatui_1997.json"
            )),
            true,
        )
        .unwrap();
        assert_eq!((page.total, page.commits.len()), (8, 8));
        assert!(page.next.is_none());
        assert_eq!(
            page.head, "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d",
            "the PR's head"
        );
        assert_eq!(page.commits.last().unwrap().oid, page.head);
        let first = &page.commits[0];
        assert!(first.oid.starts_with("de5cbc7a"));
        assert_eq!(first.author_login.as_deref(), Some("quietpigeon"));
        assert_eq!(
            (first.additions, first.deletions, first.changed_files),
            (34, 0, Some(1))
        );
        assert!(first.authored_at_ms.is_some());
        assert!(page.commits.iter().all(|c| !c.headline.is_empty()));
        // NEX-233 (cut 2026-10-24): only the merge commit has CI; two
        // force pushes replaced 1673ecb and 9428c2a; reviews name
        // replaced and listed commits.
        let facts: Vec<_> = page
            .commits
            .iter()
            .map(|c| c.facts.clone().unwrap())
            .collect();
        assert_eq!(facts[7].ci, Some(CiState::Success));
        assert_eq!(facts[7].parent_count, 2);
        assert!(
            facts[..7]
                .iter()
                .all(|f| f.ci.is_none() && f.parent_count == 1)
        );
        assert_eq!(facts[1].first_parent.as_deref(), Some(first.oid.as_str()));
        let v = page.versions.unwrap();
        assert_eq!(v.base_oid, "2b0a044cedfc3f58c99ef8ac21f83d20432c2144");
        assert_eq!((v.events_listed, v.events_total), (2, 2));
        assert_eq!(v.force_pushes(), 2);
        let e = &v.events[0];
        assert!(e.before.as_deref().unwrap().starts_with("1673ecb"));
        assert!(e.after.as_deref().unwrap().starts_with("9428c2a"));
        assert_eq!(e.actor.as_deref(), Some("quietpigeon"));
        assert!(e.before_headline.is_some());
        assert_eq!((v.reviews.len(), v.reviews_total), (24, 24));
        assert!(
            v.reviews[0]
                .commit
                .as_deref()
                .unwrap()
                .starts_with("9428c2a")
        );
    }

    /// kubernetes#108639 (2022, cut 2026-10-24): GitHub collected every
    /// replaced commit: seven force pushes with `null` commits but the
    /// last `after`, and reviews with no commit. Read as not known.
    #[test]
    fn collected_commits_read_as_not_known() {
        let page = read_page(
            "github.com",
            data(include_str!("../tests/fixtures/pr_commits_k8s_108639.json")),
            true,
        )
        .unwrap();
        let v = page.versions.unwrap();
        assert_eq!(v.force_pushes(), 7);
        assert!(v.events.iter().all(|e| e.before.is_none()));
        assert_eq!(
            v.events.last().unwrap().after.as_deref(),
            Some(page.head.as_str())
        );
        assert!(v.reviews.iter().all(|r| r.commit.is_none()));
        assert_eq!(v.reviews.len(), 2);
    }

    /// j178/prek#3014 (NEX-401, NEX-428; cut 2026-11-17): four base
    /// changes, two by hand and two GitHub made when the base merged,
    /// each with the branches GitHub names, then a force push. A name it
    /// leaves out or empties is not known.
    #[test]
    fn prek_3014_names_the_branches_of_its_base_changes() {
        let text = include_str!("../tests/fixtures/pr_commits_prek_3014.json");
        let page = read_page("github.com", data(text), true).unwrap();
        let v = page.versions.unwrap();
        let shown: Vec<_> = v
            .events
            .iter()
            .map(|e| {
                (
                    e.kind,
                    e.from_ref.as_deref(),
                    e.to_ref.as_deref(),
                    e.automatic,
                )
            })
            .collect();
        let base = EventKind::BaseChange;
        assert_eq!(
            shown,
            [
                (base, Some("main"), Some("hook-impl"), false),
                (base, Some("hook-impl"), Some("main"), true),
                (base, Some("main"), Some("repo-url"), false),
                (base, Some("repo-url"), Some("main"), true),
                (EventKind::HeadForcePush, None, None, false),
            ]
        );
        assert_eq!((v.events_listed, v.events_total), (5, 5));
        let cut = text
            .replace(r#","previousRefName":"main""#, "")
            .replace(r#""currentRefName":"hook-impl""#, r#""currentRefName":"""#)
            .replace(r#","oldBase":"hook-impl""#, "")
            .replace(r#""newBase":"main""#, r#""newBase":"""#);
        let page = read_page("github.com", data(&cut), true).unwrap();
        let events = &page.versions.unwrap().events;
        for e in &events[..2] {
            assert_eq!((e.from_ref.as_deref(), e.to_ref.as_deref()), (None, None));
        }
    }

    /// A later page carries no versions part; a first page without one
    /// fails: it was asked for.
    #[test]
    fn only_the_first_page_carries_versions() {
        let text = include_str!("../tests/fixtures/pr_commits_cli_14781.json");
        let page = read_page("h", data(text), false).unwrap();
        assert!(page.versions.is_none());
        let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
        v["data"]["node"]
            .as_object_mut()
            .unwrap()
            .remove("timelineItems");
        let err = read_page("h", data(&v.to_string()), true).unwrap_err();
        assert!(err.to_string().contains("timeline"), "{err}");
    }

    /// A file count GitHub did not give is unknown, never 0; a commit
    /// without a linked user keeps its git name; a `null` commit fails
    /// the page.
    #[test]
    fn odd_commits_stay_unknown_or_fail() {
        let commit = |files: serde_json::Value, user: serde_json::Value| {
            serde_json::json!({ "commit": {
                "oid": "a".repeat(40), "messageHeadline": "x",
                "committedDate": "2026-10-01T10:00:00Z", "authoredDate": null,
                "additions": 1, "deletions": 2, "changedFilesIfAvailable": files,
                "author": { "name": "Lena", "user": user },
                "parents": { "totalCount": 0, "nodes": [] }, "statusCheckRollup": null } })
        };
        let answer = |nodes: Vec<serde_json::Value>| {
            serde_json::json!({ "data": { "node": {
                "__typename": "PullRequest", "headRefOid": "a".repeat(40),
                "commits": { "totalCount": nodes.len(),
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": nodes } } } })
            .to_string()
        };
        let page = read_page(
            "h",
            data(&answer(vec![commit(
                serde_json::Value::Null,
                serde_json::Value::Null,
            )])),
            false,
        )
        .unwrap();
        let c = &page.commits[0];
        assert_eq!(c.changed_files, None);
        assert_eq!(
            (c.author_name.as_deref(), c.author_login.as_deref()),
            (Some("Lena"), None)
        );
        assert_eq!(c.authored_at_ms, None);
        let err = read_page("h", data(&answer(vec![serde_json::Value::Null])), false).unwrap_err();
        assert!(err.to_string().contains("commit"), "{err}");
        let gone = read_page("h", data(r#"{"data":{"node":null}}"#), true).unwrap_err();
        assert_eq!(gone.code(), ngt_core::ErrorCode::NotFound);
    }
    /// A scratch cache that holds a real PR's detail.
    async fn cache_with(
        name: &str,
        detail: &str,
    ) -> (
        std::path::PathBuf,
        ngt_core::cache::Cache,
        ngt_proto::PrId,
        u64,
    ) {
        use ngt_core::cache::{Cache, Owner};
        use ngt_proto::Host;
        let dir = std::env::temp_dir().join(format!("ngt-github-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: ngt_proto::AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "reader".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        let v: serde_json::Value = serde_json::from_str(detail).unwrap();
        let data: crate::detail::ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = crate::detail::to_record(&Host::github_com(), data.into())
            .unwrap()
            .0;
        let (repo, number, repo_db_id) =
            (d.pr.repo.full_name.clone(), d.pr.number, d.pr.repo.db_id);
        cache
            .record_pr_detail(ngt_core::time::now_ms(), d)
            .await
            .unwrap();
        let id = cache.find_pr(repo, number).await.unwrap().unwrap();
        (dir, cache, id, repo_db_id)
    }

    /// A real PR's detail and commits (and its branch's activity, when
    /// given) stored in a scratch cache, and its versions as the tree
    /// reads them.
    async fn versions_of(
        name: &str,
        detail: &str,
        commits: &str,
        activity: Option<(&str, i64)>,
    ) -> ngt_core::xray::Versions {
        let (dir, cache, id, repo_db_id) = cache_with(name, detail).await;
        // A day after the fixtures were read: the store drops events older
        // than its window, so the real clock would empty them in time.
        let now = crate::time::parse_ms("2026-10-22T10:00:00Z").unwrap();
        if let Some((answer, covered_from_ms)) = activity {
            let events = crate::activity::from_answer(answer, repo_db_id).unwrap();
            let run = ngt_core::events::RepoEvents {
                repo_db_id,
                events,
                etag: None,
                complete_since_ms: Some(covered_from_ms),
                not_modified: false,
                older_cursor: None,
            };
            cache.record_repo_events(run, now, now).await.unwrap();
        }
        let list = from_answer(commits, now).unwrap();
        assert!(cache.record_pr_commits(id.clone(), list).await.unwrap());
        let stored = cache.xray(id).await.unwrap();
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        stored.versions.unwrap()
    }

    /// (number, after, how, head's first 7, commits).
    type Shape<'a> = (Option<u32>, Option<u32>, &'a str, String, String);

    fn shape(v: &ngt_core::xray::Versions) -> Vec<Shape<'_>> {
        use ngt_core::xray::versions::Commits;
        v.versions
            .iter()
            .map(|x| {
                (
                    x.number,
                    x.after,
                    x.how.as_str(),
                    x.head.as_deref().map_or("-".into(), |h| h[..7].to_owned()),
                    match &x.commits {
                        Commits::Listed(r) => format!("{}..{}", r.start, r.end),
                        Commits::NotListed => "not listed".into(),
                        Commits::Collected => "collected".into(),
                    },
                )
            })
            .collect()
    }

    /// ratatui/ratatui#1997 end to end (NEX-233): two force pushes
    /// replaced v1 and v2; v3 is the first listed commit; a fork pushed
    /// the other seven: one group whose boundaries are not known. Only
    /// the merge commit has CI. Reviews sit on the version of their
    /// commit.
    #[tokio::test]
    async fn ratatui_1997_has_three_versions_and_a_group() {
        let v = versions_of(
            "versions-ratatui",
            include_str!("../tests/fixtures/pr_detail_ratatui_1997.json"),
            include_str!("../tests/fixtures/pr_commits_ratatui_1997.json"),
            None,
        )
        .await;
        assert_eq!(
            shape(&v),
            [
                (
                    Some(1),
                    None,
                    "not_known",
                    "1673ecb".into(),
                    "not listed".into()
                ),
                (
                    Some(2),
                    None,
                    "force_push",
                    "9428c2a".into(),
                    "not listed".into()
                ),
                (Some(3), None, "force_push", "de5cbc7".into(), "0..1".into()),
                (None, Some(3), "not_known", "1c3c9cf".into(), "1..8".into()),
            ]
        );
        assert_eq!(v.boundaries.as_str(), "partly_known");
        let ci: Vec<Option<CiState>> = v.versions.iter().map(|x| x.ci).collect();
        assert_eq!(ci, [None, None, None, Some(CiState::Success)]);
        let reviews: Vec<usize> = v.versions.iter().map(|x| x.reviews.len()).collect();
        assert_eq!(reviews, [0, 4, 0, 20]);
        assert!(v.unplaced_reviews.is_empty());
        assert_eq!(v.versions[1].pusher.as_deref(), Some("quietpigeon"));
    }

    /// kubernetes#108639 (2022): GitHub collected every replaced commit.
    /// Each force push is its own version, "collected", never "no change";
    /// a review with no commit is not placed: no version's end is known.
    #[test]
    fn k8s_108639_has_collected_versions() {
        use ngt_core::xray::versions::MyReview;
        let list = from_answer(
            include_str!("../tests/fixtures/pr_commits_k8s_108639.json"),
            ngt_core::time::now_ms(),
        )
        .unwrap();
        let facts = list.versions.clone().unwrap();
        let v = ngt_core::xray::Versions::derive(&list, &facts, None, &MyReview::NotKnown);
        let s = shape(&v);
        assert_eq!(s.len(), 8);
        assert!(s[..7].iter().all(|x| x.4 == "collected" && x.0.is_some()));
        assert_eq!(
            s[7],
            (Some(8), None, "force_push", "c9dd7bd".into(), "0..3".into())
        );
        assert_eq!(v.boundaries.as_str(), "known");
        // Both reviews (2022-03-15 17:19 and 17:23) came between the
        // fourth and the fifth force push, but the fifth's `before` is
        // collected: pushes may hide there, so neither is placed by time.
        assert_eq!(v.unplaced_reviews, [0, 1]);
        assert!(v.versions.iter().all(|x| x.reviews.is_empty()));
    }

    /// cli/cli#14781 end to end: a branch in the base repo, opened at
    /// 2fc2377 (the stored branch creation), then one push to 2e734c0.
    #[tokio::test]
    async fn cli_14781_has_an_opened_version_and_a_push() {
        let v = versions_of(
            "versions-cli",
            include_str!("../tests/fixtures/pr_detail_cli_14781.json"),
            include_str!("../tests/fixtures/pr_commits_cli_14781.json"),
            Some((
                include_str!("../tests/fixtures/activity_cli_14781.json"),
                crate::time::parse_ms("2026-10-21T10:00:00Z").unwrap(),
            )),
        )
        .await;
        assert_eq!(
            shape(&v),
            [
                (Some(1), None, "opened", "2fc2377".into(), "0..4".into()),
                (Some(2), None, "push", "2e734c0".into(), "4..6".into()),
            ]
        );
        assert_eq!(v.versions[1].pusher.as_deref(), Some("williammartin"));
        assert_eq!(v.versions[0].ci, Some(CiState::Success));
        assert_eq!(v.versions[0].reviews, [0], "copilot's review on 2fc2377");
        assert_eq!(v.boundaries.as_str(), "known");
    }

    /// The same PR when the store holds the repo's events only from after
    /// the PR was opened: the opened commits have no number.
    #[tokio::test]
    async fn cli_14781_without_history_from_its_opening() {
        let v = versions_of(
            "versions-cli-late",
            include_str!("../tests/fixtures/pr_detail_cli_14781.json"),
            include_str!("../tests/fixtures/pr_commits_cli_14781.json"),
            Some((
                include_str!("../tests/fixtures/activity_cli_14781.json"),
                crate::time::parse_ms("2026-10-21T10:30:00Z").unwrap(),
            )),
        )
        .await;
        assert_eq!(
            shape(&v),
            [
                (None, None, "not_known", "2fc2377".into(), "0..4".into()),
                (Some(1), None, "push", "2e734c0".into(), "4..6".into()),
            ]
        );
    }

    /// j178/prek#3014 (NEX-239): on 2026-11-13 the PR's base changed from
    /// `main` to `hook-impl` with no push. The head merges `hook-impl`, so
    /// its one commit (3c85595) left the list: 11 commits, then 10, under
    /// the same head a730b9c. The answer before the change was not
    /// recorded: it is the answer after it, with the base at `main`
    /// (42eefe8), that commit in its place, and no base change (REST
    /// `compare/main...a730b9c` lists the same 11).
    #[tokio::test]
    async fn prek_3014_a_new_base_drops_a_commit_under_the_same_head() {
        let (dir, cache, id, _) = cache_with(
            "retarget-prek",
            include_str!("../tests/fixtures/pr_detail_prek_3014.json"),
        )
        .await;
        let gone = "3c855955d2c6718cd8545f4a310a15bde278457a";
        let now = ngt_core::time::now_ms();
        let on_main = from_answer(
            include_str!("../tests/fixtures/pr_commits_prek_3014_main.json"),
            now,
        )
        .unwrap();
        assert_eq!((on_main.commits.len(), on_main.total), (11, 11));
        assert!(cache.record_pr_commits(id.clone(), on_main).await.unwrap());
        let retargeted = from_answer(
            include_str!("../tests/fixtures/pr_commits_prek_3014_hook_impl.json"),
            now + 1_000,
        )
        .unwrap();
        assert_eq!((retargeted.commits.len(), retargeted.total), (10, 10));
        assert!(
            cache
                .record_pr_commits(id.clone(), retargeted.clone())
                .await
                .unwrap()
        );
        let stored = cache.xray(id).await.unwrap();
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        let list = stored.commits.unwrap();
        assert_eq!(list, retargeted);
        assert_eq!(list.head_oid, "a730b9cdddb6cfc0121f784d54e139d969462ee8");
        assert!(list.position(gone).is_none(), "the commit left the PR");
        let facts = stored.versions.unwrap().facts;
        assert_eq!(facts.base_oid, gone, "the new base is hook-impl's tip");
        assert_eq!(facts.base_ref.as_deref(), Some("hook-impl"));
        // The base change keeps its branch names in the store (NEX-401).
        let e = &facts.events[0];
        assert_eq!(
            (e.kind, e.from_ref.as_deref(), e.to_ref.as_deref()),
            (EventKind::BaseChange, Some("main"), Some("hook-impl"))
        );
        // Both lists are whole under one head, the base change is the
        // only new event, and the reads are on the branches it names
        // (`main`, then `hook-impl`): 3c85595 left the PR with it
        // (NEX-427). The commit fixtures gained `baseRefName` by hand,
        // with each PR's base branch then.
        assert_eq!(
            stored.left.into_iter().collect::<Vec<_>>(),
            [(e.id.clone(), vec![gone.to_owned()])]
        );
    }

    /// NEX-382: the detail of j178/prek#3014 after the retarget names the
    /// new base (3c85595, `baseRefOid`), and the store keeps it. The list
    /// read before the retarget (11 commits, base `main`) is then for an
    /// older base under the same head; the list read after it is the
    /// PR's. A detail read before the retarget (its base set to `main`'s
    /// 42eefe8, as the answer before was not recorded) confirms the old
    /// list, and the list read after that detail names the newer base:
    /// not older, so it is not read again.
    #[tokio::test]
    async fn prek_3014_the_detail_names_the_base_the_list_follows() {
        use ngt_core::xray::Differs;
        let detail = include_str!("../tests/fixtures/pr_detail_prek_3014.json");
        let (main_base, new_base) = (
            "42eefe828ad131dea050450d56d378deacaad340",
            "3c855955d2c6718cd8545f4a310a15bde278457a",
        );
        let head = "a730b9cdddb6cfc0121f784d54e139d969462ee8";
        let field = |oid: &str| format!("\"baseRefOid\":\"{oid}\"");
        assert_eq!(detail.matches(&field(new_base)).count(), 1);
        let before = detail.replace(&field(new_base), &field(main_base));
        let now = ngt_core::time::now_ms();
        let on_main = from_answer(
            include_str!("../tests/fixtures/pr_commits_prek_3014_main.json"),
            now - 60_000,
        )
        .unwrap();
        // Read after the detail (stored at the time of `cache_with`).
        let retargeted = from_answer(
            include_str!("../tests/fixtures/pr_commits_prek_3014_hook_impl.json"),
            now + 60_000,
        )
        .unwrap();
        let mut seen = Vec::new();
        for (name, answer) in [("base-before", &before[..]), ("base-after", detail)] {
            let (dir, cache, id, _) = cache_with(name, answer).await;
            let pr = cache.get_pr(id.clone()).await.unwrap().unwrap();
            let d = pr.detail.unwrap();
            assert_eq!(d.head_sha.as_deref(), Some(head));
            assert!(
                cache
                    .record_pr_commits(id.clone(), on_main.clone())
                    .await
                    .unwrap()
            );
            let old = cache.xray(id.clone()).await.unwrap().commits.unwrap();
            assert!(
                cache
                    .record_pr_commits(id.clone(), retargeted.clone())
                    .await
                    .unwrap()
            );
            let new = cache.xray(id).await.unwrap().commits.unwrap();
            drop(cache);
            let _ = std::fs::remove_dir_all(&dir);
            seen.push((
                d.base_oid.clone(),
                old.against(Some(head), d.seen_base()),
                new.against(Some(head), d.seen_base()),
            ));
        }
        assert_eq!(
            seen,
            [
                (Some(main_base.to_owned()), None, Some(Differs::NewerBase)),
                (Some(new_base.to_owned()), Some(Differs::OlderBase), None),
            ]
        );
    }
}
