//! The Triage tab's reads (NEX-424, `docs/specs/issues.md` "Triage"):
//! the viewer's permission and labels of a batch of repos, and one repo's
//! open issues with who spoke and when.
//!
//! A repo's issues are its own connection (`Repository.issues`), never a
//! search: the search index lags, caps at 1,000 and takes 256 characters
//! of query, and a repo's read must fail or succeed alone (a repo whose
//! read failed keeps its rows). The open issues, newest update first,
//! with no window (review of #610: rules 1, 2, 4 and 5 have none); when
//! that walk is cut at the repo's limit, a second walk reads those with
//! the intake label at any age, with a limit of its own.

use ngt_core::issues::Actor;
use ngt_core::triage::{
    Act, Can, RepoAsk, RepoNow, RepoRead, Said, Suggestion, TriageFacts, TriageIssue,
};
use ngt_core::{Error, Result};
use ngt_proto::Host;
use serde::Deserialize;

use crate::search::{PageInfo, author_kind};
use crate::time::parse_ms;

/// Issues per page: 25 with the triage facts were 157 to 217 KB and
/// 2.4 to 2.6 s on astral-sh/uv and cli/cli (1 point, 2026-11-17).
pub const PAGE_SIZE: u64 = 25;
/// Repos per batch of the permission read (`nodes` takes 100).
pub const REPO_BATCH: usize = 50;

/// The repos' facts, by node ID, for github.com and GHE.com: with who may
/// open issues.
pub const REPOS: &str = concat!(
    "query ($ids: [ID!]!) {\n",
    "  nodes(ids: $ids) { __typename ... on Repository { ...TriageRepo issueCreationPolicy } }\n",
    "}\n",
    include_str!("triage_repo.graphql")
);

/// `REPOS` for a GitHub Enterprise Server: no `issueCreationPolicy`.
pub const REPOS_SERVER: &str = concat!(
    "query ($ids: [ID!]!) {\n",
    "  nodes(ids: $ids) { __typename ... on Repository { ...TriageRepo } }\n",
    "}\n",
    include_str!("triage_repo.graphql")
);

/// A page of one repo's open issues, with the Flow row's facts and the
/// triage facts, for github.com and GHE.com: with GitHub's suggestions.
pub const ISSUES: &str = concat!(
    "query ($id: ID!, $first: Int!, $after: String, $labels: [String!]) {\n",
    "  node(id: $id) {\n",
    "    __typename\n",
    "    ... on Repository {\n",
    "      issues(first: $first, after: $after, states: OPEN,\n",
    "             orderBy: { field: UPDATED_AT, direction: DESC },\n",
    "             filterBy: { labels: $labels }) {\n",
    "        totalCount\n",
    "        pageInfo { hasNextPage endCursor }\n",
    "        nodes { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields ...IssueTriage ...IssueSuggestions }\n",
    "      }\n",
    "    }\n",
    "  }\n",
    "}\n",
    include_str!("issue_row.graphql"),
    include_str!("issue_dependencies.graphql"),
    include_str!("issue_status.graphql"),
    include_str!("issue_fields.graphql"),
    include_str!("issue_triage.graphql"),
    include_str!("issue_suggestions.graphql")
);

/// `ISSUES` for a GitHub Enterprise Server: no dependency summary, no
/// suggestions. `$fields`: the spread and the file of the issue fields
/// for the server's version (#614), as `issues::search_server`.
macro_rules! issues_server {
    ($spread:literal $(, $fields:literal)?) => {
        concat!(
            "query ($id: ID!, $first: Int!, $after: String, $labels: [String!]) {\n",
            "  node(id: $id) {\n",
            "    __typename\n",
            "    ... on Repository {\n",
            "      issues(first: $first, after: $after, states: OPEN,\n",
            "             orderBy: { field: UPDATED_AT, direction: DESC },\n",
            "             filterBy: { labels: $labels }) {\n",
            "        totalCount\n",
            "        pageInfo { hasNextPage endCursor }\n",
            "        nodes { __typename ...IssueRow",
            $spread,
            " ...IssueTriage }\n",
            "      }\n",
            "    }\n",
            "  }\n",
            "}\n",
            include_str!("issue_row.graphql"),
            include_str!("issue_triage.graphql")
            $(, include_str!($fields))?
        )
    };
}

