//! What changed since my latest review of some PRs (NEX-261, founder
//! 2026-11-02), by node ID, for `:next`'s WAITING ON ME.
//!
//! Live on the founder's account (2026-11-02, 100 reviewed PRs, counts
//! only): when the reviewed commit is among the PR's last 100 commits, no
//! force push came after the review (14 of 14); when it is not, at least
//! one did (8 of 8, up to 38). GitHub has no event for a plain push, so
//! commits are counted, and force pushes. A review a push dismissed has a
//! `ReviewDismissedEvent` with its `pullRequestCommit`; one a person
//! dismissed has none. 25 PRs cost 1 point.

use gic_core::provider::SinceMyReview;
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// My latest review, the PR's last 100 commits, its newest 50 force
/// pushes and its newest 10 dismissals. `viewerLatestReview` leaves out a
/// pending review.
pub(crate) const QUERY: &str = "query ($ids: [ID!]!) {
  nodes(ids: $ids) { __typename ... on PullRequest {
    id
    headRefOid
    viewerLatestReview { id submittedAt state commit { oid } }
    commits(last: 100) { nodes { commit { oid } } }
    forced: timelineItems(itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT], last: 50) {
      pageInfo { hasPreviousPage }
      nodes { __typename ... on HeadRefForcePushedEvent { createdAt } }
    }
    dismissed: timelineItems(itemTypes: [REVIEW_DISMISSED_EVENT], last: 10) {
      nodes { __typename ... on ReviewDismissedEvent {
        previousReviewState pullRequestCommit { id } review { id }
      } }
    }
  } }
}
";

