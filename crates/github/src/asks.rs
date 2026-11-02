//! When reviews were asked (NEX-261): the open review requests of some
//! PRs and their newest request events, by node ID, for `:next`'s
//! WAITING ON YOU. `ngt_core::next::asked_at` finds mine in them.
//!
//! Live on cli/cli (2026-11-01): a request to a team the token cannot
//! see names no reviewer (`null`), in the open list and in the events.
//! `timelineItems.totalCount` counts every timeline item, not only these
//! events: `pageInfo.hasPreviousPage` says when older events exist.

use ngt_core::provider::{Asked, ReviewAsks};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// The open requests and the newest 50 request events of some PRs. A
/// re-request is a new event; bots such as Copilot add their own.
pub(crate) const QUERY: &str = "query ($ids: [ID!]!) {
  nodes(ids: $ids) { __typename ... on PullRequest {
    id
    reviewRequests(first: 100) { totalCount nodes { requestedReviewer { ...Reviewer } } }
    timelineItems(itemTypes: [REVIEW_REQUESTED_EVENT], last: 50) {
      pageInfo { hasPreviousPage }
      nodes { __typename ... on ReviewRequestedEvent { createdAt requestedReviewer { ...Reviewer } } }
    }
  } }
}
fragment Reviewer on RequestedReviewer {
  __typename
  ... on User { login } ... on Bot { login } ... on Mannequin { login }
  ... on Team { combinedSlug }
}
";

