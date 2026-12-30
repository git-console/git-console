//! A PR's files and patches over REST (NEX-29). GraphQL has no patches.
//!
//! One diff is one snapshot: the PR's head and base are read before and
//! after the pages, and a fetch during which either moved fails instead
//! of mixing two versions. GitHub lists at most 3,000 files (30 pages of
//! 100). The head and base come from one small GraphQL query (NEX-217,
//! 1 point): on cli/cli it took 499 to 657 ms, REST `pulls/{n}` 832 to
//! 1,015 ms, with the same values.

use gic_core::diff::{FileDiff, FileStatus, PrDiff};
use gic_core::{Error, Result};
use serde::Deserialize;
use serde_json::json;

use crate::client::Client;

pub const HEAD: &str = include_str!("diff_head.graphql");

const PAGE: u32 = 100;
const MAX_PAGES: u32 = 30;

#[derive(Debug, Deserialize)]
struct HeadData {
    repository: Option<HeadRepo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadRepo {
    pull_request: Option<Head>,
}

/// What a diff is for: the PR's head and base, and how many files it
/// changes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    #[serde(deserialize_with = "crate::oid::required")]
    head_ref_oid: String,
    #[serde(deserialize_with = "crate::oid::required")]
    base_ref_oid: String,
    base_ref_name: String,
    changed_files: u64,
}

impl Head {
    /// The same version of the PR: its files are the same.
    fn same(&self, other: &Head) -> bool {
        (&self.head_ref_oid, &self.base_ref_oid, &self.base_ref_name)
            == (
                &other.head_ref_oid,
                &other.base_ref_oid,
                &other.base_ref_name,
            )
    }
}

async fn head(client: &Client, owner: &str, name: &str, number: u64) -> Result<Head> {
    let vars = json!({ "owner": owner, "name": name, "number": number });
    let data = client.graphql::<HeadData>(HEAD, vars).await?.data;
    data.repository
        .and_then(|r| r.pull_request)
        .ok_or_else(|| Error::NotFound {
            what: format!("pull request {owner}/{name}#{number}"),
        })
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
    let (owner, repo) = name
        .split_once('/')
        .ok_or_else(|| Error::Internal("not owner/repo".into()))?;
    let pull_path = format!("/repos/{name}/pulls/{number}");
    let before = head(client, owner, repo, number).await?;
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
                    .filter(|sha| f.status != "removed" && gic_proto::is_oid(sha))
                    .map(|sha| sha.to_ascii_lowercase()),
            }
        }));
        if !next {
            break;
        }
    }
    let after = head(client, owner, repo, number).await?;
    if !after.same(&before) {
        return Err(Error::Host {
            host: client.host().to_string(),
            message: "the PR changed while its files were read; try again".into(),
        });
    }
    Ok(PrDiff {
        head_oid: before.head_ref_oid,
        base_oid: before.base_ref_oid,
        base_ref: Some(before.base_ref_name),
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
