//! Review writes on GitHub (NEX-37, `gic_core::review`).
//!
//! Every mutation goes through `Client::mutate`: sent once, never retried.
//! A mutation that answers `null` without an error made no change (seen
//! with `convertPullRequestToDraft` on a draft); that is an error too.

use gic_core::review::{
    MergeContext, MergeHow, MergeMethod, PendingReview, Reviewer, Write, WriteContext, WriteKind,
};
use gic_core::web::DiffLine;
use gic_core::{Error, Result};
use gic_proto::{Host, PrState};
use serde::Deserialize;

/// 1 point (`rateLimit(dryRun: true)`, NEX-167): the PR's head and
/// state, the viewer's pending review, the latest reviewers, how the repo
/// merges, and the first 100 users it can assign (filtered by `$login`
/// when one is given).
pub const CONTEXT: &str = "query ($id: ID!, $login: String) {
  viewer { login }
  node(id: $id) {
    __typename
    ... on PullRequest {
      headRefOid baseRefName isDraft viewerDidAuthor state
      author { login }
      reviews(first: 1, states: PENDING) {
        nodes { id viewerDidAuthor comments { totalCount } commit { oid } }
      }
      latestReviews(first: 100) {
        nodes { author { __typename login ... on User { id } } }
      }
      isMergeQueueEnabled isInMergeQueue viewerCanEnableAutoMerge
      autoMergeRequest { enabledAt }
      repository {
        autoMergeAllowed viewerDefaultMergeMethod
        mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed
        assignableUsers(first: 100, query: $login) { totalCount nodes { login id } }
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
    #[serde(default, deserialize_with = "crate::oid::optional")]
    head_ref_oid: Option<String>,
    base_ref_name: Option<String>,
    is_draft: Option<bool>,
    viewer_did_author: Option<bool>,
    author: Option<Login>,
    reviews: Option<Nodes<GqlPending>>,
    latest_reviews: Option<Nodes<GqlLatest>>,
    state: Option<String>,
    is_merge_queue_enabled: Option<bool>,
    is_in_merge_queue: Option<bool>,
    viewer_can_enable_auto_merge: Option<bool>,
    /// `null` when auto-merge is off; missing when not asked.
    #[serde(default, deserialize_with = "present")]
    auto_merge_request: Option<Option<serde_json::Value>>,
    repository: Option<GqlRepo>,
}

/// A field that is `null` is `Some(None)`; a missing one is `None`.
fn present<'de, D, T>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRepo {
    auto_merge_allowed: bool,
    viewer_default_merge_method: String,
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
    assignable_users: GqlUsers,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlUsers {
    total_count: u64,
    nodes: Vec<Option<GqlUser>>,
}

#[derive(Debug, Deserialize)]
struct GqlUser {
    login: String,
    id: String,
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
    #[serde(deserialize_with = "crate::oid::required")]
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

/// `stacks`: the host has native stacks (`Queries::stacks`, NEX-193).
pub fn to_context(host: &Host, stacks: bool, data: ContextData) -> Result<WriteContext> {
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
        .collect::<Vec<_>>();
    let state = match node.state.as_deref() {
        None => None,
        Some(s) => Some(PrState::parse(&s.to_ascii_lowercase()).ok_or_else(|| bad("state"))?),
    };
    let repo = node.repository;
    let candidates = repo
        .as_ref()
        .map(|r| {
            r.assignable_users
                .nodes
                .iter()
                .flatten()
                .filter(|u| u.login != viewer && author.as_deref() != Some(u.login.as_str()))
                .filter(|u| !reviewers.iter().any(|r| r.id == u.id))
                .map(|u| Reviewer {
                    login: u.login.clone(),
                    id: u.id.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    let candidates_more = repo.as_ref().map_or(0, |r| {
        let users = &r.assignable_users;
        users.total_count.saturating_sub(users.nodes.len() as u64)
    });
    let merge = match (
        repo,
        node.base_ref_name.filter(|b| !b.is_empty()),
        node.is_merge_queue_enabled,
        node.is_in_merge_queue,
        node.viewer_can_enable_auto_merge,
        node.auto_merge_request,
    ) {
        (Some(r), Some(base), Some(queue), Some(in_queue), Some(can_auto_merge), Some(auto)) => {
            let allowed = [
                (MergeMethod::Merge, r.merge_commit_allowed),
                (MergeMethod::Squash, r.squash_merge_allowed),
                (MergeMethod::Rebase, r.rebase_merge_allowed),
            ]
            .into_iter()
            .filter_map(|(m, on)| on.then_some(m))
            .collect();
            Some(MergeContext {
                base,
                queue,
                in_queue,
                auto_merge_on: auto.is_some(),
                auto_merge_allowed: r.auto_merge_allowed,
                can_auto_merge,
                default_method: MergeMethod::parse(&r.viewer_default_merge_method),
                allowed,
                no_stacks: !stacks,
            })
        }
        _ => None,
    };
    Ok(WriteContext {
        head_oid,
        viewer_is_author: node.viewer_did_author.ok_or_else(|| bad("author flag"))?,
        is_draft: node.is_draft.ok_or_else(|| bad("draft flag"))?,
        pending,
        reviewers,
        state,
        merge,
        line: None,
        candidates,
        candidates_more,
        // Core reads it from the cache (#676).
        path_reviewers: None,
    })
}

/// A review for exactly the commit the user saw: a verdict, or one
/// comment on the diff.
const REVIEW: &str = "mutation ($id: ID!, $event: PullRequestReviewEvent!, $body: String, $commit: GitObjectID, $threads: [DraftPullRequestReviewThread]) {
  addPullRequestReview(input: {pullRequestId: $id, event: $event, body: $body, commitOID: $commit, threads: $threads}) { pullRequestReview { id } }
}";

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
                REVIEW,
                json!({ "id": pr, "event": event, "body": w.body, "commit": w.context.head_oid }),
                "addPullRequestReview",
            ),
        },
        (WriteKind::LineComment, _) => {
            let place = w
                .target
                .place
                .as_ref()
                .ok_or_else(|| Error::Internal("a comment on the diff without a line".into()))?;
            let end = |l: DiffLine| match l {
                DiffLine::Old(n) => (n, "LEFT"),
                DiffLine::New(n) => (n, "RIGHT"),
            };
            let (line, side) = end(place.line);
            let start = place.start.map(end);
            let mut thread = json!({
                "path": place.path, "line": line, "side": side, "body": body()?,
            });
            if let Some((line, side)) = start {
                thread["startLine"] = json!(line);
                thread["startSide"] = json!(side);
            }
            match &w.context.pending {
                // GitHub takes one pending review per user and PR: the
                // thread joins it.
                Some(p) => {
                    thread["review"] = json!(p.id);
                    (
                        "mutation ($review: ID!, $path: String!, $body: String!, $line: Int!, $side: DiffSide!, $startLine: Int, $startSide: DiffSide) {
                          addPullRequestReviewThread(input: {pullRequestReviewId: $review, path: $path, body: $body, line: $line, side: $side, startLine: $startLine, startSide: $startSide}) { thread { id } }
                        }",
                        thread,
                        "addPullRequestReviewThread",
                    )
                }
                // One request: the comment goes out whole, or not at all.
                None => (
                    REVIEW,
                    json!({
                        "id": pr, "event": "COMMENT", "commit": w.context.head_oid,
                        "threads": [thread],
                    }),
                    "addPullRequestReview",
                ),
            }
        }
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
        // Bound to the head the user saw (NEX-167): GitHub refuses it
        // when the head moved ("Head branch was modified").
        (WriteKind::Merge, _) => {
            let how = gic_core::review::merge_how(&w.context)
                .map_err(|why| Error::WriteRefused(format!("{why}; nothing was sent")))?;
            let head = &w.context.head_oid;
            match how {
                MergeHow::Queue => (
                    "mutation ($id: ID!, $head: GitObjectID) {
                      enqueuePullRequest(input: {pullRequestId: $id, expectedHeadOid: $head}) { mergeQueueEntry { id } }
                    }",
                    json!({ "id": pr, "head": head }),
                    "enqueuePullRequest",
                ),
                MergeHow::Auto(m) => (
                    "mutation ($id: ID!, $head: GitObjectID, $method: PullRequestMergeMethod) {
                      enablePullRequestAutoMerge(input: {pullRequestId: $id, expectedHeadOid: $head, mergeMethod: $method}) { pullRequest { id } }
                    }",
                    json!({ "id": pr, "head": head, "method": m.as_str() }),
                    "enablePullRequestAutoMerge",
                ),
                MergeHow::Now(m) => (
                    "mutation ($id: ID!, $head: GitObjectID, $method: PullRequestMergeMethod) {
                      mergePullRequest(input: {pullRequestId: $id, expectedHeadOid: $head, mergeMethod: $method}) { pullRequest { id } }
                    }",
                    json!({ "id": pr, "head": head, "method": m.as_str() }),
                    "mergePullRequest",
                ),
            }
        }
        (WriteKind::Close, _) => (
            "mutation ($id: ID!) { closePullRequest(input: {pullRequestId: $id}) { pullRequest { id } } }",
            json!({ "id": pr }),
            "closePullRequest",
        ),
        (WriteKind::Reopen, _) => (
            "mutation ($id: ID!) { reopenPullRequest(input: {pullRequestId: $id}) { pullRequest { id } } }",
            json!({ "id": pr }),
            "reopenPullRequest",
        ),
        (WriteKind::Approve | WriteKind::RequestChanges, None) => {
            unreachable!("reviews always have an event")
        }
    })
}

/// A mutation answer: the field must hold a result. A payload whose every
/// field is `null` is none: GitHub answers `{"thread": null}`, with no
/// error, for a comment on a line outside the diff (live, 2027-01-02).
pub fn check_answer(host: &Host, data: &serde_json::Value, field: &str) -> Result<()> {
    let made = |v: &serde_json::Value| match v.as_object() {
        Some(payload) => payload.values().any(|v| !v.is_null()),
        None => !v.is_null(),
    };
    if data.get(field).is_some_and(made) {
        Ok(())
    } else {
        Err(Error::Host {
            host: host.to_string(),
            message: "GitHub made no change".into(),
        })
    }
}
