//! The issues some PRs close, and the open PRs that close each (NEX-261,
//! founder 2026-11-02), by node ID, for `:next`'s duplicates.
//!
//! Live on cli/cli (2026-11-02, 50 open PRs): 28 close an issue, and 4
//! issues have 2 open PRs. `includeClosedPrs: false` still gives merged
//! PRs, and `totalCount` counts them: only `OPEN` PRs are kept. 25 PRs
//! cost 1 point; with each linking PR's checks they cost 9, so the
//! rollups come in a query of their own, for the PRs of a group only.

use gic_core::links::{Issue, LinkingPr, Links};
use gic_core::provider::IssueLinks;
use gic_core::{Error, Result};
use gic_proto::ReviewDecision;
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// Each PR's first 3 issues, and the first 10 PRs that close each.
pub(crate) const QUERY: &str = "query ($ids: [ID!]!) {
  nodes(ids: $ids) { __typename ... on PullRequest {
    id
    closingIssuesReferences(first: 3) { totalCount nodes {
      number repository { nameWithOwner }
      closedByPullRequestsReferences(first: 10, includeClosedPrs: false) { totalCount nodes {
        id number title state isDraft createdAt reviewDecision
        repository { nameWithOwner }
        author { __typename login }
      } }
    } }
  } }
}
";

/// The rollup of each PR's head checks.
pub(crate) const ROLLUPS: &str = "query ($ids: [ID!]!) {
  nodes(ids: $ids) { __typename ... on PullRequest {
    id
    commits(last: 1) { nodes { commit { oid statusCheckRollup { state } } } }
  } }
}
";

