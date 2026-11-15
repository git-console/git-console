//! Base drift (NEX-387, doc 59 part c): the tip of a PR's base branch now
//! and its merge base with the PR's head, from one REST compare of the
//! branch and the head, read from page 2 with one commit per page. Page 1
//! holds the changed files with their patches (0.5 to 1.6 MB, cut at 300
//! files); page 2 holds the same merge base and counts in 11 to 30 KB
//! (doc 59, measured 2026-11-13). The repo's default branch comes from
//! one more REST read of the repo. No GraphQL point.

use serde::Deserialize;

use ngt_core::drift::MergeBase;
use ngt_core::{Error, Result};

use crate::client::Client;

#[derive(Debug, Deserialize)]
struct Compare {
    /// The first ref of the compare: the branch, at its tip now.
    base_commit: Commit,
    merge_base_commit: Commit,
    /// Commits the branch has that the head has not.
    behind_by: u64,
}

#[derive(Debug, Deserialize)]
struct Commit {
    sha: String,
    commit: Inner,
}

#[derive(Debug, Deserialize)]
struct Inner {
    committer: Option<Committer>,
}

#[derive(Debug, Deserialize)]
struct Committer {
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Repo {
    default_branch: String,
}

/// The tip of `branch` now and its merge base with `head`. `None`: the
/// host has no such branch or commit (HTTP 404).
pub async fn branch_merge_base(
    client: &Client,
    repo_db_id: u64,
    branch: &str,
    head: &str,
) -> Result<Option<MergeBase>> {
    if branch.is_empty() || !crate::since::is_oid(head) {
        return Err(Error::Internal("a merge base of a non-commit".into()));
    }
    let path = format!(
        "/repositories/{repo_db_id}/compare/{}...{head}?per_page=1&page=2",
        crate::landed::encode(branch)
    );
    let c = match client.rest_get::<Compare>(&path).await {
        Ok((c, _)) => c,
        Err(Error::NotFound { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let (repo, _) = client
        .rest_get::<Repo>(&format!("/repositories/{repo_db_id}"))
        .await?;
    let time = |c: &Commit, what: &str| -> Result<Option<i64>> {
        match c.commit.committer.as_ref().and_then(|c| c.date.as_deref()) {
            None => Ok(None),
            Some(t) => crate::time::parse_ms(t)
                .map(Some)
                .ok_or_else(|| bad(client, what)),
        }
    };
    for (c, what) in [
        (&c.base_commit, "tip"),
        (&c.merge_base_commit, "merge base"),
    ] {
        if !crate::since::is_oid(&c.sha) {
            return Err(bad(client, what));
        }
    }
    if repo.default_branch.is_empty() {
        return Err(bad(client, "default branch"));
    }
    Ok(Some(MergeBase {
        default_branch: repo.default_branch,
        tip_at_ms: time(&c.base_commit, "tip time")?,
        merge_base_at_ms: time(&c.merge_base_commit, "merge base time")?,
        tip_oid: c.base_commit.sha,
        merge_base_oid: c.merge_base_commit.sha,
        host_commits: c.behind_by,
    }))
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("compare answer is missing or has an invalid {what}"),
    }
}
