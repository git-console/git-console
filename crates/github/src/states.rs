//! The state of PRs and issues by node ID (NEX-100, #645). After an incomplete section
//! sync, the members the walk did not see are read here: a closed, merged
//! or gone PR then leaves a section of open PRs at once.

use ngt_core::triage::StateNow;
use ngt_core::{Error, Result};
use ngt_proto::PrState;
use serde::Deserialize;

use crate::client::Client;

pub(crate) const STATES: &str = "query ($ids: [ID!]!) {\n  nodes(ids: $ids) { __typename ... on PullRequest { id state } }\n}\n";

#[derive(Debug, Deserialize)]
struct Data {
    nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    state: Option<String>,
}

/// The state of each PR. GitHub fails a whole batch when one node is gone
/// (`NOT_FOUND`, HTTP 200): such a batch is read in halves, and a single
/// PR it cannot find is `None`. A node that is not a PR is left out, and
/// so is one an organization keeps from the token (NEX-140): GitHub
/// answers `null` and a `FORBIDDEN` error for it, and the rest as usual.
pub async fn states_of(
    client: &Client,
    node_ids: &[String],
) -> Result<Vec<(String, Option<PrState>)>> {
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        match client
            .graphql_partial::<Data>(STATES, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => out.extend(states_from(client.host(), answer.data)?),
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => out.push((ids[0].clone(), None)),
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn states_from(host: &ngt_proto::Host, data: Data) -> Result<Vec<(String, Option<PrState>)>> {
    let bad = || Error::Host {
        host: host.to_string(),
        message: "a PR state answer has no ID or an unknown state".into(),
    };
    data.nodes
        .into_iter()
        .flatten()
        .filter(|n| n.typename == "PullRequest")
        .map(|n| {
            let state = match n.state.as_deref() {
                Some("OPEN") => PrState::Open,
                Some("CLOSED") => PrState::Closed,
                Some("MERGED") => PrState::Merged,
                _ => return Err(bad()),
            };
            Ok((n.id.ok_or_else(bad)?, Some(state)))
        })
        .collect()
}

/// What GitHub says now of issues, by node ID (#645). 100 cost 1 point
/// and about 1 s (cli/cli, 2026-11-24, also by a dry run).
pub(crate) const ISSUES: &str = "query ($ids: [ID!]!) {\n  nodes(ids: $ids) { __typename ... on Issue { state updatedAt repository { databaseId } } }\n}\n";

#[derive(Debug, Deserialize)]
struct IssueData {
    nodes: Vec<Option<IssueNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueNode {
    #[serde(rename = "__typename")]
    typename: String,
    state: Option<String>,
    updated_at: Option<String>,
    repository: Option<IssueRepo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueRepo {
    database_id: Option<u64>,
}

/// What GitHub says now of each issue of repo `repo_db_id`, one request.
/// An ID GitHub has no node for is gone (deleted, or made a discussion);
/// an issue that answers from another repo moved, so it is gone from
/// this one. One an organization keeps from the token is left out.
pub async fn issues_of(
    client: &Client,
    repo_db_id: u64,
    node_ids: &[String],
) -> Result<Vec<(String, StateNow)>> {
    let answer = client
        .graphql_nodes::<IssueData>(ISSUES, serde_json::json!({ "ids": node_ids }))
        .await?;
    issues_from(
        client.host(),
        repo_db_id,
        node_ids,
        answer.data,
        &answer.gone,
    )
}

fn issues_from(
    host: &ngt_proto::Host,
    repo_db_id: u64,
    node_ids: &[String],
    data: IssueData,
    gone: &[usize],
) -> Result<Vec<(String, StateNow)>> {
    // GitHub answers in the order asked, a `null` per ID it gives nothing
    // for.
    if data.nodes.len() != node_ids.len() {
        return Err(Error::Host {
            host: host.to_string(),
            message: "an issue state answer does not hold one place per issue asked".into(),
        });
    }
    let mut out = Vec::with_capacity(node_ids.len());
    for (i, (id, node)) in node_ids.iter().zip(data.nodes).enumerate() {
        // A part ngt cannot read makes that issue not known, and no other.
        let now = match node {
            None if gone.contains(&i) => StateNow::Gone,
            Some(n) if n.typename == "Issue" => {
                let repo = n.repository.and_then(|r| r.database_id);
                let updated = n.updated_at.as_deref().and_then(crate::time::parse_ms);
                match (n.state.as_deref(), repo, updated) {
                    (_, Some(repo), _) if repo != repo_db_id => StateNow::Gone,
                    (Some("OPEN"), Some(_), Some(updated_at_ms)) => {
                        StateNow::Open { updated_at_ms }
                    }
                    (Some("CLOSED"), Some(_), Some(updated_at_ms)) => {
                        StateNow::Closed { updated_at_ms }
                    }
                    _ => {
                        tracing::warn!("an issue's state answer cannot be read; it stays unknown");
                        continue;
                    }
                }
            }
            _ => continue,
        };
        out.push((id.clone(), now));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_proto::Host;

    /// Real answer, saved 2026-09-29: cli/cli#14475 (merged) and an open PR.
    #[test]
    fn states_are_read_from_a_real_answer() {
        let answer: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/states_cli.json")).unwrap();
        let data: Data = serde_json::from_value(answer["data"].clone()).unwrap();
        assert_eq!(
            states_from(&Host::github_com(), data).unwrap(),
            [
                ("PR_kwDODKw3uc8AAAABEKVfxA".into(), Some(PrState::Merged)),
                ("PR_kwDODKw3uc6AVDMZ".into(), Some(PrState::Open)),
            ]
        );
    }

    /// An unknown state is an error, never a guess.
    #[test]
    fn an_unknown_state_fails() {
        let data: Data = serde_json::from_value(serde_json::json!({ "nodes": [
            { "__typename": "PullRequest", "id": "PR_1", "state": "DRAFTED" }
        ] }))
        .unwrap();
        assert!(states_from(&Host::github_com(), data).is_err());
    }

    const CLI: u64 = 212_613_049;

    /// Real answer, saved 2026-11-24: an open issue of cli/cli, an ID with
    /// no issue, a closed issue, and microsoft/vscode#265083, which moved
    /// to another repo and answers from there to the ID its old repo gave.
    fn real() -> (IssueData, Vec<usize>) {
        let answer: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/issue_states_cli.json")).unwrap();
        let gone = answer["errors"][0]["path"][1].as_u64().unwrap() as usize;
        (
            serde_json::from_value(answer["data"].clone()).unwrap(),
            vec![gone],
        )
    }

    fn ids() -> Vec<String> {
        ["open", "gone", "closed", "moved"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn issue_states_are_read_from_a_real_answer() {
        let (data, gone) = real();
        assert_eq!(
            issues_from(&Host::github_com(), CLI, &ids(), data, &gone).unwrap(),
            [
                (
                    "open".into(),
                    StateNow::Open {
                        updated_at_ms: 1_795_463_044_000
                    }
                ),
                ("gone".into(), StateNow::Gone),
                (
                    "closed".into(),
                    StateNow::Closed {
                        updated_at_ms: 1_795_476_728_000
                    }
                ),
                ("moved".into(), StateNow::Gone),
            ]
        );
        // A `null` GitHub gives no reason for, or an access error, is not
        // known: left out.
        let (data, _) = real();
        let got = issues_from(&Host::github_com(), CLI, &ids(), data, &[]).unwrap();
        assert!(got.iter().all(|(id, _)| id != "gone"), "{got:?}");
    }

    /// An unknown state or a missing part makes the issue not known, never
    /// a guess; an answer that does not hold one place per ID asked fails.
    #[test]
    fn a_wrong_issue_state_is_not_known() {
        let one = |node: serde_json::Value| -> IssueData {
            serde_json::from_value(serde_json::json!({ "nodes": [node] })).unwrap()
        };
        let good = serde_json::json!({ "__typename": "Issue", "state": "OPEN",
            "updatedAt": "2026-11-23T19:44:04Z", "repository": { "databaseId": CLI } });
        let asked = ["I".to_owned()];
        let read = |d| issues_from(&Host::github_com(), CLI, &asked, d, &[]).unwrap();
        assert_eq!(read(one(good.clone())).len(), 1);
        for (key, value) in [
            ("state", serde_json::json!("MERGED")),
            ("state", serde_json::Value::Null),
            ("updatedAt", serde_json::json!("yesterday")),
            ("repository", serde_json::Value::Null),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert!(read(one(bad.clone())).is_empty(), "{bad}");
        }
        assert!(
            issues_from(&Host::github_com(), CLI, &ids(), one(good), &[]).is_err(),
            "four asked, one answered"
        );
    }
}
