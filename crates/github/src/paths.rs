//! `:xray path` (NEX-234): a path's facts, and the merged PRs of a repo
//! with their files.
//!
//! Measured on 2026-10-27 (public repos, median of 3): the facts query
//! costs 1 point and about 0.65 s (cli/cli, vscode, servo, ratatui,
//! kubernetes). A search page of 50 merged PRs with their first 100
//! files and each reviewer's last review costs 1 point and about 3 s on
//! cli/cli; `changedFiles` is left out (it costs time, NEX-160): the
//! file list's `totalCount` says the same. `associatedPullRequests` is
//! never asked: it times out on big repos (doc 34).
//!
//! GitHub reads CODEOWNERS from `.github/`, the root and `docs/`, the
//! first that exists. `codeowners.errors` is `null` without a file. A
//! file over 3 MB is ignored by GitHub; `Blob.text` stops at about
//! 512 KB (`isTruncated`): either is a file ngt cannot read.

use ngt_core::cache::RepoRecord;
use ngt_core::xray::codeowners::PLACES;
use ngt_core::xray::path::{Facts, MergedPage, MergedPr, OwnersFile, PathKind, Review};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::since::is_oid;
use crate::time::{format_ms, parse_ms};

/// 1 point. The three places in GitHub's order; `$path` is
/// `HEAD:<path>`.
pub const FACTS: &str = "query ($owner: String!, $name: String!, $path: String!) {
  repository(owner: $owner, name: $name) {
    databaseId id nameWithOwner isPrivate
    defaultBranchRef { name }
    github: object(expression: \"HEAD:.github/CODEOWNERS\") { ...owners }
    root: object(expression: \"HEAD:CODEOWNERS\") { ...owners }
    docs: object(expression: \"HEAD:docs/CODEOWNERS\") { ...owners }
    path: object(expression: $path) { __typename }
    codeowners { errors { line } }
  }
}
fragment owners on GitObject {
  __typename
  ... on Blob { byteSize isBinary isTruncated text }
}";

/// 1 point per page of 50.
pub const MERGED_FILES: &str = "query ($q: String!, $after: String) {
  search(type: ISSUE, query: $q, first: 50, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      __typename
      ... on PullRequest {
        number title mergedAt baseRefName
        author { __typename login }
        mergeCommit { oid }
        files(first: 100) { totalCount nodes { path } }
        latestReviews(first: 20) { totalCount nodes { author { __typename login } state submittedAt } }
      }
    }
  }
}";

