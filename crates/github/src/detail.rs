//! One PR with its checks, reviews and review threads (NEX-26).
//!
//! One GraphQL query, about 1 point (measured with `rateLimit(dryRun:
//! true)`): cost counts connection requests, not nodes. The PR's own fields
//! use the search mapping, so the list and the detail read a PR the same way.
//!
//! Mapping is strict for identity and times: a missing ID or a bad time fails
//! the fetch, and nothing reaches the cache. Check status and conclusion are
//! kept verbatim; the view decides what it knows.

use ngt_core::cache::{
    CheckKind, CheckRecord, CommentRecord, PrDetailRecord, ReviewRecord, ThreadRecord,
};
use ngt_core::{Error, Result};
use ngt_proto::Host;
use serde::Deserialize;

use crate::search;
use crate::time::parse_ms;

/// One PR by its node ID: the refresh of an open PR.
pub const QUERY: &str = concat!(
    "query ($id: ID!) { node(id: $id) { __typename ...Detail } }\n",
    include_str!("detail.graphql")
);

/// One PR by owner, name and number: `:pr show owner/repo#123` when the
/// PR is not in the cache (NEX-42). Same fields, same cost.
pub const BY_NUMBER: &str = concat!(
    "query ($owner: String!, $name: String!, $number: Int!) {\n",
    "  repository(owner: $owner, name: $name) {\n",
    "    pullRequest(number: $number) { __typename ...Detail }\n",
    "  }\n",
    "}\n",
    include_str!("detail.graphql")
);

