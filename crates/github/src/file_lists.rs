//! The changed files of many open PRs at once (NEX-173), for change
//! areas and the overlap map: GitHub's first page of each PR's files,
//! with its count, head and base.
//!
//! Cost: 1 point for 50 PRs (`rateLimit(dryRun: true)` and live on
//! zephyr, 2026-10-06; 100 PRs were 1 point too). A list longer than one
//! page is cut, never paged here: the PR view reads it whole.

use ngt_core::files::{ChangeType, ChangedFile, FileList};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::since::is_oid;

pub const QUERY: &str = include_str!("file_lists.graphql");

#[derive(Debug, Deserialize)]
pub(crate) struct Data {
    nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    head_ref_oid: Option<String>,
    base_ref_name: Option<String>,
    changed_files: Option<u64>,
    files: Option<Files>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Files {
    total_count: u64,
    nodes: Option<Vec<Option<FileNode>>>,
}

/// One `PullRequestChangedFile`, as both file reads ask for it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileNode {
    pub(crate) path: String,
    additions: u64,
    deletions: u64,
    change_type: Option<String>,
}

impl FileNode {
    pub(crate) fn changed(&self) -> ChangedFile {
        ChangedFile {
            path: self.path.clone(),
            additions: self.additions,
            deletions: self.deletions,
            change: self.change_type.as_deref().and_then(ChangeType::parse),
        }
    }
}

/// The count of a PR's files: the larger of the list's count and the
/// PR's `changedFiles`, so a list shorter than either is cut.
pub(crate) fn total(total_count: u64, changed_files: Option<u64>) -> u64 {
    total_count.max(changed_files.unwrap_or(0))
}

/// The lists of each PR. GitHub fails a whole batch when one node is
/// gone (`NOT_FOUND`, HTTP 200): such a batch is read in halves, and a PR
/// it cannot find is left out. So is one an organization keeps from the
/// token (`null` with a `FORBIDDEN` error, NEX-140) and one whose answer
/// misses its head, base or files.
pub async fn file_lists(
    client: &Client,
    node_ids: &[String],
    started_ms: i64,
) -> Result<Vec<(String, FileList)>> {
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        match client
            .graphql_partial::<Data>(QUERY, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => out.extend(lists_from(answer.data, started_ms)?),
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// The lists of one recorded answer (`{"data": …}`), for tests that
/// store real answers in a cache.
pub fn from_answer(answer: &str, started_ms: i64) -> Result<Vec<(String, FileList)>> {
    let v: serde_json::Value =
        serde_json::from_str(answer).map_err(|e| Error::Internal(format!("not JSON: {e}")))?;
    let data: Data = serde_json::from_value(v["data"].clone())
        .map_err(|e| Error::Internal(format!("not a file-list answer: {e}")))?;
    lists_from(data, started_ms)
}

fn lists_from(data: Data, started_ms: i64) -> Result<Vec<(String, FileList)>> {
    let mut out = Vec::new();
    for n in data.nodes.into_iter().flatten() {
        if n.typename != "PullRequest" {
            continue;
        }
        let (Some(id), Some(head), Some(base), Some(files)) =
            (n.id, n.head_ref_oid, n.base_ref_name, n.files)
        else {
            continue;
        };
        if !is_oid(&head) {
            return Err(Error::Internal("a PR's head is not an object ID".into()));
        }
        if base.is_empty() {
            continue;
        }
        let listed: Vec<ChangedFile> = files
            .nodes
            .unwrap_or_default()
            .iter()
            .map(|f| f.as_ref().map(FileNode::changed))
            .collect::<Option<Vec<_>>>()
            // A `null` file: the list is cut there.
            .unwrap_or_else(Vec::new);
        let total = total(files.total_count, n.changed_files).max(listed.len() as u64);
        out.push((
            id,
            FileList {
                head_oid: head.to_ascii_lowercase(),
                base_ref: base,
                files: listed,
                total,
                fetched_at_ms: started_ms,
            },
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/file_lists_cli.json");

    fn data(json: &str) -> Data {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    /// A real answer: each PR's files with their counts, head and base,
    /// and a list cut at GitHub's first page.
    #[test]
    fn file_lists_are_read_from_a_real_answer() {
        let lists = lists_from(data(FIXTURE), 7).unwrap();
        assert!(lists.len() >= 2, "the fixture holds a short and a cut list");
        for (id, l) in &lists {
            assert!(id.starts_with("PR_"));
            assert_eq!(l.head_oid.len(), 40);
            assert!(!l.base_ref.is_empty());
            assert_eq!(l.fetched_at_ms, 7);
            assert!(l.files.iter().all(|f| f.change.is_some()), "{id}");
        }
        assert!(
            lists
                .iter()
                .any(|(_, l)| l.complete() && !l.files.is_empty())
        );
        let cut = lists
            .iter()
            .find(|(_, l)| !l.complete())
            .expect("a cut list");
        assert_eq!(cut.1.files.len(), 100);
        assert!(cut.1.total > 100);
    }

    /// A change type new to ngt keeps the path; a missing head or base
    /// leaves the PR out; a `null` file makes the list cut.
    #[test]
    fn odd_answers_stay_unknown() {
        let json = serde_json::json!({ "data": { "nodes": [
            { "__typename": "PullRequest", "id": "PR_1", "headRefOid": "a".repeat(40),
              "baseRefName": "main", "changedFiles": 2,
              "files": { "totalCount": 2, "nodes": [
                { "path": "a.rs", "additions": 1, "deletions": 0, "changeType": "SOMETHING_NEW" },
                { "path": "b.rs", "additions": 0, "deletions": 3, "changeType": "DELETED" } ] } },
            { "__typename": "PullRequest", "id": "PR_2", "headRefOid": null,
              "baseRefName": "main", "changedFiles": 1,
              "files": { "totalCount": 1, "nodes": [] } },
            { "__typename": "PullRequest", "id": "PR_3", "headRefOid": "b".repeat(40),
              "baseRefName": "main", "changedFiles": 2,
              "files": { "totalCount": 2, "nodes": [
                { "path": "a.rs", "additions": 1, "deletions": 0, "changeType": "ADDED" }, null ] } },
            null,
            { "__typename": "Issue", "id": "I_1" }
        ] } })
        .to_string();
        let lists = lists_from(data(&json), 1).unwrap();
        let ids: Vec<&str> = lists.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["PR_1", "PR_3"]);
        assert_eq!(lists[0].1.files[0].change, None);
        assert_eq!(lists[0].1.files[1].change, Some(ChangeType::Deleted));
        assert!(lists[0].1.complete());
        assert!(!lists[1].1.complete());
    }
}
