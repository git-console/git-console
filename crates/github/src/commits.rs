//! A PR's commits and one commit's files, for `:xray pr` (NEX-33).
//!
//! Commits: one GraphQL query per 100, by the PR's node ID; GitHub lists
//! at most 250. Measured on ratatui/ratatui#1997 (2026-10-23): 1 point,
//! 0.8 s for 8 commits. Every page names the PR's head and the count: a
//! push while the pages are read fails the read instead of mixing two
//! lists. A commit's files: REST `commits/{sha}`, 300 files a page, at
//! most 3,000 (GitHub's cap).

use ngt_core::diff::FileStatus;
use ngt_core::xray::{
    COMMIT_FILE_PAGES, COMMIT_PAGE, Commit, CommitFile, CommitFiles, CommitList, MAX_COMMIT_FILES,
    MAX_COMMITS,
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

/// One page as read: the head it names, GitHub's count, the commits, and
/// the cursor of the next page.
#[derive(Debug)]
struct Read {
    head: String,
    total: u64,
    commits: Vec<Commit>,
    next: Option<String>,
}

fn bad(client_host: &str, what: &str) -> Error {
    Error::Host {
        host: client_host.to_owned(),
        message: format!("the commit list answer has no valid {what}"),
    }
}

fn read_page(host: &str, data: Data) -> Result<Read> {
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
        let (name, login) = match c.author {
            Some(a) => (a.name, a.user.map(|u| u.login).filter(|l| !l.is_empty())),
            None => (None, None),
        };
        commits.push(Commit {
            oid: c.oid.to_ascii_lowercase(),
            headline: c.message_headline,
            author_name: name,
            author_login: login,
            authored_at_ms: authored,
            committed_at_ms: committed,
            additions: c.additions,
            deletions: c.deletions,
            changed_files: c.changed_files_if_available,
        });
    }
    let next = match (page.page_info.has_next_page, page.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(c)) if !c.is_empty() => Some(c),
        (true, _) => return Err(bad(host, "next-page cursor")),
    };
    Ok(Read {
        head,
        total: page.total_count,
        commits,
        next,
    })
}

/// Every page of a PR's commits, oldest first, up to `MAX_COMMITS`.
pub async fn pr_commits(client: &Client, node_id: &str, started_ms: i64) -> Result<CommitList> {
    let host = client.host().to_string();
    let mut list: Option<CommitList> = None;
    let mut after: Option<String> = None;
    for _ in 0..MAX_COMMITS.div_ceil(COMMIT_PAGE) {
        let answer = client
            .graphql::<Data>(QUERY, serde_json::json!({ "id": node_id, "after": after }))
            .await?;
        let page = read_page(&host, answer.data)?;
        let l = list.get_or_insert_with(|| CommitList {
            head_oid: page.head.clone(),
            commits: Vec::new(),
            total: page.total,
            fetched_at_ms: started_ms,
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
    let page = read_page("github.com", data)?;
    Ok(CommitList {
        head_oid: page.head,
        commits: page.commits,
        total: page.total,
        fetched_at_ms: started_ms,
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
        files.extend(batch.into_iter().map(|f| CommitFile {
            path: f.filename,
            previous_path: f.previous_filename.filter(|p| !p.is_empty()),
            status: FileStatus::parse(&f.status),
            additions: f.additions,
            deletions: f.deletions,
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
                "author": { "name": "Lena", "user": user } } })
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
        )
        .unwrap();
        let c = &page.commits[0];
        assert_eq!(c.changed_files, None);
        assert_eq!(
            (c.author_name.as_deref(), c.author_login.as_deref()),
            (Some("Lena"), None)
        );
        assert_eq!(c.authored_at_ms, None);
        let err = read_page("h", data(&answer(vec![serde_json::Value::Null]))).unwrap_err();
        assert!(err.to_string().contains("commit"), "{err}");
        let gone = read_page("h", data(r#"{"data":{"node":null}}"#)).unwrap_err();
        assert_eq!(gone.code(), ngt_core::ErrorCode::NotFound);
    }
}
