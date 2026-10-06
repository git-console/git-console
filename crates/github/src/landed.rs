//! What landed on a repo's default branch (NEX-50): its history, the PRs
//! merged into it, and the Actions runs on its commits.
//!
//! Measured on cli/cli, rust-analyzer and next.js (2026-09-26): a history
//! page of 100 commits costs 1 point; the merged-PR list 1 point per page.
//! Check suites per commit are not used: issue and comment workflows add
//! dozens of suites to a commit, and a 100-commit query with them failed
//! with HTTP 502. The REST runs list filters by event on the host.
//!
//! Releases (NEX-65), measured on neovim and cli/cli (2026-09-26): a page
//! of releases or tags costs 1 point. The activity feed has no tag events,
//! so the list is polled. A merge base comes from REST compare
//! `tip...tag`: the reverse order (`tag...tip`) lists the files of every
//! change since the tag (835 KB on cli/cli against 10 KB).

use ngt_core::landed::{
    CommitPr, MainCommit, MainHistory, MergedPr, MergedPrs, PrFacts, PrLink, RunsPage, Tag,
    TagList, TagSource, WorkflowRun, reverted_oid,
};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::{Client, Conditional};
use crate::since::is_oid;
use crate::time::parse_ms;

/// 1 point per page. The bodies are for revert links (NEX-69): same cost,
/// about 5 times the bytes (59 KB for 100 cli/cli commits).
pub const HISTORY: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      defaultBranchRef {
        name
        target {
          ... on Commit {
            oid
            history(first: 100, after: $after) {
              pageInfo { hasNextPage endCursor }
              nodes {
                oid messageHeadline messageBody
                parents(first: 2) { nodes { oid messageBody } }
                author { user { login } }
              }
            }
          }
        }
      }
    }
  }
}";

/// 1 point per page. Title and author cost no point and no time
/// (NEX-162, cli/cli, 2026-10-06); the size fields cost no point but up
/// to 2 s a page, so landed rows take a size only from a stored PR.
pub const MERGED: &str = "query ($id: ID!, $branch: String!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      pullRequests(states: MERGED, baseRefName: $branch, first: 50, after: $after,
                   orderBy: { field: UPDATED_AT, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes { number updatedAt mergeCommit { oid } title author { login } }
      }
    }
  }
}";

/// 1 point per page. `refs … first: 0` only counts the tags.
pub const RELEASES: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      releases(first: 50, after: $after, orderBy: { field: CREATED_AT, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes { tagName isDraft isPrerelease createdAt publishedAt tagCommit { oid } }
      }
      refs(refPrefix: \"refs/tags/\", first: 0) { totalCount }
    }
  }
}";

/// 1 point per page.
pub const TAGS: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      refs(refPrefix: \"refs/tags/\", first: 100, after: $after,
           orderBy: { field: TAG_COMMIT_DATE, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes {
          name
          target {
            __typename
            ... on Commit { oid committedDate }
            ... on Tag { target { __typename ... on Commit { oid committedDate } } }
          }
        }
      }
    }
  }
}";

/// Release and tag pages read at most.
const TAG_PAGES: usize = 4;

/// Merged-PR pages read at most.
const MERGED_PAGES: usize = 10;
/// Commits asked in one `commit_prs` query: `associatedPullRequests` is
/// the slow field (about 4 s for 50 commits on next.js).
pub const COMMITS_PER_QUERY: usize = 25;
/// Runs per page.
const RUNS_PER_PAGE: usize = 100;

