//! Line to PR (NEX-234 part 2): a file's blame at a commit, and the PRs
//! that hold one commit.
//!
//! Measured on 2026-11-25 (cli/cli): the blame costs 1 point and 1.2 s
//! (`pkg/cmd/pr/view/view.go`, 186 ranges), the PRs of a commit 0.7 s.
//! `associatedPullRequests` is never asked in the blame: it answers 502
//! on big repos (doc 34). A path that is not there, a folder, a binary
//! file and a submodule all answer `ranges: []` with no error. A query
//! GitHub stops at 10 s (a very large file) is not sent again.

use gic_core::xray::line::{Blame, BlameCommit, BlameRange, CommitPr, CommitPrs};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::files::checked_name;
use crate::since::is_oid;
use crate::time::parse_ms;

/// 1 point.
pub const QUERY: &str =
    "query ($owner: String!, $name: String!, $oid: GitObjectID!, $path: String!) {
  repository(owner: $owner, name: $name) {
    object(oid: $oid) {
      ... on Commit {
        oid
        blame(path: $path) {
          ranges {
            startingLine endingLine
            commit { oid messageHeadline committedDate author { name user { login } } }
          }
        }
      }
    }
  }
}";

#[derive(Debug, Deserialize)]
struct Data {
    repository: Option<Repo>,
}

#[derive(Debug, Deserialize)]
struct Repo {
    object: Option<Object>,
}

/// A commit, or `{}` for another kind of object.
#[derive(Debug, Deserialize)]
struct Object {
    oid: Option<String>,
    blame: Option<Ranges>,
}

#[derive(Debug, Deserialize)]
struct Ranges {
    ranges: Vec<Range>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Range {
    starting_line: u32,
    ending_line: u32,
    commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    message_headline: String,
    committed_date: String,
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
struct Author {
    name: Option<String>,
    user: Option<User>,
}

#[derive(Debug, Deserialize)]
struct User {
    login: String,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("blame answer is missing or has an invalid {what}"),
    }
}

/// The blame of `path` at commit `oid`.
pub async fn blame(
    client: &Client,
    full_name: &str,
    oid: &str,
    path: &str,
    started_ms: i64,
) -> Result<Blame> {
    let (owner, name) = checked_name(full_name)?
        .split_once('/')
        .ok_or_else(|| Error::Internal("not owner/repo".into()))?;
    if !is_oid(oid) {
        return Err(Error::Internal("the blame of a non-commit".into()));
    }
    let vars = serde_json::json!({ "owner": owner, "name": name, "oid": oid, "path": path });
    let data = client.graphql::<Data>(QUERY, vars).await?.data;
    let object = data
        .repository
        .and_then(|r| r.object)
        .ok_or_else(|| Error::NotFound {
            what: "the commit to blame".into(),
        })?;
    if object.oid.as_deref() != Some(oid) {
        return Err(bad(client, "commit"));
    }
    let ranges = object.blame.ok_or_else(|| bad(client, "blame"))?.ranges;
    let ranges = ranges
        .into_iter()
        .map(|r| {
            if r.starting_line == 0 || r.ending_line < r.starting_line {
                return Err(bad(client, "line range"));
            }
            if !is_oid(&r.commit.oid) {
                return Err(bad(client, "commit ID"));
            }
            let author = r.commit.author.and_then(|a| match a.user {
                Some(u) => Some(u.login),
                None => a.name,
            });
            Ok(BlameRange {
                from: r.starting_line,
                to: r.ending_line,
                commit: BlameCommit {
                    committed_at_ms: parse_ms(&r.commit.committed_date)
                        .ok_or_else(|| bad(client, "commit time"))?,
                    oid: r.commit.oid,
                    headline: r.commit.message_headline,
                    author: author.filter(|a| !a.is_empty()),
                },
            })
        })
        .collect::<Result<_>>()?;
    Ok(Blame {
        ranges,
        fetched_at_ms: started_ms,
    })
}

#[derive(Debug, Deserialize)]
struct RestPr {
    number: u64,
    title: String,
    user: Option<RestUser>,
    merged_at: Option<String>,
    merge_commit_sha: Option<String>,
    base: RestBase,
}

#[derive(Debug, Deserialize)]
struct RestUser {
    login: String,
    #[serde(rename = "type")]
    kind: String,
}

impl RestUser {
    /// The login as GraphQL gives it, which every other read stores: REST
    /// adds `[bot]` to an app's (`dependabot[bot]`).
    fn login(self) -> String {
        match self.login.strip_suffix("[bot]") {
            Some(login) if self.kind == "Bot" => login.to_owned(),
            _ => self.login,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RestBase {
    repo: Option<RestRepo>,
}

#[derive(Debug, Deserialize)]
struct RestRepo {
    id: u64,
}

/// The PRs of repo `repo_db_id` that hold commit `oid`. GitHub also lists
/// PRs of other repos of the network: their numbers are not this repo's.
pub async fn prs_of_commit(client: &Client, repo_db_id: u64, oid: &str) -> Result<CommitPrs> {
    if !is_oid(oid) {
        return Err(Error::Internal("the PRs of a non-commit".into()));
    }
    let (list, more) = client
        .rest_get::<Vec<RestPr>>(&format!(
            "/repositories/{repo_db_id}/commits/{oid}/pulls?per_page=100"
        ))
        .await?;
    let prs = list
        .into_iter()
        .filter(|p| p.base.repo.as_ref().is_some_and(|r| r.id == repo_db_id))
        .map(|p| {
            let merged_at_ms = p
                .merged_at
                .as_deref()
                .map(|t| parse_ms(t).ok_or_else(|| bad(client, "merge time")))
                .transpose()?;
            let merged = merged_at_ms.is_some();
            let author_kind = crate::search::author_kind(p.user.as_ref().map(|u| u.kind.as_str()));
            Ok(CommitPr {
                number: p.number,
                title: Some(p.title),
                author: p.user.map(RestUser::login),
                author_kind,
                merged,
                merged_at_ms,
                // On a PR that is not merged it is a test merge.
                merge_oid: p.merge_commit_sha.filter(|_| merged),
            })
        })
        .collect::<Result<_>>()?;
    Ok(CommitPrs { prs, more })
}