#[derive(Debug, Deserialize)]
pub struct DetailData {
    /// Read twice: once by the search mapping, once for the detail parts.
    pub node: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct ByNumberData {
    repository: Option<RepoNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoNode {
    pull_request: Option<serde_json::Value>,
}

impl From<ByNumberData> for DetailData {
    fn from(d: ByNumberData) -> Self {
        Self {
            node: d.repository.and_then(|r| r.pull_request),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extra {
    head_ref_oid: Option<String>,
    merge_commit: Option<MergeCommit>,
    commits: Option<Nodes<CommitNode>>,
    latest_reviews: Option<Page<GqlReview>>,
    review_requests: Option<Page<GqlRequest>>,
    review_threads: Option<Page<GqlThread>>,
}

#[derive(Debug, Deserialize)]
struct MergeCommit {
    oid: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    total_count: u64,
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    contexts: Page<GqlCheck>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCheck {
    #[serde(rename = "__typename")]
    typename: String,
    // CheckRun
    database_id: Option<u64>,
    name: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    details_url: Option<String>,
    check_suite: Option<CheckSuite>,
    // StatusContext
    id: Option<String>,
    context: Option<String>,
    state: Option<String>,
    target_url: Option<String>,
    created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSuite {
    workflow_run: Option<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    workflow: Workflow,
}

#[derive(Debug, Deserialize)]
struct Workflow {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReview {
    author: Option<Author>,
    state: String,
    submitted_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRequest {
    requested_reviewer: Option<Reviewer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviewer {
    login: Option<String>,
    combined_slug: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlThread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u64>,
    original_line: Option<u64>,
    start_line: Option<u64>,
    diff_side: Option<String>,
    comments: Page<GqlComment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlComment {
    database_id: Option<u64>,
    author: Option<Author>,
    body: String,
    created_at: String,
    diff_hunk: Option<String>,
}

/// Convert the answer for one PR.
pub fn to_record(host: &Host, data: DetailData) -> Result<PrDetailRecord> {
    let bad = |what: &str| Error::Host {
        host: host.to_string(),
        message: format!("PR detail answer is missing or has an invalid {what}"),
    };
    let node = data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.get("__typename").and_then(|t| t.as_str()) != Some("PullRequest") {
        return Err(bad("type"));
    }
    let base: search::Node = serde_json::from_value(node.clone()).map_err(|_| bad("PR"))?;
    let pr = search::to_record(host, base)?;
    let extra: Extra = serde_json::from_value(node).map_err(|e| {
        // The kind only: a serde message can quote host text (NEX-52).
        tracing::warn!("PR detail shape does not match: {:?}", e.classify());
        bad("detail")
    })?;

    // Checks must belong to the head commit, as in the list (ADR 0013).
    let last = extra
        .commits
        .and_then(|c| c.nodes.into_iter().flatten().next())
        .ok_or_else(|| bad("head commit"))?;
    if extra.head_ref_oid.as_deref() != Some(last.commit.oid.as_str()) {
        return Err(Error::Host {
            host: host.to_string(),
            message: "the PR's head commit changed during the query; try again".into(),
        });
    }
    let (checks, checks_total) = match last.commit.status_check_rollup {
        None => (Vec::new(), 0),
        Some(r) => (
            r.contexts
                .nodes
                .into_iter()
                .flatten()
                .filter_map(|c| check(c).transpose())
                .collect::<Result<Vec<_>, String>>()
                .map_err(|what| bad(&what))?,
            r.contexts.total_count,
        ),
    };

    let reviews = extra.latest_reviews.ok_or_else(|| bad("reviews"))?;
    let requests = extra
        .review_requests
        .ok_or_else(|| bad("review requests"))?;
    let threads = extra.review_threads.ok_or_else(|| bad("review threads"))?;
    let merge_oid = extra.merge_commit.map(|m| m.oid);
    if merge_oid
        .as_deref()
        .is_some_and(|o| !crate::since::is_oid(o))
    {
        return Err(bad("merge commit"));
    }
    Ok(PrDetailRecord {
        pr,
        merge_oid,
        checks,
        checks_total,
        reviews: reviews
            .nodes
            .into_iter()
            .flatten()
            .map(|r| ReviewRecord {
                author_is_bot: r.author.as_ref().is_some_and(|a| a.typename == "Bot"),
                author_login: r.author.map(|a| a.login),
                state: r.state,
                submitted_at_ms: r.submitted_at.as_deref().and_then(parse_ms),
            })
            .collect(),
        requested_reviewers: requests
            .nodes
            .into_iter()
            .flatten()
            .filter_map(|r| r.requested_reviewer)
            .filter_map(|r| r.login.or(r.combined_slug))
            .collect(),
        requested_total: requests.total_count,
        threads: threads
            .nodes
            .into_iter()
            .flatten()
            .map(thread)
            .collect::<Result<Vec<_>, String>>()
            .map_err(|what| bad(&what))?,
        threads_total: threads.total_count,
    })
}

/// One check. `Ok(None)` for a kind we do not know: it is counted in the
/// total, so the view says that some checks are not shown.
fn check(c: GqlCheck) -> Result<Option<CheckRecord>, String> {
    let time = |t: Option<String>, what: &str| -> Result<Option<i64>, String> {
        t.map(|t| parse_ms(&t).ok_or_else(|| what.to_owned()))
            .transpose()
    };
    match c.typename.as_str() {
        "CheckRun" => Ok(Some(CheckRecord {
            key: format!(
                "run:{}",
                c.database_id.filter(|v| *v > 0).ok_or("check run ID")?
            ),
            kind: CheckKind::Run,
            name: c.name.ok_or("check run name")?,
            workflow: c
                .check_suite
                .and_then(|s| s.workflow_run)
                .map(|r| r.workflow.name),
            status: Some(c.status.ok_or("check run status")?),
            conclusion: c.conclusion,
            started_at_ms: time(c.started_at, "check start time")?,
            completed_at_ms: time(c.completed_at, "check end time")?,
            url: c.details_url,
        })),
        "StatusContext" => Ok(Some(CheckRecord {
            key: format!(
                "status:{}",
                c.id.filter(|v| !v.is_empty()).ok_or("status ID")?
            ),
            kind: CheckKind::Status,
            name: c.context.ok_or("status context")?,
            workflow: None,
            status: None,
            conclusion: Some(c.state.ok_or("status state")?),
            started_at_ms: time(c.created_at, "status time")?,
            completed_at_ms: None,
            url: c.target_url,
        })),
        other => {
            tracing::warn!("unknown check kind `{other}`; not shown");
            Ok(None)
        }
    }
}

fn thread(t: GqlThread) -> Result<ThreadRecord, String> {
    if t.id.is_empty() {
        return Err("thread ID".into());
    }
    let comments = t
        .comments
        .nodes
        .into_iter()
        .flatten()
        .map(|c| {
            Ok(CommentRecord {
                db_id: c.database_id.filter(|v| *v > 0).ok_or("comment ID")?,
                author_is_bot: c.author.as_ref().is_some_and(|a| a.typename == "Bot"),
                author_login: c.author.map(|a| a.login),
                body: c.body,
                created_at_ms: parse_ms(&c.created_at).ok_or("comment time")?,
                diff_hunk: c.diff_hunk.unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(ThreadRecord {
        node_id: t.id,
        path: t.path,
        line: t.line,
        original_line: t.original_line,
        start_line: t.start_line,
        diff_side: t.diff_side,
        is_resolved: t.is_resolved,
        is_outdated: t.is_outdated,
        comments,
        comments_total: t.comments.total_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real answers from public PRs (no private text), saved 2026-09-25.
    fn fixture(name: &str) -> serde_json::Value {
        let text = match name {
            "cli_14318" => include_str!("../tests/fixtures/pr_detail_cli_14318.json"),
            "cli_13788" => include_str!("../tests/fixtures/pr_detail_cli_13788.json"),
            "k8s_142412" => include_str!("../tests/fixtures/pr_detail_k8s_142412.json"),
            _ => unreachable!(),
        };
        serde_json::from_str::<serde_json::Value>(text).unwrap()["data"].clone()
    }

    fn map(data: serde_json::Value) -> Result<PrDetailRecord> {
        to_record(&Host::github_com(), serde_json::from_value(data).unwrap())
    }

    #[test]
    fn a_merged_pr_with_resolved_threads() {
        let d = map(fixture("cli_14318")).unwrap();
        assert_eq!(
            (d.pr.number, d.pr.repo.full_name.as_str()),
            (14318, "cli/cli")
        );
        // NEX-51: the commit its merge put on trunk (cli/cli uses merge
        // commits). An open PR has none.
        assert_eq!(
            d.merge_oid.as_deref(),
            Some("a82d1e998dc0369a16975a074e2eecdd272cc026")
        );
        assert_eq!((d.checks.len(), d.checks_total), (23, 23));
        assert!(
            d.checks
                .iter()
                .all(|c| c.kind == CheckKind::Run && c.key.starts_with("run:"))
        );
        assert!(
            d.checks
                .iter()
                .all(|c| c.status.as_deref() == Some("COMPLETED"))
        );
        assert!(
            d.checks
                .iter()
                .any(|c| c.conclusion.as_deref() == Some("SKIPPED"))
        );
        assert!(d.checks.iter().any(|c| c.workflow.is_some()));
        assert_eq!((d.threads.len(), d.threads_total), (9, 9));
        assert!(d.threads.iter().all(|t| t.is_resolved));
        // Outdated threads have no current line, only the original one.
        let outdated: Vec<_> = d.threads.iter().filter(|t| t.is_outdated).collect();
        assert_eq!(outdated.len(), 7);
        assert!(
            outdated
                .iter()
                .all(|t| t.line.is_none() && t.original_line.is_some())
        );
        for t in &d.threads {
            assert_eq!(t.comments.len() as u64, t.comments_total);
            assert!(t.comments.iter().all(|c| !c.diff_hunk.is_empty()));
        }
        assert_eq!(d.requested_total, 2);
        assert_eq!(d.reviews[0].state, "COMMENTED");
    }

    #[test]
    fn failing_checks_and_an_open_thread() {
        let d = map(fixture("cli_13788")).unwrap();
        let failed: Vec<_> = d
            .checks
            .iter()
            .filter(|c| c.conclusion.as_deref() == Some("FAILURE"))
            .collect();
        assert_eq!(failed.len(), 3);
        assert!(failed.iter().all(|c| c.completed_at_ms >= c.started_at_ms));
        let open: Vec<_> = d.threads.iter().filter(|t| !t.is_resolved).collect();
        assert_eq!(open.len(), 1);
        assert_eq!(
            (open[0].line, open[0].diff_side.as_deref()),
            (Some(84), Some("RIGHT"))
        );
    }

    #[test]
    fn commit_statuses_keep_their_state() {
        let d = map(fixture("k8s_142412")).unwrap();
        assert!(d.checks.iter().all(|c| c.kind == CheckKind::Status));
        assert!(
            d.checks
                .iter()
                .all(|c| c.key.starts_with("status:") && c.status.is_none())
        );
        let states: std::collections::BTreeSet<_> = d
            .checks
            .iter()
            .filter_map(|c| c.conclusion.as_deref())
            .collect();
        assert_eq!(
            states,
            ["FAILURE", "PENDING", "SUCCESS"].into_iter().collect()
        );
    }

    /// GitHub sends `node: null` with a `NOT_FOUND` error, which the client
    /// maps (see `tests/client.rs`). This covers `node: null` alone.
    #[test]
    fn a_missing_pr_is_not_found() {
        let err = map(serde_json::json!({ "node": null })).unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::NotFound);
    }

    #[test]
    fn checks_of_another_commit_fail_the_fetch() {
        let mut data = fixture("cli_13788");
        data["node"]["headRefOid"] = "0000000000000000000000000000000000000000".into();
        assert!(
            map(data)
                .unwrap_err()
                .to_string()
                .contains("head commit changed")
        );
    }

    /// A merge commit that is not an object ID fails the fetch; an open
    /// PR's `null` is no merge commit.
    #[test]
    fn a_bad_merge_commit_fails_the_fetch() {
        let mut data = fixture("cli_14318");
        data["node"]["mergeCommit"]["oid"] = "main".into();
        assert!(map(data).unwrap_err().to_string().contains("merge commit"));
        let mut data = fixture("cli_13788");
        data["node"]["mergeCommit"] = serde_json::Value::Null;
        assert_eq!(map(data).unwrap().merge_oid, None);
    }

    #[test]
    fn a_comment_without_an_id_fails_the_fetch() {
        let mut data = fixture("cli_13788");
        data["node"]["reviewThreads"]["nodes"][0]["comments"]["nodes"][0]["databaseId"] =
            serde_json::Value::Null;
        assert!(map(data).unwrap_err().to_string().contains("comment ID"));
    }

    #[test]
    fn an_unknown_kind_of_check_is_counted_not_shown() {
        let mut data = fixture("k8s_142412");
        let contexts =
            &mut data["node"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
        let before = contexts["nodes"].as_array().unwrap().len();
        contexts["nodes"][0] = serde_json::json!({ "__typename": "SomethingNew" });
        let d = map(data).unwrap();
        assert_eq!(d.checks.len(), before - 1);
        assert_eq!(d.checks_total as usize, before, "the total still counts it");
    }
}
