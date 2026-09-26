//! Review writes on GitHub (NEX-37, `ngt_core::review`).
//!
//! Every mutation goes through `Client::mutate`: sent once, never retried.
//! A mutation that answers `null` without an error made no change (seen
//! with `convertPullRequestToDraft` on a draft); that is an error too.

use ngt_core::review::{PendingReview, Reviewer, Write, WriteContext, WriteKind};
use ngt_core::{Error, Result};
use ngt_proto::Host;
use serde::Deserialize;

/// About 1 point: the PR's head, the viewer's pending review and the
/// latest reviewers.
pub const CONTEXT: &str = "query ($id: ID!) {
  viewer { login }
  node(id: $id) {
    __typename
    ... on PullRequest {
      headRefOid isDraft viewerDidAuthor
      author { login }
      reviews(first: 1, states: PENDING) {
        nodes { id viewerDidAuthor comments { totalCount } commit { oid } }
      }
      latestReviews(first: 100) {
        nodes { author { __typename login ... on User { id } } }
      }
    }
  }
}";

#[derive(Debug, Deserialize)]
pub struct ContextData {
    viewer: Login,
    node: Option<ContextNode>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextNode {
    #[serde(rename = "__typename")]
    typename: String,
    head_ref_oid: Option<String>,
    is_draft: Option<bool>,
    viewer_did_author: Option<bool>,
    author: Option<Login>,
    reviews: Option<Nodes<GqlPending>>,
    latest_reviews: Option<Nodes<GqlLatest>>,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPending {
    id: String,
    viewer_did_author: bool,
    comments: Count,
    commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
struct GqlLatest {
    author: Option<GqlActor>,
}

#[derive(Debug, Deserialize)]
struct GqlActor {
    #[serde(rename = "__typename")]
    typename: String,
    login: String,
    id: Option<String>,
}

pub fn to_context(host: &Host, data: ContextData) -> Result<WriteContext> {
    let bad = |what: &str| Error::Host {
        host: host.to_string(),
        message: format!("write context answer is missing or has an invalid {what}"),
    };
    let node = data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.typename != "PullRequest" {
        return Err(bad("type"));
    }
    let head_oid = node
        .head_ref_oid
        .filter(|h| !h.is_empty())
        .ok_or_else(|| bad("head commit"))?;
    let author = node.author.map(|a| a.login);
    let viewer = data.viewer.login;
    let pending = node
        .reviews
        .into_iter()
        .flat_map(|r| r.nodes)
        .flatten()
        .find(|r| r.viewer_did_author)
        .map(|r| PendingReview {
            id: r.id,
            comments: r.comments.total_count,
            commit_oid: r.commit.map(|c| c.oid),
        });
    let reviewers = node
        .latest_reviews
        .into_iter()
        .flat_map(|r| r.nodes)
        .flatten()
        .filter_map(|r| r.author)
        .filter(|a| a.typename == "User" && a.login != viewer)
        .filter(|a| author.as_deref() != Some(a.login.as_str()))
        .filter_map(|a| a.id.map(|id| Reviewer { login: a.login, id }))
        .collect();
    Ok(WriteContext {
        head_oid,
        viewer_is_author: node.viewer_did_author.ok_or_else(|| bad("author flag"))?,
        is_draft: node.is_draft.ok_or_else(|| bad("draft flag"))?,
        pending,
        reviewers,
    })
}

/// The mutation for `w`, its variables, and the field that must not be
/// `null` in the answer.
pub fn mutation(w: &Write) -> Result<(&'static str, serde_json::Value, &'static str)> {
    let pr = &w.target.node_id;
    let thread = || {
        w.target
            .thread
            .clone()
            .ok_or_else(|| Error::Internal("a thread write without a thread".into()))
    };
    let body = || {
        w.body
            .clone()
            .ok_or_else(|| Error::Internal("a write without its text".into()))
    };
    let event = match w.kind {
        WriteKind::Approve => Some("APPROVE"),
        WriteKind::RequestChanges => Some("REQUEST_CHANGES"),
        _ => None,
    };
    use serde_json::json;
    Ok(match (w.kind, event) {
        (_, Some(event)) => match &w.context.pending {
            // One pending review per user and PR: submit it, never add one.
            Some(p) => (
                "mutation ($id: ID!, $event: PullRequestReviewEvent!, $body: String) {
                  submitPullRequestReview(input: {pullRequestReviewId: $id, event: $event, body: $body}) { pullRequestReview { id } }
                }",
                json!({ "id": p.id, "event": event, "body": w.body }),
                "submitPullRequestReview",
            ),
            // For exactly the commit the user saw.
            None => (
                "mutation ($id: ID!, $event: PullRequestReviewEvent!, $body: String, $commit: GitObjectID) {
                  addPullRequestReview(input: {pullRequestId: $id, event: $event, body: $body, commitOID: $commit}) { pullRequestReview { id } }
                }",
                json!({ "id": pr, "event": event, "body": w.body, "commit": w.context.head_oid }),
                "addPullRequestReview",
            ),
        },
        (WriteKind::Comment, _) => (
            "mutation ($id: ID!, $body: String!) {
              addComment(input: {subjectId: $id, body: $body}) { commentEdge { node { id } } }
            }",
            json!({ "id": pr, "body": body()? }),
            "addComment",
        ),
        (WriteKind::Reply, _) => (
            "mutation ($id: ID!, $body: String!) {
              addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $id, body: $body}) { comment { id } }
            }",
            json!({ "id": thread()?, "body": body()? }),
            "addPullRequestReviewThreadReply",
        ),
        (WriteKind::Resolve, _) => (
            "mutation ($id: ID!) { resolveReviewThread(input: {threadId: $id}) { thread { id } } }",
            json!({ "id": thread()? }),
            "resolveReviewThread",
        ),
        (WriteKind::Unresolve, _) => (
            "mutation ($id: ID!) { unresolveReviewThread(input: {threadId: $id}) { thread { id } } }",
            json!({ "id": thread()? }),
            "unresolveReviewThread",
        ),
        (WriteKind::Ready, _) => (
            "mutation ($id: ID!) { markPullRequestReadyForReview(input: {pullRequestId: $id}) { pullRequest { id } } }",
            json!({ "id": pr }),
            "markPullRequestReadyForReview",
        ),
        (WriteKind::Draft, _) => (
            "mutation ($id: ID!) { convertPullRequestToDraft(input: {pullRequestId: $id}) { pullRequest { id } } }",
            json!({ "id": pr }),
            "convertPullRequestToDraft",
        ),
        (WriteKind::RequestReview, _) => {
            let reviewer = w
                .reviewer
                .as_ref()
                .ok_or_else(|| Error::Internal("a review request without a reviewer".into()))?;
            (
                "mutation ($id: ID!, $users: [ID!]) {
                  requestReviews(input: {pullRequestId: $id, userIds: $users, union: true}) { pullRequest { id } }
                }",
                json!({ "id": pr, "users": [reviewer.id] }),
                "requestReviews",
            )
        }
        (WriteKind::Approve | WriteKind::RequestChanges, None) => {
            unreachable!("reviews always have an event")
        }
    })
}

/// A mutation answer: the field must hold a result.
pub fn check_answer(host: &Host, data: &serde_json::Value, field: &str) -> Result<()> {
    if data.get(field).is_some_and(|v| !v.is_null()) {
        Ok(())
    } else {
        Err(Error::Host {
            host: host.to_string(),
            message: "GitHub made no change".into(),
        })
    }
}
