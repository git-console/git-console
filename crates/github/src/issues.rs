//! Issues (NEX-421, ADR 0034): the tab search, an issue's detail, and
//! their mapping to core's records.
//!
//! Mapping is strict, as for PRs (`search.rs`): a missing required field
//! fails the whole read, so a half-understood answer never reaches the
//! cache. A field the answer does not hold (not asked) is not known,
//! never "none"; a value new to gic makes only that fact unknown.

use gic_core::cache::{Label, RepoRecord};
use gic_core::issues::{
    Actor, ClosedBy, Closer, Dependencies, FieldKind, FixPr, Fixes, IssueComment,
    IssueDetailRecord, IssueField, IssueFields, IssueLink, IssueLinkRepo, IssueRecord, IssueSearch,
    PlanningStatus, StateReason, SubIssues, Timeline, TimelineItem,
};
use gic_core::{Error, Result};
use gic_proto::{Host, IssueState, PrState, ReviewDecision};
use serde::Deserialize;

use crate::search::{PageInfo, author_kind, present, rollup_state};
use crate::time::parse_ms;

/// Issues per search page, as for PRs (ADR 0013): 25 cost 1 point and
/// took 1.6 to 4.8 s with the closing PRs on cli/cli and astral-sh/uv
/// (2026-11-16).
pub const PAGE_SIZE: u64 = 25;
/// Comment pages one detail read takes at most: the newest 1,000.
pub const COMMENT_PAGES: usize = 10;

/// The tab search (ADR 0034): `ISSUE_ADVANCED`, as for PRs (NEX-76),
/// with the dependency summary, for github.com and GHE.com.
pub const SEARCH: &str = concat!(
    "query ($q: String!, $first: Int!, $after: String) {\n",
    "  search(query: $q, type: ISSUE_ADVANCED, first: $first, after: $after) {\n",
    "    issueCount\n",
    "    pageInfo { hasNextPage endCursor }\n",
    "    nodes { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields }\n",
    "  }\n",
    "}\n",
    include_str!("issue_row.graphql"),
    include_str!("issue_dependencies.graphql"),
    include_str!("issue_status.graphql"),
    include_str!("issue_fields.graphql")
);

/// `SEARCH` for a GitHub Enterprise Server: without the dependency
/// summary, which GHES 3.19 cannot answer whole. `$fields`: the spread
/// and the file of the issue fields for the server's version (#614).
macro_rules! search_server {
    ($spread:literal $(, $fields:literal)?) => {
        concat!(
            "query ($q: String!, $first: Int!, $after: String) {\n",
            "  search(query: $q, type: ISSUE_ADVANCED, first: $first, after: $after) {\n",
            "    issueCount\n",
            "    pageInfo { hasNextPage endCursor }\n",
            "    nodes { __typename ...IssueRow",
            $spread,
            " }\n",
            "  }\n",
            "}\n",
            include_str!("issue_row.graphql")
            $(, include_str!($fields))?
        )
    };
}

/// `SEARCH` for a GitHub Enterprise Server with no issue fields (3.19,
/// 3.20) or whose version gic does not know.
pub const SEARCH_NO_DEPS: &str = search_server!("");
/// `SEARCH` for GHES 3.21: issue fields with no multi select (#614).
pub const SEARCH_GHES_3_21: &str = search_server!(" ...IssueFields", "issue_fields_3_21.graphql");
/// `SEARCH` for GHES 3.22 and later: every issue field (#614).
pub const SEARCH_GHES_3_22: &str = search_server!(" ...IssueFields", "issue_fields.graphql");

/// One issue with its conversation and timeline, by node ID.
pub const DETAIL: &str = concat!(
    "query ($id: ID!) {\n",
    "  node(id: $id) { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields ...IssueDetail }\n",
    "}\n",
    include_str!("issue_row.graphql"),
    include_str!("issue_dependencies.graphql"),
    include_str!("issue_status.graphql"),
    include_str!("issue_fields.graphql"),
    include_str!("issue_detail.graphql"),
    include_str!("issue_comments.graphql")
);

/// `DETAIL` for a GitHub Enterprise Server, as `search_server`.
macro_rules! detail_server {
    ($spread:literal $(, $fields:literal)?) => {
        concat!(
            "query ($id: ID!) {\n",
            "  node(id: $id) { __typename ...IssueRow",
            $spread,
            " ...IssueDetail }\n",
            "}\n",
            include_str!("issue_row.graphql"),
            include_str!("issue_detail.graphql"),
            include_str!("issue_comments.graphql")
            $(, include_str!($fields))?
        )
    };
}

/// `DETAIL` for a GitHub Enterprise Server, as `SEARCH_NO_DEPS`.
pub const DETAIL_NO_DEPS: &str = detail_server!("");
pub const DETAIL_GHES_3_21: &str = detail_server!(" ...IssueFields", "issue_fields_3_21.graphql");
pub const DETAIL_GHES_3_22: &str = detail_server!(" ...IssueFields", "issue_fields.graphql");

/// The same, by repo and number. A transferred issue's old number is
/// `NOT_FOUND` (live 2026-11-16, ADR 0034 notes).
pub const BY_NUMBER: &str = concat!(
    "query ($owner: String!, $name: String!, $number: Int!) {\n",
    "  repository(owner: $owner, name: $name) {\n",
    "    issue(number: $number) { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields ...IssueDetail }\n",
    "  }\n",
    "}\n",
    include_str!("issue_row.graphql"),
    include_str!("issue_dependencies.graphql"),
    include_str!("issue_status.graphql"),
    include_str!("issue_fields.graphql"),
    include_str!("issue_detail.graphql"),
    include_str!("issue_comments.graphql")
);

/// `BY_NUMBER` for a GitHub Enterprise Server, as `search_server`.
macro_rules! by_number_server {
    ($spread:literal $(, $fields:literal)?) => {
        concat!(
            "query ($owner: String!, $name: String!, $number: Int!) {\n",
            "  repository(owner: $owner, name: $name) {\n",
            "    issue(number: $number) { __typename ...IssueRow",
            $spread,
            " ...IssueDetail }\n",
            "  }\n",
            "}\n",
            include_str!("issue_row.graphql"),
            include_str!("issue_detail.graphql"),
            include_str!("issue_comments.graphql")
            $(, include_str!($fields))?
        )
    };
}

/// `BY_NUMBER` for a GitHub Enterprise Server, as `SEARCH_NO_DEPS`.
pub const BY_NUMBER_NO_DEPS: &str = by_number_server!("");
pub const BY_NUMBER_GHES_3_21: &str =
    by_number_server!(" ...IssueFields", "issue_fields_3_21.graphql");
pub const BY_NUMBER_GHES_3_22: &str = by_number_server!(" ...IssueFields", "issue_fields.graphql");

/// What an issue names beyond its row (NEX-423): its first 25
/// sub-issues, the first 10 issues that block it, and its parent, each
/// as a row of the issue list, so the issue view shows each one's S and
/// FIX from the same facts as the list. One request, read only when the
/// issue's own row names some.
pub const RELATED: &str = concat!(
    "query ($id: ID!) {\n",
    "  node(id: $id) {\n",
    "    __typename\n",
    "    ... on Issue {\n",
    "      subIssues(first: 25) { totalCount nodes { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields } }\n",
    "      blockedBy(first: 10) { totalCount nodes { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields } }\n",
    "      parent { __typename ...IssueRow ...IssueDependencies ...IssueStatus ...IssueFields }\n",
    "    }\n",
    "  }\n",
    "}\n",
    include_str!("issue_row.graphql"),
    include_str!("issue_dependencies.graphql"),
    include_str!("issue_status.graphql"),
    include_str!("issue_fields.graphql")
);

/// `RELATED` for a GitHub Enterprise Server: no dependencies, so no
/// blockers (`IssueDependencies`). Fields as `search_server`.
macro_rules! related_server {
    ($spread:literal $(, $fields:literal)?) => {
        concat!(
            "query ($id: ID!) {\n",
            "  node(id: $id) {\n",
            "    __typename\n",
            "    ... on Issue {\n",
            "      subIssues(first: 25) { totalCount nodes { __typename ...IssueRow",
            $spread,
            " } }\n",
            "      parent { __typename ...IssueRow",
            $spread,
            " }\n",
            "    }\n",
            "  }\n",
            "}\n",
            include_str!("issue_row.graphql")
            $(, include_str!($fields))?
        )
    };
}

/// `RELATED` for a GitHub Enterprise Server, as `SEARCH_NO_DEPS`.
pub const RELATED_NO_DEPS: &str = related_server!("");
pub const RELATED_GHES_3_21: &str = related_server!(" ...IssueFields", "issue_fields_3_21.graphql");
pub const RELATED_GHES_3_22: &str = related_server!(" ...IssueFields", "issue_fields.graphql");

/// An older page of an issue's comments.
pub const COMMENTS_PAGE: &str = concat!(
    "query ($id: ID!, $before: String!) {\n",
    "  node(id: $id) { __typename ... on Issue { comments(last: 100, before: $before) { ...IssueComments } } }\n",
    "}\n",
    include_str!("issue_comments.graphql")
);