#[derive(Debug, Deserialize)]
struct NodeData<T> {
    node: Option<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryRepo {
    #[serde(rename = "__typename")]
    typename: String,
    default_branch_ref: Option<BranchRef>,
}

#[derive(Debug, Deserialize)]
struct BranchRef {
    name: String,
    target: Option<Tip>,
}

#[derive(Debug, Deserialize)]
struct Tip {
    oid: Option<String>,
    history: Option<History>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    page_info: PageInfo,
    nodes: Vec<Option<HistoryCommit>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryCommit {
    oid: String,
    message_headline: String,
    message_body: String,
    parents: Nodes<Parent>,
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parent {
    oid: String,
    message_body: String,
}

#[derive(Debug, Deserialize)]
struct Author {
    user: Option<Login>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("landed answer is missing or has an invalid {what}"),
    }
}

fn gone() -> Error {
    Error::NotFound {
        what: "the repository (deleted, or not visible to this token)".into(),
    }
}

pub async fn history(
    client: &Client,
    repo_node_id: &str,
    after: Option<String>,
) -> Result<MainHistory> {
    let answer = client
        .graphql::<NodeData<HistoryRepo>>(
            HISTORY,
            serde_json::json!({ "id": repo_node_id, "after": after }),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "type"));
    }
    let branch = repo
        .default_branch_ref
        .ok_or_else(|| bad(client, "default branch"))?;
    let tip = branch.target.ok_or_else(|| bad(client, "branch tip"))?;
    let oid = tip.oid.ok_or_else(|| bad(client, "branch tip"))?;
    let h = tip.history.ok_or_else(|| bad(client, "history"))?;
    let commits = h
        .nodes
        .into_iter()
        .flatten()
        .map(|c| {
            if !is_oid(&c.oid) {
                return Err(bad(client, "commit ID"));
            }
            let parents: Vec<Parent> = c.parents.nodes.into_iter().flatten().collect();
            // A merge's revert is on its merged branch tip (cli/cli#14462).
            let reverts = reverted_oid(&c.message_body)
                .or_else(|| parents.get(1).and_then(|p| reverted_oid(&p.message_body)));
            Ok(MainCommit {
                parent: parents.into_iter().next().map(|p| p.oid),
                reverts,
                oid: c.oid,
                headline: c.message_headline,
                author_login: c.author.and_then(|a| a.user).map(|u| u.login),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let next = match (h.page_info.has_next_page, h.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(c)) => Some(c),
        (true, None) => return Err(bad(client, "history cursor")),
    };
    Ok(MainHistory {
        branch: branch.name,
        tip: oid,
        commits,
        next,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergedRepo {
    pull_requests: Option<PrPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrPage {
    page_info: PageInfo,
    nodes: Vec<Option<PrNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    number: u64,
    updated_at: String,
    merge_commit: Option<Oid>,
    title: String,
    author: Option<Login>,
}

/// Merged PRs, newest updated first, until one was last updated before
/// `since_ms`: a PR's update time is never before its merge.
pub async fn merged(
    client: &Client,
    repo_node_id: &str,
    branch: &str,
    since_ms: i64,
) -> Result<MergedPrs> {
    let mut prs = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MERGED_PAGES {
        let answer = client
            .graphql::<NodeData<MergedRepo>>(
                MERGED,
                serde_json::json!({ "id": repo_node_id, "branch": branch, "after": after }),
            )
            .await?;
        let page = answer
            .data
            .node
            .ok_or_else(gone)?
            .pull_requests
            .ok_or_else(|| bad(client, "PR list"))?;
        let mut reached = false;
        for pr in page.nodes.into_iter().flatten() {
            let updated = parse_ms(&pr.updated_at).ok_or_else(|| bad(client, "PR time"))?;
            if updated < since_ms {
                reached = true;
                break;
            }
            if let Some(m) = pr.merge_commit {
                prs.push(MergedPr {
                    number: pr.number,
                    merge_oid: m.oid,
                    facts: PrFacts {
                        title: pr.title,
                        author_login: pr.author.map(|a| a.login),
                    },
                });
            }
        }
        if reached || !page.page_info.has_next_page {
            return Ok(MergedPrs {
                prs,
                complete: true,
            });
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "PR cursor"))?,
        );
    }
    Ok(MergedPrs {
        prs,
        complete: false,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Associated {
    associated_pull_requests: Option<Nodes<AssocPr>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssocPr {
    number: u64,
    merged: bool,
    base_ref_name: String,
    title: String,
    author: Option<Login>,
}

/// The merged PR into `branch` of each commit, with its title and author.
/// A commit with no merged PR into the branch was pushed directly; a
/// commit the host does not find is unknown.
pub async fn commit_prs(
    client: &Client,
    repo_node_id: &str,
    branch: &str,
    oids: &[String],
) -> Result<Vec<CommitPr>> {
    let mut out = Vec::new();
    for chunk in oids.chunks(COMMITS_PER_QUERY) {
        let mut vars = vec!["$id: ID!".to_owned()];
        let mut fields = String::new();
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, oid) in chunk.iter().enumerate() {
            if !is_oid(oid) {
                return Err(Error::Internal(
                    "a landed commit is not an object ID".into(),
                ));
            }
            vars.push(format!("$o{i}: GitObjectID!"));
            fields.push_str(&format!(
                "c{i}: object(oid: $o{i}) {{ ... on Commit {{ associatedPullRequests(first: 5) {{ nodes {{ number merged baseRefName title author {{ login }} }} }} }} }}\n"
            ));
            values.insert(format!("o{i}"), oid.as_str().into());
        }
        let query = format!(
            "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
            vars.join(", ")
        );
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &query,
                serde_json::Value::Object(values),
            )
            .await?;
        let repo = answer.data.node.ok_or_else(gone)?;
        for (i, oid) in chunk.iter().enumerate() {
            let (link, facts) = match repo.get(&format!("c{i}")) {
                Some(serde_json::Value::Null) | None => (PrLink::Unknown, None),
                Some(v) => {
                    let a: Associated =
                        serde_json::from_value(v.clone()).map_err(|_| bad(client, "commit PRs"))?;
                    let prs = a
                        .associated_pull_requests
                        .ok_or_else(|| bad(client, "commit PRs"))?;
                    prs.nodes
                        .into_iter()
                        .flatten()
                        .find(|p| p.merged && p.base_ref_name == branch)
                        .map_or((PrLink::None, None), |p| {
                            (
                                PrLink::Pr(p.number),
                                Some(PrFacts {
                                    title: p.title,
                                    author_login: p.author.map(|a| a.login),
                                }),
                            )
                        })
                }
            };
            out.push(CommitPr {
                oid: oid.clone(),
                link,
                facts,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Debug, Deserialize)]
struct Run {
    id: u64,
    workflow_id: u64,
    name: Option<String>,
    event: String,
    head_sha: String,
    head_branch: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    run_attempt: Option<u32>,
    created_at: String,
    run_started_at: Option<String>,
    updated_at: Option<String>,
}

/// Percent-encode a query value: only unreserved characters pass.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub async fn runs(
    client: &Client,
    repo_db_id: u64,
    event: &str,
    branch: &str,
    from_day: &str,
    page: u32,
    etag: Option<String>,
) -> Result<RunsPage> {
    let day_ok = from_day.len() == 10
        && from_day.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !matches!(event, "push" | "merge_group") || !day_ok || page == 0 {
        return Err(Error::Internal("bad workflow runs request".into()));
    }
    let mut path = format!(
        "/repositories/{repo_db_id}/actions/runs?event={event}&per_page={RUNS_PER_PAGE}&page={page}&created=%3E%3D{from_day}"
    );
    if event == "push" {
        path.push_str("&branch=");
        path.push_str(&encode(branch));
    }
    let (data, etag) = match client.rest_get_if::<Runs>(&path, etag.as_deref()).await? {
        Conditional::NotModified => return Ok(RunsPage::NotModified),
        Conditional::Page { data, etag, .. } => (data, etag),
    };
    let last = data.workflow_runs.len() < RUNS_PER_PAGE;
    // Merge-queue runs run on `gh-readonly-queue/<branch>/…`; their commit
    // is the one that lands on the branch.
    let queue = format!("gh-readonly-queue/{branch}/");
    let runs = data
        .workflow_runs
        .into_iter()
        .filter(|r| match r.event.as_str() {
            "push" => r.head_branch.as_deref() == Some(branch),
            "merge_group" => r
                .head_branch
                .as_deref()
                .is_some_and(|b| b.starts_with(&queue)),
            _ => false,
        })
        .map(|r| {
            if !is_oid(&r.head_sha) || r.id == 0 || r.workflow_id == 0 {
                return Err(bad(client, "workflow run"));
            }
            let time = |t: Option<&str>| {
                t.map(|t| parse_ms(t).ok_or_else(|| bad(client, "run time")))
                    .transpose()
            };
            Ok(WorkflowRun {
                created_at_ms: parse_ms(&r.created_at).ok_or_else(|| bad(client, "run time"))?,
                started_at_ms: time(r.run_started_at.as_deref())?,
                updated_at_ms: time(r.updated_at.as_deref())?,
                run_id: r.id,
                workflow_id: r.workflow_id,
                name: r.name.unwrap_or_default(),
                event: r.event,
                head_sha: r.head_sha,
                status: r
                    .status
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| bad(client, "run status"))?,
                conclusion: r.conclusion.filter(|c| !c.is_empty()),
                attempt: r.run_attempt.unwrap_or(1).max(1),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RunsPage::Page { runs, last, etag })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleasesRepo {
    #[serde(rename = "__typename")]
    typename: String,
    releases: Option<ReleasePage>,
    refs: Option<Count>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleasePage {
    page_info: PageInfo,
    nodes: Vec<Option<ReleaseNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseNode {
    tag_name: String,
    is_draft: bool,
    is_prerelease: bool,
    created_at: String,
    published_at: Option<String>,
    tag_commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagsRepo {
    refs: Option<TagPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagPage {
    page_info: PageInfo,
    nodes: Vec<Option<TagRef>>,
}

#[derive(Debug, Deserialize)]
struct TagRef {
    name: String,
    target: Option<Target>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    #[serde(rename = "__typename")]
    typename: String,
    oid: Option<String>,
    committed_date: Option<String>,
    target: Option<Box<Target>>,
}

impl Target {
    /// The commit an annotated tag or a lightweight one points to. A tag
    /// of a tree or a blob has none.
    fn commit(self) -> Option<(String, String)> {
        match self.typename.as_str() {
            "Commit" => Some((self.oid?, self.committed_date?)),
            "Tag" => self.target?.commit(),
            _ => None,
        }
    }
}

/// Published releases, newest created first, until one was created before
/// `from_ms`. A repo without a published release gives its tags instead,
/// newest commit first.
pub async fn tags(client: &Client, repo_node_id: &str, from_ms: i64) -> Result<TagList> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    let mut tag_count = 0;
    let mut oldest = i64::MAX;
    let mut reached = false;
    for _ in 0..TAG_PAGES {
        let answer = client
            .graphql::<NodeData<ReleasesRepo>>(
                RELEASES,
                serde_json::json!({ "id": repo_node_id, "after": after }),
            )
            .await?;
        let repo = answer.data.node.ok_or_else(gone)?;
        if repo.typename != "Repository" {
            return Err(bad(client, "type"));
        }
        tag_count = repo
            .refs
            .ok_or_else(|| bad(client, "tag count"))?
            .total_count;
        let page = repo.releases.ok_or_else(|| bad(client, "release list"))?;
        for r in page.nodes.into_iter().flatten() {
            let created = parse_ms(&r.created_at).ok_or_else(|| bad(client, "release time"))?;
            oldest = oldest.min(created);
            reached |= created < from_ms;
            // Drafts are not releases. A release whose tag is gone holds
            // nothing we can check.
            let (false, Some(published), Some(commit)) = (r.is_draft, r.published_at, r.tag_commit)
            else {
                continue;
            };
            if !is_oid(&commit.oid) || r.tag_name.is_empty() {
                return Err(bad(client, "release"));
            }
            out.push(Tag {
                name: r.tag_name,
                commit_oid: commit.oid,
                at_ms: parse_ms(&published).ok_or_else(|| bad(client, "release time"))?,
                prerelease: r.is_prerelease,
            });
        }
        if reached || !page.page_info.has_next_page {
            reached = true;
            break;
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "release cursor"))?,
        );
    }
    if !out.is_empty() {
        return Ok(TagList {
            source: TagSource::Releases,
            tags: out,
            complete_from_ms: if reached { from_ms } else { oldest },
        });
    }
    if !reached {
        // Only drafts in the pages read: whether a release follows is not
        // known.
        return Err(bad(
            client,
            "release list (only drafts in the newest pages)",
        ));
    }
    if tag_count == 0 {
        return Ok(TagList {
            source: TagSource::None,
            tags: Vec::new(),
            complete_from_ms: from_ms,
        });
    }
    let mut after: Option<String> = None;
    let mut oldest = i64::MAX;
    for _ in 0..TAG_PAGES {
        let answer = client
            .graphql::<NodeData<TagsRepo>>(
                TAGS,
                serde_json::json!({ "id": repo_node_id, "after": after }),
            )
            .await?;
        let page = answer
            .data
            .node
            .ok_or_else(gone)?
            .refs
            .ok_or_else(|| bad(client, "tag list"))?;
        let mut reached = false;
        for t in page.nodes.into_iter().flatten() {
            let Some((oid, date)) = t.target.and_then(Target::commit) else {
                continue;
            };
            if !is_oid(&oid) || t.name.is_empty() {
                return Err(bad(client, "tag"));
            }
            let at = parse_ms(&date).ok_or_else(|| bad(client, "tag time"))?;
            oldest = oldest.min(at);
            reached |= at < from_ms;
            out.push(Tag {
                name: t.name,
                commit_oid: oid,
                at_ms: at,
                prerelease: false,
            });
        }
        if reached || !page.page_info.has_next_page {
            return Ok(TagList {
                source: TagSource::Tags,
                tags: out,
                complete_from_ms: from_ms,
            });
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "tag cursor"))?,
        );
    }
    Ok(TagList {
        source: TagSource::Tags,
        tags: out,
        complete_from_ms: oldest,
    })
}

#[derive(Debug, Deserialize)]
struct Compare {
    merge_base_commit: Sha,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
}

/// The merge base of `tip` and `other`. `tip...other` lists only the
/// changes from the base to `other`: none for a tag on the branch.
pub async fn merge_base(
    client: &Client,
    repo_db_id: u64,
    tip: &str,
    other: &str,
) -> Result<String> {
    if !is_oid(tip) || !is_oid(other) {
        return Err(Error::Internal("a merge base of a non-commit".into()));
    }
    let (c, _) = client
        .rest_get::<Compare>(&format!(
            "/repositories/{repo_db_id}/compare/{tip}...{other}?per_page=1"
        ))
        .await?;
    if !is_oid(&c.merge_base_commit.sha) {
        return Err(bad(client, "merge base"));
    }
    Ok(c.merge_base_commit.sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_are_encoded() {
        assert_eq!(encode("main"), "main");
        assert_eq!(encode("release/1.0+x&y=z"), "release%2F1.0%2Bx%26y%3Dz");
    }
}