/// GitHub ignores a CODEOWNERS file over 3 MB.
const OWNERS_MAX_BYTES: u64 = 3 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct FactsData {
    repository: Option<RepoFacts>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoFacts {
    database_id: Option<u64>,
    id: String,
    name_with_owner: String,
    is_private: bool,
    default_branch_ref: Option<Name>,
    github: Option<Object>,
    root: Option<Object>,
    docs: Option<Object>,
    path: Option<Object>,
    codeowners: Option<Codeowners>,
}

#[derive(Debug, Deserialize)]
struct Name {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Object {
    #[serde(rename = "__typename")]
    typename: String,
    byte_size: Option<u64>,
    is_binary: Option<bool>,
    is_truncated: Option<bool>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Codeowners {
    errors: Vec<OwnerError>,
}

#[derive(Debug, Deserialize)]
struct OwnerError {
    line: u32,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("path answer is missing or has an invalid {what}"),
    }
}

/// A repo `owner/name` and a branch the search query can hold as they
/// are; anything else is not searched.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

/// The repo, its default branch, what `path` is on it, and its
/// CODEOWNERS file.
pub async fn facts(client: &Client, full_name: &str, path: &str) -> Result<Facts> {
    let Some((owner, name)) = full_name.split_once('/') else {
        return Err(Error::Usage(format!(
            "`{}` is not a repo; use owner/name",
            ngt_core::text::clean(full_name)
        )));
    };
    let answer = client
        .graphql::<FactsData>(
            FACTS,
            serde_json::json!({ "owner": owner, "name": name, "path": format!("HEAD:{path}") }),
        )
        .await?;
    let r = answer.data.repository.ok_or_else(|| Error::NotFound {
        what: format!(
            "repository {} (deleted, or not visible to this token)",
            ngt_core::text::clean(full_name)
        ),
    })?;
    let db_id = r.database_id.ok_or_else(|| bad(client, "repo ID"))?;
    if r.id.is_empty() || r.name_with_owner.matches('/').count() != 1 {
        return Err(bad(client, "repo"));
    }
    let branch = r.default_branch_ref.map(|b| b.name);
    let kind = match r.path.as_ref().map(|o| o.typename.as_str()) {
        None => PathKind::Missing,
        Some("Blob") => PathKind::File,
        Some("Tree") => PathKind::Folder,
        Some(_) => PathKind::Other,
    };
    let found = [r.github, r.root, r.docs]
        .into_iter()
        .zip(PLACES)
        .find_map(|(o, place)| o.filter(|o| o.typename == "Blob").map(|o| (o, place)));
    let owners = match found {
        None => OwnersFile::None,
        Some((o, place)) => {
            let place = place.to_owned();
            if o.is_binary == Some(true) {
                OwnersFile::Unreadable {
                    place,
                    why: "binary",
                }
            } else if o.is_truncated != Some(false)
                || o.byte_size.is_none_or(|b| b > OWNERS_MAX_BYTES)
            {
                OwnersFile::Unreadable {
                    place,
                    why: "too_large",
                }
            } else {
                let text = o.text.ok_or_else(|| bad(client, "CODEOWNERS text"))?;
                OwnersFile::Text { place, text }
            }
        }
    };
    let owner_errors = r
        .codeowners
        .map(|c| c.errors.into_iter().map(|e| e.line).collect());
    Ok(Facts {
        repo: RepoRecord {
            db_id,
            node_id: r.id,
            full_name: r.name_with_owner,
            is_private: r.is_private,
        },
        branch,
        kind,
        owners,
        owner_errors,
    })
}

#[derive(Debug, Deserialize)]
struct SearchData {
    search: SearchPage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchPage {
    issue_count: u64,
    page_info: PageInfo,
    nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    number: Option<u64>,
    title: Option<String>,
    merged_at: Option<String>,
    base_ref_name: Option<String>,
    author: Option<Login>,
    merge_commit: Option<Oid>,
    files: Option<Connection<PathNode>>,
    latest_reviews: Option<Connection<ReviewNode>>,
}

#[derive(Debug, Deserialize)]
struct Login {
    #[serde(rename = "__typename")]
    typename: Option<String>,
    login: String,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    total_count: u64,
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct PathNode {
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    author: Option<Login>,
    state: String,
    submitted_at: Option<String>,
}

/// One page of PRs merged into `branch` from `from_ms` to `to_ms`.
pub async fn merged_with_files(
    client: &Client,
    full_name: &str,
    branch: &str,
    from_ms: i64,
    to_ms: i64,
    after: Option<String>,
) -> Result<MergedPage> {
    if !plain(full_name) || !plain(branch) || full_name.matches('/').count() != 1 {
        // Names from the host: `Host` keeps them out of the log and marks
        // the message untrusted for an agent.
        return Err(Error::Host {
            host: client.host().to_string(),
            message: crate::client::host_text(&format!(
                "`{full_name}` on `{branch}` cannot be searched"
            )),
        });
    }
    let q = format!(
        "repo:{full_name} is:pr is:merged base:{branch} merged:{}..{}",
        format_ms(from_ms),
        format_ms(to_ms)
    );
    let answer = client
        .graphql::<SearchData>(MERGED_FILES, serde_json::json!({ "q": q, "after": after }))
        .await?;
    let page = answer.data.search;
    let mut prs = Vec::new();
    for n in page.nodes.into_iter().flatten() {
        if n.typename != "PullRequest" || n.base_ref_name.as_deref() != Some(branch) {
            continue;
        }
        let number = n.number.ok_or_else(|| bad(client, "PR number"))?;
        let merged_at_ms = n
            .merged_at
            .as_deref()
            .and_then(parse_ms)
            .ok_or_else(|| bad(client, "merge time"))?;
        let files = n.files.ok_or_else(|| bad(client, "file list"))?;
        let reviews = n.latest_reviews.ok_or_else(|| bad(client, "review list"))?;
        let listed: Vec<Review> = reviews
            .nodes
            .into_iter()
            .flatten()
            .map(|r| Review {
                kind: crate::search::author_kind(
                    r.author.as_ref().and_then(|a| a.typename.as_deref()),
                ),
                login: r.author.map(|a| a.login),
                state: r.state,
                at_ms: r.submitted_at.as_deref().and_then(parse_ms),
            })
            .collect();
        let paths: Vec<String> = files
            .nodes
            .into_iter()
            .flatten()
            .map(|f| f.path)
            .filter(|p| !p.is_empty())
            .collect();
        prs.push(MergedPr {
            number,
            title: n.title.ok_or_else(|| bad(client, "PR title"))?,
            author_kind: crate::search::author_kind(
                n.author.as_ref().and_then(|a| a.typename.as_deref()),
            ),
            author: n.author.map(|a| a.login),
            merged_at_ms,
            merge_oid: n.merge_commit.map(|m| m.oid).filter(|o| is_oid(o)),
            files_total: files.total_count.max(paths.len() as u64),
            files: paths,
            reviews_total: reviews.total_count.max(listed.len() as u64),
            reviews: listed,
        });
    }
    let next = if page.page_info.has_next_page {
        Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "search cursor"))?,
        )
    } else {
        None
    };
    Ok(MergedPage {
        prs,
        count: page.issue_count,
        next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security audit 2026-12-30: the branch and the repo are host text.
    /// As a usage error their names reached the log, with no mark.
    #[tokio::test]
    async fn a_branch_that_cannot_be_searched_is_host_text() {
        let client = Client::for_local_test(
            "http://127.0.0.1:9/graphql",
            secrecy::SecretString::from("t".to_owned()),
            crate::Pacing::default(),
        )
        .unwrap();
        let e = merged_with_files(&client, "org/secret", "codename+falcon", 0, 1, None)
            .await
            .err()
            .unwrap();
        assert!(e.to_string().contains("codename+falcon"), "{e}");
        assert_eq!(e.log_text(), "github.com returned an error");
        assert_eq!(e.untrusted_fields(), ["message"]);
    }
}
