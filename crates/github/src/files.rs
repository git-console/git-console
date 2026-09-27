//! A PR's files and patches over REST (NEX-29). GraphQL has no patches.
//!
//! One diff is one snapshot: the PR's head is read before and after the
//! pages, and a fetch during which the head moved fails instead of mixing
//! two versions. GitHub lists at most 3,000 files (30 pages of 100).

use ngt_core::diff::{FileDiff, FileStatus, PrDiff};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;

const PAGE: u32 = 100;
const MAX_PAGES: u32 = 30;

#[derive(Debug, Deserialize)]
struct Pull {
    head: Sha,
    base: Sha,
    changed_files: u64,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhFile {
    filename: String,
    status: String,
    additions: u64,
    deletions: u64,
    patch: Option<String>,
    previous_filename: Option<String>,
    /// The file's blob at the head; for a removed file, the old blob.
    sha: Option<String>,
}

/// `owner/repo` with only the characters GitHub allows, so nothing else
/// reaches a URL path.
pub(crate) fn checked_name(full_name: &str) -> Result<&str> {
    let ok = full_name.split_once('/').is_some_and(|(owner, repo)| {
        let part = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        part(owner) && part(repo)
    });
    if ok {
        Ok(full_name)
    } else {
        Err(Error::Internal(format!("`{full_name}` is not owner/repo")))
    }
}

pub async fn pr_diff(
    client: &Client,
    full_name: &str,
    number: u64,
    started_ms: i64,
) -> Result<PrDiff> {
    let name = checked_name(full_name)?;
    let pull_path = format!("/repos/{name}/pulls/{number}");
    let (before, _) = client.rest_get::<Pull>(&pull_path).await?;
    let mut files = Vec::new();
    for page in 1..=MAX_PAGES {
        let (batch, next) = client
            .rest_get::<Vec<GhFile>>(&format!("{pull_path}/files?per_page={PAGE}&page={page}"))
            .await?;
        files.extend(batch.into_iter().map(|f| {
            FileDiff {
                path: f.filename,
                previous_path: f.previous_filename,
                status: FileStatus::parse(&f.status),
                additions: f.additions,
                deletions: f.deletions,
                patch: f.patch,
                // Only a checked oid reaches the cache and a query (NEX-72).
                blob_oid: f
                    .sha
                    .filter(|sha| f.status != "removed" && crate::since::is_oid(sha))
                    .map(|sha| sha.to_ascii_lowercase()),
            }
        }));
        if !next {
            break;
        }
    }
    let (after, _) = client.rest_get::<Pull>(&pull_path).await?;
    if after.head.sha != before.head.sha || after.base.sha != before.base.sha {
        return Err(Error::Host {
            host: client.host().to_string(),
            message: "the PR changed while its files were read; try again".into(),
        });
    }
    Ok(PrDiff {
        head_oid: before.head.sha,
        base_oid: before.base.sha,
        base_ref: before.base.git_ref,
        files,
        files_total: before.changed_files,
        fetched_at_ms: started_ms,
        blob_oids_known: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_repo_names_reach_a_url() {
        assert!(checked_name("cli/cli").is_ok());
        assert!(checked_name("org/my.repo_x-1").is_ok());
        for bad in [
            "cli",
            "cli/cli/x",
            "../x",
            "a/..",
            "a/b?c=1",
            "a/b#1",
            "a/ b",
            "/b",
        ] {
            assert!(checked_name(bad).is_err(), "{bad}");
        }
    }
}
