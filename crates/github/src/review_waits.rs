//! The review wait in place (#891, `ngt_core::review_wait`): a repo's
//! merged PRs with their creation, their first ready and draft events
//! and their first reviews.
//!
//! Measured on 2026-11-30 (public repos, a page of 50 PRs merged in 30
//! days): 1 point per page (`rateLimit(dryRun: true)`, at 25 and 50 too),
//! about 1.7 to 1.9 s on cli/cli, vercel/next.js and grafana/grafana; 2.1
//! to 2.2 s on next.js with `reviews(first: 25)`. The timeline asks two
//! event kinds only: doc 72's rich timelines that timed out at 50 asked
//! many. `reviews(first: 10)` cut 6 of 50 next.js PRs (bots review
//! often), `first: 25` cut 1.

use ngt_core::review_wait::{MergedPr, Page, Review, Switch};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::time::{format_ms, parse_ms};

/// 1 point per page of 50. `states` leaves out a pending review.
pub const QUERY: &str = "query ($q: String!, $after: String) {
  search(type: ISSUE, query: $q, first: 50, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      __typename
      ... on PullRequest {
        number createdAt mergedAt baseRefName
        author { __typename login }
        switches: timelineItems(itemTypes: [READY_FOR_REVIEW_EVENT, CONVERT_TO_DRAFT_EVENT], first: 10) {
          filteredCount
          nodes { __typename ... on ReadyForReviewEvent { createdAt } ... on ConvertToDraftEvent { createdAt } }
        }
        firstReviews: reviews(first: 25, states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]) {
          totalCount
          nodes { author { __typename login } state submittedAt }
        }
      }
    }
  }
}";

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
    created_at: Option<String>,
    merged_at: Option<String>,
    base_ref_name: Option<String>,
    author: Option<Login>,
    switches: Option<Switches>,
    first_reviews: Option<Reviews>,
}

#[derive(Debug, Deserialize)]
struct Login {
    #[serde(rename = "__typename")]
    typename: Option<String>,
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Switches {
    filtered_count: u64,
    nodes: Vec<Option<SwitchNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwitchNode {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviews {
    total_count: u64,
    nodes: Vec<Option<ReviewNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    author: Option<Login>,
    state: String,
    submitted_at: Option<String>,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("review wait answer is missing or has an invalid {what}"),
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

/// One page of PRs merged into `branch` from `from_ms` to `to_ms`.
/// `listed`: the results the page holds, PRs or not; a node GitHub left
/// `null` (a timeout) is not listed, so the page is partial.
pub async fn merged_review_waits(
    client: &Client,
    full_name: &str,
    branch: &str,
    from_ms: i64,
    to_ms: i64,
    after: Option<String>,
) -> Result<Page> {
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
        .graphql::<SearchData>(QUERY, serde_json::json!({ "q": q, "after": after }))
        .await?;
    let page = answer.data.search;
    let listed = page.nodes.iter().flatten().count() as u64;
    let mut prs = Vec::new();
    for n in page.nodes.into_iter().flatten() {
        if n.typename != "PullRequest" || n.base_ref_name.as_deref() != Some(branch) {
            continue;
        }
        let time =
            |v: Option<&str>, what: &str| v.and_then(parse_ms).ok_or_else(|| bad(client, what));
        let switches = n.switches.ok_or_else(|| bad(client, "event list"))?;
        let listed_switches: Vec<Switch> = switches
            .nodes
            .into_iter()
            .flatten()
            .map(|s| {
                let ready = match s.typename.as_str() {
                    "ReadyForReviewEvent" => true,
                    "ConvertToDraftEvent" => false,
                    _ => return Err(bad(client, "event kind")),
                };
                Ok(Switch {
                    ready,
                    at_ms: time(s.created_at.as_deref(), "event time")?,
                })
            })
            .collect::<Result<_>>()?;
        let reviews = n.first_reviews.ok_or_else(|| bad(client, "review list"))?;
        let listed_reviews: Vec<Review> = reviews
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
        prs.push(MergedPr {
            number: n.number.ok_or_else(|| bad(client, "PR number"))?,
            created_at_ms: time(n.created_at.as_deref(), "creation time")?,
            merged_at_ms: time(n.merged_at.as_deref(), "merge time")?,
            author: n.author.map(|a| a.login),
            switches_total: switches.filtered_count.max(listed_switches.len() as u64),
            switches: listed_switches,
            reviews_total: reviews.total_count.max(listed_reviews.len() as u64),
            reviews: listed_reviews,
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
    Ok(Page {
        prs,
        count: page.issue_count,
        listed,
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
        let e = merged_review_waits(&client, "org/secret", "codename+falcon", 0, 1, None)
            .await
            .err()
            .unwrap();
        assert!(e.to_string().contains("codename+falcon"), "{e}");
        assert_eq!(e.log_text(), "github.com returned an error");
        assert_eq!(e.untrusted_fields(), ["message"]);
    }
}