#[derive(Debug, Deserialize)]
pub struct AsksData {
    pub nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AsksPr {
    id: String,
    review_requests: Requests,
    timeline_items: Timeline,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Requests {
    total_count: u64,
    nodes: Vec<Option<Request>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    requested_reviewer: Option<Reviewer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    page_info: PageInfo,
    nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_previous_page: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    created_at: String,
    requested_reviewer: Option<Reviewer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviewer {
    #[serde(rename = "__typename")]
    kind: String,
    login: Option<String>,
    combined_slug: Option<String>,
}

fn asked(r: Option<Reviewer>) -> Asked {
    match r {
        Some(Reviewer {
            kind,
            combined_slug: Some(slug),
            ..
        }) if kind == "Team" => Asked::Team(slug),
        Some(Reviewer {
            login: Some(login), ..
        }) => Asked::Login(login),
        _ => Asked::Hidden,
    }
}

/// The review requests of some PRs, at most 25 (a page of the list).
/// A PR an organization hides from the token comes back `null` and is
/// left out (NEX-143); a gone PR, or a batch GitHub stops for asking too
/// much, is read again in halves, as `checks::waiting_of` does.
pub async fn asks_of(client: &Client, node_ids: &[String]) -> Result<Vec<ReviewAsks>> {
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        match client
            .graphql_partial::<AsksData>(QUERY, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => out.extend(asks_from(client.host(), answer.data)?),
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => {}
            // A long timeline can make GitHub stop a batch (NEX-99): read
            // it in halves; a single PR that still asks too much is left
            // out, so it stays due and the rest is read.
            Err(e) if crate::client::asked_too_much(&e) && ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(e) if crate::client::asked_too_much(&e) => {
                tracing::warn!("one PR's review requests ask too much; they stay unread");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Map the answer. Strict: a PR of another shape, or a time ngt cannot
/// read, fails the whole read, so a half-understood answer is never
/// stored. An event of another kind is left out.
pub fn asks_from(host: &ngt_proto::Host, data: AsksData) -> Result<Vec<ReviewAsks>> {
    let bad = || Error::Host {
        host: host.to_string(),
        message: "review requests answer is missing or has an invalid PR".into(),
    };
    let mut out = Vec::new();
    for node in data.nodes.into_iter().flatten() {
        if node.get("__typename").and_then(|t| t.as_str()) != Some("PullRequest") {
            continue;
        }
        let pr: AsksPr = serde_json::from_value(node).map_err(|e| {
            // The kind only: a serde message can quote host text (NEX-52).
            tracing::warn!("review requests shape does not match: {:?}", e.classify());
            bad()
        })?;
        let open: Vec<Asked> = pr
            .review_requests
            .nodes
            .into_iter()
            .flatten()
            .map(|r| asked(r.requested_reviewer))
            .collect();
        let open = (open.len() as u64 >= pr.review_requests.total_count).then_some(open);
        let mut events = Vec::new();
        for node in pr.timeline_items.nodes.into_iter().flatten() {
            if node.get("__typename").and_then(|t| t.as_str()) != Some("ReviewRequestedEvent") {
                continue;
            }
            let e: Event = serde_json::from_value(node).map_err(|e| {
                tracing::warn!("review request event does not match: {:?}", e.classify());
                bad()
            })?;
            let at = parse_ms(&e.created_at).ok_or_else(bad)?;
            events.push((asked(e.requested_reviewer), at));
        }
        out.push(ReviewAsks {
            node_id: pr.id,
            open,
            events,
            older: pr.timeline_items.page_info.has_previous_page,
        });
    }
    Ok(out)
}

/// The teams a login is in (NEX-273), in up to 20 organizations of the
/// viewer, 100 teams each: 1 point (2026-11-02). A team the token cannot
/// see is not listed.
pub(crate) const TEAMS: &str = "query ($login: String!) {
  viewer { organizations(first: 20) { totalCount nodes {
    teams(first: 100, userLogins: [$login]) { totalCount nodes { combinedSlug } }
  } } }
}
";

#[derive(Debug, Deserialize)]
pub struct TeamsData {
    viewer: Viewer,
}

#[derive(Debug, Deserialize)]
struct Viewer {
    organizations: Orgs,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Orgs {
    total_count: u64,
    nodes: Vec<Option<Org>>,
}

#[derive(Debug, Deserialize)]
struct Org {
    teams: Teams,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Teams {
    total_count: u64,
    nodes: Vec<Option<Team>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Team {
    combined_slug: String,
}

/// The teams of `login`. `None` when the answer holds only part of them:
/// more organizations or teams than one page, or an organization GitHub
/// left out (`null`, an organization that hides itself from the token).
pub async fn teams_of(client: &Client, login: &str) -> Result<Option<Vec<String>>> {
    let answer = client
        .graphql_partial::<TeamsData>(TEAMS, serde_json::json!({ "login": login }))
        .await?;
    Ok(teams_from(answer.data))
}

pub fn teams_from(data: TeamsData) -> Option<Vec<String>> {
    let orgs = data.viewer.organizations;
    if orgs.total_count > orgs.nodes.len() as u64 {
        return None;
    }
    let mut out = Vec::new();
    for org in orgs.nodes {
        let teams = org?.teams;
        if teams.total_count > teams.nodes.len() as u64 {
            return None;
        }
        for team in teams.nodes {
            out.push(team?.combined_slug);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_proto::Host;

    fn fixture() -> AsksData {
        // A real answer, saved 2026-11-01 (four open cli/cli PRs).
        let text = include_str!("../tests/fixtures/review_asks_cli_four_prs.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    /// A hidden team is `Hidden`, in the open list and the events; a bot
    /// and a person are logins; the events keep their order and times.
    #[test]
    fn a_real_answer_reads_the_requests_and_their_times() {
        let got = asks_from(&Host::github_com(), fixture()).unwrap();
        assert_eq!(got.len(), 4);
        assert_eq!(got[0].open, Some(vec![]));
        assert_eq!(
            got[0].events,
            [(
                Asked::Login("copilot-pull-request-reviewer".into()),
                parse_ms("2026-10-21T10:05:41Z").unwrap()
            )]
        );
        assert_eq!(
            got[2].open,
            Some(vec![
                Asked::Hidden,
                Asked::Login("BagToad".into()),
                Asked::Login("williammartin".into())
            ])
        );
        let at = |t| parse_ms(t).unwrap();
        assert_eq!(
            got[2].events,
            [
                (Asked::Hidden, at("2026-10-27T17:35:20Z")),
                (
                    Asked::Login("copilot-pull-request-reviewer".into()),
                    at("2026-10-27T17:35:21Z")
                ),
                (Asked::Login("BagToad".into()), at("2026-10-27T17:35:22Z")),
                (
                    Asked::Login("williammartin".into()),
                    at("2026-10-28T09:14:33Z")
                ),
            ]
        );
        assert!(got.iter().all(|a| !a.older));
        assert_eq!(
            ngt_core::next::asked_at(&got[2], "williammartin", None),
            Some(at("2026-10-28T09:14:33Z"))
        );
    }

    /// NEX-273: a real answer (founder's account, 2026-11-02; the names
    /// replaced): every team of every organization; a cut list or an
    /// organization left out is not known.
    #[test]
    fn my_teams_are_read_whole_or_not_at_all() {
        let text = include_str!("../tests/fixtures/my_teams_cut.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: TeamsData = serde_json::from_value(v["data"].clone()).unwrap();
        assert_eq!(
            teams_from(data),
            Some(vec![
                "org0/team1".into(),
                "org0/team2".into(),
                "org0/team3".into()
            ])
        );
        let mut cut = v["data"].clone();
        cut["viewer"]["organizations"]["totalCount"] = 21.into();
        assert_eq!(teams_from(serde_json::from_value(cut).unwrap()), None);
        let mut hidden = v["data"].clone();
        hidden["viewer"]["organizations"]["nodes"][1] = serde_json::Value::Null;
        assert_eq!(teams_from(serde_json::from_value(hidden).unwrap()), None);
        let mut many = v["data"].clone();
        many["viewer"]["organizations"]["nodes"][0]["teams"]["totalCount"] = 101.into();
        assert_eq!(teams_from(serde_json::from_value(many).unwrap()), None);
    }

    /// More open requests than one page is not a list; an unreadable time
    /// fails the read; a team is known by its slug.
    #[test]
    fn a_cut_list_and_a_bad_time_are_not_read() {
        let data = |json: serde_json::Value| -> AsksData { serde_json::from_value(json).unwrap() };
        let pr = |requests: serde_json::Value, at: &str| {
            serde_json::json!({ "nodes": [{
                "__typename": "PullRequest", "id": "PR_1",
                "reviewRequests": requests,
                "timelineItems": { "pageInfo": { "hasPreviousPage": true }, "nodes": [
                    { "__typename": "ReviewRequestedEvent", "createdAt": at,
                      "requestedReviewer": { "__typename": "Team", "combinedSlug": "org/web" } },
                    { "__typename": "ReviewRequestRemovedEvent" }
                ] }
            }] })
        };
        let cut = serde_json::json!({ "totalCount": 101, "nodes": [] });
        let got = asks_from(&Host::github_com(), data(pr(cut, "2026-11-01T00:00:00Z"))).unwrap();
        assert_eq!(got[0].open, None);
        assert!(got[0].older);
        assert_eq!(got[0].events.len(), 1, "another kind is left out");
        assert_eq!(got[0].events[0].0, Asked::Team("org/web".into()));
        let ok = serde_json::json!({ "totalCount": 0, "nodes": [] });
        assert!(asks_from(&Host::github_com(), data(pr(ok, "yesterday"))).is_err());
    }
}