/// `ISSUES` for a GitHub Enterprise Server with no issue fields (3.19,
/// 3.20) or whose version ngt does not know.
pub const ISSUES_SERVER: &str = issues_server!("");
/// `ISSUES` for GHES 3.21: issue fields with no multi select (#614).
pub const ISSUES_GHES_3_21: &str = issues_server!(" ...IssueFields", "issue_fields_3_21.graphql");
/// `ISSUES` for GHES 3.22 and later: every issue field (#614).
pub const ISSUES_GHES_3_22: &str = issues_server!(" ...IssueFields", "issue_fields.graphql");

/// The viewer's saved replies (NEX-424).
pub const SAVED_REPLIES: &str =
    "query { viewer { savedReplies(first: 100) { nodes { title body } } } }";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepliesData {
    viewer: RepliesViewer,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepliesViewer {
    saved_replies: Option<ReplyNodes>,
}

#[derive(Debug, Deserialize)]
struct ReplyNodes {
    nodes: Vec<Option<ReplyNode>>,
}

#[derive(Debug, Deserialize)]
struct ReplyNode {
    title: String,
    body: String,
}

/// The viewer's saved replies: title and text.
pub async fn saved_replies(client: &crate::Client) -> Result<Vec<(String, String)>> {
    let answer = client
        .graphql::<RepliesData>(SAVED_REPLIES, serde_json::json!({}))
        .await?;
    Ok(answer
        .data
        .viewer
        .saved_replies
        .map(|r| {
            r.nodes
                .into_iter()
                .flatten()
                .map(|n| (n.title, n.body))
                .collect()
        })
        .unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct ReposData {
    nodes: Vec<Option<RepoNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoNode {
    #[serde(rename = "__typename")]
    typename: String,
    database_id: Option<u64>,
    id: Option<String>,
    name_with_owner: Option<String>,
    is_private: Option<bool>,
    is_archived: Option<bool>,
    viewer_permission: Option<String>,
    has_issues_enabled: Option<bool>,
    issue_creation_policy: Option<String>,
    labels: Option<RepoLabels>,
    /// Missing: the host has none.
    #[serde(default, deserialize_with = "crate::search::present")]
    issue_types: Option<Option<TypeNodes>>,
    /// `known<n>`: the labels found by name.
    #[serde(flatten)]
    known: std::collections::BTreeMap<String, Option<NameOnly>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoLabels {
    total_count: u64,
    nodes: Vec<Option<NameOnly>>,
}

#[derive(Debug, Deserialize)]
struct NameOnly {
    name: String,
}

#[derive(Debug, Deserialize)]
struct TypeNodes {
    nodes: Vec<Option<TypeNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TypeNode {
    name: String,
    is_enabled: Option<bool>,
}

fn bad(host: &Host, what: &str) -> Error {
    Error::Host {
        host: host.to_string(),
        message: format!("triage answer is missing or has an invalid {what}"),
    }
}

/// The facts of a batch of repos (node IDs, at most `REPO_BATCH`), in the
/// order asked. `Gone`: GitHub has no such repo for the token (deleted, or
/// no access). `NotKnown`: GitHub gave nothing for it (an organization
/// keeps it from the token), which is no proof that it is gone (#645).
/// GitHub answers a gone node with `NOT_FOUND` for the whole batch (live,
/// 2026-11-17): such a batch is read one repo at a time.
pub async fn repos(
    client: &crate::Client,
    document: &str,
    node_ids: &[String],
) -> Result<Vec<RepoNow>> {
    if node_ids.len() > REPO_BATCH {
        return Err(Error::Usage(format!(
            "a triage repo batch holds at most {REPO_BATCH} repos"
        )));
    }
    match batch(client, document, node_ids).await {
        Err(Error::NotFound { .. }) if node_ids.len() > 1 => {
            let mut out = Vec::with_capacity(node_ids.len());
            for id in node_ids {
                match batch(client, document, std::slice::from_ref(id)).await {
                    Ok(mut one) => out.push(one.pop().unwrap_or(RepoNow::NotKnown)),
                    Err(Error::NotFound { .. }) => out.push(RepoNow::Gone),
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        }
        Err(Error::NotFound { .. }) => Ok(vec![RepoNow::Gone]),
        other => other,
    }
}

async fn batch(
    client: &crate::Client,
    document: &str,
    node_ids: &[String],
) -> Result<Vec<RepoNow>> {
    let answer = client
        .graphql_partial::<ReposData>(document, serde_json::json!({ "ids": node_ids }))
        .await?;
    let host = client.host();
    let nodes = answer.data.nodes;
    if nodes.len() != node_ids.len() {
        return Err(bad(host, "list of repos"));
    }
    nodes
        .into_iter()
        .map(|n| match n {
            Some(n) if n.typename == "Repository" => {
                repo_of(host, n).map(|r| RepoNow::Read(Box::new(r)))
            }
            _ => Ok(RepoNow::NotKnown),
        })
        .collect()
}

fn repo_of(host: &Host, n: RepoNode) -> Result<ngt_core::triage::TriageRepo> {
    let bad = |what: &str| bad(host, what);
    let labels = n.labels.ok_or_else(|| bad("labels"))?;
    let mut names: Vec<String> = labels.nodes.into_iter().flatten().map(|l| l.name).collect();
    for l in n.known.into_values().flatten() {
        if !names.contains(&l.name) {
            names.push(l.name);
        }
    }
    Ok(ngt_core::triage::TriageRepo {
        repo: ngt_core::cache::RepoRecord {
            db_id: n.database_id.ok_or_else(|| bad("repo ID"))?,
            node_id: n.id.ok_or_else(|| bad("repo node ID"))?,
            full_name: n.name_with_owner.ok_or_else(|| bad("repo name"))?,
            is_private: n.is_private.ok_or_else(|| bad("repo visibility"))?,
        },
        permission: n.viewer_permission,
        has_issues: n.has_issues_enabled.ok_or_else(|| bad("issues setting"))?,
        archived: n.is_archived.ok_or_else(|| bad("archived flag"))?,
        creation_policy: n.issue_creation_policy,
        labels_total: labels.total_count,
        labels: names,
        issue_types: n.issue_types.map(|t| {
            t.map(|t| {
                t.nodes
                    .into_iter()
                    .flatten()
                    .filter(|t| t.is_enabled != Some(false))
                    .map(|t| t.name)
                    .collect()
            })
            .unwrap_or_default()
        }),
    })
}

#[derive(Debug, Deserialize)]
struct IssuesData {
    node: Option<RepoIssues>,
}

#[derive(Debug, Deserialize)]
struct RepoIssues {
    #[serde(rename = "__typename")]
    typename: String,
    issues: Option<IssuePage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssuePage {
    total_count: u64,
    page_info: PageInfo,
    nodes: Vec<Option<TriageNode>>,
}

/// An issue with its Flow row and its triage facts.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TriageNode {
    #[serde(flatten)]
    row: crate::issues::Node,
    locked: Option<bool>,
    viewer_can_label: Option<bool>,
    viewer_can_close: Option<bool>,
    viewer_can_assign: Option<bool>,
    viewer_can_type: Option<bool>,
    said: Option<SaidList>,
    recent: Option<Recent>,
    acts: Option<ActList>,
    /// Missing: not asked (a host without them).
    #[serde(default, deserialize_with = "crate::search::present")]
    pending_suggestions: Option<Option<Vec<Option<GqlSuggestion>>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaidList {
    total_count: u64,
    nodes: Vec<Option<GqlSaid>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSaid {
    id: String,
    author: Option<GqlActor>,
    author_association: String,
    created_at: String,
    is_minimized: bool,
}

#[derive(Debug, Deserialize)]
struct Recent {
    nodes: Vec<Option<RecentNode>>,
}

#[derive(Debug, Deserialize)]
struct RecentNode {
    id: String,
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActList {
    filtered_count: u64,
    nodes: Vec<Option<GqlAct>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlAct {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: Option<String>,
    actor: Option<GqlActor>,
    label: Option<NameOnly>,
}

#[derive(Debug, Deserialize)]
struct GqlActor {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSuggestion {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: Option<String>,
    rationale: Option<String>,
    label: Option<NameOnly>,
    issue_type: Option<NameOnly>,
    assignee: Option<Login>,
    state_reason: Option<String>,
    suggested_value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Login {
    login: Option<String>,
}

fn actor(a: Option<GqlActor>) -> Option<Actor> {
    a.map(|a| Actor {
        kind: author_kind(Some(&a.typename)),
        login: a.login,
    })
}

/// The kinds of `Act`, from the event's type.
fn act_kind(typename: &str) -> Option<&'static str> {
    Some(match typename {
        "LabeledEvent" => "labeled",
        "AssignedEvent" => "assigned",
        "IssueTypeAddedEvent" | "IssueTypeChangedEvent" => "typed",
        "MilestonedEvent" => "milestoned",
        "ClosedEvent" => "closed",
        "ReopenedEvent" => "reopened",
        "TransferredEvent" => "transferred",
        "MarkedAsDuplicateEvent" => "duplicate",
        _ => return None,
    })
}

fn facts(host: &Host, n: &mut TriageNode) -> Result<TriageFacts> {
    let bad = |what: &str| bad(host, what);
    let said = n.said.take().ok_or_else(|| bad("comments"))?;
    let acts = n.acts.take().ok_or_else(|| bad("events"))?;
    let said_list = said
        .nodes
        .into_iter()
        .flatten()
        .map(|c| {
            Ok(Said {
                node_id: c.id,
                kind: author_kind(c.author.as_ref().map(|a| a.typename.as_str())),
                login: c.author.map(|a| a.login),
                association: c.author_association,
                at_ms: parse_ms(&c.created_at).ok_or_else(|| bad("comment time"))?,
                minimized: c.is_minimized,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // An event of a kind ngt does not know, or with no time, is left out:
    // the count then says more were not read.
    let act_list: Vec<Act> = acts
        .nodes
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(Act {
                kind: act_kind(&a.typename)?.to_owned(),
                at_ms: parse_ms(a.created_at.as_deref()?)?,
                actor: actor(a.actor),
                label: a.label.map(|l| l.name),
            })
        })
        .collect();
    let suggestions = n.pending_suggestions.take().map(|list| {
        list.unwrap_or_default()
            .into_iter()
            .flatten()
            .map(|s| Suggestion {
                kind: match s.typename.as_str() {
                    "PendingLabelSuggestion" => "label",
                    "PendingTypeSuggestion" => "type",
                    "PendingAssigneeSuggestion" => "assignee",
                    "PendingCloseSuggestion" => "close",
                    _ => "field",
                }
                .to_owned(),
                value: s
                    .label
                    .map(|l| l.name)
                    .or(s.issue_type.map(|t| t.name))
                    .or(s.assignee.and_then(|a| a.login))
                    .or(s.state_reason)
                    .or(s.suggested_value),
                rationale: s.rationale,
                at_ms: s.created_at.as_deref().and_then(parse_ms),
            })
            .collect()
    });
    Ok(TriageFacts {
        said: said_list,
        comments_total: said.total_count,
        recent: n
            .recent
            .take()
            .map(|r| {
                r.nodes
                    .into_iter()
                    .flatten()
                    .map(|c| (c.id, c.body))
                    .collect()
            })
            .unwrap_or_default(),
        acts: act_list,
        acts_total: acts.filtered_count,
        suggestions,
        can: Can {
            label: n.viewer_can_label,
            close: n.viewer_can_close,
            assign: n.viewer_can_assign,
            kind: n.viewer_can_type,
        },
        locked: n.locked.ok_or_else(|| bad("lock flag"))?,
    })
}

/// One page of a repo's issues, as records.
fn page_of(host: &Host, page: IssuePage) -> Result<Vec<TriageIssue>> {
    page.nodes
        .into_iter()
        .flatten()
        .map(|mut n| {
            let facts = facts(host, &mut n)?;
            let issue = crate::issues::to_record(host, n.row, crate::issues::Denied::default())?;
            Ok(TriageIssue { issue, facts })
        })
        .collect()
}

/// Read one walk of a repo's open issues, newest update first: all, or
/// those with `label`. `seen` holds the issues every walk of this read
/// stored, so an issue is stored once; whether a page repeats is judged
/// against this walk's own issues only (review of #610: a page of issues
/// the other walk read is no repeat). Stops when it read `ask.limit`
/// issues of its own. Whether it read every match, and the host's count.
/// Not every one: it stopped at the limit, a page repeated, the host's
/// count changed between pages, or it is not the number of issues the
/// pages gave. A walk that is not whole says nothing of the issues it did
/// not return: one updated while it ran moves past the cursor, with the
/// same count (review of #655).
async fn walk(
    client: &crate::Client,
    document: &str,
    ask: &RepoAsk,
    label: Option<&str>,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<TriageIssue>,
) -> Result<(bool, u64)> {
    let host = client.host().clone();
    let mut after: Option<String> = None;
    let mut own = std::collections::HashSet::new();
    // Every page but the last adds an issue of this walk's own, so a
    // stable walk needs at most this many pages; more means the host does
    // not move on (review of #610).
    let most_pages = ask.limit / PAGE_SIZE as usize + 2;
    let mut pages = 0;
    let mut first_total: Option<u64> = None;
    let mut moved = false;
    loop {
        pages += 1;
        let answer = client
            .graphql::<IssuesData>(
                document,
                serde_json::json!({
                    "id": ask.node_id,
                    "first": PAGE_SIZE,
                    "after": after,
                    "labels": label.map(|l| vec![l]),
                }),
            )
            .await?;
        let node = answer.data.node.ok_or_else(|| Error::NotFound {
            what: format!("repo {}", ask.full_name),
        })?;
        if node.typename != "Repository" {
            return Err(bad(&host, "repo"));
        }
        let page = node.issues.ok_or_else(|| bad(&host, "issues"))?;
        let total = page.total_count;
        // The order is newest update first: an issue closed, opened or
        // updated while the walk runs changes what its pages hold, and one
        // can be in none of them (#645). The count shows it.
        moved |= *first_total.get_or_insert(total) != total;
        let next = page
            .page_info
            .has_next_page
            .then(|| page.page_info.end_cursor.clone());
        let issues = page_of(&host, page)?;
        // An empty page that says more follow does not move on either.
        let stuck = issues.is_empty() && next.is_some() || pages > most_pages;
        let mut repeat = !issues.is_empty();
        let mut cut = false;
        for issue in issues {
            if own.contains(&issue.issue.node_id) {
                continue;
            }
            repeat = false;
            if own.len() >= ask.limit {
                cut = true;
                break;
            }
            own.insert(issue.issue.node_id.clone());
            if seen.insert(issue.issue.node_id.clone()) {
                out.push(issue);
            }
        }
        // A page of issues this walk already read (an update moved them
        // across the page boundary, or the host repeats itself): the walk
        // is not one stable read. It stops, incomplete, so it never loops.
        if repeat || stuck {
            return Ok((false, total));
        }
        if cut || (own.len() >= ask.limit && next.is_some()) {
            return Ok((false, total));
        }
        match next {
            None => return Ok((!moved && own.len() as u64 == total, total)),
            Some(None) => {
                return Err(Error::Host {
                    host: host.to_string(),
                    message: "a page says there is a next page but gives no cursor".into(),
                });
            }
            Some(cursor) => after = cursor,
        }
    }
}

/// One repo's open issues, newest update first, at most `ask.limit`; when
/// that read is cut, also the newest `ask.limit` with its intake label
/// (those the first walk read are not stored twice).
pub async fn issues(client: &crate::Client, document: &str, ask: &RepoAsk) -> Result<RepoRead> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let (complete, total) = walk(client, document, ask, None, &mut seen, &mut out).await?;
    if let Some(label) = ask.intake.as_deref().filter(|_| !complete) {
        walk(client, document, ask, Some(label), &mut seen, &mut out).await?;
    }
    Ok(RepoRead {
        complete,
        total: total.max(out.len() as u64),
        issues: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Host {
        Host::github_com()
    }

    /// A page cut from a live read of astral-sh/uv (2026-11-17, public;
    /// bodies shortened): the facts map whole, and events by the reporter
    /// that a template set are kept with their actor.
    #[test]
    fn a_live_page_maps_to_triage_facts() {
        let text = include_str!("../tests/fixtures/triage_issues_uv.json");
        let answer: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: IssuesData = serde_json::from_value(answer["data"].clone()).unwrap();
        let page = data.node.unwrap().issues.unwrap();
        let total = page.total_count;
        let issues = page_of(&host(), page).unwrap();
        assert!(total >= issues.len() as u64);
        assert!(!issues.is_empty());
        let i = &issues[0];
        assert!(i.facts.comments_total >= i.facts.said.len() as u64);
        assert!(i.facts.acts_total >= i.facts.acts.len() as u64);
        assert!(i.facts.recent.len() <= 3);
        assert_eq!(i.facts.can.label, Some(false), "a reader cannot label");
        assert!(i.facts.suggestions.is_some(), "github.com asks for them");
        // Every said comment has a time and an association.
        for s in issues.iter().flat_map(|i| &i.facts.said) {
            assert!(s.at_ms > 0 && !s.association.is_empty());
        }
    }

    /// A repo batch maps permission, policy, labels and types; a node that
    /// is not a repo (deleted, or hidden from the token) is `None`.
    #[test]
    fn repo_facts_map() {
        let text = include_str!("../tests/fixtures/triage_repos.json");
        let answer: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ReposData = serde_json::from_value(answer["data"].clone()).unwrap();
        let repos: Vec<_> = data
            .nodes
            .into_iter()
            .map(|n| {
                n.filter(|n| n.typename == "Repository")
                    .map(|n| repo_of(&host(), n).unwrap())
            })
            .collect();
        let uv = repos[0].as_ref().unwrap();
        assert_eq!(uv.repo.full_name, "astral-sh/uv");
        assert_eq!(uv.permission.as_deref(), Some("READ"));
        assert!(!uv.triaged(), "a reader cannot triage");
        assert_eq!(uv.creation_policy.as_deref(), Some("ALL"));
        assert!(uv.labels.len() as u64 <= uv.labels_total);
        assert!(
            uv.issue_types
                .as_ref()
                .is_some_and(|t| t.contains(&"Bug".to_owned()))
        );
        assert!(repos[1].is_none());
    }

    /// Live answer for microsoft/vscode (2026-11-24, public): 747 labels,
    /// the first 100 read, and the two known names GitHub found past them
    /// (#645).
    #[test]
    fn a_known_label_past_the_first_100_is_found() {
        let text = include_str!("../tests/fixtures/triage_repos_vscode.json");
        let mut answer: serde_json::Value = serde_json::from_str(text).unwrap();
        let repo = |answer: &serde_json::Value| {
            let data: ReposData = serde_json::from_value(answer["data"].clone()).unwrap();
            repo_of(&host(), data.nodes.into_iter().next().unwrap().unwrap()).unwrap()
        };
        let found = repo(&answer);
        assert_eq!((found.labels_total, found.labels.len()), (747, 102));
        assert!(!found.labels_whole());
        let rules = |r: &ngt_core::triage::TriageRepo| {
            ngt_core::triage::Rules::of(&ngt_core::triage::TriageConfig::default(), r, None)
        };
        let r = rules(&found);
        assert_eq!(r.intake.as_deref(), Some("triage-needed"));
        assert_eq!(r.needs_info.as_deref(), Some("info-needed"));
        assert!(!r.intake_unknown && !r.needs_info_unknown);
        // None found, and more labels than read: not known, never "none".
        for (k, v) in answer["data"]["nodes"][0].as_object_mut().unwrap() {
            if k.starts_with("known") {
                *v = serde_json::Value::Null;
            }
        }
        let r = rules(&repo(&answer));
        assert_eq!((r.intake, r.needs_info), (None, None));
        assert!(r.intake_unknown && r.needs_info_unknown);
    }

    /// The query looks up every label name core knows, as core spells it.
    #[test]
    fn the_query_looks_up_every_known_label() {
        let asked: Vec<&str> = REPOS
            .match_indices("label(name: \"")
            .map(|(at, lead)| REPOS[at + lead.len()..].split('"').next().unwrap())
            .collect();
        let known: Vec<&str> = ngt_core::triage::INTAKE_LABELS
            .iter()
            .chain(ngt_core::triage::NEEDS_INFO_LABELS)
            .copied()
            .collect();
        assert_eq!(asked, known);
    }
}