#[derive(Debug, Deserialize)]
pub struct NodesData {
    pub nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinksPr {
    id: String,
    closing_issues_references: Connection<IssueNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    total_count: u64,
    nodes: Vec<Option<T>>,
}

impl<T> Connection<T> {
    /// GitHub counts more than it gave: past the page, or a `null` node,
    /// which it hides from the token (#987).
    fn cut(&self) -> bool {
        self.total_count > self.nodes.iter().flatten().count() as u64
    }
}

#[derive(Debug, Deserialize)]
struct Repo {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueNode {
    number: u64,
    repository: Repo,
    closed_by_pull_requests_references: Connection<PrNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    id: String,
    number: u64,
    title: String,
    state: String,
    is_draft: bool,
    created_at: String,
    review_decision: Option<String>,
    repository: Repo,
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
struct Author {
    #[serde(rename = "__typename")]
    typename: Option<String>,
    login: String,
}

#[derive(Debug, Deserialize)]
struct RollupPr {
    id: String,
    commits: Commits,
}

#[derive(Debug, Deserialize)]
struct Commits {
    nodes: Vec<Option<CommitNode>>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    /// Missing: an answer from before #766.
    oid: Option<String>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
}

/// Which query `by_ids` sends.
#[derive(Clone, Copy)]
enum Query {
    Links,
    Rollups,
}

/// Read a query for some PRs by node ID. A PR an organization hides from
/// the token comes back `null` and is left out (NEX-143); a gone PR, or a
/// batch GitHub stops for asking too much, is read again in halves, as
/// `asks::asks_of` does.
async fn by_ids<T>(
    client: &Client,
    query: Query,
    node_ids: &[String],
    map: impl Fn(NodesData) -> Result<Vec<T>>,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        let vars = serde_json::json!({ "ids": ids });
        let answer = match query {
            Query::Links => client.graphql_partial::<NodesData>(QUERY, vars).await,
            Query::Rollups => client.graphql_partial::<NodesData>(ROLLUPS, vars).await,
        };
        match answer {
            Ok(answer) => out.extend(map(answer.data)?),
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => {}
            Err(e) if crate::client::asked_too_much(&e) && ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(e) if crate::client::asked_too_much(&e) => {
                tracing::warn!("one PR's issue links ask too much; they stay unread");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// The issues some PRs close, at most 25.
pub async fn links_of(client: &Client, node_ids: &[String]) -> Result<Vec<IssueLinks>> {
    let host = client.host().clone();
    by_ids(client, Query::Links, node_ids, |data| {
        links_from(&host, data)
    })
    .await
}

/// The rollups of some PRs' heads, at most 50.
pub async fn rollups_of(
    client: &Client,
    node_ids: &[String],
) -> Result<gic_core::provider::Rollups> {
    let host = client.host().clone();
    by_ids(client, Query::Rollups, node_ids, |data| {
        rollups_from(&host, data)
    })
    .await
}

fn bad(host: &gic_proto::Host) -> Error {
    Error::Host {
        host: host.to_string(),
        message: "issue-links answer is missing or has an invalid PR".into(),
    }
}

fn of_kind(node: &serde_json::Value, kind: &str) -> bool {
    node.get("__typename").and_then(|t| t.as_str()) == Some(kind)
}

/// Map the answer. Strict: a PR of another shape, or a time gic cannot
/// read, fails the whole read, so a half-understood answer is never
/// stored. A node of another kind is left out.
pub fn links_from(host: &gic_proto::Host, data: NodesData) -> Result<Vec<IssueLinks>> {
    // The kind only: a serde message can quote host text (NEX-52).
    let shape = |e: serde_json::Error| {
        tracing::warn!("issue-links shape does not match: {:?}", e.classify());
        bad(host)
    };
    let mut out = Vec::new();
    for node in data.nodes.into_iter().flatten() {
        if !of_kind(&node, "PullRequest") {
            continue;
        }
        let pr: LinksPr = serde_json::from_value(node).map_err(shape)?;
        let read = pr.closing_issues_references;
        let mut issues = Vec::new();
        for issue in read.nodes.iter().flatten() {
            let closers = &issue.closed_by_pull_requests_references;
            let mut prs = Vec::new();
            for p in closers.nodes.iter().flatten() {
                if p.state != "OPEN" {
                    continue;
                }
                let created_at_ms = parse_ms(&p.created_at).ok_or_else(|| bad(host))?;
                prs.push(LinkingPr {
                    node_id: p.id.clone(),
                    repo: p.repository.name_with_owner.clone(),
                    number: p.number,
                    title: p.title.clone(),
                    author: p.author.as_ref().map(|a| a.login.clone()),
                    author_kind: crate::search::author_kind(
                        p.author.as_ref().and_then(|a| a.typename.as_deref()),
                    ),
                    draft: p.is_draft,
                    created_at_ms,
                    review: review(p.review_decision.as_deref()),
                    ci: None,
                    row: None,
                    head_oid: None,
                });
            }
            issues.push(Issue {
                repo: issue.repository.name_with_owner.clone(),
                number: issue.number,
                more: closers.cut(),
                prs,
            });
        }
        out.push(IssueLinks {
            node_id: pr.id,
            links: Links {
                more_issues: read.cut(),
                issues,
            },
        });
    }
    Ok(out)
}

/// GitHub's review decision. A word new to gic is not known, never "none
/// required" (NEX-90).
fn review(word: Option<&str>) -> Option<Option<ReviewDecision>> {
    match word {
        None => Some(None),
        Some("APPROVED") => Some(Some(ReviewDecision::Approved)),
        Some("CHANGES_REQUESTED") => Some(Some(ReviewDecision::ChangesRequested)),
        Some("REVIEW_REQUIRED") => Some(Some(ReviewDecision::ReviewRequired)),
        Some(_) => {
            tracing::warn!("unknown reviewDecision of a linking PR; it stays unknown");
            None
        }
    }
}

/// Map the rollups. A PR with no commit listed has CI not known.
pub fn rollups_from(
    host: &gic_proto::Host,
    data: NodesData,
) -> Result<gic_core::provider::Rollups> {
    let shape = |e: serde_json::Error| {
        tracing::warn!("rollups shape does not match: {:?}", e.classify());
        bad(host)
    };
    let mut out = Vec::new();
    for node in data.nodes.into_iter().flatten() {
        if !of_kind(&node, "PullRequest") {
            continue;
        }
        let pr: RollupPr = serde_json::from_value(node).map_err(shape)?;
        let head = pr.commits.nodes.into_iter().flatten().next();
        let ci = head.as_ref().and_then(|c| {
            let (state, known) = crate::search::rollup_state(
                c.commit
                    .status_check_rollup
                    .as_ref()
                    .map(|r| r.state.as_str()),
            );
            known.then_some(state)
        });
        // The commit the rollup is of (#766); one gic cannot read is none.
        let head = head
            .and_then(|c| c.commit.oid)
            .filter(|o| crate::issues::is_oid(o));
        out.push((pr.id, ci, head));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_proto::{AuthorKind, CiState};

    fn fixture(name: &str) -> serde_json::Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn data(v: &serde_json::Value) -> NodesData {
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    fn read(v: &serde_json::Value) -> Result<Vec<IssueLinks>> {
        links_from(&gic_proto::Host::github_com(), data(v))
    }

    /// Cut from cli/cli (2026-11-02): two PRs in a group of two each, one
    /// PR alone on its issue, one whose issue a merged PR also closes,
    /// and one that closes no issue.
    #[test]
    fn issue_links_read() {
        let got = read(&fixture("issue_links_cli_five_prs.json")).unwrap();
        let groups: Vec<(u64, Vec<u64>, bool)> = got
            .iter()
            .flat_map(|l| &l.links.issues)
            .map(|i| (i.number, i.prs.iter().map(|p| p.number).collect(), i.more))
            .collect();
        assert_eq!(
            groups,
            [
                (11247, vec![13348, 13798], false),
                (13546, vec![13758, 13788], false),
                (14844, vec![14845], false),
                // #10547 is merged: GitHub gives it with `includeClosedPrs:
                // false`, and counts it.
                (10527, vec![11500], false),
            ]
        );
        assert_eq!(got.len(), 5);
        assert!(got[4].links.issues.is_empty());
        assert!(got.iter().all(|l| !l.links.more_issues));
        let p = &got[3].links.issues[0].prs[0];
        assert_eq!(
            (p.draft, p.author_kind, p.review, p.ci),
            (
                true,
                AuthorKind::User,
                Some(Some(ReviewDecision::ReviewRequired)),
                None
            )
        );
        assert_eq!(got[0].links.issues[0].bots(), Some(0));
    }

    /// More PRs than read make the issue's open PRs a floor; more issues
    /// than read say so. A time gic cannot read fails the whole answer.
    #[test]
    fn more_than_read_and_a_bad_time() {
        let mut v = fixture("issue_links_cli_five_prs.json");
        let pr = &mut v["data"]["nodes"][0]["closingIssuesReferences"];
        pr["totalCount"] = 4.into();
        pr["nodes"][0]["closedByPullRequestsReferences"]["totalCount"] = 11.into();
        let got = read(&v).unwrap();
        assert!(got[0].links.more_issues);
        assert!(got[0].links.issues[0].more);
        assert_eq!(got[0].links.issues[0].bots(), None);
        v["data"]["nodes"][1]["closingIssuesReferences"]["nodes"][0]["closedByPullRequestsReferences"]
            ["nodes"][0]["createdAt"] = "yesterday".into();
        assert!(read(&v).is_err());
    }

    /// #987: a PR or an issue that GitHub hides from the token is a `null`
    /// node, and `totalCount` counts it: the list is not whole.
    #[test]
    fn a_hidden_node_makes_the_list_a_floor() {
        let mut v = fixture("issue_links_cli_five_prs.json");
        let issue = |v: &mut serde_json::Value, pr: usize| {
            v["data"]["nodes"][pr]["closingIssuesReferences"]["nodes"][0].take()
        };
        // A closing PR in a private repo: one of two is left.
        v["data"]["nodes"][0]["closingIssuesReferences"]["nodes"][0]["closedByPullRequestsReferences"]
            ["nodes"][1]
            .take();
        // The whole issue, in a private repo.
        issue(&mut v, 1);
        let got = read(&v).unwrap();
        let first = &got[0].links;
        assert_eq!((first.issues[0].prs.len(), first.issues[0].more), (1, true));
        assert_eq!(first.issues[0].bots(), None, "not known");
        assert!(!first.more_issues);
        assert!(got[1].links.issues.is_empty());
        assert!(got[1].links.more_issues, "not known to close none");
    }

    /// A word new to gic is not known; a bot's kind comes from GitHub's
    /// type.
    #[test]
    fn unknown_review_and_bot_kind() {
        let mut v = fixture("issue_links_cli_five_prs.json");
        let p = &mut v["data"]["nodes"][0]["closingIssuesReferences"]["nodes"][0]["closedByPullRequestsReferences"]
            ["nodes"][0];
        p["reviewDecision"] = "MAYBE".into();
        p["author"]["__typename"] = "Bot".into();
        let got = read(&v).unwrap();
        let issue = &got[0].links.issues[0];
        assert_eq!(issue.prs[0].review, None);
        assert_eq!(issue.prs[0].author_kind, AuthorKind::Bot);
        assert_eq!(issue.bots(), Some(1));
    }

    /// Success, failure, and no checks at all (`null`): none, not
    /// unknown. A state new to gic is not known.
    #[test]
    fn rollups_read() {
        let mut v = fixture("issue_links_ci_cli_four_prs.json");
        let host = gic_proto::Host::github_com();
        let read = rollups_from(&host, data(&v)).unwrap();
        // The head each rollup is of (#766; cut live 2026-11-26).
        let heads: Vec<_> = read.iter().map(|(_, _, h)| h.as_deref()).collect();
        assert_eq!(
            heads,
            [
                Some("2cd48dc3741585389ca1a788cb5969720ce2d2a7"),
                Some("71a6960b240de0550584ad60f27d26df59ddb3cf"),
                Some("ce08f095a8f75b3835479d0cc1b7b593404070e3"),
                Some("2537a3b6931a787d6b4b0ab686cd4cf7eda0dfda"),
            ]
        );
        let got: Vec<_> = read.into_iter().map(|(_, ci, _)| ci).collect();
        assert_eq!(
            got,
            [
                Some(Some(CiState::Success)),
                Some(None),
                Some(Some(CiState::Success)),
                Some(Some(CiState::Failure)),
            ]
        );
        v["data"]["nodes"][0]["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] =
            "SOON".into();
        v["data"]["nodes"][1]["commits"]["nodes"] = serde_json::json!([]);
        // A head gic cannot read is none, never a guess.
        v["data"]["nodes"][2]["commits"]["nodes"][0]["commit"]["oid"] = "CE08F095".into();
        let got = rollups_from(&host, data(&v)).unwrap();
        assert_eq!((got[0].1, got[1].1), (None, None));
        assert_eq!((got[1].2.as_deref(), got[2].2.as_deref()), (None, None));
    }
}
