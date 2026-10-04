//! The state of PRs by node ID (NEX-100). After an incomplete section
//! sync, the members the walk did not see are read here: a closed, merged
//! or gone PR then leaves a section of open PRs at once.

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
}