#[derive(Debug, Deserialize)]
pub struct SinceData {
    pub nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SincePr {
    id: String,
    #[serde(deserialize_with = "crate::oid::required")]
    head_ref_oid: String,
    viewer_latest_review: Option<Review>,
    commits: Nodes<CommitNode>,
    forced: Timeline,
    dismissed: Timeline,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review {
    id: String,
    submitted_at: Option<String>,
    state: String,
    commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

#[derive(Debug, Deserialize)]
struct Id {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Oid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    #[serde(default)]
    page_info: Option<PageInfo>,
    nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_previous_page: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pushed {
    created_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dismissed {
    previous_review_state: Option<String>,
    pull_request_commit: Option<Id>,
    review: Option<Id>,
}

/// What changed since my latest review of some PRs, at most 25. A PR an
/// organization hides from the token comes back `null` and is left out
/// (NEX-143); a gone PR, or a batch GitHub stops for asking too much, is
/// read again in halves, as `asks::asks_of` does.
pub async fn since_of(client: &Client, node_ids: &[String]) -> Result<Vec<SinceMyReview>> {
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        match client
            .graphql_partial::<SinceData>(QUERY, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => out.extend(since_from(client.host(), answer.data)?),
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
                tracing::warn!("one PR's changes since your review ask too much; they stay unread");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Map the answer. Strict: a PR of another shape, or a time gic cannot
/// read, fails the whole read, so a half-understood answer is never
/// stored. A PR with no submitted review of mine is left out; an event
/// of another kind is too.
pub fn since_from(host: &gic_proto::Host, data: SinceData) -> Result<Vec<SinceMyReview>> {
    let bad = || Error::Host {
        host: host.to_string(),
        message: "changes-since-review answer is missing or has an invalid PR".into(),
    };
    // The kind only: a serde message can quote host text (NEX-52).
    let shape = |e: serde_json::Error| {
        tracing::warn!(
            "changes-since-review shape does not match: {:?}",
            e.classify()
        );
        bad()
    };
    let of_kind = |node: &serde_json::Value, kind: &str| {
        node.get("__typename").and_then(|t| t.as_str()) == Some(kind)
    };
    let mut out = Vec::new();
    for node in data.nodes.into_iter().flatten() {
        if !of_kind(&node, "PullRequest") {
            continue;
        }
        let pr: SincePr = serde_json::from_value(node).map_err(shape)?;
        let Some(review) = pr.viewer_latest_review else {
            continue;
        };
        let (Some(at), Some(commit)) = (review.submitted_at.as_deref(), review.commit) else {
            continue;
        };
        let review_at_ms = parse_ms(at).ok_or_else(bad)?;
        let head = pr.head_ref_oid;
        let reviewed = commit.oid;
        if head.is_empty() || reviewed.is_empty() || review.state.is_empty() {
            return Err(bad());
        }
        // Force pushes after my review: the newest 50, oldest first. More
        // exist when GitHub holds older ones and the oldest read is after it.
        let mut pushes = Vec::new();
        for node in pr.forced.nodes.into_iter().flatten() {
            if of_kind(&node, "HeadRefForcePushedEvent") {
                let p: Pushed = serde_json::from_value(node).map_err(shape)?;
                pushes.push(parse_ms(&p.created_at).ok_or_else(bad)?);
            }
        }
        let forced = pushes.iter().filter(|t| **t > review_at_ms).count() as u64;
        let older = pr.forced.page_info.is_some_and(|p| p.has_previous_page);
        let forced_more = older && forced > 0 && forced == pushes.len() as u64;
        let oids: Vec<String> = pr
            .commits
            .nodes
            .into_iter()
            .flatten()
            .map(|c| c.commit.oid)
            .collect();
        let (commits, forced, forced_more) = if head == reviewed {
            // Nothing is after the head; a force push back to it changed
            // nothing to review.
            (Some(0), 0, false)
        } else {
            let after = oids
                .iter()
                .rposition(|o| *o == reviewed)
                .map(|i| (oids.len() - 1 - i) as u64);
            (after, forced, forced_more)
        };
        // The dismissal of this review: its own event, matched by ID.
        let (mut dismissed_from, mut dismissed_by_push) = (None, None);
        if review.state == "DISMISSED" {
            for node in pr.dismissed.nodes.into_iter().flatten() {
                if !of_kind(&node, "ReviewDismissedEvent") {
                    continue;
                }
                let d: Dismissed = serde_json::from_value(node).map_err(shape)?;
                if d.review.is_some_and(|r| r.id == review.id) {
                    dismissed_from = d.previous_review_state.filter(|s| !s.is_empty());
                    dismissed_by_push = Some(d.pull_request_commit.is_some());
                }
            }
        }
        out.push(SinceMyReview {
            node_id: pr.id,
            head_oid: head,
            review_oid: reviewed,
            review_at_ms,
            review_state: review.state,
            dismissed_from,
            dismissed_by_push,
            commits,
            forced,
            forced_more,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/since_my_reviews_five_prs.json"
        ))
        .unwrap()
    }

    fn read(v: serde_json::Value) -> Result<Vec<SinceMyReview>> {
        let data: SinceData = serde_json::from_value(v["data"].clone()).unwrap();
        since_from(&gic_proto::Host::github_com(), data)
    }

    /// Cut from the founder's reviewed PRs (2026-11-02; IDs and oids
    /// replaced): the head I reviewed; a commit since; a force push
    /// since, which rewrote the reviewed commit; an approval a push
    /// dismissed (its event matched by the review's ID, not another
    /// review's); a change request a person dismissed.
    #[test]
    fn each_kind_of_change_since_my_review_reads() {
        let got: Vec<_> = read(fixture())
            .unwrap()
            .into_iter()
            .map(|r| {
                (
                    r.node_id,
                    r.review_state,
                    r.commits,
                    r.forced,
                    r.forced_more,
                    r.dismissed_from,
                    r.dismissed_by_push,
                )
            })
            .collect();
        let s = |v: &str| v.to_owned();
        assert_eq!(
            got,
            [
                (s("PR_fake01"), s("APPROVED"), Some(0), 0, false, None, None),
                (s("PR_fake03"), s("APPROVED"), Some(1), 0, false, None, None),
                (s("PR_fake05"), s("COMMENTED"), None, 1, false, None, None),
                (
                    s("PR_fake07"),
                    s("DISMISSED"),
                    Some(1),
                    0,
                    false,
                    Some(s("APPROVED")),
                    Some(true)
                ),
                (
                    s("PR_fake11"),
                    s("DISMISSED"),
                    Some(1),
                    0,
                    false,
                    Some(s("CHANGES_REQUESTED")),
                    Some(false)
                ),
            ]
        );
    }

    /// A pending review is no review (`viewerLatestReview: null`): the PR
    /// is left out. A time gic cannot read fails the whole answer.
    #[test]
    fn no_review_is_left_out_and_a_bad_time_fails_all() {
        let mut v = fixture();
        v["data"]["nodes"][0]["viewerLatestReview"] = serde_json::Value::Null;
        assert_eq!(read(v.clone()).unwrap().len(), 4);
        v["data"]["nodes"][2]["forced"]["nodes"][0]["createdAt"] = "yesterday".into();
        assert!(read(v).is_err());
    }

    /// Only the dismissal of my latest review counts: another review's
    /// event, newer and of another kind, does not.
    #[test]
    fn the_dismissal_is_my_reviews_own() {
        let mut v = fixture();
        let other = &mut v["data"]["nodes"][3]["dismissed"]["nodes"][1];
        other["previousReviewState"] = "CHANGES_REQUESTED".into();
        other["pullRequestCommit"] = serde_json::Value::Null;
        let r = &read(v).unwrap()[3];
        assert_eq!(
            (r.dismissed_from.as_deref(), r.dismissed_by_push),
            (Some("APPROVED"), Some(true))
        );
    }

    /// More force pushes than read, all after my review: at least that
    /// many. Some before it: the count is whole.
    #[test]
    fn force_pushes_past_the_page_count_as_more() {
        let mut v = fixture();
        let pr = &mut v["data"]["nodes"][2];
        pr["forced"]["pageInfo"]["hasPreviousPage"] = true.into();
        let more = |v: serde_json::Value| {
            let r = read(v).unwrap();
            (r[2].forced, r[2].forced_more)
        };
        assert_eq!(more(v.clone()), (1, true));
        let at = v["data"]["nodes"][2]["viewerLatestReview"]["submittedAt"].clone();
        let before = serde_json::json!({
            "__typename": "HeadRefForcePushedEvent",
            "createdAt": "2020-01-01T00:00:00Z",
        });
        assert!(at.as_str().unwrap() > "2020-01-01T00:00:00Z");
        v["data"]["nodes"][2]["forced"]["nodes"]
            .as_array_mut()
            .unwrap()
            .insert(0, before);
        assert_eq!(more(v), (1, false));
    }
}