#[derive(Debug, Deserialize)]
pub struct SearchData {
    pub search: Search,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Search {
    pub issue_count: u64,
    pub page_info: PageInfo,
    pub nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
pub struct DetailData {
    pub node: Option<Node>,
}

#[derive(Debug, Deserialize)]
pub struct ByNumberData {
    pub repository: Option<ByNumberRepo>,
}

#[derive(Debug, Deserialize)]
pub struct ByNumberRepo {
    pub issue: Option<Node>,
}

#[derive(Debug, Deserialize)]
pub struct RelatedData {
    pub node: Option<RelatedNode>,
}

/// An issue's links as `RELATED` gives them.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedNode {
    #[serde(rename = "__typename")]
    typename: String,
    sub_issues: Option<RelatedList>,
    /// Missing: not asked (a GitHub Enterprise Server).
    blocked_by: Option<RelatedList>,
    #[serde(default, deserialize_with = "present")]
    parent: Option<Option<Node>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelatedList {
    total_count: u64,
    nodes: Vec<Option<Node>>,
}

/// An issue as the queries give it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    number: Option<u64>,
    title: Option<String>,
    /// Missing: not asked.
    #[serde(default, deserialize_with = "present")]
    body: Option<Option<String>>,
    state: Option<String>,
    state_reason: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    closed_at: Option<String>,
    author: Option<GqlActor>,
    author_association: Option<String>,
    repository: Option<Repository>,
    /// Missing: not asked (a host without issue types); `null`: no type.
    #[serde(default, deserialize_with = "present")]
    issue_type: Option<Option<Named>>,
    labels: Option<Labels>,
    assigned_actors: Option<Assigned>,
    comments: Option<Comments>,
    /// The detail's newest comments.
    conversation: Option<Comments>,
    reactions: Option<Count>,
    #[serde(default, deserialize_with = "present")]
    sub_issues_summary: Option<Option<GqlSubIssues>>,
    #[serde(default, deserialize_with = "present")]
    issue_dependencies_summary: Option<Option<GqlDependencies>>,
    /// Missing: not asked (a GitHub Enterprise Server); `null`: GitHub
    /// gave none, not known (NEX-426).
    #[serde(default, deserialize_with = "present")]
    issue_field_values: Option<Option<GqlFieldValues>>,
    /// Missing: not asked (a GitHub Enterprise Server); `null`: GitHub
    /// names none (#676).
    #[serde(default, deserialize_with = "present")]
    status: Option<Option<GqlStatus>>,
    #[serde(default, deserialize_with = "present")]
    parent: Option<Option<LinkNode>>,
    #[serde(default, deserialize_with = "present")]
    duplicate_of: Option<Option<LinkNode>>,
    /// Missing: not asked.
    closed_by_pull_requests_references: Option<FixList>,
    close_event: Option<Nodes<GqlCloseEvent>>,
    timeline: Option<GqlTimeline>,
    /// The detail's last transfers.
    transfers: Option<Nodes<GqlTransfer>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlTransfer {
    from_repository: Option<IdOnly>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdOnly {
    database_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GqlActor {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
}

/// An account in a union (an assignee): its login when it is an actor.
#[derive(Debug, Deserialize)]
struct Assignee {
    #[serde(rename = "__typename")]
    typename: String,
    login: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    database_id: Option<u64>,
    id: String,
    name_with_owner: String,
    is_private: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShortRepo {
    database_id: Option<u64>,
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
struct Named {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Labels {
    total_count: u64,
    nodes: Vec<Option<GqlLabel>>,
}

#[derive(Debug, Deserialize)]
struct GqlLabel {
    name: String,
    color: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assigned {
    total_count: u64,
    nodes: Vec<Option<Assignee>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

/// The comment count, and a page of comments when the detail asked.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comments {
    total_count: u64,
    page_info: Option<CommentPageInfo>,
    nodes: Option<Vec<Option<GqlComment>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentPageInfo {
    has_previous_page: bool,
    start_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlComment {
    id: String,
    body: String,
    created_at: String,
    updated_at: String,
    is_minimized: bool,
    minimized_reason: Option<String>,
    author_association: String,
    author: Option<GqlActor>,
}

/// An issue's field values (NEX-426, `issue_fields.graphql`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlFieldValues {
    total_count: u64,
    nodes: Vec<Option<GqlFieldValue>>,
}

/// One field value: its kind by `__typename`, the field's name, and the
/// value under its alias.
#[derive(Debug, Deserialize)]
struct GqlFieldValue {
    #[serde(rename = "__typename")]
    typename: String,
    field: Option<GqlField>,
    text: Option<String>,
    number: Option<f64>,
    date: Option<String>,
    option: Option<String>,
    options: Option<Vec<Named>>,
}

#[derive(Debug, Deserialize)]
struct GqlField {
    name: Option<String>,
}

/// An issue's status (#676, `issue_status.graphql`).
#[derive(Debug, Deserialize)]
struct GqlStatus {
    name: Option<String>,
    category: Option<GqlStatusCategory>,
}

#[derive(Debug, Deserialize)]
struct GqlStatusCategory {
    key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSubIssues {
    total: u64,
    completed: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlDependencies {
    blocked_by: u64,
    total_blocked_by: u64,
    blocking: u64,
    total_blocking: u64,
}

#[derive(Debug, Deserialize)]
struct LinkNode {
    number: u64,
    repository: ShortRepo,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixList {
    total_count: u64,
    nodes: Vec<Option<GqlFix>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlFix {
    id: String,
    number: u64,
    /// Missing: not asked (an answer from before NEX-423).
    title: Option<String>,
    state: String,
    is_draft: bool,
    created_at: String,
    merged_at: Option<String>,
    review_decision: Option<String>,
    merge_commit: Option<Oid>,
    author: Option<GqlActor>,
    repository: ShortRepo,
    status_check_rollup: Option<State>,
    /// Missing: an answer from before #766.
    head_ref_oid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Debug, Deserialize)]
struct State {
    state: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCloseEvent {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: Option<String>,
    state_reason: Option<String>,
    actor: Option<GqlActor>,
    closer: Option<GqlCloser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCloser {
    #[serde(rename = "__typename")]
    typename: String,
    number: Option<u64>,
    repository: Option<ShortRepo>,
    oid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlTimeline {
    filtered_count: u64,
    nodes: Vec<Option<GqlEvent>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlEvent {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: Option<String>,
    actor: Option<GqlActor>,
    label: Option<Named>,
    assignee: Option<Assignee>,
    from_repository: Option<NameOnly>,
    canonical: Option<Referenced>,
    source: Option<Referenced>,
    subject: Option<Referenced>,
    issue_type: Option<Named>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameOnly {
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
struct Referenced {
    number: Option<u64>,
    repository: Option<NameOnly>,
}

impl Referenced {
    fn reference(&self) -> Option<String> {
        Some(format!(
            "{}#{}",
            self.repository.as_ref()?.name_with_owner,
            self.number?
        ))
    }
}

fn actor(a: Option<GqlActor>) -> Option<Actor> {
    a.map(|a| Actor {
        kind: author_kind(Some(&a.typename)),
        login: a.login,
    })
}

fn bad(host: &Host, what: &str) -> Error {
    Error::Host {
        host: host.to_string(),
        message: format!("issue answer is missing or has an invalid {what}"),
    }
}

/// The issues of one search page. A row that is not an issue fails the
/// read: the tab's query found pull requests, and a tab that skipped them
/// would never count as complete. `denied`: the paths of the page's
/// access errors, for what they make not known of a row (`Denied`).
pub fn to_records(
    host: &Host,
    search: Search,
    denied: &[Vec<serde_json::Value>],
) -> Result<Vec<IssueRecord>> {
    let under = |index: usize| {
        Denied::under(denied, |path| match path {
            [s, nodes, i, rest @ ..]
                if s.as_str() == Some("search")
                    && nodes.as_str() == Some("nodes")
                    && i.as_u64() == Some(index as u64) =>
            {
                Some(rest)
            }
            _ => None,
        })
    };
    search
        .nodes
        .into_iter()
        .enumerate()
        .filter_map(|(i, n)| Some((i, n?)))
        .map(|(i, n)| {
            if n.typename != "Issue" {
                return Err(Error::Host {
                    host: host.to_string(),
                    message: "the issue search found a pull request; an issue tab's query \
                              must find issues only"
                        .into(),
                });
            }
            to_record(host, n, under(i))
        })
        .collect()
}

/// What an access error keeps of one issue: a `null` there is not known,
/// never none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Denied {
    pub closer: bool,
    pub parent: bool,
    pub duplicate_of: bool,
}

impl Denied {
    /// From the paths of the answer's access errors. `rest`: the path
    /// below the issue's node; `None`: another node's.
    fn under<'a>(
        paths: &'a [Vec<serde_json::Value>],
        rest: impl Fn(&'a [serde_json::Value]) -> Option<&'a [serde_json::Value]>,
    ) -> Self {
        let mut out = Self::default();
        for path in paths {
            match rest(path).and_then(|r| r.first()?.as_str()) {
                Some("closeEvent") => out.closer = true,
                Some("parent") => out.parent = true,
                Some("duplicateOf") => out.duplicate_of = true,
                _ => {}
            }
        }
        out
    }
}

/// One issue's row from an answer.
pub fn to_record(host: &Host, n: Node, denied: Denied) -> Result<IssueRecord> {
    let bad = |what: &str| bad(host, what);
    let repo = n.repository.ok_or_else(|| bad("repository"))?;
    let state = match n.state.as_deref() {
        Some("OPEN") => IssueState::Open,
        Some("CLOSED") => IssueState::Closed,
        _ => return Err(bad("issue state")),
    };
    let time = |t: Option<&str>, what: &str| t.and_then(parse_ms).ok_or_else(|| bad(what));
    let updated_raw = n.updated_at.clone().ok_or_else(|| bad("update time"))?;
    // GitHub gives a closed issue its close time (500 of 500 checked,
    // back to 2009, 2026-11-16) and an open one none.
    let closed_at_ms = match (state, n.closed_at.as_deref()) {
        (IssueState::Closed, None) => return Err(bad("close time")),
        (_, None) => None,
        (_, Some(t)) => Some(parse_ms(t).ok_or_else(|| bad("close time"))?),
    };
    let assigned = n.assigned_actors.ok_or_else(|| bad("assignees"))?;
    let assignees: Vec<Actor> = assigned
        .nodes
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(Actor {
                kind: author_kind(Some(&a.typename)),
                login: a.login?,
            })
        })
        .collect();
    // An assignee the token cannot see is left out of the list, never
    // out of the count.
    let link = |l: Option<Option<LinkNode>>, kept: bool| -> Result<Option<Option<IssueLink>>> {
        l.filter(|l| l.is_some() || !kept)
            .map(|l| {
                l.map(|l| {
                    Ok(IssueLink {
                        repo_db_id: l
                            .repository
                            .database_id
                            .filter(|v| *v > 0)
                            .ok_or_else(|| bad("linked issue's repository"))?,
                        full_name: l.repository.name_with_owner,
                        number: l.number,
                    })
                })
                .transpose()
            })
            .transpose()
    };
    // A reason new to gic, or one that does not fit the state, is not
    // known, never a guess. Its text stays out of the log.
    let (state_reason, state_reason_known) = match n.state_reason.as_deref() {
        None => (None, true),
        Some(r) => match StateReason::parse(r).filter(|r| r.fits(state)) {
            Some(r) => (Some(r), true),
            None => {
                tracing::warn!("stateReason unknown or not fit for the state; it stays unknown");
                (None, false)
            }
        },
    };
    let labels = n.labels.ok_or_else(|| bad("labels"))?;
    let label_list: Vec<Label> = labels
        .nodes
        .into_iter()
        .flatten()
        .map(|l| Label {
            name: l.name,
            color: l.color,
        })
        .collect();
    let comments_total = n.comments.as_ref().map(|c| c.total_count);
    let fixes = n
        .closed_by_pull_requests_references
        .map(|f| fixes(host, f))
        .transpose()?;
    let closer = match state {
        IssueState::Open => None,
        IssueState::Closed => n
            .close_event
            .map(|e| closer(host, e, denied.closer))
            .transpose()?,
    };
    Ok(IssueRecord {
        repo: RepoRecord {
            db_id: repo
                .database_id
                .filter(|v| *v > 0)
                .ok_or_else(|| bad("repository ID"))?,
            node_id: repo.id,
            full_name: repo.name_with_owner,
            is_private: repo.is_private,
        },
        number: n.number.filter(|v| *v > 0).ok_or_else(|| bad("number"))?,
        node_id: n.id.filter(|v| !v.is_empty()).ok_or_else(|| bad("ID"))?,
        title: n.title.ok_or_else(|| bad("title"))?,
        body: n.body.map(Option::unwrap_or_default),
        state,
        state_reason,
        state_reason_known,
        issue_type: n.issue_type.map(|t| t.map(|t| t.name)),
        // `null`: GitHub gave none, which is not "none set".
        fields: n.issue_field_values.flatten().map(fields),
        status: n.status.and_then(status),
        author_kind: author_kind(n.author.as_ref().map(|a| a.typename.as_str())),
        author_login: n.author.map(|a| a.login),
        author_association: n
            .author_association
            .filter(|a| !a.is_empty())
            .ok_or_else(|| bad("author association"))?,
        labels_total: labels.total_count.max(label_list.len() as u64),
        labels: label_list,
        assignees_total: assigned.total_count.max(assignees.len() as u64),
        assignees,
        comments_total,
        thumbs_up: n.reactions.map(|r| r.total_count),
        // A part above its total is not true: the summary is not known,
        // never a number cut to fit.
        sub_issues: n
            .sub_issues_summary
            .flatten()
            .filter(|s| fits("sub-issue", s.completed, s.total))
            .map(|s| SubIssues {
                total: s.total,
                completed: s.completed,
            }),
        dependencies: n
            .issue_dependencies_summary
            .flatten()
            .filter(|d| {
                fits("dependency", d.blocked_by, d.total_blocked_by)
                    && fits("dependency", d.blocking, d.total_blocking)
            })
            .map(|d| Dependencies {
                blocked_by_open: d.blocked_by,
                blocked_by_total: d.total_blocked_by,
                blocking_open: d.blocking,
                blocking_total: d.total_blocking,
            }),
        parent: link(n.parent, denied.parent)?,
        duplicate_of: link(n.duplicate_of, denied.duplicate_of)?,
        created_at_ms: time(n.created_at.as_deref(), "creation time")?,
        updated_at_ms: time(Some(&updated_raw), "update time")?,
        host_updated_at: updated_raw,
        closed_at_ms,
        fixes,
        closer,
    })
}

/// An issue's status as core's (#676): `Some(None)` when GitHub names
/// none. A status with no name or no category key is not known (`None`),
/// never "none". A category key new to gic keeps the status: only its
/// category is not known. Host text stays out of the log.
fn status(s: Option<GqlStatus>) -> Option<Option<PlanningStatus>> {
    let Some(s) = s else {
        return Some(None);
    };
    let name = s.name.filter(|n| !n.is_empty());
    let key = s.category.and_then(|c| c.key).filter(|k| !k.is_empty());
    let (Some(name), Some(category)) = (name, key) else {
        tracing::warn!("issue status without a name or a category; it stays unknown");
        return None;
    };
    let status = PlanningStatus { name, category };
    if status.category().is_none() {
        tracing::warn!("issue status category unknown; the category stays unknown");
    }
    Some(Some(status))
}

/// An issue's field values as core's (NEX-426). A value gic cannot read
/// (a kind new to gic, a field the token cannot see, a value missing) is
/// left out and still counted in `total`: the view says "N more", never
/// a value it guessed.
fn fields(f: GqlFieldValues) -> IssueFields {
    let mut items = Vec::new();
    for v in f.nodes.into_iter().flatten() {
        let Some(name) = v.field.and_then(|f| f.name).filter(|n| !n.is_empty()) else {
            continue;
        };
        let value = match v.typename.as_str() {
            "IssueFieldTextValue" => v.text.map(|t| (FieldKind::Text, vec![t])),
            "IssueFieldNumberValue" => v
                .number
                .filter(|n| n.is_finite())
                .map(|n| (FieldKind::Number, vec![number_text(n)])),
            "IssueFieldDateValue" => v.date.map(|d| (FieldKind::Date, vec![d])),
            "IssueFieldSingleSelectValue" => v.option.map(|o| (FieldKind::SingleSelect, vec![o])),
            "IssueFieldMultiSelectValue" => v.options.map(|o| {
                (
                    FieldKind::MultiSelect,
                    o.into_iter().map(|o| o.name).collect(),
                )
            }),
            _ => None,
        };
        if let Some((kind, values)) = value {
            items.push(IssueField { name, kind, values });
        }
    }
    IssueFields {
        total: f.total_count.max(items.len() as u64),
        items,
    }
}

/// A number field's value as GitHub shows it: `3`, not `3.0`.
fn number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Whether a summary's part fits in its total; a summary where it does
/// not is not known.
fn fits(what: &str, part: u64, total: u64) -> bool {
    let fits = part <= total;
    if !fits {
        tracing::warn!("{what} summary counts more than its total; it stays unknown");
    }
    fits
}

/// A commit ID: 40 or 64 lower-case hex digits.
pub(crate) fn is_oid(o: &str) -> bool {
    matches!(o.len(), 40 | 64)
        && o.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn fixes(host: &Host, list: FixList) -> Result<Fixes> {
    let bad = |what: &str| bad(host, what);
    let mut prs = Vec::with_capacity(list.nodes.len());
    // A PR the token cannot see is a `null` node: counted, not listed.
    for f in list.nodes.into_iter().flatten() {
        let state = match f.state.as_str() {
            "OPEN" => PrState::Open,
            "CLOSED" => PrState::Closed,
            "MERGED" => PrState::Merged,
            _ => return Err(bad("closing PR's state")),
        };
        let merged_at_ms = match (state, f.merged_at.as_deref()) {
            (PrState::Merged, Some(t)) => Some(parse_ms(t).ok_or_else(|| bad("merge time"))?),
            (PrState::Merged, None) => return Err(bad("merge time")),
            _ => None,
        };
        let merge_oid = f
            .merge_commit
            .map(|c| c.oid)
            .filter(|_| state == PrState::Merged)
            .filter(|o| is_oid(o));
        // A value new to gic is unknown, never "no review required".
        let (review_decision, review_known) = match f.review_decision.as_deref() {
            None => (None, true),
            Some("APPROVED") => (Some(ReviewDecision::Approved), true),
            Some("CHANGES_REQUESTED") => (Some(ReviewDecision::ChangesRequested), true),
            Some("REVIEW_REQUIRED") => (Some(ReviewDecision::ReviewRequired), true),
            Some(_) => {
                tracing::warn!("unknown reviewDecision on a closing PR; it stays unknown");
                (None, false)
            }
        };
        let (ci_state, ci_known) =
            rollup_state(f.status_check_rollup.as_ref().map(|s| s.state.as_str()));
        prs.push(FixPr {
            repo: IssueLinkRepo {
                db_id: f
                    .repository
                    .database_id
                    .filter(|v| *v > 0)
                    .ok_or_else(|| bad("closing PR's repository"))?,
                full_name: f.repository.name_with_owner,
            },
            node_id: f.id,
            number: f.number,
            title: f.title,
            state,
            is_draft: f.is_draft,
            created_at_ms: parse_ms(&f.created_at).ok_or_else(|| bad("PR creation time"))?,
            merged_at_ms,
            merge_oid,
            review_decision,
            review_known,
            ci_state,
            ci_known,
            row: None,
            // The head the rollup is of (#766); one gic cannot read is none.
            head_oid: f.head_ref_oid.filter(|o| is_oid(o)),
            author_kind: author_kind(f.author.as_ref().map(|a| a.typename.as_str())),
            author_login: f.author.map(|a| a.login),
        });
    }
    Ok(Fixes {
        total: list.total_count.max(prs.len() as u64),
        prs,
    })
}

/// How a closed issue closed, from its last close event (ADR 0034).
/// GitHub gives a `null` closer when none closed it and when the token
/// cannot see the one that did: that is "no visible closer", never "by
/// hand". With an access error on the event (`hidden`) it is not known.
fn closer(host: &Host, events: Nodes<GqlCloseEvent>, hidden: bool) -> Result<Closer> {
    let bad = |what: &str| bad(host, what);
    let Some(e) = events
        .nodes
        .into_iter()
        .flatten()
        .find(|e| e.typename == "ClosedEvent")
    else {
        return Ok(Closer {
            by: ClosedBy::Unknown,
            at_ms: None,
            actor: None,
            reason: None,
        });
    };
    let by = match e.closer {
        None if hidden => ClosedBy::Unknown,
        None => ClosedBy::NoCloser,
        Some(c) => match c.typename.as_str() {
            "PullRequest" => {
                let repo = c.repository.ok_or_else(|| bad("closing PR"))?;
                ClosedBy::Pr {
                    pr: IssueLink {
                        repo_db_id: repo
                            .database_id
                            .filter(|v| *v > 0)
                            .ok_or_else(|| bad("closing PR's repository"))?,
                        full_name: repo.name_with_owner,
                        number: c.number.ok_or_else(|| bad("closing PR"))?,
                    },
                }
            }
            "Commit" => ClosedBy::Commit {
                oid: c.oid.ok_or_else(|| bad("closing commit"))?,
            },
            "ProjectV2" => ClosedBy::Project,
            _ => ClosedBy::Unknown,
        },
    };
    Ok(Closer {
        by,
        at_ms: Some(
            e.created_at
                .as_deref()
                .and_then(parse_ms)
                .ok_or_else(|| bad("close time"))?,
        ),
        actor: actor(e.actor),
        reason: e.state_reason.filter(|r| !r.is_empty()),
    })
}

/// The comments of one page, oldest first.
fn comments(host: &Host, nodes: Vec<Option<GqlComment>>) -> Result<Vec<IssueComment>> {
    nodes
        .into_iter()
        .flatten()
        .map(|c| {
            let at = |t: &str| parse_ms(t).ok_or_else(|| bad(host, "comment time"));
            Ok(IssueComment {
                node_id: Some(c.id)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| bad(host, "comment ID"))?,
                author_kind: author_kind(c.author.as_ref().map(|a| a.typename.as_str())),
                author_login: c.author.map(|a| a.login),
                author_association: Some(c.author_association)
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| bad(host, "comment association"))?,
                body: c.body,
                created_at_ms: at(&c.created_at)?,
                updated_at_ms: at(&c.updated_at)?,
                is_minimized: c.is_minimized,
                minimized_reason: c
                    .minimized_reason
                    .filter(|r| c.is_minimized && !r.is_empty()),
            })
        })
        .collect()
}

/// The timeline events, oldest first, in gic's words. A kind gic did not
/// ask for is skipped; an event with no time fails the read.
fn timeline(host: &Host, t: GqlTimeline, own: &str) -> Result<Timeline> {
    let mut items = Vec::with_capacity(t.nodes.len());
    for e in t.nodes.into_iter().flatten() {
        let kind = match e.typename.as_str() {
            "LabeledEvent" => "labeled",
            "UnlabeledEvent" => "unlabeled",
            "AssignedEvent" => "assigned",
            "UnassignedEvent" => "unassigned",
            "ClosedEvent" => "closed",
            "ReopenedEvent" => "reopened",
            "TransferredEvent" => "transferred",
            "MarkedAsDuplicateEvent" => "duplicate",
            "ConnectedEvent" => "connected",
            "IssueTypeAddedEvent" => "typed",
            _ => continue,
        };
        let subject = match kind {
            "labeled" | "unlabeled" => e.label.map(|l| l.name),
            "assigned" | "unassigned" => e.assignee.and_then(|a| a.login),
            "transferred" => e.from_repository.map(|r| r.name_with_owner),
            "duplicate" => e.canonical.as_ref().and_then(Referenced::reference),
            // The other side of the link: the event names both.
            "connected" => [e.source.as_ref(), e.subject.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(Referenced::reference)
                .find(|r| r != own),
            "typed" => e.issue_type.map(|t| t.name),
            _ => None,
        };
        items.push(TimelineItem {
            kind: kind.into(),
            at_ms: e
                .created_at
                .as_deref()
                .and_then(parse_ms)
                .ok_or_else(|| bad(host, "event time"))?,
            actor: actor(e.actor),
            subject,
        });
    }
    Ok(Timeline {
        total: t.filtered_count.max(items.len() as u64),
        items,
    })
}

/// Where the comments read so far stop: the cursor of the next older
/// page, if GitHub has one.
pub struct Older(Option<String>);

/// One issue with its first page of comments and its timeline, and where
/// older comments go on.
pub fn to_detail(host: &Host, mut n: Node) -> Result<(IssueDetailRecord, Older)> {
    if n.typename != "Issue" {
        return Err(Error::NotFound {
            what: "issue".into(),
        });
    }
    let page = n.conversation.take().ok_or_else(|| bad(host, "comments"))?;
    let info = page.page_info.ok_or_else(|| bad(host, "comment page"))?;
    let list = comments(host, page.nodes.ok_or_else(|| bad(host, "comment page"))?)?;
    let t = n.timeline.take().ok_or_else(|| bad(host, "timeline"))?;
    // A repo the token cannot see gives no ID: no evidence.
    let transferred_from = n
        .transfers
        .take()
        .ok_or_else(|| bad(host, "transfers"))?
        .nodes
        .into_iter()
        .flatten()
        .filter_map(|t| t.from_repository?.database_id.filter(|v| *v > 0))
        .collect();
    // A detail read fails on any access error (`Client::graphql`).
    let issue = to_record(host, n, Denied::default())?;
    let own = format!("{}#{}", issue.repo.full_name, issue.number);
    let timeline = timeline(host, t, &own)?;
    let older = info
        .has_previous_page
        .then_some(info.start_cursor)
        .flatten();
    if info.has_previous_page && older.is_none() {
        return Err(bad(host, "comment cursor"));
    }
    Ok((
        IssueDetailRecord {
            comments_total: page.total_count.max(list.len() as u64),
            older: older.is_some(),
            comments: list,
            issue,
            timeline,
            transferred_from,
        },
        Older(older),
    ))
}

/// Read the older comment pages the first answer left, up to
/// `COMMENT_PAGES` in all. Pages are not one snapshot: the last page's
/// count is the total. A page that fails fails the read, so the stored
/// conversation stays.
pub async fn more_comments(
    client: &crate::Client,
    mut d: IssueDetailRecord,
    older: Older,
) -> Result<IssueDetailRecord> {
    #[derive(Deserialize)]
    struct Data {
        node: Option<PageNode>,
    }
    #[derive(Deserialize)]
    struct PageNode {
        comments: Option<Comments>,
    }
    let host = client.host().clone();
    let mut before = older.0;
    let mut pages = 1;
    while pages < COMMENT_PAGES
        && let Some(cursor) = before.take()
    {
        pages += 1;
        let answer = client
            .graphql::<Data>(
                COMMENTS_PAGE,
                serde_json::json!({ "id": d.issue.node_id, "before": cursor }),
            )
            .await?;
        let page = answer
            .data
            .node
            .and_then(|n| n.comments)
            .ok_or_else(|| bad(&host, "comment page"))?;
        let info = page.page_info.ok_or_else(|| bad(&host, "comment page"))?;
        let mut list = comments(&host, page.nodes.ok_or_else(|| bad(&host, "comment page"))?)?;
        // Older first: this page goes before the comments read so far.
        list.retain(|c| !d.comments.iter().any(|o| o.node_id == c.node_id));
        list.append(&mut d.comments);
        d.comments = list;
        d.comments_total = page.total_count.max(d.comments.len() as u64);
        before = info
            .has_previous_page
            .then_some(info.start_cursor)
            .flatten();
        if info.has_previous_page && before.is_none() {
            return Err(bad(&host, "comment cursor"));
        }
    }
    d.older = before.is_some();
    Ok(d)
}

/// Every issue of a tab's search: pages of 25 that halve on a timeout, as
/// the PR search does (ADR 0013). Complete only when every page was read
/// in one stable walk under GitHub's cap, the rows counted equal the
/// host's count, and no organization hid one.
pub async fn search(
    gh: &crate::GitHub,
    query: &str,
    paging: gic_core::provider::Paging<'_, IssueRecord>,
) -> Result<IssueSearch> {
    let mut document = gh.issue_queries().await?.search;
    let host = gh.client.host().clone();
    let mut issues = Vec::new();
    let mut after: Option<String> = None;
    let mut total = 0;
    let mut pages_complete = false;
    let mut stable = true;
    let mut seen = std::collections::HashSet::new();
    let mut denied: Vec<crate::access::Denied> = Vec::new();
    let mut hidden_rows = 0_u64;
    let max_pages = crate::search::RESULT_CAP.div_ceil(crate::search::MIN_PAGE_SIZE);
    let mut size = PAGE_SIZE;
    let mut pages = 0_u64;
    // A smaller first page comes sooner (NEX-422, as NEX-169 for PRs);
    // one more page at most.
    let mut first_page = paging
        .first
        .map(|n| n.clamp(crate::search::MIN_PAGE_SIZE, PAGE_SIZE));
    for _ in 0..=max_pages {
        let first = first_page.map_or(size, |n| n.min(size));
        let answer = match gh
            .search_page_of::<SearchData>(document, query, first, &after)
            .await
        {
            // A page GitHub stopped for asking too much: the same cursor,
            // half as many issues (NEX-99). The small first page halves
            // alone: later pages halve from their own size, not from it
            // (second review of NEX-422: 10 made every page 6).
            Err(e) if crate::client::asked_too_much(&e) && first > crate::search::MIN_PAGE_SIZE => {
                let half = |n: u64| (n / 2).max(crate::search::MIN_PAGE_SIZE);
                if first < size {
                    size = half(size);
                    first_page = Some(half(first));
                } else {
                    size = half(first);
                    first_page = None;
                }
                tracing::warn!(
                    first = size,
                    "issue search page asked too much; reading fewer issues per page"
                );
                continue;
            }
            // The same page without the issue fields and status, and the
            // rest too (#614, #676): what the pages before gave stays. Each
            // read that asks for the status asks for the fields too.
            Err(e) if document.contains("issueFieldValues") && gh.without_fields(&e) => {
                document = gh.issue_queries().await?.search;
                continue;
            }
            other => other?,
        };
        first_page = None;
        denied.extend(answer.denied);
        let page = answer.data.search;
        hidden_rows = hidden_rows.saturating_add(denied_rows(&answer.denied_paths, &page) as u64);
        let denied_paths = answer.denied_paths;
        if after.is_some() && page.issue_count != total {
            stable = false;
        }
        total = page.issue_count;
        let next = page
            .page_info
            .has_next_page
            .then(|| page.page_info.end_cursor.clone());
        let start = issues.len();
        for issue in to_records(&host, page, &denied_paths)? {
            if seen.insert(issue.node_id.clone()) {
                issues.push(issue);
            } else {
                stable = false;
            }
        }
        if let Some(each) = paging.each {
            each(&issues[start..]);
        }
        pages += 1;
        match next {
            None => {
                pages_complete = true;
                break;
            }
            Some(None) => {
                return Err(Error::Host {
                    host: host.to_string(),
                    message: "search says there is a next page but gives no cursor".into(),
                });
            }
            Some(cursor) => {
                if pages >= paging.pages.unwrap_or(u64::MAX).max(1) {
                    break;
                }
                after = cursor;
            }
        }
    }
    let counted = (issues.len() as u64).saturating_add(hidden_rows);
    let read_all =
        pages_complete && stable && total <= crate::search::RESULT_CAP && counted == total;
    Ok(IssueSearch {
        complete: read_all && denied.is_empty(),
        hidden: denied.first().map(|d| d.hidden(&host, denied.len() as u64)),
        issues,
        total,
        read_all,
    })
}

/// Distinct null search rows named by access errors (as
/// `search::denied_rows`).
fn denied_rows(paths: &[Vec<serde_json::Value>], page: &Search) -> usize {
    paths
        .iter()
        .filter_map(|path| {
            let [search, nodes, index, ..] = path.as_slice() else {
                return None;
            };
            if search.as_str() != Some("search") || nodes.as_str() != Some("nodes") {
                return None;
            }
            let index = usize::try_from(index.as_u64()?).ok()?;
            page.nodes
                .get(index)
                .filter(|node| node.is_none())
                .map(|_| index)
        })
        .collect::<std::collections::HashSet<_>>()
        .len()
}

/// The detail of one issue by node ID, with its older comment pages.
/// `detail_doc`: `DETAIL`, or `DETAIL_NO_DEPS` for the host.
pub async fn detail(
    client: &crate::Client,
    detail_doc: &str,
    node_id: &str,
) -> Result<IssueDetailRecord> {
    let answer = client
        .graphql::<DetailData>(detail_doc, serde_json::json!({ "id": node_id }))
        .await?;
    let node = answer.data.node.ok_or_else(|| Error::NotFound {
        what: "issue".into(),
    })?;
    let (d, older) = to_detail(client.host(), node)?;
    more_comments(client, d, older).await
}

/// What issue `node_id` names beyond its row (NEX-423). `related_doc`:
/// `RELATED`, or `RELATED_NO_DEPS` for the host. An issue an
/// organization keeps from the token is a `null` node: GitHub's count
/// holds it, the list does not, and the read goes on (NEX-63).
pub async fn related(
    client: &crate::Client,
    related_doc: &str,
    node_id: &str,
) -> Result<gic_core::issues::IssueRelated> {
    let answer = client
        .graphql_partial::<RelatedData>(related_doc, serde_json::json!({ "id": node_id }))
        .await?;
    let node = answer.data.node.ok_or_else(|| Error::NotFound {
        what: "issue".into(),
    })?;
    to_related(client.host(), node, &answer.denied_paths)
}

/// The links of an issue from `RELATED`'s answer. `denied`: the paths of
/// its access errors, as in a search page.
pub fn to_related(
    host: &Host,
    n: RelatedNode,
    denied: &[Vec<serde_json::Value>],
) -> Result<gic_core::issues::IssueRelated> {
    use gic_core::issues::{IssueRelated, Related};
    if n.typename != "Issue" {
        return Err(Error::NotFound {
            what: "issue".into(),
        });
    }
    let under = |field: &str, index: Option<usize>| {
        Denied::under(denied, |path| match (path, index) {
            ([_, f, nodes, i, rest @ ..], Some(index))
                if f.as_str() == Some(field)
                    && nodes.as_str() == Some("nodes")
                    && i.as_u64() == Some(index as u64) =>
            {
                Some(rest)
            }
            ([_, f, rest @ ..], None) if f.as_str() == Some(field) => Some(rest),
            _ => None,
        })
    };
    let list = |field: &str, l: RelatedList| -> Result<Related> {
        let mut issues = Vec::with_capacity(l.nodes.len());
        for (i, node) in l.nodes.into_iter().enumerate() {
            let Some(node) = node else { continue };
            if node.typename != "Issue" {
                return Err(bad(host, "related issue"));
            }
            issues.push(to_record(host, node, under(field, Some(i)))?);
        }
        Ok(Related {
            total: l.total_count.max(issues.len() as u64),
            issues,
        })
    };
    let sub_issues = list(
        "subIssues",
        n.sub_issues.ok_or_else(|| bad(host, "sub-issues"))?,
    )?;
    let blocked_by = n.blocked_by.map(|b| list("blockedBy", b)).transpose()?;
    let parent = match n.parent {
        None => return Err(bad(host, "parent")),
        Some(None) => None,
        Some(Some(p)) if p.typename == "Issue" => Some(to_record(host, p, under("parent", None))?),
        Some(Some(_)) => return Err(bad(host, "parent")),
    };
    Ok(IssueRelated {
        sub_issues,
        blocked_by,
        parent,
    })
}

/// The detail of one issue by repo and number. `by_number_doc`:
/// `BY_NUMBER`, or `BY_NUMBER_NO_DEPS` for the host.
pub async fn by_number(
    client: &crate::Client,
    by_number_doc: &str,
    full_name: &str,
    number: u64,
) -> Result<IssueDetailRecord> {
    let name = crate::files::checked_name(full_name)?;
    let (owner, repo) = name
        .split_once('/')
        .ok_or_else(|| Error::Usage(format!("`{full_name}` is not owner/name")))?;
    let answer = client
        .graphql::<ByNumberData>(
            by_number_doc,
            serde_json::json!({ "owner": owner, "name": repo, "number": number }),
        )
        .await?;
    let node = answer
        .data
        .repository
        .and_then(|r| r.issue)
        .ok_or_else(|| Error::NotFound {
            what: format!("issue #{number}"),
        })?;
    let (d, older) = to_detail(client.host(), node)?;
    more_comments(client, d, older).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_proto::{AuthorKind, CiState};

    fn page(fixture: &str) -> Vec<IssueRecord> {
        let answer: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        to_records(&Host::github_com(), data.search, &[]).unwrap()
    }

    fn number(list: &[IssueRecord], n: u64) -> &IssueRecord {
        list.iter().find(|i| i.number == n).unwrap()
    }

    fn by_number(fixture: &str) -> (IssueDetailRecord, Older) {
        let answer: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let data: ByNumberData = serde_json::from_value(answer["data"].clone()).unwrap();
        to_detail(&Host::github_com(), data.repository.unwrap().issue.unwrap()).unwrap()
    }

    /// ADR 0034, live on astral-sh/uv: a closed issue says how it
    /// closed, apart from the PRs GitHub links: by a linked PR's merge,
    /// or with no visible closer while a linked PR was closed unmerged.
    /// An access error on the close event makes the closer not known.
    #[test]
    fn a_closed_issue_keeps_its_closer_apart_from_its_fixes() {
        let uv = page(include_str!(
            "../tests/fixtures/issue_search_uv_closed_linked.json"
        ));
        assert_eq!(uv.len(), 25);
        let i = number(&uv, 23202);
        let pr = |n| IssueLink {
            repo_db_id: 699532645,
            full_name: "astral-sh/uv".into(),
            number: n,
        };
        assert_eq!(
            i.closer.as_ref().unwrap().by,
            ClosedBy::Pr { pr: pr(23209) }
        );
        assert_eq!(
            i.closer.as_ref().unwrap().reason.as_deref(),
            Some("COMPLETED")
        );
        let fixes = i.fixes.as_ref().unwrap();
        assert_eq!((fixes.total, fixes.prs.len()), (2, 2));
        // A PR of another repo (a private fork's) links it too.
        assert_eq!(fixes.prs[0].repo.full_name, "astral-sh/uv-dev");
        assert_eq!(
            (fixes.prs[0].state, fixes.prs[0].merge_oid.as_deref()),
            (PrState::Closed, None)
        );
        let merged = &fixes.prs[1];
        assert_eq!(merged.number, 23209);
        assert_eq!(merged.state, PrState::Merged);
        assert_eq!(
            merged.merge_oid.as_deref(),
            Some("1c4fe21a188f83e4c1b9f216e9f291adb6c68e16")
        );
        assert!(merged.merged_at_ms.is_some());
        assert_eq!(
            (merged.ci_state, merged.ci_known),
            (Some(CiState::Success), true)
        );
        assert_eq!((merged.review_decision, merged.review_known), (None, true));
        assert_eq!((i.labels.len(), i.labels_total), (2, 2));
        assert_eq!(i.assignees.len(), 1);
        assert_eq!(i.issue_type, Some(None), "asked, and no type");
        assert_eq!(i.comments_total, Some(1));
        assert_eq!(i.thumbs_up, Some(0));

        // No visible closer: the linked PR closed unmerged, CI failing.
        let by_hand = number(&uv, 23103);
        assert_eq!(by_hand.closer.as_ref().unwrap().by, ClosedBy::NoCloser);
        let at = uv.iter().position(|i| i.number == 23103).unwrap();
        let answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_uv_closed_linked.json"
        ))
        .unwrap();
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let denied =
            [
                serde_json::json!(["search", "nodes", at, "closeEvent", "nodes", 0, "closer"])
                    .as_array()
                    .unwrap()
                    .clone(),
            ];
        let hidden = to_records(&Host::github_com(), data.search, &denied).unwrap();
        let closer = hidden[at].closer.as_ref().unwrap();
        assert_eq!((hidden[at].number, &closer.by), (23103, &ClosedBy::Unknown));
        assert_eq!(closer.actor, by_hand.closer.as_ref().unwrap().actor);
        assert_eq!(
            number(&hidden, 23202).closer.as_ref().unwrap().by,
            ClosedBy::Pr { pr: pr(23209) },
            "an error on another row leaves this one"
        );
        assert_eq!(
            by_hand.closer.as_ref().unwrap().actor,
            Some(Actor {
                login: "BurntSushi".into(),
                kind: AuthorKind::User
            })
        );
        let fix = &by_hand.fixes.as_ref().unwrap().prs[0];
        assert_eq!(
            (fix.state, fix.ci_state),
            (PrState::Closed, Some(CiState::Failure))
        );
        // A draft that links it, and a review decision given.
        let draft = &number(&uv, 22966).fixes.as_ref().unwrap().prs[0];
        assert_eq!((draft.state, draft.is_draft), (PrState::Open, true));
        let approved = &number(&uv, 12639).fixes.as_ref().unwrap().prs[0];
        assert_eq!(approved.review_decision, Some(ReviewDecision::Approved));

        // A commit closed it (uv#22579).
        let (d, _) = by_number(include_str!("../tests/fixtures/issue_detail_uv_22579.json"));
        // The head its closing PR's rollup is of (#766): uv#22581 is
        // merged, so its head then is its head now (read 2026-11-26).
        let fix = &d.issue.fixes.as_ref().unwrap().prs[0];
        assert_eq!(
            (fix.ci_state, fix.head_oid.as_deref()),
            (
                Some(CiState::Failure),
                Some("468943d51d01d0277a4b9a9557ef0be7896d4e37")
            )
        );
        assert_eq!(
            d.issue.closer.unwrap().by,
            ClosedBy::Commit {
                oid: "e26c375d44cdec8039b1ee11e6eac84f0574a623".into()
            }
        );
        // An answer with no head (from before #766) says none, never a
        // guess; nor does a head gic cannot read.
        let fix = &by_hand.fixes.as_ref().unwrap().prs[0];
        assert_eq!(fix.head_oid, None);
        let mut odd: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/issue_detail_uv_22579.json"))
                .unwrap();
        odd["data"]["repository"]["issue"]["closedByPullRequestsReferences"]["nodes"][0]["headRefOid"] =
            "468943D5".into();
        let (d, _) = by_number(&odd.to_string());
        assert_eq!(d.issue.fixes.as_ref().unwrap().prs[0].head_oid, None);
    }

    /// An access error on the parent or the duplicate (an organization
    /// keeps it from the token) makes it not known, never none (#645):
    /// for a search row and for a row of an issue's links.
    #[test]
    fn a_denied_parent_or_duplicate_is_not_known() {
        let answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        let data = || -> SearchData { serde_json::from_value(answer["data"].clone()).unwrap() };
        let host = Host::github_com();
        let plain = to_records(&host, data().search, &[]).unwrap();
        let at = plain
            .iter()
            .position(|i| i.parent == Some(None) && i.duplicate_of == Some(None))
            .unwrap();
        let path = |field: &str| serde_json::json!(["search", "nodes", at, field]);
        let denied: Vec<Vec<serde_json::Value>> = ["parent", "duplicateOf"]
            .map(|f| path(f).as_array().unwrap().clone())
            .to_vec();
        for (n, (field, want)) in [
            ("parent", (None, Some(None))),
            ("duplicateOf", (Some(None), None)),
        ]
        .into_iter()
        .enumerate()
        {
            let got = to_records(&host, data().search, &denied[n..=n]).unwrap();
            assert_eq!(
                (got[at].parent.clone(), got[at].duplicate_of.clone()),
                want,
                "{field}"
            );
            let same = |i: usize| got[i].parent == plain[i].parent;
            assert!((0..got.len()).filter(|i| *i != at).all(same));
        }
        // The same of the links read: a sub-issue, and the parent's own.
        let node = answer["data"]["search"]["nodes"][at].clone();
        let related = serde_json::json!({
            "__typename": "Issue",
            "subIssues": { "totalCount": 1, "nodes": [node] },
            "parent": node,
        });
        let read = |denied: &[Vec<serde_json::Value>]| {
            let n: RelatedNode = serde_json::from_value(related.clone()).unwrap();
            to_related(&host, n, denied).unwrap()
        };
        let free = read(&[]);
        assert_eq!(free.sub_issues.issues[0].parent, Some(None));
        let list = |v: serde_json::Value| v.as_array().unwrap().clone();
        let got = read(&[
            list(serde_json::json!([
                "node",
                "subIssues",
                "nodes",
                0,
                "parent"
            ])),
            list(serde_json::json!(["node", "parent", "duplicateOf"])),
        ]);
        assert_eq!(got.sub_issues.issues[0].parent, None);
        assert_eq!(got.sub_issues.issues[0].duplicate_of, Some(None));
        assert_eq!(got.parent.as_ref().unwrap().duplicate_of, None);
        assert_eq!(got.parent.as_ref().unwrap().parent, Some(None));
    }

    /// A reopened issue is open with its reason, and keeps no closer: its
    /// last close event is from before the reopen. GitHub links more PRs
    /// than the three read: `more`.
    #[test]
    fn a_reopened_issue_has_no_closer_and_says_when_fixes_are_cut() {
        let cli = page(include_str!(
            "../tests/fixtures/issue_search_cli_reopened.json"
        ));
        let i = number(&cli, 5773);
        assert_eq!(
            (i.state, i.state_reason, i.closed_at_ms),
            (IssueState::Open, Some(StateReason::Reopened), None)
        );
        assert_eq!(i.closer, None);
        let cut = cli
            .iter()
            .find(|i| i.fixes.as_ref().is_some_and(Fixes::more))
            .expect("an issue with more than three linked PRs");
        assert_eq!(cut.fixes.as_ref().unwrap().prs.len(), 3);
    }

    /// Parents, sub-issue summaries, duplicates and bots, as GitHub gave
    /// them on cli/cli.
    #[test]
    fn parents_sub_issues_duplicates_and_bots_are_read() {
        let cli = page(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ));
        let i = number(&cli, 14529);
        assert_eq!(
            i.parent,
            Some(Some(IssueLink {
                repo_db_id: 212613049,
                full_name: "cli/cli".into(),
                number: 14563
            }))
        );
        assert_eq!(
            i.sub_issues,
            Some(SubIssues {
                total: 6,
                completed: 6
            })
        );
        assert_eq!(
            i.dependencies,
            Some(Dependencies {
                blocked_by_open: 0,
                blocked_by_total: 0,
                blocking_open: 0,
                blocking_total: 0
            })
        );
        let closed = page(include_str!(
            "../tests/fixtures/issue_search_cli_closed.json"
        ));
        let dup = number(&closed, 15021);
        assert_eq!(dup.state_reason, Some(StateReason::Duplicate));
        assert_eq!(
            dup.duplicate_of.as_ref().unwrap().as_ref().unwrap().number,
            14188
        );
        let bot = number(&closed, 15063);
        assert_eq!(bot.author_kind, AuthorKind::Bot);
        let closer = bot.closer.as_ref().unwrap();
        assert_eq!(closer.by, ClosedBy::NoCloser);
        assert_eq!(closer.actor.as_ref().unwrap().kind, AuthorKind::Bot);
        assert_eq!(bot.duplicate_of, Some(None), "asked, and none");
    }

    /// GitHub's label count is kept: a list cut at 100 says so.
    #[test]
    fn a_cut_label_list_keeps_the_count() {
        let mut answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        answer["data"]["search"]["nodes"][0]["labels"]["totalCount"] = 130.into();
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
        assert_eq!(list[0].labels_total, 130);
        assert!(
            list[1..]
                .iter()
                .all(|i| i.labels_total == i.labels.len() as u64)
        );
    }

    /// A summary whose part is above its total is not true: it is not
    /// known, never a number cut to fit (review of NEX-421).
    #[test]
    fn a_summary_above_its_total_is_not_known() {
        let mut answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        let nodes = answer["data"]["search"]["nodes"].as_array_mut().unwrap();
        let at = nodes.iter().position(|n| n["number"] == 14529).unwrap();
        nodes[at]["subIssuesSummary"]["completed"] = 7.into();
        nodes[at]["issueDependenciesSummary"]["blocking"] = 1.into();
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
        let i = number(&list, 14529);
        assert_eq!((i.sub_issues, i.dependencies), (None, None));
    }

    /// A field the answer does not hold was not asked (a GitHub
    /// Enterprise Server): not known, never none or 0.
    #[test]
    fn a_part_not_asked_stays_not_known() {
        let mut answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        for node in answer["data"]["search"]["nodes"].as_array_mut().unwrap() {
            let node = node.as_object_mut().unwrap();
            for key in [
                "issueDependenciesSummary",
                "issueType",
                "subIssuesSummary",
                "parent",
                "duplicateOf",
                "closedByPullRequestsReferences",
                "reactions",
            ] {
                node.remove(key);
            }
        }
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
        let i = number(&list, 14529);
        assert_eq!(i.dependencies, None);
        assert_eq!(i.issue_type, None);
        assert_eq!(i.sub_issues, None);
        assert_eq!((i.parent.clone(), i.duplicate_of.clone()), (None, None));
        assert_eq!((i.fixes.clone(), i.thumbs_up), (None, None));
    }

    /// NEX-426: an issue's fields as GitHub gives them. No public repo
    /// sets one (8 checked on 2026-11-18, each `totalCount: 0`), so the
    /// values are built from the schema (github/docs, `fpt`), on a real
    /// cli/cli row. Each kind maps to its text; a number reads as GitHub
    /// shows it; a value of a kind new to gic, or of a field the token
    /// cannot see, is counted but not listed; `{totalCount: 0}` is none
    /// set, `null` and a missing part are not known.
    #[test]
    fn issue_fields_map_and_unknown_ones_stay_unknown() {
        let base: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        let with = |values: serde_json::Value| {
            let mut answer = base.clone();
            for node in answer["data"]["search"]["nodes"].as_array_mut().unwrap() {
                node["issueFieldValues"] = values.clone();
            }
            let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
            let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
            number(&list, 14529).fields.clone()
        };
        let field =
            |name: &str| serde_json::json!({ "__typename": "IssueFieldText", "name": name });
        let got = with(serde_json::json!({
            "totalCount": 7,
            "nodes": [
                { "__typename": "IssueFieldSingleSelectValue", "field": field("Priority"), "option": "P1" },
                { "__typename": "IssueFieldNumberValue", "field": field("Effort"), "number": 3.0 },
                { "__typename": "IssueFieldNumberValue", "field": field("Score"), "number": 2.5 },
                { "__typename": "IssueFieldDateValue", "field": field("Start"), "date": "2026-11-20" },
                { "__typename": "IssueFieldMultiSelectValue", "field": field("Area"),
                  "options": [{ "name": "cli" }, { "name": "api, docs" }] },
                { "__typename": "IssueFieldTextValue", "field": null, "text": "hidden field" },
                { "__typename": "IssueFieldColourValue", "field": field("Colour") }
            ]
        }))
        .unwrap();
        let shown: Vec<(&str, FieldKind, Vec<&str>)> = got
            .items
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    f.kind,
                    f.values.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                ("Priority", FieldKind::SingleSelect, vec!["P1"]),
                ("Effort", FieldKind::Number, vec!["3"]),
                ("Score", FieldKind::Number, vec!["2.5"]),
                ("Start", FieldKind::Date, vec!["2026-11-20"]),
                ("Area", FieldKind::MultiSelect, vec!["cli", "api, docs"]),
            ]
        );
        // Two left out, and GitHub counts 7: 2 more not read.
        assert_eq!((got.total, got.more()), (7, 2));
        let none = with(serde_json::json!({ "totalCount": 0, "nodes": [] })).unwrap();
        assert_eq!((none.total, none.items.len()), (0, 0));
        assert_eq!(with(serde_json::Value::Null), None, "null is not none");
        let mut answer = base.clone();
        for node in answer["data"]["search"]["nodes"].as_array_mut().unwrap() {
            node.as_object_mut().unwrap().remove("issueFieldValues");
        }
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
        assert_eq!(number(&list, 14529).fields, None, "not asked: not known");
    }

    /// #676: an issue's status as GitHub gives it. The values are real:
    /// 80 recent issues of cli/cli, astral-sh/uv, github/roadmap and
    /// microsoft/vscode (2026-11-26) gave `Backlog`/`backlog`,
    /// `Todo`/`planned`, `In review`/`started`, `Done`/`completed`,
    /// `Not planned`/`not_planned`, or `null`. `null` is none; missing
    /// (not asked: a GitHub Enterprise Server) is not known; a category
    /// key new to gic keeps the status, with its key verbatim and its
    /// category not known; a status with no name is not known.
    #[test]
    fn the_issue_status_maps_and_a_new_category_stays_unknown() {
        use gic_core::issues::StatusCategory;
        let base: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        let read = |answer: serde_json::Value| {
            let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
            let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
            number(&list, 14529).status.clone()
        };
        let with = |status: serde_json::Value| {
            let mut answer = base.clone();
            for node in answer["data"]["search"]["nodes"].as_array_mut().unwrap() {
                node["status"] = status.clone();
            }
            read(answer)
        };
        let status =
            |name: &str, key: &str| serde_json::json!({ "name": name, "category": { "key": key } });
        for (name, key, category) in [
            ("Backlog", "backlog", StatusCategory::Backlog),
            ("Todo", "planned", StatusCategory::Planned),
            ("In review", "started", StatusCategory::Started),
            ("Done", "completed", StatusCategory::Completed),
            ("Not planned", "not_planned", StatusCategory::NotPlanned),
            ("Duplicate", "duplicate", StatusCategory::Duplicate),
        ] {
            let got = with(status(name, key)).flatten().unwrap();
            assert_eq!((got.name.as_str(), got.category()), (name, Some(category)));
            assert_eq!(category.as_str(), key);
        }
        assert_eq!(with(serde_json::Value::Null), Some(None), "null: none");
        let new = with(status("Waiting", "blocked")).flatten().unwrap();
        assert_eq!(
            (new.name.as_str(), new.category.as_str(), new.category()),
            ("Waiting", "blocked", None),
            "a new key: the name stays, the category is not known"
        );
        assert_eq!(with(status("", "started")), None, "no name: not known");
        assert_eq!(
            with(serde_json::json!({ "name": "Todo", "category": null })),
            None,
            "no category: not known"
        );
        // Not asked: a GitHub Enterprise Server's answer has no `status`.
        assert!(base["data"]["search"]["nodes"][0].get("status").is_none());
        assert_eq!(read(base.clone()), None, "not asked: not known");
    }

    /// A required field missing fails the read; a review decision new to
    /// gic leaves only that fact unknown, and its text stays out of the
    /// log.
    #[test]
    fn unknown_values_stay_unknown_and_missing_ones_fail() {
        let answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_uv_closed_linked.json"
        ))
        .unwrap();
        let mut broken = answer.clone();
        broken["data"]["search"]["nodes"][0]
            .as_object_mut()
            .unwrap()
            .remove("authorAssociation");
        let data: SearchData = serde_json::from_value(broken["data"].clone()).unwrap();
        assert!(to_records(&Host::github_com(), data.search, &[]).is_err());
        // A closed issue always has its close time on GitHub.
        let mut no_time = answer.clone();
        assert_eq!(no_time["data"]["search"]["nodes"][0]["state"], "CLOSED");
        no_time["data"]["search"]["nodes"][0]["closedAt"] = serde_json::Value::Null;
        let data: SearchData = serde_json::from_value(no_time["data"].clone()).unwrap();
        assert!(to_records(&Host::github_com(), data.search, &[]).is_err());

        let marker = "private-host-marker";
        let mut odd = answer;
        odd["data"]["search"]["nodes"][0]["closedByPullRequestsReferences"]["nodes"][0]["reviewDecision"] =
            marker.into();
        let log = crate::search::tests::captured(|| {
            let data: SearchData = serde_json::from_value(odd["data"].clone()).unwrap();
            let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
            let fix = &list[0].fixes.as_ref().unwrap().prs[0];
            assert_eq!((fix.review_decision, fix.review_known), (None, false));
        });
        assert!(log.contains("reviewDecision"), "{log}");
        assert!(!log.contains(marker), "{log}");

        // A state reason new to gic, or one that does not fit the state,
        // is not known; the text stays out of the log.
        let mut odd: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_uv_closed_linked.json"
        ))
        .unwrap();
        odd["data"]["search"]["nodes"][0]["stateReason"] = marker.into();
        odd["data"]["search"]["nodes"][1]["stateReason"] = "REOPENED".into();
        let log = crate::search::tests::captured(|| {
            let data: SearchData = serde_json::from_value(odd["data"].clone()).unwrap();
            let list = to_records(&Host::github_com(), data.search, &[]).unwrap();
            for i in &list[..2] {
                assert_eq!(i.state, IssueState::Closed);
                assert_eq!((i.state_reason, i.state_reason_known), (None, false));
            }
            assert_eq!(
                (list[2].state_reason.is_some(), list[2].state_reason_known),
                (true, true)
            );
        });
        assert!(log.contains("stateReason"), "{log}");
        assert!(!log.contains(marker), "{log}");
    }

    /// A pull request in the answer fails the read: a tab that skipped it
    /// would never count as complete. ISSUE_ADVANCED gives a PR as a node
    /// with only its type, since the fragments are on `Issue`.
    #[test]
    fn a_pull_request_row_fails_the_read() {
        let mut answer: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/issue_search_cli_parent.json"
        ))
        .unwrap();
        answer["data"]["search"]["nodes"][3] = serde_json::json!({ "__typename": "PullRequest" });
        let data: SearchData = serde_json::from_value(answer["data"].clone()).unwrap();
        let err = to_records(&Host::github_com(), data.search, &[]).unwrap_err();
        assert!(err.to_string().contains("pull request"), "{err}");
    }

    /// The detail: the newest comments with their association, kind and
    /// hidden state, and the timeline events in gic's words.
    #[test]
    fn a_detail_reads_comments_and_timeline() {
        let (d, older) = by_number(include_str!("../tests/fixtures/issue_detail_uv_23202.json"));
        assert_eq!(d.issue.number, 23202);
        assert_eq!((d.comments.len(), d.comments_total, d.older), (1, 1, false));
        assert!(older.0.is_none());
        assert!(!d.comments[0].author_association.is_empty());
        let kinds: Vec<&str> = d.timeline.items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(d.timeline.total, 4);
        for k in ["labeled", "assigned", "closed"] {
            assert!(kinds.contains(&k), "{kinds:?}");
        }
        let labeled = d
            .timeline
            .items
            .iter()
            .find(|i| i.kind == "labeled")
            .unwrap();
        assert!(labeled.subject.is_some());

        let (d, older) = by_number(include_str!(
            "../tests/fixtures/issue_detail_cli_14090.json"
        ));
        assert_eq!(
            (d.comments.len(), d.comments_total, d.older),
            (100, 231, true)
        );
        assert!(older.0.is_some());
        assert!(
            d.comments
                .windows(2)
                .all(|w| w[0].created_at_ms <= w[1].created_at_ms),
            "oldest first"
        );
        assert!(d.timeline.items.iter().any(|i| i.kind == "unlabeled"));
    }

    /// The detail names the repos the issue was transferred from: the
    /// evidence that an old ref is this issue (ADR 0034). The shape of a
    /// transfer is GitHub's (microsoft/vscode-remote-release#11184, from
    /// microsoft/vscode, 2026-11-16); a repo the token cannot see gives
    /// no ID and is no evidence.
    #[test]
    fn a_detail_names_the_repos_it_moved_from() {
        let fixture = include_str!("../tests/fixtures/issue_detail_uv_23202.json");
        let (d, _) = by_number(fixture);
        assert!(d.transferred_from.is_empty());
        let mut answer: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let issue = &mut answer["data"]["repository"]["issue"];
        issue["transfers"]["nodes"] = serde_json::json!([
            { "__typename": "TransferredEvent", "fromRepository": null },
            { "__typename": "TransferredEvent", "fromRepository": { "databaseId": 41881900 } }
        ]);
        let (d, _) = by_number(&answer.to_string());
        assert_eq!(d.transferred_from, [41881900]);
        answer["data"]["repository"]["issue"]
            .as_object_mut()
            .unwrap()
            .remove("transfers");
        let data: ByNumberData = serde_json::from_value(answer["data"].clone()).unwrap();
        assert!(to_detail(&Host::github_com(), data.repository.unwrap().issue.unwrap()).is_err());
    }

    /// The live check of NEX-421: syncs two issue tabs of public repos
    /// into a scratch cache (`GIC_LIVE_CACHE_DIR`) and reads one detail,
    /// through the real client and core's `sync_tab`. Prints counts and
    /// public numbers only. By hand:
    /// `GIC_LIVE_CACHE_DIR=<scratch> cargo test -p gic-github --lib -- --ignored --exact issues::tests::live_tab_sync_on_public_repos --nocapture`
    #[tokio::test]
    #[ignore = "asks GitHub; a live check by hand"]
    async fn live_tab_sync_on_public_repos() {
        use gic_core::cache::{Cache, Owner};
        use gic_core::issues::{Asked, Synced, Tab, sync_tab};
        let root = std::env::var_os("GIC_LIVE_CACHE_DIR").expect("set GIC_LIVE_CACHE_DIR");
        let token = crate::auth::resolve(
            &Host::github_com(),
            None,
            |k| std::env::var(k).ok(),
            crate::auth::run_gh,
        )
        .expect("a token: GH_TOKEN, GITHUB_TOKEN or gh");
        let gh = crate::GitHub::new(crate::Client::new(Host::github_com(), token.secret).unwrap());
        let cache = Cache::open(
            std::path::Path::new(&root),
            &Owner {
                account: gic_proto::AccountId {
                    host: Host::github_com(),
                    user_db_id: 1,
                },
                login: "live-check".into(),
                scopes: "repo".into(),
            },
        )
        .unwrap();
        let tabs = [
            Tab::new(
                "cli new",
                "repo:cli/cli is:issue is:open created:>@today-30d",
            )
            .unwrap(),
            Tab::new(
                "uv fixed",
                "repo:astral-sh/uv is:issue is:closed linked:pr closed:>@today-14d",
            )
            .unwrap(),
        ];
        for tab in &tabs {
            let start = std::time::Instant::now();
            let done = sync_tab(
                &gh,
                &cache,
                tab,
                gic_core::time::now_ms,
                0,
                Asked::user(),
                None,
            )
            .await
            .unwrap();
            let Synced::Stored(r) = done else {
                panic!("{done:?}")
            };
            let view = cache.issue_tab(tab.key.clone(), 1_000).await.unwrap();
            let sync = view.sync.unwrap();
            println!(
                "{}: {} ms, inserted {}, members {}, host total {:?}, complete {:?}",
                tab.title,
                start.elapsed().as_millis(),
                r.inserted,
                view.issues.len(),
                sync.total,
                sync.complete
            );
        }
        let d = gic_core::provider::Provider::issue_by_number(&gh, "astral-sh/uv", 23202)
            .await
            .unwrap();
        let started = gic_core::time::now_ms();
        cache.record_issue_detail(started, d, None).await.unwrap();
        println!("detail uv#23202 stored");
    }

    /// NEX-193: the queries for a GitHub Enterprise Server are the others
    /// less the dependency, status and field fragments and their spreads
    /// (NEX-426: GHES 3.19 and 3.20 have no issue fields; #676: no GHES
    /// has issue statuses), and nothing else.
    #[test]
    fn the_server_queries_lack_only_the_dependencies_and_fields() {
        let deps = include_str!("issue_dependencies.graphql");
        let status = include_str!("issue_status.graphql");
        let fields = include_str!("issue_fields.graphql");
        for (with, without) in [
            (SEARCH, SEARCH_NO_DEPS),
            (DETAIL, DETAIL_NO_DEPS),
            (BY_NUMBER, BY_NUMBER_NO_DEPS),
            (RELATED, RELATED_NO_DEPS),
            (crate::triage::ISSUES, crate::triage::ISSUES_SERVER),
        ] {
            let less = with
                .replace(deps, "")
                .replace(status, "")
                .replace(fields, "")
                .replace(" ...IssueDependencies", "")
                .replace(" ...IssueStatus", "")
                .replace(" ...IssueFields", "");
            // RELATED and the triage read lose more on a server (the
            // blockers, the suggestions): only the three fragments here.
            if with == SEARCH || with == DETAIL || with == BY_NUMBER {
                assert_eq!(less, without);
            }
            assert!(with.contains("issueFieldValues"));
            assert!(with.contains("status { name category { key } }"));
            assert!(!without.contains("issueDependenciesSummary"));
            assert!(!without.contains("issueFieldValues"));
            assert!(!without.contains("status {"));
        }
        // #676: no GitHub Enterprise Server has issue statuses (3.19 to
        // 3.23): no read sent to one asks for it.
        for (_, q) in &crate::SERVER_ISSUES {
            for doc in [q.search, q.detail, q.by_number, q.related, q.triage] {
                assert!(!doc.contains("IssueStatus") && !doc.contains("status {"));
            }
        }
        let cloud = &crate::ISSUES_CLOUD;
        for doc in [
            cloud.search,
            cloud.detail,
            cloud.by_number,
            cloud.related,
            cloud.triage,
        ] {
            assert!(
                doc.contains(" ...IssueStatus") && doc.contains("status { name category { key } }")
            );
        }
    }
}
