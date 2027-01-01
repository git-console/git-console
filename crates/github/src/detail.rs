//! One PR with its checks, reviews and review threads (NEX-26).
//!
//! One GraphQL query, about 1 point (measured with `rateLimit(dryRun:
//! true)`): cost counts connection requests, not nodes. The PR's own fields
//! use the search mapping, so the list and the detail read a PR the same way.
//!
//! Mapping is strict for identity and times: a missing ID or a bad time fails
//! the fetch, and nothing reaches the cache. Check status and conclusion are
//! kept verbatim; the view decides what it knows.

use gic_core::cache::{
    CommentRecord, Conversation, ConversationComment, Opinionated, PrDetailRecord, ReviewRecord,
    ReviewWord, ReviewWords, ThreadRecord,
};
use gic_core::{Error, Result};
use gic_proto::{Host, PrState};
use serde::Deserialize;

use crate::checks::{self, HeadCi};
use crate::search;
use crate::time::parse_ms;

/// The fragments every detail query uses; the stack's are apart. A
/// GitHub Enterprise Server gets `context_server.graphql`, without the
/// fields it lacks (NEX-406).
macro_rules! detail_fragments {
    ($context:literal) => {
        concat!(
            include_str!("detail.graphql"),
            include_str!("threads.graphql"),
            include_str!("base_rules.graphql"),
            include_str!("ci.graphql"),
            include_str!($context),
            include_str!("waiting.graphql")
        )
    };
}

/// One PR by its node ID: the refresh of an open PR. With its stack, for
/// github.com and GHE.com (NEX-193).
pub const QUERY: &str = concat!(
    "query ($id: ID!, $pr: ID, $number: Int, $required: Boolean = true) {\n",
    "  node(id: $id) { __typename ...Detail ...StackLayers }\n",
    "}\n",
    detail_fragments!("context.graphql"),
    include_str!("stack_layers.graphql")
);

/// `QUERY` for a host without native stacks (GitHub Enterprise Server):
/// it refuses a whole query that names `stack` (NEX-193), or, before
/// 3.22, `runAttempt` (NEX-406).
pub const QUERY_NO_STACK: &str = concat!(
    "query ($id: ID!, $pr: ID, $number: Int, $required: Boolean = true) {\n",
    "  node(id: $id) { __typename ...Detail }\n",
    "}\n",
    detail_fragments!("context_server.graphql")
);

/// Bounded background detail reads, with the same fields as one detail,
/// but no `isRequired` (#634): it needs one PR, and a batch has up to
/// three. The cache keeps a stored answer of the same check.
pub const BATCH: &str = concat!(
    "query ($ids: [ID!]!, $pr: ID, $number: Int, $required: Boolean = false) {\n",
    "  nodes(ids: $ids) { __typename ...Detail ...StackLayers }\n",
    "}\n",
    detail_fragments!("context.graphql"),
    include_str!("stack_layers.graphql")
);
pub const BATCH_NO_STACK: &str = concat!(
    "query ($ids: [ID!]!, $pr: ID, $number: Int, $required: Boolean = false) {\n",
    "  nodes(ids: $ids) { __typename ...Detail }\n",
    "}\n",
    detail_fragments!("context_server.graphql")
);

#[derive(Deserialize)]
pub struct BatchData {
    pub nodes: Vec<Option<serde_json::Value>>,
}

/// One PR by owner, name and number: `:pr show owner/repo#123` when the
/// PR is not in the cache (NEX-42). Same fields, same cost.
pub const BY_NUMBER: &str = concat!(
    "query ($owner: String!, $name: String!, $number: Int!, $pr: ID, $required: Boolean = true) {\n",
    "  repository(owner: $owner, name: $name) {\n",
    "    pullRequest(number: $number) { __typename ...Detail ...StackLayers }\n",
    "  }\n",
    "}\n",
    detail_fragments!("context.graphql"),
    include_str!("stack_layers.graphql")
);

/// `BY_NUMBER` for a host without native stacks (NEX-193).
pub const BY_NUMBER_NO_STACK: &str = concat!(
    "query ($owner: String!, $name: String!, $number: Int!, $pr: ID, $required: Boolean = true) {\n",
    "  repository(owner: $owner, name: $name) {\n",
    "    pullRequest(number: $number) { __typename ...Detail }\n",
    "  }\n",
    "}\n",
    detail_fragments!("context_server.graphql")
);

/// The next page of a PR's review threads, by the PR's node ID (#411).
pub const THREADS_PAGE: &str = concat!(
    "query ($id: ID!, $after: String!) {\n",
    "  node(id: $id) { __typename ... on PullRequest {\n",
    "    reviewThreads(first: 100, after: $after) { ...Threads }\n",
    "  } }\n",
    "}\n",
    include_str!("threads.graphql")
);

/// At most this many pages of threads after the first: 1,000 threads.
/// A page costs about 1 point; a PR with more than 100 threads is rare
/// (#411).
pub const THREAD_PAGES: usize = 9;

/// Another page of threads only while the threads read hold fewer
/// comments than this. A page adds at most 5,000 (100 threads of 50), so
/// a detail holds at most 7,500: the PR view's frame budget is measured
/// there (`queue::every_thread`). Public PRs with 183 to 352 threads held
/// 265 to 791 comments (#411).
pub const MORE_THREADS_BELOW: usize = 2_500;

/// For a layer of a native stack above its base (NEX-131): the stack
/// base's rules, which GitHub applies to every layer, and each layer's
/// state. One query, only for such a PR: never on a host without stacks,
/// whose detail has no stack (NEX-193).
pub const STACK_BASE: &str = concat!(
    "query ($owner: String!, $name: String!, $base: String!, $stack: ID!) {\n",
    "  repository(owner: $owner, name: $name) { ref(qualifiedName: $base) { ...BaseRules } }\n",
    "  node(id: $stack) { __typename ... on PullRequestStack {\n",
    "    entries(first: 50) { nodes { position pullRequest {\n",
    "      number state isDraft reviewDecision mergeable\n",
    "      commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }\n",
    "    } } }\n",
    "  } }\n",
    "}\n",
    include_str!("base_rules.graphql")
);

#[derive(Debug, Deserialize)]
pub struct DetailData {
    /// Read twice: once by the search mapping, once for the detail parts.
    pub node: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct ByNumberData {
    repository: Option<RepoNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoNode {
    pull_request: Option<serde_json::Value>,
}

impl From<ByNumberData> for DetailData {
    fn from(d: ByNumberData) -> Self {
        Self {
            node: d.repository.and_then(|r| r.pull_request),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extra {
    #[serde(default, deserialize_with = "crate::oid::optional")]
    head_ref_oid: Option<String>,
    /// NEX-382. Missing: not asked (an answer shape from before).
    #[serde(default, deserialize_with = "crate::oid::optional")]
    base_ref_oid: Option<String>,
    merge_commit: Option<MergeCommit>,
    merge_state_status: Option<String>,
    mergeable: Option<String>,
    merge_queue_entry: Option<GqlQueueEntry>,
    /// #758. Missing: not asked (an answer shape from before); `null`: off.
    #[serde(default, deserialize_with = "search::present")]
    auto_merge_request: Option<Option<GqlAutoMerge>>,
    #[serde(default, deserialize_with = "search::present")]
    base_ref: Option<Option<GqlBaseRef>>,
    commits: Option<Nodes<CommitNode>>,
    latest_reviews: Option<Page<GqlReview>>,
    /// NEX-151. Missing: not asked (an answer shape from before).
    latest_opinionated_reviews: Option<Page<GqlReview>>,
    review_requests: Option<Page<GqlRequest>>,
    review_threads: Option<ThreadPage>,
    all_commits: Option<Page<GqlCommitNode>>,
    stack: Option<GqlStack>,
    /// NEX-161. Without `nodes`: not asked (an answer shape from before).
    comments: Option<ConversationPage>,
    /// NEX-372. Missing: not asked (an answer shape from before).
    review_words: Option<ReviewWordsPage>,
    /// NEX-263: the life line. Missing: not asked (a shape from before).
    merged_at: Option<String>,
    closed_at: Option<String>,
    review_history: Option<Page<GqlReview>>,
    /// NEX-384: the journey. Missing: not asked (a shape from before).
    journey: Option<GqlJourney>,
    approvals: Option<Page<GqlReview>>,
    merged_by: Option<Author>,
    /// #676: the viewer's unsent review. Missing: not asked (an answer
    /// shape from before).
    pending_review: Option<Nodes<GqlPendingReview>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPendingReview {
    id: String,
    created_at: String,
    updated_at: String,
    comments: Count,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

/// The viewer's unsent review (#676). `Ok(None)`: not asked;
/// `Ok(Some(None))`: none. A review with no ID or a time gic cannot read
/// fails the read, as the other times do.
fn pending_review(
    page: Option<Nodes<GqlPendingReview>>,
) -> std::result::Result<Option<Option<gic_core::cache::PendingReviewRecord>>, &'static str> {
    let Some(page) = page else {
        return Ok(None);
    };
    let Some(r) = page.nodes.into_iter().flatten().next() else {
        return Ok(Some(None));
    };
    if r.id.is_empty() {
        return Err("unsent review ID");
    }
    Ok(Some(Some(gic_core::cache::PendingReviewRecord {
        id: r.id,
        comments: r.comments.total_count,
        created_at_ms: parse_ms(&r.created_at).ok_or("unsent review time")?,
        updated_at_ms: parse_ms(&r.updated_at).ok_or("unsent review time")?,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlJourney {
    /// The events of the asked types; `totalCount` counts all events.
    filtered_count: u64,
    nodes: Vec<Option<GqlJourneyItem>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlJourneyItem {
    #[serde(rename = "__typename")]
    typename: String,
    created_at: String,
    /// Only on a removal from the merge queue.
    reason: Option<String>,
    /// Only on a dismissed review: its state before, and the review.
    previous_review_state: Option<String>,
    review: Option<GqlDismissedReview>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlDismissedReview {
    author: Option<Author>,
    submitted_at: Option<String>,
}

/// The journey's facts (NEX-384). `Ok(None)`: not asked. A time or an
/// event type gic cannot read fails the read, as the other times do.
fn journey_facts(
    draft: bool,
    journey: Option<GqlJourney>,
    approvals: Option<Page<GqlReview>>,
    merged_by: Option<Author>,
) -> std::result::Result<Option<gic_core::life::JourneyFacts>, &'static str> {
    use gic_core::life::{Actor, Item, ItemKind, JourneyFacts};
    let Some(journey) = journey else {
        return Ok(None);
    };
    let approvals = approvals.ok_or("approvals")?;
    let items = journey
        .nodes
        .into_iter()
        .flatten()
        .map(|i| {
            let kind = match i.typename.as_str() {
                "ReadyForReviewEvent" => ItemKind::Ready,
                "ConvertToDraftEvent" => ItemKind::Draft,
                "AddedToMergeQueueEvent" => ItemKind::Queued,
                "RemovedFromMergeQueueEvent" => ItemKind::Unqueued { reason: i.reason },
                "ReviewDismissedEvent" => ItemKind::Dismissed {
                    review: i.review.map(|r| {
                        review(GqlReview {
                            author: r.author,
                            author_association: None,
                            state: i.previous_review_state.clone().unwrap_or_default(),
                            submitted_at: r.submitted_at,
                            body: None,
                            commit: None,
                        })
                    }),
                    previous: i.previous_review_state,
                },
                _ => return Err("journey event"),
            };
            let at_ms = parse_ms(&i.created_at).ok_or("journey time")?;
            Ok(Item { kind, at_ms })
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Some(JourneyFacts {
        draft,
        items,
        items_total: journey.filtered_count,
        approvals: approvals.nodes.into_iter().flatten().map(review).collect(),
        approvals_total: approvals.total_count,
        merged_by: merged_by.map(|a| Actor {
            kind: search::author_kind(Some(&a.typename)),
            login: a.login,
        }),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationPage {
    total_count: u64,
    nodes: Option<Vec<Option<GqlConversationComment>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlConversationComment {
    database_id: Option<u64>,
    author: Option<Author>,
    author_association: Option<String>,
    body: String,
    created_at: String,
    is_minimized: bool,
    minimized_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewWordsPage {
    total_count: u64,
    nodes: Vec<Option<GqlReviewWord>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReviewWord {
    author: Option<Author>,
    state: String,
    body: String,
    submitted_at: Option<String>,
    is_minimized: bool,
}

/// The reviews with their text, oldest first (NEX-372). A pending review
/// is no word: it leaves the list and the count. A sent review with no
/// time fails the read, as other times do.
fn review_words(page: ReviewWordsPage) -> Result<ReviewWords, &'static str> {
    let mut pending = 0;
    let mut reviews = Vec::new();
    for r in page.nodes.into_iter().flatten() {
        if r.state == "PENDING" {
            pending += 1;
            continue;
        }
        let at = r.submitted_at.as_deref().ok_or("review time")?;
        reviews.push(ReviewWord {
            author_kind: search::author_kind(r.author.as_ref().map(|a| a.typename.as_str())),
            author_login: r.author.map(|a| a.login),
            state: r.state,
            body: r.body,
            submitted_at_ms: parse_ms(at).ok_or("review time")?,
            minimized: r.is_minimized,
        });
    }
    Ok(ReviewWords {
        reviews,
        total: page.total_count.saturating_sub(pending),
    })
}

/// The conversation's comments, oldest first, and the reviews' text when
/// asked. `None`: not asked.
fn conversation(
    page: ConversationPage,
    reviews: Option<ReviewWordsPage>,
) -> Result<Option<Conversation>, &'static str> {
    let Some(nodes) = page.nodes else {
        return Ok(None);
    };
    let comments = nodes
        .into_iter()
        .flatten()
        .map(|c| {
            Ok(ConversationComment {
                db_id: c.database_id.filter(|v| *v > 0).ok_or("comment ID")?,
                author_kind: search::author_kind(c.author.as_ref().map(|a| a.typename.as_str())),
                author_association: c.author_association.filter(|a| !a.is_empty()),
                author_login: c.author.map(|a| a.login),
                body: c.body,
                created_at_ms: parse_ms(&c.created_at).ok_or("comment time")?,
                minimized: c.is_minimized,
                minimized_reason: c.minimized_reason.filter(|_| c.is_minimized),
            })
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    Ok(Some(Conversation {
        comments,
        total: page.total_count,
        reviews: reviews.map(review_words).transpose()?,
    }))
}

/// A stack's layers (NEX-39).
#[derive(Debug, Deserialize)]
struct GqlStack {
    number: u64,
    size: u64,
    entries: Option<Page<GqlLayer>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlLayer {
    position: u64,
    pull_request: Option<GqlLayerPr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlLayerPr {
    number: u64,
    state: String,
    is_draft: bool,
}

#[derive(Debug, Deserialize)]
struct GqlCommitNode {
    commit: GqlCommitMessage,
}

#[derive(Debug, Deserialize)]
struct GqlCommitMessage {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    message: String,
}

#[derive(Debug, Deserialize)]
struct MergeCommit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlQueueEntry {
    position: u32,
    state: String,
    estimated_time_to_merge: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlBaseRef {
    ref_update_rule: Option<GqlUpdateRule>,
    rules: Option<Page<GqlRule>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlUpdateRule {
    required_approving_review_count: Option<u32>,
    #[serde(default)]
    required_status_check_contexts: Vec<Option<String>>,
    #[serde(default)]
    requires_conversation_resolution: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRule {
    parameters: Option<GqlRuleParams>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRuleParams {
    required_approving_review_count: Option<u32>,
    #[serde(default)]
    required_review_thread_resolution: bool,
    #[serde(default)]
    required_status_checks: Vec<GqlRequiredCheck>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlAutoMerge {
    enabled_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRequiredCheck {
    context: String,
    /// The app the ruleset takes this check from: its database ID, as
    /// `checkSuite.app.databaseId` (#631). `null`: any source.
    integration_id: Option<i64>,
}

/// What the answer said about merging (NEX-79); `None` when it did not
/// ask (an answer shape from before). The base branch's protection and
/// its rulesets together make its rules.
fn merge_facts(x: &mut Extra) -> Option<gic_core::merge::MergeFacts> {
    use gic_core::merge::{AutoMerge, MergeFacts, QueueEntry};
    let state = x.merge_state_status.take()?;
    let rules = x.base_ref.take().map(|base| {
        base_rules(base.unwrap_or(GqlBaseRef {
            ref_update_rule: None,
            rules: None,
        }))
    });
    Some(MergeFacts {
        state: Some(state),
        mergeable: x.mergeable.take(),
        queue: x.merge_queue_entry.take().map(|q| QueueEntry {
            position: q.position,
            state: q.state,
            eta_secs: q.estimated_time_to_merge,
        }),
        rules,
        below: None,
        auto_merge: match x.auto_merge_request.take() {
            None => AutoMerge::NotKnown,
            Some(None) => AutoMerge::Off,
            Some(Some(a)) => AutoMerge::On {
                enabled_at_ms: a.enabled_at.as_deref().and_then(parse_ms),
            },
        },
    })
}

/// A branch's protection and rulesets together. Each required check
/// keeps its source (#631): a ruleset names its app; branch protection
/// names it only to admins (`branchProtectionRule`) and in REST, so its
/// checks are `Source::Unknown`.
fn base_rules(base: GqlBaseRef) -> gic_core::merge::BaseRules {
    use gic_core::merge::{BaseRules, RequiredCheck, Source};
    let mut r = BaseRules {
        complete: true,
        ..BaseRules::default()
    };
    let mut approvals = 0;
    if let Some(u) = base.ref_update_rule {
        r.checks.extend(
            u.required_status_check_contexts
                .into_iter()
                .flatten()
                .map(|name| RequiredCheck {
                    name,
                    source: Source::Unknown,
                }),
        );
        approvals = approvals.max(u.required_approving_review_count.unwrap_or(0));
        r.threads_must_resolve |= u.requires_conversation_resolution;
    }
    if let Some(page) = base.rules {
        r.complete = page.total_count <= page.nodes.len() as u64;
        for p in page
            .nodes
            .into_iter()
            .flatten()
            .filter_map(|n| n.parameters)
        {
            approvals = approvals.max(p.required_approving_review_count.unwrap_or(0));
            r.threads_must_resolve |= p.required_review_thread_resolution;
            r.checks
                .extend(p.required_status_checks.into_iter().map(|c| RequiredCheck {
                    name: c.context,
                    // GitHub's REST API says -1 for "any source".
                    source: match c.integration_id.and_then(|id| u64::try_from(id).ok()) {
                        Some(id) if id > 0 => Source::App(id),
                        _ => Source::Any,
                    },
                }));
        }
    }
    let mut seen = std::collections::HashSet::new();
    r.checks.retain(|c| seen.insert(c.clone()));
    for c in &r.checks {
        if !r.required_checks.contains(&c.name) {
            r.required_checks.push(c.name.clone());
        }
    }
    r.required_approvals = (approvals > 0).then_some(approvals);
    r
}

/// The stack's node ID in a detail answer, for `stack_base`.
pub fn stack_id(data: &DetailData) -> Option<String> {
    data.node.as_ref()?["stack"]["id"]
        .as_str()
        .map(str::to_owned)
}

#[derive(Debug, Deserialize)]
pub struct StackBaseData {
    repository: Option<StackBaseRepo>,
    node: Option<StackNode>,
}

#[derive(Debug, Deserialize)]
struct StackBaseRepo {
    #[serde(rename = "ref")]
    base: Option<GqlBaseRef>,
}

#[derive(Debug, Deserialize)]
struct StackNode {
    entries: Option<Nodes<StackEntry>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StackEntry {
    position: u64,
    pull_request: Option<StackLayerPr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StackLayerPr {
    number: u64,
    state: String,
    is_draft: bool,
    review_decision: Option<String>,
    mergeable: Option<String>,
    commits: Option<Nodes<StackCommit>>,
}

#[derive(Debug, Deserialize)]
struct StackCommit {
    commit: StackRollup,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StackRollup {
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
}

/// Whether `d` is a layer above its stack's base: its own base is the
/// layer below, whose branch has no rules of its own (NEX-131).
pub fn above_stack_base(d: &PrDetailRecord) -> Option<&gic_core::stack::Place> {
    let x = d.pr.details.as_ref()?;
    let place = x.stack.as_ref()?.as_ref()?;
    (place.position > 1 && x.base_ref.as_deref() != Some(place.base_ref.as_str())).then_some(place)
}

/// Put the stack base's rules and the open layers below into `d`'s merge
/// facts. Without the stack's ID the rules are unknown: the direct base's
/// would say "none".
pub fn apply_stack_base(d: &mut PrDetailRecord, answer: Option<StackBaseData>) {
    let Some(place) = above_stack_base(d).cloned() else {
        return;
    };
    let Some(merge) = d.merge.as_mut() else {
        return;
    };
    let Some(answer) = answer else {
        merge.rules = None;
        return;
    };
    merge.rules = answer.repository.and_then(|r| r.base).map(base_rules);
    merge.below = answer.node.and_then(|n| n.entries).map(|e| {
        e.nodes
            .into_iter()
            .flatten()
            .filter(|l| l.position < place.position)
            .filter_map(|l| {
                let pr = l.pull_request?;
                (pr.state == "OPEN").then(|| gic_core::merge::LowerLayer {
                    position: l.position,
                    number: pr.number,
                    draft: pr.is_draft,
                    review: pr.review_decision,
                    ci: pr
                        .commits
                        .and_then(|c| c.nodes.into_iter().flatten().next())
                        .and_then(|c| c.commit.status_check_rollup)
                        .map(|r| r.state),
                    mergeable: pr.mergeable,
                })
            })
            .collect()
    });
}

/// Read the stack base for a layer above it (NEX-131); nothing for any
/// other PR. A failure fails the detail read: the stored detail stays.
pub async fn stack_base(
    client: &crate::Client,
    mut d: PrDetailRecord,
    stack_id: Option<String>,
) -> Result<PrDetailRecord> {
    let Some(place) = above_stack_base(&d).cloned() else {
        return Ok(d);
    };
    let answer = match stack_id {
        None => None,
        Some(id) => {
            let (owner, name) =
                d.pr.repo
                    .full_name
                    .split_once('/')
                    .ok_or_else(|| Error::Host {
                        host: client.host().to_string(),
                        message: "the PR's repository has no owner".into(),
                    })?;
            let vars = serde_json::json!({
                "owner": owner, "name": name,
                "base": format!("refs/heads/{}", place.base_ref), "stack": id,
            });
            Some(
                client
                    .graphql::<StackBaseData>(STACK_BASE, vars)
                    .await?
                    .data,
            )
        }
    };
    apply_stack_base(&mut d, answer);
    Ok(d)
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    total_count: u64,
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Debug, Deserialize)]
struct Commit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    #[serde(flatten)]
    ci: HeadCi,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReview {
    author: Option<Author>,
    /// Asked only with the opinions.
    author_association: Option<String>,
    state: String,
    submitted_at: Option<String>,
    /// Asked only with the opinions (NEX-151).
    body: Option<String>,
    /// The commit the review was on (#672): asked only in the latest
    /// reviews and opinions. Missing: not asked; `null`: GitHub names
    /// none.
    #[serde(default, deserialize_with = "search::present")]
    commit: Option<Option<MergeCommit>>,
}

fn review(r: GqlReview) -> ReviewRecord {
    ReviewRecord {
        author_kind: search::author_kind(r.author.as_ref().map(|a| a.typename.as_str())),
        author_association: r.author_association.filter(|a| !a.is_empty()),
        author_login: r.author.map(|a| a.login),
        state: r.state,
        submitted_at_ms: r.submitted_at.as_deref().and_then(parse_ms),
        body: r.body,
        commit: r.commit.map(|c| c.map(|c| c.oid)),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRequest {
    requested_reviewer: Option<Reviewer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviewer {
    login: Option<String>,
    combined_slug: Option<String>,
}

/// A page of threads. Without `pageInfo` (an answer shape from before
/// #411): no page after it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadPage {
    total_count: u64,
    page_info: Option<checks::PageInfo>,
    nodes: Vec<Option<GqlThread>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlThread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u64>,
    original_line: Option<u64>,
    diff_side: Option<String>,
    /// Missing (not asked): `None`, never `false`.
    viewer_can_resolve: Option<bool>,
    /// NEX-199. Missing (not asked): `None`, never `false`.
    viewer_can_unresolve: Option<bool>,
    comments: Page<GqlComment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlComment {
    /// #666: the comment's ID, a BigInt that GitHub sends as a string.
    /// `databaseId` gave the same number; GitHub deprecated it there.
    full_database_id: Option<String>,
    author: Option<Author>,
    body: String,
    created_at: String,
    /// NEX-318: when GitHub sent the comment with its review; `null`
    /// for a pending one. Missing (not asked): `None` too.
    published_at: Option<String>,
    diff_hunk: Option<String>,
    /// NEX-388: the first line of the comment's range in the current
    /// diff; `null` for one line.
    start_line: Option<u64>,
    author_association: Option<String>,
    state: Option<String>,
    /// NEX-161. Missing (not asked): `None`, never `false`.
    is_minimized: Option<bool>,
    minimized_reason: Option<String>,
    /// NEX-33. Missing (not asked) apart from `null` (GitHub names none).
    #[serde(default, deserialize_with = "search::present")]
    original_commit: Option<Option<GqlOid>>,
}

#[derive(Debug, Deserialize)]
struct GqlOid {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

/// What the first answer left to read: more pages of checks and of
/// threads (`more`).
pub struct Left {
    pub checks: checks::Read,
    /// The cursor after the threads read.
    threads: Option<String>,
}

/// Convert the answer for one PR. The checks and the threads hold their
/// first page; `Left` says what is left (`more`).
pub fn to_record(host: &Host, data: DetailData) -> Result<(PrDetailRecord, Left)> {
    let bad = |what: &str| Error::Host {
        host: host.to_string(),
        message: format!("PR detail answer is missing or has an invalid {what}"),
    };
    let node = data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.get("__typename").and_then(|t| t.as_str()) != Some("PullRequest") {
        return Err(bad("type"));
    }
    let base: search::Node = serde_json::from_value(node.clone()).map_err(|_| bad("PR"))?;
    let pr = search::to_record(host, base)?;
    let mut extra: Extra = serde_json::from_value(node).map_err(|e| {
        // The kind only: a serde message can quote host text (NEX-52).
        tracing::warn!("PR detail shape does not match: {:?}", e.classify());
        bad("detail")
    })?;

    // Checks must belong to the head commit, as in the list (ADR 0013).
    let merge = merge_facts(&mut extra);
    let last = extra
        .commits
        .and_then(|c| c.nodes.into_iter().flatten().next())
        .ok_or_else(|| bad("head commit"))?;
    if extra.head_ref_oid.as_deref() != Some(last.commit.oid.as_str()) {
        return Err(Error::Host {
            host: host.to_string(),
            message: "the PR's head commit changed during the query; try again".into(),
        });
    }
    let mut read = last.commit.ci.read().map_err(|what| bad(&what))?;

    let reviews = extra.latest_reviews.ok_or_else(|| bad("reviews"))?;
    let requests = extra
        .review_requests
        .ok_or_else(|| bad("review requests"))?;
    let threads = extra.review_threads.ok_or_else(|| bad("review threads"))?;
    let merge_oid = extra.merge_commit.map(|m| m.oid);
    let base_oid = extra.base_ref_oid;
    // Layers only for a stack the PR is in; a layer gic cannot read is
    // left out, so the layers below it count as unknown.
    let in_stack = pr.details.as_ref().and_then(|d| d.stack.clone()).flatten();
    let stack_layers = extra
        .stack
        .filter(|s| in_stack.is_some_and(|p| p.number == s.number))
        .and_then(|s| {
            let layers = s
                .entries?
                .nodes
                .into_iter()
                .flatten()
                .filter_map(|l| {
                    let pr = l.pull_request?;
                    let state = match pr.state.as_str() {
                        "OPEN" => PrState::Open,
                        "CLOSED" => PrState::Closed,
                        "MERGED" => PrState::Merged,
                        _ => return None,
                    };
                    Some(gic_core::stack::Layer {
                        position: l.position,
                        number: pr.number,
                        state,
                        draft: pr.is_draft,
                    })
                })
                .collect();
            Some(gic_core::stack::Layers {
                number: s.number,
                size: s.size,
                layers,
            })
        });
    let conversation = extra
        .comments
        .map(|c| conversation(c, extra.review_words))
        .transpose()
        .map_err(bad)?
        .flatten();
    // The life line (NEX-263): its first reviews and when it ended. A time
    // gic cannot read fails the read, as the other times do.
    let time = |t: Option<String>, what: &str| {
        t.map(|t| parse_ms(&t).ok_or_else(|| bad(what))).transpose()
    };
    let journey =
        journey_facts(pr.is_draft, extra.journey, extra.approvals, extra.merged_by).map_err(bad)?;
    let life = match extra.review_history {
        None => None,
        Some(history) => Some(gic_core::life::Life {
            merged_at_ms: time(extra.merged_at, "merge time")?,
            closed_at_ms: time(extra.closed_at, "close time")?,
            reviews_total: history.total_count,
            reviews: history.nodes.into_iter().flatten().map(review).collect(),
            journey,
        }),
    };
    let pending_review = pending_review(extra.pending_review).map_err(bad)?;
    let record = PrDetailRecord {
        pr,
        base_oid,
        stack_layers,
        conversation,
        life,
        pending_review,
        merge_oid,
        checks: std::mem::take(&mut read.checks),
        checks_total: read.total,
        waiting: read.waiting,
        merge,
        reviews: reviews.nodes.into_iter().flatten().map(review).collect(),
        opinions: extra.latest_opinionated_reviews.map(|page| Opinionated {
            reviews: page.nodes.into_iter().flatten().map(review).collect(),
            total: page.total_count,
        }),
        requested_reviewers: requests
            .nodes
            .into_iter()
            .flatten()
            .filter_map(|r| r.requested_reviewer)
            .filter_map(|r| r.login.or(r.combined_slug))
            .collect(),
        requested_total: requests.total_count,
        threads: Vec::new(),
        thread_commits: Default::default(),
        threads_total: threads.total_count,
        // Not asked (an answer shape from before): keep what is stored.
        commits: extra.all_commits.map(|page| gic_core::cache::PrCommits {
            messages: page
                .nodes
                .into_iter()
                .flatten()
                .map(|n| gic_core::cache::CommitMessage {
                    oid: n.commit.oid,
                    message: n.commit.message,
                })
                .collect(),
            total: page.total_count,
        }),
    };
    let mut record = record;
    let after = add_threads(&mut record, threads).map_err(|what| bad(&what))?;
    Ok((
        record,
        Left {
            checks: read,
            threads: after,
        },
    ))
}

/// Add one page of threads; a thread a page already gave is not added
/// twice. The page's count is the total. Gives the cursor of the next
/// page.
fn add_threads(d: &mut PrDetailRecord, page: ThreadPage) -> Result<Option<String>, String> {
    d.threads_total = page.total_count;
    let mut seen: std::collections::HashSet<String> =
        d.threads.iter().map(|t| t.node_id.clone()).collect();
    for t in page.nodes.into_iter().flatten() {
        let (th, commit) = thread(t)?;
        if !seen.insert(th.node_id.clone()) {
            continue;
        }
        if let Some(commit) = commit {
            d.thread_commits.insert(th.node_id.clone(), commit);
        }
        d.threads.push(th);
    }
    Ok(page
        .page_info
        .filter(|p| p.has_next_page)
        .and_then(|p| p.end_cursor))
}

/// Read the pages the first answer left: checks (NEX-89), at most
/// `checks::DETAIL_PAGES`, and threads (#411), at most `THREAD_PAGES`.
/// Pages are not one snapshot: the count of the last page is the total.
/// A page that fails fails the read, so it never stores fewer threads
/// than a whole read before it did.
pub async fn more(
    client: &crate::Client,
    mut d: PrDetailRecord,
    left: Left,
) -> Result<PrDetailRecord> {
    let mut read = left.checks;
    read.checks = std::mem::take(&mut d.checks);
    read.more(client, &d.pr.node_id, checks::DETAIL_PAGES)
        .await?;
    d.checks = read.checks;
    d.checks_total = read.total;
    more_threads(client, &mut d, left.threads).await?;
    Ok(d)
}

async fn more_threads(
    client: &crate::Client,
    d: &mut PrDetailRecord,
    mut after: Option<String>,
) -> Result<()> {
    #[derive(Deserialize)]
    struct Data {
        node: Option<PageNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageNode {
        review_threads: Option<ThreadPage>,
    }
    let comments = |d: &PrDetailRecord| d.threads.iter().map(|t| t.comments.len()).sum::<usize>();
    let mut used = 0;
    while used < THREAD_PAGES
        && comments(d) < MORE_THREADS_BELOW
        && let Some(cursor) = after.take()
    {
        used += 1;
        let answer = client
            .graphql::<Data>(
                THREADS_PAGE,
                serde_json::json!({ "id": d.pr.node_id, "after": cursor }),
            )
            .await?;
        let bad = |what: &str| Error::Host {
            host: client.host().to_string(),
            message: format!("review threads page is missing or has an invalid {what}"),
        };
        let page = answer
            .data
            .node
            .and_then(|n| n.review_threads)
            .ok_or_else(|| bad("page"))?;
        after = add_threads(d, page).map_err(|what| bad(&what))?;
    }
    Ok(())
}

/// A review comment's ID from GitHub's `fullDatabaseId` (#666): whole
/// digits, above 0. The number is the one the deprecated `databaseId`
/// gave, so a stored comment keeps its key. Missing, `null` or any other
/// text is no ID: the read fails, as it does for any comment without one.
fn review_comment_id(full: Option<&str>) -> Option<u64> {
    let full = full?;
    // `u64::from_str` also takes a leading `+`.
    if !full.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    full.parse().ok().filter(|id| *id > 0)
}

/// One thread, and the commit its first comment was written on: `None`
/// when not asked, `Some(None)` when GitHub names none (NEX-33).
fn thread(t: GqlThread) -> Result<(ThreadRecord, Option<Option<String>>), String> {
    if t.id.is_empty() {
        return Err("thread ID".into());
    }
    let first = t.comments.nodes.iter().flatten().next();
    let commit = first
        .and_then(|c| c.original_commit.as_ref())
        .map(|c| c.as_ref().map(|c| c.oid.clone()));
    // The first comment's range is the thread's (NEX-388): GitHub's
    // thread `startLine` is slow and keeps an old start.
    let start_line = t
        .comments
        .nodes
        .iter()
        .flatten()
        .next()
        .and_then(|c| c.start_line);
    let comments = t
        .comments
        .nodes
        .into_iter()
        .flatten()
        .map(|c| {
            Ok(CommentRecord {
                db_id: review_comment_id(c.full_database_id.as_deref()).ok_or("comment ID")?,
                author_kind: search::author_kind(c.author.as_ref().map(|a| a.typename.as_str())),
                author_login: c.author.map(|a| a.login),
                body: c.body,
                created_at_ms: parse_ms(&c.created_at).ok_or("comment time")?,
                published_at_ms: c
                    .published_at
                    .map(|at| parse_ms(&at).ok_or("comment sent time"))
                    .transpose()?,
                diff_hunk: c.diff_hunk.unwrap_or_default(),
                author_association: c.author_association,
                state: c.state,
                minimized_reason: c.minimized_reason.filter(|_| c.is_minimized == Some(true)),
                minimized: c.is_minimized,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let record = ThreadRecord {
        node_id: t.id,
        path: t.path,
        line: t.line,
        original_line: t.original_line,
        start_line,
        diff_side: t.diff_side,
        is_resolved: t.is_resolved,
        is_outdated: t.is_outdated,
        comments,
        comments_total: t.comments.total_count,
        viewer_can_resolve: t.viewer_can_resolve,
        viewer_can_unresolve: t.viewer_can_unresolve,
    };
    Ok((record, commit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::cache::CheckKind;

    /// Real answers from public PRs (no private text), saved 2026-09-25.
    fn fixture(name: &str) -> serde_json::Value {
        let text = match name {
            "cli_14318" => include_str!("../tests/fixtures/pr_detail_cli_14318.json"),
            "cli_13788" => include_str!("../tests/fixtures/pr_detail_cli_13788.json"),
            "k8s_142412" => include_str!("../tests/fixtures/pr_detail_k8s_142412.json"),
            "cli_14952" => {
                include_str!("../tests/fixtures/pr_detail_cli_14952_moved_threads.json")
            }
            "cli_14796" => {
                include_str!("../tests/fixtures/pr_detail_cli_14796_published_later.json")
            }
            _ => unreachable!(),
        };
        serde_json::from_str::<serde_json::Value>(text).unwrap()["data"].clone()
    }

    fn map(data: serde_json::Value) -> Result<PrDetailRecord> {
        to_record(&Host::github_com(), serde_json::from_value(data).unwrap()).map(|(d, _)| d)
    }

    /// NEX-388: a thread starts where its first comment starts in the
    /// current diff (cli/cli#14952, merged; read 2026-11-16). GitHub's
    /// thread `startLine` said 219 for the range at 342..344: the start
    /// before the range moved. A one-line comment has no start line.
    #[test]
    fn a_thread_starts_where_its_first_comment_starts_now() {
        let pr = fixture("cli_14952")["repository"]["pullRequest"].clone();
        let d = map(serde_json::json!({ "node": pr })).unwrap();
        let lines: Vec<_> = d.threads.iter().map(|t| (t.start_line, t.line)).collect();
        assert_eq!(
            lines,
            [
                (Some(241), Some(243)),
                (None, None),
                (None, None),
                (None, Some(205)),
                (None, None),
                (Some(342), Some(344)),
                (None, None),
            ]
        );
    }

    /// NEX-318: a review comment keeps when GitHub sent it apart from
    /// when it was drafted (cli/cli#14796, merged; read 2026-11-16). The
    /// thread's first comment was drafted at 09:44:41 and sent with its
    /// review at 09:50:45; the reply was sent at once.
    #[test]
    fn a_comment_keeps_when_github_sent_it() {
        let pr = fixture("cli_14796")["repository"]["pullRequest"].clone();
        let d = map(serde_json::json!({ "node": pr })).unwrap();
        let times: Vec<_> = d.threads[0]
            .comments
            .iter()
            .map(|c| (c.db_id, c.created_at_ms, c.published_at_ms))
            .collect();
        assert_eq!(
            times,
            [
                (
                    4_358_213_254,
                    parse_ms("2026-10-23T09:44:41Z").unwrap(),
                    parse_ms("2026-10-23T09:50:45Z")
                ),
                (
                    4_358_333_969,
                    parse_ms("2026-10-23T09:59:24Z").unwrap(),
                    parse_ms("2026-10-23T09:59:24Z")
                ),
            ]
        );
    }

    /// NEX-388 review: every review-thread comment in every fixture has
    /// `startLine`, the field the thread's start now comes from. A fixture
    /// without it reads every thread as one line, and no other test notices.
    /// NEX-318: and `publishedAt`: without it a comment reads as sent when
    /// it was drafted.
    /// #666: and its ID as `fullDatabaseId`, a string. A fixture recorded
    /// with the deprecated `databaseId` is no answer to the query gic
    /// sends, and it cannot be replayed.
    #[test]
    fn every_fixture_thread_comment_has_its_id_start_line_and_sent_time() {
        fn walk(v: &serde_json::Value, file: &str, missing: &mut Vec<String>) {
            match v {
                serde_json::Value::Object(o) => {
                    let is_thread = o.contains_key("isOutdated") && o.contains_key("comments");
                    if is_thread && let Some(nodes) = o["comments"]["nodes"].as_array() {
                        for c in nodes {
                            // NEX-318: and when GitHub sent it.
                            for key in ["startLine", "publishedAt"] {
                                if c.get(key).is_none() {
                                    missing.push(format!("{file}: {} {key}", o["id"]));
                                }
                            }
                            if !c["fullDatabaseId"].is_string() || c.get("databaseId").is_some() {
                                missing.push(format!("{file}: {} fullDatabaseId", o["id"]));
                            }
                        }
                    }
                    o.values().for_each(|x| walk(x, file, missing));
                }
                serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, file, missing)),
                _ => {}
            }
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut missing = Vec::new();
        let mut threads_seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            if !text.contains("\"isOutdated\"") {
                continue;
            }
            threads_seen += 1;
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            walk(&v, &name, &mut missing);
        }
        assert!(
            threads_seen > 10,
            "the walk found {threads_seen} fixtures with threads"
        );
        assert!(missing.is_empty(), "comments without a field: {missing:?}");
    }

    /// NEX-318: each thread comment asks when GitHub sent it. Without it
    /// the answer has no `publishedAt`, and every comment reads as sent
    /// when it was drafted: no test of a mapping would notice.
    #[test]
    fn thread_comments_ask_when_github_sent_them() {
        let page = include_str!("threads.graphql");
        let comments = &page[page.find("comments(first:").unwrap()..];
        let asked: Vec<&str> = comments
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .flat_map(str::split_whitespace)
            .collect();
        assert!(asked.contains(&"createdAt"), "{asked:?}");
        assert!(asked.contains(&"publishedAt"), "{asked:?}");
    }

    /// #666: each thread comment asks its ID as `fullDatabaseId`, never
    /// as `databaseId`, which GitHub deprecated on review comments with a
    /// removal date of 2024-07-01. A host that drops the field refuses
    /// the whole query, and with it every PR that has a thread.
    #[test]
    fn thread_comments_ask_their_full_id_never_the_deprecated_one() {
        let page = include_str!("threads.graphql");
        let asked: Vec<&str> = page
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .flat_map(str::split_whitespace)
            .collect();
        assert!(asked.contains(&"fullDatabaseId"), "{asked:?}");
        assert!(!asked.contains(&"databaseId"), "{asked:?}");
    }

    /// NEX-388: the thread page never asks for the thread's own
    /// `startLine`. On 100 outdated threads of kubernetes#137050 it took
    /// 6 to 9 s, and the detail read timed out (HTTP 502).
    #[test]
    fn the_thread_page_never_asks_for_the_threads_start_line() {
        let page = include_str!("threads.graphql");
        let thread = &page[..page.find("comments(first:").unwrap()];
        let asked: Vec<&str> = thread
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .flat_map(str::split_whitespace)
            .collect();
        assert!(asked.contains(&"originalLine"), "{asked:?}");
        assert!(!asked.contains(&"startLine"), "{asked:?}");
    }

    #[test]
    fn a_merged_pr_with_resolved_threads() {
        let d = map(fixture("cli_14318")).unwrap();
        assert_eq!(
            (d.pr.number, d.pr.repo.full_name.as_str()),
            (14318, "cli/cli")
        );
        // NEX-51: the commit its merge put on trunk (cli/cli uses merge
        // commits). An open PR has none.
        assert_eq!(
            d.merge_oid.as_deref(),
            Some("a82d1e998dc0369a16975a074e2eecdd272cc026")
        );
        assert_eq!((d.checks.len(), d.checks_total), (23, 23));
        assert!(
            d.checks
                .iter()
                .all(|c| c.kind == CheckKind::Run && c.key.starts_with("run:"))
        );
        assert!(
            d.checks
                .iter()
                .all(|c| c.status.as_deref() == Some("COMPLETED"))
        );
        assert!(
            d.checks
                .iter()
                .any(|c| c.conclusion.as_deref() == Some("SKIPPED"))
        );
        assert!(d.checks.iter().any(|c| c.workflow.is_some()));
        assert_eq!((d.threads.len(), d.threads_total), (9, 9));
        assert!(d.threads.iter().all(|t| t.is_resolved));
        // Outdated threads have no current line, only the original one.
        let outdated: Vec<_> = d.threads.iter().filter(|t| t.is_outdated).collect();
        assert_eq!(outdated.len(), 7);
        assert!(
            outdated
                .iter()
                .all(|t| t.line.is_none() && t.original_line.is_some())
        );
        for t in &d.threads {
            assert_eq!(t.comments.len() as u64, t.comments_total);
            assert!(t.comments.iter().all(|c| !c.diff_hunk.is_empty()));
            // NEX-81: a non-member may not resolve; each comment says its
            // author's tie to the repo and that it was sent.
            assert_eq!(t.viewer_can_resolve, Some(false));
            assert!(
                t.comments
                    .iter()
                    .all(|c| c.state.as_deref() == Some("SUBMITTED"))
            );
            assert!(
                t.comments
                    .iter()
                    .all(|c| c.author_association.as_deref() == Some("CONTRIBUTOR"))
            );
        }
        assert_eq!(d.requested_total, 2);
        assert_eq!(d.reviews[0].state, "COMMENTED");
    }

    #[test]
    fn failing_checks_and_an_open_thread() {
        let d = map(fixture("cli_13788")).unwrap();
        let failed: Vec<_> = d
            .checks
            .iter()
            .filter(|c| c.conclusion.as_deref() == Some("FAILURE"))
            .collect();
        assert_eq!(failed.len(), 3);
        assert!(failed.iter().all(|c| c.completed_at_ms >= c.started_at_ms));
        let open: Vec<_> = d.threads.iter().filter(|t| !t.is_resolved).collect();
        assert_eq!(open.len(), 1);
        assert_eq!(
            (open[0].line, open[0].diff_side.as_deref()),
            (Some(84), Some("RIGHT"))
        );
    }

    /// NEX-39: a closed layer of a native stack (cli/cli#13953, read
    /// 2026-10-01): layer 2 of 3 onto `trunk`; layer 1 merged, layer 3
    /// closed.
    #[test]
    fn a_stacked_pr_with_its_layers() {
        use gic_core::stack::{Layer, Place};
        let text = include_str!("../tests/fixtures/pr_detail_cli_13953_stack.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        let place = Place {
            number: 13956,
            size: 3,
            position: 2,
            base_ref: "trunk".into(),
        };
        let x = d.pr.details.as_ref().unwrap();
        assert_eq!(x.stack, Some(Some(place.clone())));
        // NEX-170: a branch of the repo itself (read 2026-10-10).
        assert_eq!(
            x.head_ref.as_deref(),
            Some("tidy-dev-worktree-client-helper")
        );
        let layers = d.stack_layers.as_ref().unwrap();
        assert_eq!((layers.number, layers.size), (13956, 3));
        assert_eq!(
            layers.layers[0],
            Layer {
                position: 1,
                number: 13946,
                state: PrState::Merged,
                draft: false
            }
        );
        assert_eq!(
            layers.below(&place, 13953).unwrap().words(),
            "1 merged below"
        );
    }

    /// #411: GitHub's second page of kubernetes/kubernetes#140665's 115
    /// threads (read 2026-11-07). Each thread is added once, with its
    /// commit; the page's count is the total; the last page leaves no
    /// cursor.
    #[test]
    fn a_page_of_threads_adds_each_thread_once() {
        let text = include_str!("../tests/fixtures/threads_page_k8s_140665.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let page = || -> ThreadPage {
            serde_json::from_value(v["data"]["node"]["reviewThreads"].clone()).unwrap()
        };
        let mut d = map(fixture("cli_13788")).unwrap();
        let first = d.threads.len();
        assert_eq!(add_threads(&mut d, page()), Ok(None));
        assert_eq!((d.threads.len(), d.threads_total), (first + 15, 115));
        assert!(
            d.threads[first..].iter().all(
                |t| t.node_id.starts_with("PRRT_") && d.thread_commits.contains_key(&t.node_id)
            )
        );
        // The same page again adds nothing.
        assert_eq!(add_threads(&mut d, page()), Ok(None));
        assert_eq!(d.threads.len(), first + 15);
    }

    /// The first page says where the next starts (#411). An answer
    /// without `pageInfo` (a shape from before) has no next page.
    #[test]
    fn the_first_page_of_threads_says_what_is_left() {
        let left = |data: &serde_json::Value| {
            to_record(
                &Host::github_com(),
                serde_json::from_value(data.clone()).unwrap(),
            )
            .unwrap()
            .1
            .threads
        };
        let mut data = fixture("cli_13788");
        assert_eq!(left(&data), None);
        data["node"]["reviewThreads"]["pageInfo"] =
            serde_json::json!({ "hasNextPage": true, "endCursor": "Y3Vyc29y" });
        assert_eq!(left(&data).as_deref(), Some("Y3Vyc29y"));
        data["node"]["reviewThreads"]["pageInfo"]["hasNextPage"] = false.into();
        assert_eq!(left(&data), None);
    }

    /// NEX-95: GitHub's answer for a head whose CI history it deleted
    /// (cli/cli#11149, head from 2025-06-19, read 2026-10-01): no error,
    /// a `null` rollup, no check suites. gic reads it as "no checks" with
    /// the head's date, which the view turns into "may have expired".
    #[test]
    fn a_head_whose_ci_history_expired() {
        let text = include_str!("../tests/fixtures/pr_detail_cli_11149_expired.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        let x = d.pr.details.as_ref().unwrap();
        assert_eq!((x.ci_known, x.ci_state), (true, None));
        assert_eq!(
            (d.checks.len(), d.checks_total, d.waiting),
            (0, 0, Some(Some(0)))
        );
        let head_at = parse_ms("2025-06-19T04:36:52Z").unwrap();
        assert_eq!(x.head_at_ms, Some(head_at));
        let read_at = parse_ms("2026-10-01T11:00:00Z").unwrap();
        assert!(gic_core::ci::Retention::default().may_have_expired(x.head_at_ms, read_at));
    }

    #[test]
    fn commit_statuses_keep_their_state() {
        let d = map(fixture("k8s_142412")).unwrap();
        assert!(d.checks.iter().all(|c| c.kind == CheckKind::Status));
        assert!(
            d.checks
                .iter()
                .all(|c| c.key.starts_with("status:") && c.status.is_none())
        );
        let states: std::collections::BTreeSet<_> = d
            .checks
            .iter()
            .filter_map(|c| c.conclusion.as_deref())
            .collect();
        assert_eq!(
            states,
            ["FAILURE", "PENDING", "SUCCESS"].into_iter().collect()
        );
    }

    /// GitHub sends `node: null` with a `NOT_FOUND` error, which the client
    /// maps (see `tests/client.rs`). This covers `node: null` alone.
    #[test]
    fn a_missing_pr_is_not_found() {
        let err = map(serde_json::json!({ "node": null })).unwrap_err();
        assert_eq!(err.code(), gic_core::ErrorCode::NotFound);
    }

    #[test]
    fn checks_of_another_commit_fail_the_fetch() {
        let mut data = fixture("cli_13788");
        data["node"]["headRefOid"] = "0000000000000000000000000000000000000000".into();
        assert!(
            map(data)
                .unwrap_err()
                .to_string()
                .contains("head commit changed")
        );
    }

    /// A merge commit that is not an object ID fails the fetch; an open
    /// PR's `null` is no merge commit.
    #[test]
    fn a_bad_merge_commit_fails_the_fetch() {
        let mut data = fixture("cli_14318");
        data["node"]["mergeCommit"]["oid"] = "main".into();
        assert!(
            map(data)
                .unwrap_err()
                .to_string()
                .contains("invalid detail")
        );
        let mut data = fixture("cli_13788");
        data["node"]["mergeCommit"] = serde_json::Value::Null;
        assert_eq!(map(data).unwrap().merge_oid, None);
    }

    /// Checks missing from the answer are not "no checks" (NEX-89); a
    /// `null` rollup is.
    #[test]
    fn missing_checks_fail_the_fetch_and_null_checks_are_none() {
        let mut data = fixture("cli_13788");
        let commit = &mut data["node"]["commits"]["nodes"][0]["commit"];
        commit.as_object_mut().unwrap().remove("ci");
        assert!(map(data).unwrap_err().to_string().contains("checks"));
        let mut data = fixture("cli_13788");
        data["node"]["commits"]["nodes"][0]["commit"]["ci"] = serde_json::Value::Null;
        let d = map(data).unwrap();
        assert_eq!((d.checks.len(), d.checks_total), (0, 0));
    }

    /// #666: the ID is GitHub's `fullDatabaseId`, digits in a string.
    /// Anything else is no ID, and the deprecated `databaseId` never
    /// stands in for it: a comment stored under a guessed key could
    /// replace another comment.
    #[test]
    fn a_comment_without_an_id_fails_the_fetch() {
        use serde_json::json;
        let with = |id: serde_json::Value| {
            let mut data = fixture("cli_13788");
            let c = &mut data["node"]["reviewThreads"]["nodes"][0]["comments"]["nodes"][0];
            assert_eq!(c["fullDatabaseId"], "3619422472");
            c["fullDatabaseId"] = id;
            c["databaseId"] = 3_619_422_472_u64.into();
            map(data)
        };
        for bad in [json!(null), json!(""), json!("0"), json!("-1"), json!("+7")] {
            let e = with(bad.clone()).unwrap_err().to_string();
            assert!(e.contains("comment ID"), "{bad}: {e}");
        }
        let mut data = fixture("cli_13788");
        let c = &mut data["node"]["reviewThreads"]["nodes"][0]["comments"]["nodes"][0];
        c.as_object_mut().unwrap().remove("fullDatabaseId");
        c["databaseId"] = 3_619_422_472_u64.into();
        assert!(map(data).unwrap_err().to_string().contains("comment ID"));
        let d = with(json!("3619422472")).unwrap();
        assert_eq!(d.threads[0].comments[0].db_id, 3_619_422_472);
    }

    #[test]
    fn an_unknown_kind_of_check_is_counted_not_shown() {
        let mut data = fixture("k8s_142412");
        let contexts = &mut data["node"]["commits"]["nodes"][0]["commit"]["ci"]["contexts"];
        let before = contexts["nodes"].as_array().unwrap().len();
        contexts["nodes"][0] = serde_json::json!({ "__typename": "SomethingNew" });
        let d = map(data).unwrap();
        assert_eq!(d.checks.len(), before - 1);
        assert_eq!(d.checks_total as usize, before, "the total still counts it");
    }
}

/// NEX-79: why a PR waits, from real answers (public PRs, 2026-09-28).
#[cfg(test)]
mod merge_tests {
    use super::*;
    use gic_core::merge::{Blocker, Context, QueueEntry, Verdict, waits};

    fn record(name: &str) -> PrDetailRecord {
        let text = match name {
            "blocked" => include_str!("../tests/fixtures/pr_detail_cli_14474.json"),
            "dirty" => include_str!("../tests/fixtures/merge_dirty_cli_13798.json"),
            "draft" => include_str!("../tests/fixtures/merge_draft_cli_13894.json"),
            "behind" => include_str!("../tests/fixtures/merge_behind_servo_48468.json"),
            "clean" => include_str!("../tests/fixtures/merge_clean_servo_48224.json"),
            "queued" => include_str!("../tests/fixtures/merge_queued_servo_48441.json"),
            "stacked" => include_str!("../tests/fixtures/pr_detail_cli_14453_stack.json"),
            "auto" => include_str!("../tests/fixtures/pr_detail_wip_744_auto_merge.json"),
            _ => unreachable!(),
        };
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        to_record(&Host::github_com(), data.into()).unwrap().0
    }

    /// #758: auto-merge on with its time (motlin/wip#744, held behind its
    /// base since 2026-11-20, real answer 2026-11-27); `null` is off; an
    /// answer that did not ask is not known, never off.
    #[test]
    fn the_detail_reads_whether_auto_merge_is_on() {
        use gic_core::merge::AutoMerge;
        let auto = |r: &PrDetailRecord| r.merge.as_ref().unwrap().auto_merge;
        let on = record("auto");
        assert_eq!(
            auto(&on),
            AutoMerge::On {
                enabled_at_ms: crate::time::parse_ms("2026-11-20T12:26:15Z")
            }
        );
        assert_eq!(on.merge.as_ref().unwrap().state.as_deref(), Some("BEHIND"));
        assert_eq!(auto(&record("behind")), AutoMerge::NotKnown, "not asked");
        let text = include_str!("../tests/fixtures/pr_detail_wip_744_auto_merge.json");
        let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
        v["data"]["repository"]["pullRequest"]["autoMergeRequest"] = serde_json::Value::Null;
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let off = to_record(&Host::github_com(), data.into()).unwrap().0;
        assert_eq!(auto(&off), AutoMerge::Off);
    }

    /// NEX-131: cli/cli#14453 is layer 4 of 7; its own base is layer 3's
    /// branch, which has no rules, so the detail alone says "no required
    /// checks". The stack base (`trunk`) requires 3 checks and 1 approval,
    /// and below it layer 1 has conflicts and layers 2 and 3 need review
    /// (both answers real, 2026-10-01).
    #[test]
    fn a_stacked_layer_waits_for_its_stack_base_and_the_layers_below() {
        use gic_core::merge::LayerWhy;
        let mut d = record("stacked");
        let own = d.merge.as_ref().unwrap().rules.clone().unwrap();
        assert!(own.required_checks.is_empty(), "the direct base has none");
        assert_eq!(above_stack_base(&d).map(|p| p.position), Some(4));
        let text = include_str!("../tests/fixtures/stack_base_cli_14457.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let answer: StackBaseData = serde_json::from_value(v["data"].clone()).unwrap();
        apply_stack_base(&mut d, Some(answer));
        let rules = d.merge.as_ref().unwrap().rules.clone().unwrap();
        assert_eq!(rules.required_checks.len(), 3);
        assert_eq!(rules.required_approvals, Some(1));
        let (v, b) = verdict(&d);
        assert_eq!(v, Verdict::Blocked);
        let layer = |position, number, why| Blocker::LayerBelow {
            position,
            number,
            why,
        };
        assert_eq!(
            b[..3],
            [
                layer(1, 14450, LayerWhy::Conflicts),
                layer(2, 14451, LayerWhy::ReviewRequired),
                layer(3, 14452, LayerWhy::ReviewRequired),
            ]
        );
        assert_eq!(b[3..], [Blocker::ReviewRequired(Some(1))]);
        assert_eq!(
            gic_core::merge::words(&v, &b[..1]),
            "blocked: layer 1 below (#14450): conflicts"
        );
    }

    /// NEX-160: the detail writes `mergeable` to the row too, so the list
    /// and the detail keep one value. A fixture from before the size was
    /// asked leaves the size unknown, never 0.
    #[test]
    fn the_detail_reads_mergeable_for_the_row() {
        use gic_proto::Mergeable;
        let d = record("dirty").pr.details.unwrap();
        assert_eq!(d.mergeable, Some(Some(Mergeable::Conflicting)));
        assert_eq!(d.size, None, "not asked");
        let d = record("clean").pr.details.unwrap();
        assert_eq!(d.mergeable, Some(Some(Mergeable::Mergeable)));
    }

    /// Without the stack's ID the stack base's rules are unknown, never
    /// the direct base's "none"; a PR on its stack's base is left alone.
    #[test]
    fn a_stack_base_not_read_is_unknown() {
        let mut d = record("stacked");
        apply_stack_base(&mut d, None);
        assert_eq!(d.merge.as_ref().unwrap().rules, None);
        let mut bottom = record("stacked");
        let x = bottom.pr.details.as_mut().unwrap();
        x.base_ref = Some("trunk".into());
        assert_eq!(above_stack_base(&bottom), None);
        let before = bottom.merge.clone();
        apply_stack_base(&mut bottom, None);
        assert_eq!(bottom.merge, before);
    }

    /// NEX-32: each commit's message comes with the detail. An answer
    /// that did not ask keeps what is stored (`None`); a commit that is
    /// not an object ID is refused.
    #[test]
    fn commit_messages_come_with_the_detail() {
        let d = record("draft");
        let c = d.commits.as_ref().expect("asked");
        assert_eq!((c.messages.len(), c.total), (4, 4));
        assert!(
            c.messages
                .iter()
                .all(|m| gic_proto::is_oid(&m.oid) && !m.message.is_empty())
        );
        let text = include_str!("../tests/fixtures/merge_draft_cli_13894.json");
        let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
        let pr = &mut v["data"]["repository"]["pullRequest"];
        let all = pr.as_object_mut().unwrap().remove("allCommits").unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let old = to_record(&Host::github_com(), data.into()).unwrap().0;
        assert_eq!(old.commits, None, "not asked");
        let mut bad = all;
        bad["nodes"][0]["commit"]["oid"] = "HEAD".into();
        v["data"]["repository"]["pullRequest"]["allCommits"] = bad;
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        assert!(to_record(&Host::github_com(), data.into()).is_err());
    }

    /// What gic says for the record, with everything the detail read.
    fn verdict(d: &PrDetailRecord) -> (Verdict, Vec<Blocker>) {
        let details = d.pr.details.as_ref().unwrap();
        let cx = Context {
            is_draft: d.pr.is_draft,
            checks: (d.checks.len() as u64 == d.checks_total).then_some((&d.checks[..], true)),
            waiting: d.waiting.flatten(),
            review: details.review_known.then_some(details.review_decision),
            unresolved: Some((
                d.threads.iter().filter(|t| !t.is_resolved).count() as u64,
                d.threads.len() as u64 == d.threads_total,
            )),
        };
        waits(d.merge.as_ref(), &cx)
    }

    fn codes(b: &[Blocker]) -> Vec<&'static str> {
        b.iter().map(Blocker::code).collect()
    }

    /// cli/cli#14474: GitHub says BLOCKED. Its 3 required `build` checks
    /// never ran, because the workflow waits for a maintainer's approval;
    /// and it needs 1 approval (branch protection).
    #[test]
    fn a_blocked_pr_names_its_blockers() {
        let d = record("blocked");
        let m = d.merge.as_ref().unwrap();
        assert_eq!(m.state.as_deref(), Some("BLOCKED"));
        let rules = m.rules.as_ref().unwrap();
        assert_eq!(
            rules.required_checks,
            [
                "build (macos-latest)",
                "build (ubuntu-latest)",
                "build (windows-latest)"
            ]
        );
        assert_eq!(rules.required_approvals, Some(1));
        let (v, b) = verdict(&d);
        assert_eq!(v, Verdict::Blocked);
        assert_eq!(
            codes(&b),
            [
                "required_checks_missing",
                "workflows_waiting_approval",
                "review_required"
            ]
        );
        assert_eq!(b[2], Blocker::ReviewRequired(Some(1)));
    }

    #[test]
    fn conflicts_draft_and_behind_come_first() {
        assert_eq!(codes(&verdict(&record("dirty")).1)[0], "conflicts");
        assert_eq!(codes(&verdict(&record("draft")).1)[0], "draft");
        // servo#48468: BEHIND, its required "Result" check has not
        // reported yet (the workflow still runs), and changes requested.
        let (v, b) = verdict(&record("behind"));
        assert_eq!(v, Verdict::Blocked);
        assert_eq!(
            codes(&b),
            [
                "behind_base",
                "required_checks_missing",
                "changes_requested"
            ]
        );
        assert_eq!(b[1], Blocker::RequiredChecksMissing(vec!["Result".into()]));
    }

    #[test]
    fn a_clean_pr_is_ready() {
        assert_eq!(verdict(&record("clean")), (Verdict::Ready, vec![]));
    }

    /// servo#48441: first in the merge queue; its merge state is UNKNOWN.
    #[test]
    fn a_queued_pr_says_where_it_is() {
        let d = record("queued");
        assert_eq!(d.merge.as_ref().unwrap().state.as_deref(), Some("UNKNOWN"));
        assert_eq!(
            verdict(&d).0,
            Verdict::InQueue(QueueEntry {
                position: 1,
                state: "AWAITING_CHECKS".into(),
                eta_secs: Some(2536),
            })
        );
    }

    /// An answer without the merge fields (older shape) says nothing.
    #[test]
    fn an_answer_without_merge_fields_is_not_read() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/pr_detail_cli_13788.json"))
                .unwrap();
        let data: DetailData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data).unwrap().0;
        assert_eq!(d.merge, None);
    }
}

/// NEX-79: zephyr keeps its required checks and approvals in rulesets,
/// not in branch protection; both sources make the base branch's rules.
#[cfg(test)]
mod ruleset_tests {
    use super::*;

    #[test]
    fn rulesets_add_required_checks_and_approvals() {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/merge_rulesets_zephyr_120221.json"
        ))
        .unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        let rules = d.merge.unwrap().rules.unwrap();
        assert_eq!(
            rules.required_checks,
            [
                "Run compliance checks on patch series (PR)",
                "Scan code for licenses",
                "Prevent Merging",
                "Check Twister Status / all jobs passed",
                "Documentation Build Status / all jobs passed"
            ]
        );
        assert_eq!(rules.required_approvals, Some(2));
        assert!(rules.complete);
        assert!(!rules.threads_must_resolve);
        // Each ruleset check names GitHub Actions (#631).
        assert!(
            rules
                .checks
                .iter()
                .all(|c| c.source == gic_core::merge::Source::App(15368)),
            "{:?}",
            rules.checks
        );
    }

    /// #631: a ruleset binds a required check to one app
    /// (`integrationId`), or takes it from any source (`null`). Branch
    /// protection names no app: its checks are `Unknown`. grafana's
    /// main, read live 2026-11-19.
    #[test]
    fn a_ruleset_names_the_app_of_a_required_check() {
        use gic_core::merge::{RequiredCheck, Source};
        #[derive(Deserialize)]
        struct Repo {
            #[serde(rename = "ref")]
            base: GqlBaseRef,
        }
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/base_rules_grafana_main.json"
        ))
        .unwrap();
        let repo: Repo = serde_json::from_value(v["data"]["repository"].clone()).unwrap();
        let mut base = repo.base;
        base.ref_update_rule
            .as_mut()
            .unwrap()
            .required_status_check_contexts = vec![Some("policy-bot".into()), Some("dco".into())];
        let rules = base_rules(base);
        let check = |name: &str, source| RequiredCheck {
            name: name.into(),
            source,
        };
        assert_eq!(
            rules.checks,
            [
                check("policy-bot", Source::Unknown),
                check("dco", Source::Unknown),
                check("policy-bot", Source::App(3_306_711)),
                check("license/cla", Source::Any),
            ]
        );
        assert_eq!(rules.required_checks, ["policy-bot", "dco", "license/cla"]);
    }

    /// Review of #636 (home-assistant/core#193367, read live
    /// 2026-11-19 by `BY_NUMBER` with `isRequired` asked): the first
    /// page's checks keep GitHub's word, and the detail's own rules and
    /// checks name the blocker GitHub's merge state implies.
    #[test]
    fn a_detail_read_keeps_github_s_required_word() {
        use gic_core::merge::{Blocker, Context, waits};
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/pr_detail_home_assistant_193367_required.json"
        ))
        .unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        assert_eq!(d.checks.len(), 37);
        assert!(d.checks.iter().all(|c| c.is_required.is_some()));
        let mut required: Vec<&str> = d
            .checks
            .iter()
            .filter(|c| c.is_required == Some(true))
            .map(|c| c.name.as_str())
            .collect();
        required.sort_unstable();
        assert_eq!(
            required,
            [
                "Check all requirements",
                "Check hassfest",
                "Collect information & changes data",
                "ha-bot"
            ]
        );
        let cx = Context {
            checks: Some((&d.checks, true)),
            ..Context::default()
        };
        let blockers = waits(d.merge.as_ref(), &cx).1;
        assert!(
            blockers.contains(&Blocker::RequiredChecksFailing(vec!["ha-bot".into()])),
            "{blockers:?}"
        );
    }

    /// #634, real answers read live 2026-11-19: the base's rules and the
    /// PR's checks with GitHub's `isRequired`. home-assistant/core's dev
    /// binds `ha-bot` (a status) to app 97978; cpython's main is branch
    /// protection, names only (`Source::Unknown`). Both PRs were BLOCKED
    /// on GitHub; gic names the failing check GitHub marks required.
    #[test]
    fn github_s_required_word_and_the_rules_name_the_blocker() {
        use gic_core::merge::{Blocker, Context, MergeFacts, Source, waits};
        #[derive(Deserialize)]
        struct Repo {
            #[serde(rename = "ref")]
            base: GqlBaseRef,
        }
        let json = |text: &str| -> serde_json::Value { serde_json::from_str(text).unwrap() };
        for (rules, page, source, failing) in [
            (
                include_str!("../tests/fixtures/base_rules_home_assistant_dev.json"),
                include_str!("../tests/fixtures/checks_page_home_assistant_193367.json"),
                Source::App(97_978),
                "ha-bot",
            ),
            (
                include_str!("../tests/fixtures/base_rules_cpython_main.json"),
                include_str!("../tests/fixtures/checks_page_cpython_162252.json"),
                Source::Unknown,
                "All required checks pass",
            ),
        ] {
            let repo: Repo =
                serde_json::from_value(json(rules)["data"]["repository"].clone()).unwrap();
            let rules = base_rules(repo.base);
            assert!(rules.complete);
            let checks = crate::checks::tests::records(
                json(page)["data"]["node"]["statusCheckRollup"]["contexts"].clone(),
            );
            let rule = rules.checks.iter().find(|c| c.name == failing);
            assert_eq!(rule.map(|c| c.source), Some(source));
            for c in &checks {
                assert_eq!(rules.requires(c), c.is_required.unwrap(), "{}", c.name);
            }
            let facts = MergeFacts {
                state: Some("BLOCKED".into()),
                rules: Some(rules),
                ..MergeFacts::default()
            };
            let cx = Context {
                checks: Some((&checks, true)),
                ..Context::default()
            };
            assert_eq!(
                waits(Some(&facts), &cx).1,
                [Blocker::RequiredChecksFailing(vec![failing.into()])]
            );
        }
    }
}

/// NEX-151: what reviewers said, from real answers (public PRs,
/// 2026-10-04).
#[cfg(test)]
mod opinion_tests {
    use super::*;
    use gic_core::cache::PrView;
    use gic_core::review::Opinions;
    use gic_proto::ReviewDecision;

    fn record(name: &str) -> PrDetailRecord {
        let text = match name {
            "cli_14475" => include_str!("../tests/fixtures/pr_detail_cli_14475_opinions.json"),
            "hol_guard_3537" => {
                include_str!("../tests/fixtures/pr_detail_hol_guard_3537_no_decision.json")
            }
            "abacus_8074" => {
                include_str!("../tests/fixtures/pr_detail_abacus_8074_open_threads.json")
            }
            _ => unreachable!(),
        };
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        to_record(&Host::github_com(), data.into()).unwrap().0
    }

    fn opinions(d: &PrDetailRecord) -> Option<Option<Opinions>> {
        d.pr.details.as_ref().unwrap().opinions
    }

    /// The PR, each comment and each opinion keep the tie GitHub
    /// gave their author; an answer without one is not known.
    #[test]
    fn the_detail_keeps_each_author_s_tie() {
        for field in [
            "author { login __typename } authorAssociation\n",
            "databaseId author { login __typename } authorAssociation body",
            "author { login __typename } authorAssociation state submittedAt body",
        ] {
            assert!(QUERY.contains(field), "{field}");
            assert!(QUERY_NO_STACK.contains(field), "{field}");
        }
        let text = include_str!("../tests/fixtures/pr_detail_ratatui_1997.json");
        let ties = |tie: Option<&str>| {
            let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
            let pr = &mut v["data"]["repository"]["pullRequest"];
            pr["authorAssociation"] = tie.into();
            pr["comments"]["nodes"][0]["authorAssociation"] = tie.into();
            pr["latestOpinionatedReviews"]["nodes"][0]["authorAssociation"] = tie.into();
            let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
            let d = to_record(&Host::github_com(), data.into()).unwrap().0;
            [
                d.pr.author_association,
                d.conversation.unwrap().comments[0]
                    .author_association
                    .clone(),
                d.opinions.unwrap().reviews[0].author_association.clone(),
            ]
        };
        let said = |t: &str| [(); 3].map(|()| Some(t.to_owned()));
        assert_eq!(ties(Some("MEMBER")), said("MEMBER"));
        assert_eq!(ties(Some("NONE")), said("NONE"));
        assert_eq!(ties(Some("")), [None, None, None]);
        assert_eq!(ties(None), [None, None, None]);
    }

    /// Bug B: williammartin approved, then replied in a thread.
    /// `latestReviews` keeps the reply (COMMENTED); his opinion is the
    /// approval, with its text.
    #[test]
    fn an_approval_stays_after_a_later_comment() {
        let d = record("cli_14475");
        let latest: Vec<_> = d
            .reviews
            .iter()
            .map(|r| (r.author_login.as_deref().unwrap(), r.state.as_str()))
            .collect();
        assert!(
            latest.contains(&("williammartin", "COMMENTED")),
            "{latest:?}"
        );
        let o = d.opinions.as_ref().expect("asked");
        assert_eq!(o.total, 1);
        let r = &o.reviews[0];
        assert_eq!(
            (r.author_login.as_deref(), r.state.as_str(), r.author_kind),
            (
                Some("williammartin"),
                "APPROVED",
                gic_proto::AuthorKind::User
            )
        );
        assert!(r.submitted_at_ms.is_some());
        assert!(
            r.body
                .as_deref()
                .is_some_and(|b| b.starts_with("Lots of thoughts")),
            "{:?}",
            r.body
        );
        // `latestReviews` asks for no text: not asked, not empty.
        assert!(d.reviews.iter().all(|r| r.body.is_none()));
        assert_eq!(
            opinions(&d),
            Some(Some(Opinions {
                approved: 1,
                changes_requested: 0,
                bots: Some(gic_core::review::Bots {
                    approved: 0,
                    changes_requested: 0
                }),
            }))
        );
    }

    /// Bug A: an approval, and `reviewDecision` is `null`. The base's
    /// ruleset still asks for 1 approval, so `null` is not "no review
    /// required".
    #[test]
    fn a_null_decision_with_an_approval_keeps_the_approval() {
        let d = record("hol_guard_3537");
        let x = d.pr.details.as_ref().unwrap();
        assert_eq!((x.review_decision, x.review_known), (None, true));
        assert_eq!(
            x.opinions,
            Some(Some(Opinions {
                approved: 1,
                changes_requested: 0,
                bots: Some(gic_core::review::Bots {
                    approved: 0,
                    changes_requested: 0
                }),
            }))
        );
        let o = d.opinions.as_ref().unwrap();
        assert_eq!(o.reviews[0].author_login.as_deref(), Some("kantorcodes"));
        assert_eq!(o.reviews[0].body.as_deref(), Some(""));
        let rules = d.merge.unwrap().rules.unwrap();
        assert_eq!((rules.required_approvals, rules.complete), (Some(1), true));
    }

    /// Open threads do not change the decision: 8 open threads, approved.
    #[test]
    fn open_threads_do_not_change_the_decision() {
        let d = record("abacus_8074");
        let open = d.threads.iter().filter(|t| !t.is_resolved).count();
        assert_eq!(open, 8);
        let x = d.pr.details.as_ref().unwrap();
        assert_eq!(x.review_decision, Some(ReviewDecision::Approved));
        assert_eq!(
            x.opinions,
            Some(Some(Opinions {
                approved: 1,
                changes_requested: 0,
                bots: Some(gic_core::review::Bots {
                    approved: 0,
                    changes_requested: 0
                }),
            }))
        );
    }

    /// 2026-10-04T19:00:00Z, after the fixture was read.
    const NOW: i64 = 1_791_140_400_000;

    /// hol-guard#3537 stored in a new cache, read back as `:next` and
    /// snooze see it (NEX-168). `edits` change the answer before it is
    /// stored, in order, one detail read each.
    async fn stored(name: &str, edits: &[&dyn Fn(&mut serde_json::Value)]) -> PrView {
        let text = include_str!("../tests/fixtures/pr_detail_hol_guard_3537_no_decision.json");
        stored_from(name, text, ("hashgraph-online/hol-guard", 3537), edits).await
    }

    /// A real answer stored in a new cache and read back, as `stored`.
    async fn stored_from(
        name: &str,
        text: &str,
        (repo, number): (&str, u64),
        edits: &[&dyn Fn(&mut serde_json::Value)],
    ) -> PrView {
        use gic_core::cache::{Cache, Owner};
        let dir = std::env::temp_dir().join(format!("gic-github-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "zerocodefast".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        for (i, edit) in edits.iter().enumerate() {
            let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
            edit(&mut v["data"]["repository"]["pullRequest"]);
            let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
            let d = to_record(&Host::github_com(), data.into()).unwrap().0;
            let at = NOW - 60_000 + i as i64;
            cache.record_pr_detail(at, d).await.unwrap();
        }
        let id = cache.find_pr(repo.into(), number);
        let id = id.await.unwrap().unwrap();
        let view = cache.get_pr(id).await.unwrap().unwrap();
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        view
    }

    /// The answer as GitHub sent it.
    fn as_sent(_: &mut serde_json::Value) {}

    /// GitHub says it can merge and its CI passed.
    fn clean(pr: &mut serde_json::Value) {
        pr["mergeStateStatus"] = "CLEAN".into();
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = "SUCCESS".into();
    }

    /// An answer that did not ask for opinions (before NEX-151).
    fn not_asked(pr: &mut serde_json::Value) {
        pr.as_object_mut()
            .unwrap()
            .remove("latestOpinionatedReviews");
    }

    fn no_opinions(pr: &mut serde_json::Value) {
        pr["latestOpinionatedReviews"] = serde_json::json!({ "totalCount": 0, "nodes": [] });
    }

    fn changes_requested(pr: &mut serde_json::Value) {
        pr["latestOpinionatedReviews"]["nodes"][0]["state"] = "CHANGES_REQUESTED".into();
    }

    /// The `:next` queue with only this PR, as one of mine.
    fn next(view: &PrView) -> gic_core::next::NextQueue {
        let inputs = gic_core::next::Inputs {
            mine: vec![view.summary.clone()],
            details: [(
                view.summary.id.clone(),
                gic_core::next::NextDetail::from(view.detail.clone().unwrap()),
            )]
            .into(),
            ..Default::default()
        };
        gic_core::next::derive(inputs, NOW)
    }

    fn codes(q: &gic_core::next::NextQueue) -> Vec<&'static str> {
        q.rows
            .iter()
            .flat_map(|r| r.reasons.iter().map(gic_core::next::Reason::code))
            .collect()
    }

    /// NEX-168: `:next` reads a `null` decision through what reviewers
    /// said. Approved and green with no decision is ready to merge; a
    /// change request is one on mine; with opinions not known, it is
    /// neither, and counted as not known.
    #[tokio::test]
    async fn next_reads_a_null_decision_through_the_opinions() {
        let ready = next(&stored("next-ready", &[&clean]).await);
        assert_eq!(codes(&ready), ["ready_to_merge"]);
        assert_eq!(ready.unknown.state_not_known, 0);

        let unknown = next(&stored("next-unknown", &[&|pr| (clean(pr), not_asked(pr)).0]).await);
        assert_eq!(codes(&unknown), Vec::<&str>::new());
        assert_eq!(unknown.unknown.state_not_known, 1);

        let asked = next(&stored("next-asked", &[&changes_requested]).await);
        assert_eq!(codes(&asked)[0], "changes_requested_on_mine");
        let not_ready = next(
            &stored(
                "next-not-ready",
                &[&|pr| (clean(pr), changes_requested(pr)).0],
            )
            .await,
        );
        assert_eq!(codes(&not_ready), ["changes_requested_on_mine"]);
    }

    /// NEX-168: an approval under a `null` decision wakes a snoozed PR.
    /// No opinions and unknown opinions keep the fingerprint of before
    /// NEX-168, so old snoozes hold and unknown never wakes one.
    #[tokio::test]
    async fn an_approval_with_no_decision_wakes_a_snooze() {
        use gic_core::next::{fingerprint, snooze};
        let before = stored("snooze-before", &[&no_opinions]).await.summary;
        let at = fingerprint(&before);
        assert!(at.ends_with("|-"), "{at}");
        let snoozes: snooze::Snoozes = [(before.id.to_string(), at.clone())].into();
        assert!(snooze::holds(&snoozes, &before));
        let unknown = stored("snooze-unknown", &[&not_asked]).await.summary;
        assert_eq!(fingerprint(&unknown), at, "unknown does not wake it");

        let approved = stored("snooze-approved", &[&no_opinions, &as_sent]).await;
        assert!(!snooze::holds(&snoozes, &approved.summary), "approved");
        let asked = stored("snooze-asked", &[&no_opinions, &changes_requested]).await;
        assert!(!snooze::holds(&snoozes, &asked.summary), "changes asked");
        assert_ne!(fingerprint(&approved.summary), fingerprint(&asked.summary));
    }

    const CLI_14475: &str = include_str!("../tests/fixtures/pr_detail_cli_14475_opinions.json");

    /// cli/cli#14475 stored, with `edits`, as of the test's name.
    async fn cli_14475(name: &str, edits: &[&dyn Fn(&mut serde_json::Value)]) -> PrView {
        stored_from(name, CLI_14475, ("cli/cli", 14475), edits).await
    }

    /// The `:next` queue of `view` for `me`: as my PR, or as another's PR
    /// I reviewed (NEX-343).
    fn next_for(view: &PrView, me: &str, mine: bool) -> gic_core::next::NextQueue {
        let pr = view.summary.clone();
        let (mine, reviewed) = if mine {
            (vec![pr], vec![])
        } else {
            (vec![], vec![pr])
        };
        let inputs = gic_core::next::Inputs {
            mine,
            reviewed,
            details: [(
                view.summary.id.clone(),
                gic_core::next::NextDetail::from(view.detail.clone().unwrap()),
            )]
            .into(),
            me: Some(me.into()),
            ..Default::default()
        };
        gic_core::next::derive(inputs, NOW)
    }

    fn replies(q: &gic_core::next::NextQueue) -> Option<gic_core::next::Replies> {
        q.rows.first().and_then(gic_core::next::NextRow::replies)
    }

    /// A comment by `login` (a `User`) at the end of thread `i`.
    fn reply(i: usize, login: &'static str, db_id: u64) -> impl Fn(&mut serde_json::Value) {
        move |pr| {
            let th = &mut pr["reviewThreads"]["nodes"][i]["comments"];
            let mut c = th["nodes"][0].clone();
            c["fullDatabaseId"] = db_id.to_string().into();
            c["author"] = serde_json::json!({ "login": login, "__typename": "User" });
            c["createdAt"] = "2026-09-24T09:00:00Z".into();
            c["publishedAt"] = "2026-09-24T09:00:00Z".into();
            th["nodes"].as_array_mut().unwrap().push(c);
            th["totalCount"] = (th["totalCount"].as_u64().unwrap() + 1).into();
        }
    }

    /// NEX-343: cli/cli#14475 as sent. On BagToad's PR, williammartin
    /// wrote last in two open threads: they wait on BagToad, the author.
    /// In the two others BagToad answered; resolved threads wait on no
    /// one. GitHub's merge state is UNKNOWN, so no merge reason: the row
    /// is RETURNED TO YOU, aged from the older reply, from when GitHub
    /// sent it (NEX-318).
    #[tokio::test]
    async fn threads_that_wait_on_the_author_return_the_pr() {
        use gic_core::next::{Lane, Replies};
        let view = cli_14475("replies-author", &[&as_sent]).await;
        let q = next_for(&view, "BagToad", true);
        assert_eq!(codes(&q), ["threads_wait_on_me"]);
        assert_eq!(q.rows[0].lane(), Lane::Returned);
        // 2026-09-23T12:54:33Z: williammartin's thread with no answer,
        // sent with his review; he drafted it at 08:11:01 (NEX-318).
        let since_ms = 1_790_168_073_000;
        assert_eq!(
            replies(&q),
            Some(Replies {
                threads: 2,
                bots: 0,
                since_ms
            })
        );
        assert_eq!(q.rows[0].waits_since_ms(), Some(since_ms));
        let read = view.detail.as_ref().unwrap().fetched_at_ms;
        assert_eq!(q.rows[0].facts_at_ms, Some(read), "the threads' read");
        assert_eq!(q.unknown.threads_not_read, 0, "read at its last update");
        assert_eq!(q.rows[0].reply_mark, Some(4_085_617_265));

        // A reviewer of it: the threads williammartin wrote in, where
        // BagToad wrote last, wait on him.
        let q = next_for(&view, "williammartin", false);
        assert_eq!(codes(&q), ["threads_wait_on_me"]);
        // 2026-09-23T16:30:32Z: BagToad's older answer, sent 1 s after
        // the draft (NEX-318).
        let since_ms = 1_790_181_032_000;
        assert_eq!(
            replies(&q),
            Some(Replies {
                threads: 2,
                bots: 0,
                since_ms
            })
        );
        // Someone who wrote in no thread: nothing waits on them.
        let q = next_for(&view, "zerocodefast", false);
        assert!(q.rows.is_empty(), "{:?}", codes(&q));
        assert_eq!(q.unknown.threads_not_read, 0);
    }

    /// NEX-343: my answer takes a thread off; a thread GitHub cut (more
    /// comments than it sent) may wait on me: not known, never "no".
    #[tokio::test]
    async fn my_answer_ends_a_wait_and_a_cut_thread_is_not_known() {
        let answered = cli_14475("replies-answered", &[&reply(8, "BagToad", 4_090_000_000)]).await;
        let q = next_for(&answered, "BagToad", true);
        assert_eq!(replies(&q).map(|r| r.threads), Some(1));
        assert_eq!(q.unknown.threads_not_read, 0);

        let cut = |pr: &mut serde_json::Value| {
            pr["reviewThreads"]["nodes"][8]["comments"]["totalCount"] = 60.into();
        };
        let q = next_for(&cli_14475("replies-cut", &[&cut]).await, "BagToad", true);
        assert_eq!(replies(&q).map(|r| r.threads), Some(1), "the whole one");
        assert_eq!(q.unknown.threads_not_read, 1);
        assert_eq!(q.rows[0].reply_mark, None, "no snooze part");
    }

    /// NEX-343: cli/cli#14781 as sent, a draft by williammartin with two
    /// open Copilot threads. They wait on him, counted as a bot's; they
    /// put the draft in RETURNED TO YOU, before WORKING.
    #[tokio::test]
    async fn copilot_threads_count_as_bots_and_outrank_a_draft() {
        use gic_core::next::{Lane, Reason, Replies};
        let text = include_str!("../tests/fixtures/pr_detail_cli_14781.json");
        let view = stored_from("replies-bots", text, ("cli/cli", 14781), &[&as_sent]).await;
        let q = next_for(&view, "williammartin", true);
        assert_eq!(codes(&q), ["blocked", "threads_wait_on_me"]);
        assert!(matches!(&q.rows[0].reasons[0], Reason::Blocked(b) if b.len() == 1));
        assert_eq!(q.rows[0].lane(), Lane::Returned);
        assert_eq!(
            replies(&q),
            Some(Replies {
                threads: 2,
                bots: 2,
                // 2026-10-21T10:12:05Z: sent 1 s after the draft.
                since_ms: 1_792_577_525_000
            })
        );
    }

    /// NEX-343: a snoozed row wakes when a newer comment waits on me, not
    /// when I answer. A snooze taken before NEX-343 has no replies part:
    /// it is compared as before and does not wake.
    #[tokio::test]
    async fn a_new_reply_wakes_a_snooze() {
        use gic_core::next::{fingerprint, snooze};
        let row = |v: &PrView| next_for(v, "BagToad", true).rows[0].clone();
        let before = row(&cli_14475("snooze-replies-before", &[&as_sent]).await);
        let at = before.fingerprint();
        assert!(at.ends_with("|replies=4085617265"), "{at}");
        let snoozes: snooze::Snoozes = [(before.pr.id.to_string(), at)].into();
        assert!(snooze::holds_row(&snoozes, &before));
        assert!(snooze::holds(&snoozes, &before.pr), "the PR alone");

        let answered = row(&cli_14475(
            "snooze-replies-mine",
            &[&reply(8, "BagToad", 4_090_000_000)],
        )
        .await);
        assert!(snooze::holds_row(&snoozes, &answered), "my answer");
        let new = row(&cli_14475(
            "snooze-replies-new",
            &[&reply(6, "williammartin", 4_090_000_001)],
        )
        .await);
        assert!(!snooze::holds_row(&snoozes, &new), "a new reply");

        let old: snooze::Snoozes = [(before.pr.id.to_string(), fingerprint(&before.pr))].into();
        assert!(snooze::holds_row(&old, &new), "a snooze from before");
    }

    /// NEX-180: hol-guard#3537 as sent: GitHub's `null` decision under a
    /// ruleset that asks for an approval. gic cannot see whether a review
    /// holds the merge, so auto-merge may not say "when the checks pass".
    /// With GitHub's decision, and the rest read whole, it sees all.
    #[tokio::test]
    async fn a_null_decision_under_an_approval_rule_hides_a_blocker() {
        use gic_core::review::MergeLine;
        // The answer holds the first 100 of 286 checks: as if the rest
        // were read, the list is whole.
        fn whole(pr: &mut serde_json::Value) {
            let checks = &mut pr["commits"]["nodes"][0]["commit"]["ci"]["contexts"];
            checks["totalCount"] = 100.into();
            checks["pageInfo"]["hasNextPage"] = false.into();
        }
        let null = stored("sees-all-null", &[&whole]).await;
        let rules = null.detail.as_ref().unwrap().merge.as_ref().unwrap();
        let rules = rules.rules.as_ref().unwrap();
        assert!(rules.complete && rules.required_approvals.is_some());
        assert!(!MergeLine::of(&null).sees_all);
        let decided = |pr: &mut serde_json::Value| {
            whole(pr);
            pr["reviewDecision"] = "APPROVED".into();
        };
        let approved = stored("sees-all-decided", &[&decided]).await;
        assert!(MergeLine::of(&approved).sees_all);
        // No rule asks for an approval: GitHub's `null` means none needed.
        let no_rule = |pr: &mut serde_json::Value| {
            whole(pr);
            let rules = &mut pr["baseRef"]["rules"];
            let nodes = rules["nodes"].as_array_mut().unwrap();
            nodes.retain(|n| n["type"] != "PULL_REQUEST");
            rules["totalCount"] = nodes.len().into();
        };
        let no_rule = stored("sees-all-no-rule", &[&no_rule]).await;
        assert!(MergeLine::of(&no_rule).sees_all);
        // One page of checks out of three, or rulesets cut short: gic
        // cannot know every blocker.
        let partial = stored(
            "sees-all-partial",
            &[&|pr| pr["reviewDecision"] = "APPROVED".into()],
        )
        .await;
        assert!(!MergeLine::of(&partial).sees_all);
        let cut = |pr: &mut serde_json::Value| {
            decided(pr);
            pr["baseRef"]["rules"]["totalCount"] = 60.into();
        };
        let cut = stored("sees-all-cut", &[&cut]).await;
        assert!(!MergeLine::of(&cut).sees_all);
    }

    const KYVERNO_18298: &str =
        include_str!("../tests/fixtures/pr_detail_kyverno_18298_bot_approval.json");

    /// NEX-237: kyverno/kyverno#18298 (public, read 2026-10-26). Copilot
    /// code review approved, no person did, and GitHub's decision says
    /// `APPROVED`. gic keeps GitHub's decision and counts the approval as
    /// a bot's, from the type GitHub gives the account.
    #[test]
    fn a_copilot_approval_is_a_bots() {
        use gic_core::review::Bots;
        use gic_proto::AuthorKind;
        let v: serde_json::Value = serde_json::from_str(KYVERNO_18298).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        let x = d.pr.details.as_ref().unwrap();
        assert_eq!(x.review_decision, Some(ReviewDecision::Approved));
        let o = x.opinions.unwrap().unwrap();
        assert_eq!(
            o,
            Opinions {
                approved: 1,
                changes_requested: 0,
                bots: Some(Bots {
                    approved: 1,
                    changes_requested: 0
                }),
            }
        );
        assert!(o.only_bots_approved());
        let r = &d.opinions.as_ref().unwrap().reviews[0];
        assert_eq!(
            (r.author_login.as_deref(), r.author_kind),
            (Some("copilot-pull-request-reviewer"), AuthorKind::Bot)
        );
        assert_eq!(d.pr.author_kind, AuthorKind::User);
        let said = &d.conversation.as_ref().unwrap().comments[0];
        assert_eq!(
            (said.author_login.as_deref(), said.author_kind),
            (Some("coderabbitai"), AuthorKind::Bot)
        );
    }

    /// #672: each latest review keeps the commit it was on, through the
    /// cache. kyverno/kyverno#18298 (public; commits read 2026-11-27):
    /// Copilot approved the head. `null`: GitHub names no commit. An
    /// answer that did not ask (hol-guard#3537, read before #672): not
    /// known, never "no commit".
    #[tokio::test]
    async fn a_review_keeps_the_commit_it_was_on() {
        let head = "0d31dd692f15f7642cfe2caae8e841d788210451";
        let repo = ("kyverno/kyverno", 18298);
        let commits = |v: &PrView| {
            let d = v.detail.as_ref().unwrap();
            let of = |r: &[ReviewRecord]| r.iter().map(|r| r.commit.clone()).collect::<Vec<_>>();
            (of(&d.reviews), of(&d.opinions.as_ref().unwrap().reviews))
        };
        let read = stored_from("review-commit", KYVERNO_18298, repo, &[&as_sent]).await;
        let on_head = vec![Some(Some(head.to_owned()))];
        assert_eq!(commits(&read), (on_head.clone(), on_head));
        let none = |pr: &mut serde_json::Value| {
            pr["latestReviews"]["nodes"][0]["commit"] = serde_json::Value::Null;
        };
        let read = stored_from("review-no-commit", KYVERNO_18298, repo, &[&none]).await;
        assert_eq!(commits(&read).0, [Some(None)]);
        let before = stored("review-commit-not-asked", &[&as_sent]).await;
        let d = before.detail.as_ref().unwrap();
        assert!(d.reviews.iter().all(|r| r.commit.is_none()), "{d:?}");
    }

    /// #672 part 2: kyverno/kyverno#18298 as GitHub sent it, as a PR
    /// that asks my review: Copilot approved the head and no person did,
    /// so `approval:bot` and not `approval:old`. GitHub's decision says
    /// approved by bots alone, which the row says already: no tag. The
    /// same answer with the approval on an older commit is
    /// `approval:old`; by a person, neither.
    #[tokio::test]
    async fn the_queue_says_what_approved_the_head() {
        let at = ("kyverno/kyverno", 18298);
        let row = |v: &PrView| {
            let inputs = gic_core::next::Inputs {
                review_requested: vec![v.summary.clone()],
                details: [(
                    v.summary.id.clone(),
                    gic_core::next::NextDetail::from(v.detail.clone().unwrap()),
                )]
                .into(),
                ..Default::default()
            };
            gic_core::next::derive(inputs, NOW).rows.remove(0)
        };
        let facts = |r: &gic_core::next::NextRow| {
            let a = r.approvals;
            (a.old, a.bots_only, a.why)
        };
        let bot = row(&stored_from("approvals-bot", KYVERNO_18298, at, &[&as_sent]).await);
        assert_eq!(facts(&bot), (Some(false), Some(true), None));
        assert!(bot.approval_marks().is_empty(), "said by the review mark");
        let older = |pr: &mut serde_json::Value| {
            for list in ["latestReviews", "latestOpinionatedReviews"] {
                pr[list]["nodes"][0]["commit"]["oid"] = "1".repeat(40).into();
            }
        };
        let old = row(&stored_from("approvals-old", KYVERNO_18298, at, &[&older]).await);
        assert_eq!(facts(&old), (Some(true), Some(false), None));
        assert_eq!(old.approval_marks(), [gic_core::next::ApprovalMark::Old]);
        let person = |pr: &mut serde_json::Value| {
            for list in ["latestReviews", "latestOpinionatedReviews"] {
                pr[list]["nodes"][0]["author"]["__typename"] = "User".into();
            }
        };
        let person = row(&stored_from("approvals-person", KYVERNO_18298, at, &[&person]).await);
        assert_eq!(facts(&person), (Some(false), Some(false), None));
    }

    /// NEX-237: an approval by a bot alone is not "approved" in `:next`:
    /// a clean, green PR is not ready to merge until a person approves.
    /// The same answer with the approval by a user is.
    #[tokio::test]
    async fn a_bot_approval_alone_is_not_ready_to_merge() {
        fn green(pr: &mut serde_json::Value) {
            pr["mergeStateStatus"] = "CLEAN".into();
            let ci = &mut pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
            *ci = serde_json::json!({ "state": "SUCCESS" });
        }
        let at = ("kyverno/kyverno", 18298);
        let bot = stored_from("bot-approval", KYVERNO_18298, at, &[&green]).await;
        let d = bot.summary.details.as_ref().unwrap();
        assert!(
            d.opinions.unwrap().only_bots_approved(),
            "stored and read back"
        );
        // GitHub's decision stays GitHub's.
        assert_eq!(
            d.review_now(),
            gic_core::review::ReviewNow::Decision(ReviewDecision::Approved)
        );
        assert_eq!(codes(&next(&bot)), Vec::<&str>::new());
        let person = |pr: &mut serde_json::Value| {
            green(pr);
            pr["latestOpinionatedReviews"]["nodes"][0]["author"]["__typename"] = "User".into();
        };
        let person = stored_from("person-approval", KYVERNO_18298, at, &[&person]).await;
        assert_eq!(codes(&next(&person)), ["ready_to_merge"]);
        // With no decision from GitHub, gic's own reading (NEX-168) does
        // not count a bot's approval either: not ready, and snooze sees
        // no approval. A person's approval counts.
        let undecided = |pr: &mut serde_json::Value| {
            green(pr);
            pr["reviewDecision"] = serde_json::Value::Null;
        };
        let bot = stored_from("bot-undecided", KYVERNO_18298, at, &[&undecided]).await;
        assert_eq!(codes(&next(&bot)), Vec::<&str>::new());
        let print = gic_core::next::fingerprint(&bot.summary);
        assert!(print.ends_with("|-"), "{print}");
        let person = |pr: &mut serde_json::Value| {
            undecided(pr);
            pr["latestOpinionatedReviews"]["nodes"][0]["author"]["__typename"] = "User".into();
        };
        let person = stored_from("person-undecided", KYVERNO_18298, at, &[&person]).await;
        assert_eq!(codes(&next(&person)), ["ready_to_merge"]);
        let print = gic_core::next::fingerprint(&person.summary);
        assert!(print.ends_with("|-:1:0"), "{print}");
    }

    /// NEX-237: each author's kind is the type GitHub gives, never the
    /// login (public answers, read 2026-10-26). A deleted account is
    /// GitHub's `ghost` user (Project-Tick/MeshMC#9); a user whose login
    /// ends in "bot" is a user; Dependabot's PR and a triage app's comment
    /// are bots (cli/cli#14766).
    #[test]
    fn authors_take_the_type_github_gives() {
        use gic_proto::AuthorKind::{Bot, User};
        let read = |text: &str| {
            let v: serde_json::Value = serde_json::from_str(text).unwrap();
            let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
            to_record(&Host::github_com(), data.into()).unwrap().0
        };
        let ghost = read(include_str!(
            "../tests/fixtures/pr_detail_meshmc_9_ghost_author.json"
        ));
        assert_eq!(
            (ghost.pr.author_login.as_deref(), ghost.pr.author_kind),
            (Some("ghost"), User)
        );
        let said = &ghost.conversation.as_ref().unwrap().comments;
        let named = said
            .iter()
            .find(|c| c.author_login.as_deref() == Some("projecttickbot"))
            .unwrap();
        assert_eq!(named.author_kind, User, "a login is not a type");
        let app = read(include_str!(
            "../tests/fixtures/pr_detail_cli_14766_app_author.json"
        ));
        assert_eq!(
            (app.pr.author_login.as_deref(), app.pr.author_kind),
            (Some("dependabot"), Bot)
        );
        let said = &app.conversation.as_ref().unwrap().comments[0];
        assert_eq!(
            (said.author_login.as_deref(), said.author_kind),
            (Some("cli-triage"), Bot)
        );
        let o = app.pr.details.as_ref().unwrap().opinions.unwrap().unwrap();
        assert_eq!(
            (o.approved_by_people(), o.only_bots_approved()),
            (Some(1), false)
        );
    }

    /// An answer shape from before NEX-151: not asked, not "none".
    #[test]
    fn an_answer_without_opinions_says_not_asked() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/pr_detail_cli_14474.json"))
                .unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        let d = to_record(&Host::github_com(), data.into()).unwrap().0;
        assert_eq!(d.opinions, None);
        assert_eq!(opinions(&d), None);
    }
}

/// NEX-161: the conversation and comments GitHub hid, from real answers
/// (nodejs/node, public, saved 2026-10-05).
#[cfg(test)]
mod conversation_tests {
    use super::*;

    fn record(text: &str) -> PrDetailRecord {
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        to_record(&Host::github_com(), data.into()).unwrap().0
    }

    fn conversation() -> PrDetailRecord {
        record(include_str!(
            "../tests/fixtures/pr_detail_node_65794_conversation.json"
        ))
    }

    fn minimized_thread() -> PrDetailRecord {
        record(include_str!(
            "../tests/fixtures/pr_detail_node_66524_minimized_thread.json"
        ))
    }

    /// Store `d` in a scratch cache and read it back as the view does.
    async fn stored(name: &str, d: PrDetailRecord) -> gic_core::cache::PrView {
        use gic_core::cache::{Cache, Owner};
        let dir = std::env::temp_dir().join(format!("gic-github-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "reader".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        let (repo, number) = (d.pr.repo.full_name.clone(), d.pr.number);
        cache.record_pr_detail(1_000, d).await.unwrap();
        let id = cache.find_pr(repo, number).await.unwrap().unwrap();
        let view = cache.get_pr(id).await.unwrap().unwrap();
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        view
    }

    /// #666: GitHub's answer to the thread page as gic asks it now
    /// (cli/cli#14952, merged; threads 2 to 7 of 7, read 2026-11-24).
    /// Each comment's `fullDatabaseId` is a string. Its number is the one
    /// `databaseId` gave for the same comment in the same hour, and in
    /// the detail recorded on 2026-11-16: stored and read back, each
    /// comment has the key it had before, and its thread.
    #[tokio::test]
    async fn a_stored_review_comment_keeps_the_id_database_id_gave() {
        let text = include_str!("../tests/fixtures/threads_page_cli_14952_full_database_id.json");
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        let threads = &v["data"]["node"]["reviewThreads"];
        assert!(threads["nodes"][0]["comments"]["nodes"][0]["fullDatabaseId"].is_string());
        // The first page: the PR's detail with its first thread only.
        let mut detail: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/pr_detail_cli_14952_moved_threads.json"
        ))
        .unwrap();
        detail["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        let mut d = record(&detail.to_string());
        let page: ThreadPage = serde_json::from_value(threads.clone()).unwrap();
        assert_eq!(add_threads(&mut d, page), Ok(None));
        let view = stored("full-database-id", d).await;
        // The cache reads threads in the view's order: compare by thread.
        let mut ids: Vec<(String, Vec<u64>)> = view
            .detail
            .unwrap()
            .threads
            .into_iter()
            .map(|t| (t.node_id, t.comments.iter().map(|c| c.db_id).collect()))
            .collect();
        ids.sort();
        let want: [(&str, [u64; 2]); 7] = [
            ("PRRT_kwDODKw3uc60TZz0", [4_486_953_732, 4_488_300_621]),
            ("PRRT_kwDODKw3uc60TZ0q", [4_486_953_815, 4_488_300_623]),
            ("PRRT_kwDODKw3uc60TZ1I", [4_486_953_861, 4_488_300_646]),
            ("PRRT_kwDODKw3uc60TZ1w", [4_486_953_922, 4_488_300_892]),
            ("PRRT_kwDODKw3uc60TZ2V", [4_486_953_982, 4_488_300_638]),
            ("PRRT_kwDODKw3uc60TZ23", [4_486_954_036, 4_488_300_819]),
            ("PRRT_kwDODKw3uc60TZ3X", [4_486_954_091, 4_488_300_828]),
        ];
        let mut want: Vec<(String, Vec<u64>)> = want
            .iter()
            .map(|(thread, ids)| ((*thread).to_owned(), ids.to_vec()))
            .collect();
        want.sort();
        assert_eq!(ids, want);
    }

    /// NEX-192: a real stacked PR (cli/cli#14453, layer 4 of 7) stored and
    /// read back has a merge line that knows it is stacked, so a merge is
    /// refused before the dialog. A PR in no stack still merges.
    #[tokio::test]
    async fn a_stored_stack_layer_is_never_sent_a_merge() {
        use gic_core::review::{MergeContext, MergeLine, MergeMethod, WriteContext, merge_how};
        let ctx = |line: MergeLine| WriteContext {
            head_oid: line.head.clone().unwrap(),
            state: Some(gic_proto::PrState::Open),
            merge: Some(MergeContext {
                default_method: Some(MergeMethod::Squash),
                allowed: vec![MergeMethod::Squash],
                ..MergeContext::default()
            }),
            line: Some(MergeLine {
                verdict: gic_core::merge::Verdict::Ready,
                blockers: vec![],
                ..line
            }),
            ..WriteContext::default()
        };
        let stacked = record(include_str!(
            "../tests/fixtures/pr_detail_cli_14453_stack.json"
        ));
        let line = MergeLine::of(&stored("merge-stacked", stacked).await);
        assert_eq!(line.in_stack, Some(true));
        let why = merge_how(&ctx(line)).unwrap_err();
        assert!(why.contains("in a stack"), "{why}");

        let line = MergeLine::of(&stored("merge-alone", conversation()).await);
        assert_eq!(line.in_stack, Some(false));
        assert!(merge_how(&ctx(line)).is_ok());
    }

    /// NEX-372: the reviews' text, from a real answer (cli/cli#13899,
    /// public, saved 2026-11-18), and `:next`'s `asked` rule over it.
    /// BagToad's last word is a comment; pokui and imkp1 named
    /// `@BagToad` after it. imkp1 wrote the last word. Before imkp1's
    /// first comment, BagToad's review text named `@imkp1`; a hidden
    /// comment that names imkp1 later asks nothing.
    #[test]
    fn the_reviews_text_is_read_and_a_mention_after_my_last_word_asks_me() {
        use gic_core::next::asks::{AskState, of_conversation};
        let d = record(include_str!(
            "../tests/fixtures/pr_detail_cli_13899_asked.json"
        ));
        let c = d.conversation.clone().expect("asked");
        let r = c.reviews.as_ref().expect("the reviews' text was asked");
        assert_eq!((r.reviews.len(), r.total), (3, 3));
        let kinds: Vec<(&str, gic_proto::AuthorKind, &str)> = r
            .reviews
            .iter()
            .map(|w| {
                (
                    w.author_login.as_deref().unwrap(),
                    w.author_kind,
                    w.state.as_str(),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("BagToad", gic_proto::AuthorKind::User, "CHANGES_REQUESTED"),
                (
                    "copilot-pull-request-reviewer",
                    gic_proto::AuthorKind::Bot,
                    "COMMENTED"
                ),
                ("imkp1", gic_proto::AuthorKind::User, "COMMENTED"),
            ]
        );
        assert!(r.reviews[0].body.contains("@imkp1"));
        assert!(r.reviews[2].body.is_empty(), "a reply in a thread");

        let AskState::Asked(a) = of_conversation(&c, "BagToad") else {
            panic!("pokui and imkp1 asked BagToad");
        };
        let who: Vec<Option<&str>> = a.by.iter().map(|(l, _)| l.as_deref()).collect();
        assert_eq!(who, [Some("pokui"), Some("imkp1")]);
        assert_eq!(a.first_ms, parse_ms("2026-09-01T16:54:13Z").unwrap());
        assert_eq!(a.newest_ms, parse_ms("2026-09-01T16:56:01Z").unwrap());
        assert_eq!(of_conversation(&c, "imkp1"), AskState::No, "the last word");
        assert_eq!(of_conversation(&c, "octocat"), AskState::No, "never named");

        // The PR on 2026-07-17 at 06:00: the review text asked imkp1, and
        // imkp1 answered at 05:21; the hidden comment after asks nothing.
        let at = |c: &mut gic_core::cache::Conversation, t: &str| {
            let t = parse_ms(t).unwrap();
            c.comments.retain(|w| w.created_at_ms < t);
            c.total = c.comments.len() as u64;
            let r = c.reviews.as_mut().unwrap();
            r.reviews.retain(|w| w.submitted_at_ms < t);
            r.total = r.reviews.len() as u64;
        };
        let mut then = c.clone();
        at(&mut then, "2026-07-17T06:00:00Z");
        assert_eq!(of_conversation(&then, "imkp1"), AskState::No);
        let mut before = c.clone();
        at(&mut before, "2026-07-17T05:21:51Z");
        let AskState::Asked(a) = of_conversation(&before, "imkp1") else {
            panic!("the review text asked imkp1");
        };
        assert_eq!(
            a.by,
            [(Some("BagToad".into()), gic_proto::AuthorKind::User)]
        );
        // GitHub cut the comments: the words before the oldest comment
        // held are not known, and none of them is mine.
        let mut cut = c.clone();
        cut.comments
            .retain(|w| w.author_login.as_deref() != Some("BagToad"));
        cut.comments.drain(..cut.comments.len() - 2);
        assert_eq!(
            of_conversation(&cut, "BagToad"),
            AskState::Asked(a_late(&c))
        );
        assert_eq!(of_conversation(&cut, "octocat"), AskState::NotKnown);
        // A read from before NEX-372: not known.
        let old = gic_core::cache::Conversation {
            reviews: None,
            ..c.clone()
        };
        assert_eq!(of_conversation(&old, "octocat"), AskState::NotKnown);
    }

    /// NEX-372: a pending review (only its writer sees it, with no
    /// `submittedAt`) is no word: it leaves the list and the count. A
    /// sent review with no time fails the read.
    #[test]
    fn a_pending_review_is_no_word() {
        let page = |nodes: serde_json::Value| -> ReviewWordsPage {
            serde_json::from_value(serde_json::json!({ "totalCount": 3, "nodes": nodes })).unwrap()
        };
        let node = |state: &str, at: Option<&str>| {
            serde_json::json!({
                "author": { "login": "me", "__typename": "User" },
                "state": state, "body": "", "submittedAt": at, "isMinimized": false,
            })
        };
        let words = review_words(page(serde_json::json!([
            node("COMMENTED", Some("2026-11-01T10:00:00Z")),
            node("APPROVED", Some("2026-11-02T10:00:00Z")),
            node("PENDING", None),
        ])))
        .unwrap();
        assert_eq!((words.reviews.len(), words.total), (2, 2));
        let bad = review_words(page(serde_json::json!([node("COMMENTED", None)])));
        assert_eq!(bad.unwrap_err(), "review time");
    }

    /// What the last two comments of cli/cli#13899 ask BagToad.
    fn a_late(c: &gic_core::cache::Conversation) -> gic_core::next::asks::Asked {
        let last: Vec<_> = c.comments.iter().rev().take(2).rev().collect();
        gic_core::next::asks::Asked {
            first_ms: last[0].created_at_ms,
            newest_ms: last[1].created_at_ms,
            by: last
                .iter()
                .map(|w| (w.author_login.clone(), w.author_kind))
                .collect(),
        }
    }

    #[test]
    fn the_conversation_keeps_hidden_comments_with_their_reason() {
        let d = conversation();
        let c = d.conversation.as_ref().expect("asked");
        assert_eq!((c.comments.len(), c.total), (21, 21));
        let hidden: Vec<&str> = c
            .comments
            .iter()
            .filter(|c| c.minimized)
            .map(|c| c.minimized_reason.as_deref().unwrap())
            .collect();
        assert_eq!(hidden, ["RESOLVED", "OUTDATED", "OFF_TOPIC", "OFF_TOPIC"]);
        // Hidden comments keep their text; the oldest comes first.
        assert!(c.comments.iter().all(|c| !c.body.is_empty()));
        assert!(
            c.comments
                .windows(2)
                .all(|w| w[0].created_at_ms <= w[1].created_at_ms)
        );
        assert!(
            c.comments
                .iter()
                .all(|c| c.minimized_reason.is_none() || c.minimized)
        );
    }

    #[test]
    fn a_hidden_review_comment_says_why() {
        let d = minimized_thread();
        let hidden: Vec<(Option<bool>, Option<&str>)> = d
            .threads
            .iter()
            .flat_map(|t| &t.comments)
            .filter(|c| c.minimized == Some(true))
            .map(|c| (c.minimized, c.minimized_reason.as_deref()))
            .collect();
        assert_eq!(hidden, [(Some(true), Some("RESOLVED"))]);
        assert!(
            d.threads
                .iter()
                .flat_map(|t| &t.comments)
                .all(|c| c.minimized.is_some())
        );
    }

    /// NEX-263: a real answer (kyverno/kyverno#18298, 2026-11-02, open):
    /// its first reviews oldest first with their kinds and times, the
    /// host's count, and no end yet. An answer from before has no life.
    #[test]
    fn the_life_line_facts_are_read() {
        let d = record(include_str!(
            "../tests/fixtures/pr_detail_kyverno_18298_life.json"
        ));
        let life = d.life.expect("asked");
        assert_eq!((life.merged_at_ms, life.closed_at_ms), (None, None));
        assert_eq!(life.reviews_total, 2);
        let got: Vec<(&str, gic_proto::AuthorKind, bool)> = life
            .reviews
            .iter()
            .map(|r| (r.state.as_str(), r.author_kind, r.submitted_at_ms.is_some()))
            .collect();
        assert_eq!(
            got,
            [
                ("APPROVED", gic_proto::AuthorKind::Bot, true),
                ("CHANGES_REQUESTED", gic_proto::AuthorKind::Bot, true),
            ]
        );
        let old = record(include_str!("../tests/fixtures/pr_detail_cli_14474.json"));
        assert_eq!(old.life, None, "not asked");
    }

    /// NEX-384: real answers cut to the journey's fields (2026-11-14, all
    /// merged), each through the detail's mapping and `journey::of`.
    mod journey {
        use super::*;
        use gic_core::journey::{self, Kind, State, Why};
        use gic_proto::AuthorKind;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Cut {
            created_at: String,
            is_draft: bool,
            merged_at: Option<String>,
            closed_at: Option<String>,
            author: Option<Author>,
            review_history: Page<GqlReview>,
            journey: Option<GqlJourney>,
            approvals: Option<Page<GqlReview>>,
            merged_by: Option<Author>,
        }

        fn at(t: &str) -> i64 {
            parse_ms(t).unwrap()
        }

        /// The journey of a cut answer, as the PR view and `pr status`
        /// make it: no landing read (CI and release are not read).
        fn of(fixture: &str) -> journey::Journey {
            let v: serde_json::Value = serde_json::from_str(fixture).unwrap();
            let cut: Cut = serde_json::from_value(v["data"]["repository"]["pullRequest"].clone())
                .expect("the journey's fields");
            let life = gic_core::life::Life {
                merged_at_ms: cut.merged_at.as_deref().map(at),
                closed_at_ms: cut.closed_at.as_deref().map(at),
                reviews_total: cut.review_history.total_count,
                reviews: cut
                    .review_history
                    .nodes
                    .into_iter()
                    .flatten()
                    .map(review)
                    .collect(),
                journey: journey_facts(cut.is_draft, cut.journey, cut.approvals, cut.merged_by)
                    .unwrap(),
            };
            let author = cut.author.map(|a| a.login);
            journey::of(&journey::Input {
                merged_at_ms: None,
                created_at_ms: at(&cut.created_at),
                state: PrState::Merged,
                author: author.as_deref(),
                life: Some(&life),
                landing: None,
                base: None,
                now_ms: at("2026-11-14T00:00:00Z"),
            })
        }

        fn when(j: &journey::Journey, kind: Kind) -> (State, Option<i64>, Option<Kind>) {
            let s = j.stage(kind);
            (s.state, s.at_ms, s.wait.map(|w| w.from))
        }

        /// cli/cli#14181: opened as a draft, ready 2m40s later; a bot's
        /// review after the person's is no note; merged by its author.
        #[test]
        fn a_draft_made_ready() {
            let j = of(include_str!("../tests/fixtures/pr_journey_cli_14181.json"));
            let opened = at("2026-08-18T05:53:49Z");
            assert_eq!(
                when(&j, Kind::Ready),
                (
                    State::Done,
                    Some(at("2026-08-18T05:56:29Z")),
                    Some(Kind::Opened)
                )
            );
            assert_eq!(
                j.drafts.unwrap().draft_ms,
                at("2026-08-18T05:56:29Z") - opened
            );
            assert!(j.drafts.unwrap().opened_as_draft);
            assert_eq!(
                when(&j, Kind::FirstReview),
                (
                    State::Done,
                    Some(at("2026-08-18T05:57:15Z")),
                    Some(Kind::Ready)
                )
            );
            assert_eq!(j.bot_review_at_ms, None, "the bot came after");
            assert_eq!(
                when(&j, Kind::Approved),
                (
                    State::Done,
                    Some(at("2026-08-20T11:40:50Z")),
                    Some(Kind::FirstReview)
                )
            );
            assert_eq!(when(&j, Kind::Queued).0, State::None);
            assert_eq!(
                when(&j, Kind::Merged),
                (
                    State::Done,
                    Some(at("2026-08-25T21:29:58Z")),
                    Some(Kind::Approved)
                )
            );
            let by = j.merged_by.clone().unwrap();
            assert_eq!((by.login.as_str(), by.kind), ("BagToad", AuthorKind::User));
            assert_eq!(when(&j, Kind::CiOnBase).0, State::Unknown(Why::NotRead));
        }

        /// bevyengine/bevy#23491: queued, then removed with the reason
        /// `merged` when the queue merged it: no removal. Queue time is
        /// the wait to the merge.
        #[test]
        fn a_queue_merge_is_no_removal() {
            let j = of(include_str!("../tests/fixtures/pr_journey_bevy_23491.json"));
            assert_eq!(
                (j.queue_entries, j.removals.clone()),
                (Some(1), Some(vec![]))
            );
            assert_eq!(
                when(&j, Kind::Queued),
                (
                    State::Done,
                    Some(at("2026-10-06T06:34:40Z")),
                    Some(Kind::Approved)
                )
            );
            let merged = j.stage(Kind::Merged);
            assert_eq!(merged.at_ms, Some(at("2026-10-06T07:10:12Z")));
            assert_eq!(
                merged.wait.map(|w| (w.from, w.ms)),
                Some((Kind::Queued, 35 * 60_000 + 32_000))
            );
            assert_eq!(when(&j, Kind::Approved).1, Some(at("2026-04-08T11:24:50Z")));
        }

        /// kubernetes/kubernetes#137050: approved by prow labels, so no
        /// GitHub approval ("none", never "not approved"); never a draft;
        /// merged by a bot.
        #[test]
        fn a_label_approval_is_no_github_approval() {
            let j = of(include_str!("../tests/fixtures/pr_journey_k8s_137050.json"));
            assert_eq!(when(&j, Kind::Approved), (State::None, None, None));
            assert_eq!(when(&j, Kind::Ready).0, State::None, "opened ready");
            assert_eq!(j.drafts.unwrap().draft_ms, 0);
            assert_eq!(
                when(&j, Kind::FirstReview).1,
                Some(at("2026-02-20T00:23:55Z"))
            );
            let by = j.merged_by.clone().unwrap();
            assert_eq!(
                (by.login.as_str(), by.kind),
                ("kubernetes-prow", AuthorKind::Bot)
            );
        }

        /// oven-sh/bun#36087: 355 reviews, the read holds 50. A bot
        /// reviewed 2 minutes in; the first person 2 days later: that
        /// is the first review, the bot's a note.
        #[test]
        fn a_bot_review_is_a_note() {
            let j = of(include_str!("../tests/fixtures/pr_journey_bun_36087.json"));
            assert_eq!(
                when(&j, Kind::FirstReview),
                (
                    State::Done,
                    Some(at("2026-07-29T11:48:16Z")),
                    Some(Kind::Opened)
                )
            );
            assert_eq!(j.bot_review_at_ms, Some(at("2026-07-27T10:28:26Z")));
            assert_eq!(when(&j, Kind::Approved).0, State::None);
        }

        /// rust-lang/rust#158734: a draft for 19 days; one GitHub
        /// approval (bors `r+` merges); merged by the `rust-bors` bot.
        #[test]
        fn a_bors_merge_names_the_bot() {
            let j = of(include_str!(
                "../tests/fixtures/pr_journey_rust_158734.json"
            ));
            assert_eq!(when(&j, Kind::Ready).1, Some(at("2026-07-22T08:42:22Z")));
            assert_eq!(
                when(&j, Kind::Approved),
                (
                    State::Done,
                    Some(at("2026-07-22T21:28:36Z")),
                    Some(Kind::FirstReview)
                )
            );
            let by = j.merged_by.clone().unwrap();
            assert_eq!((by.login.as_str(), by.kind), ("rust-bors", AuthorKind::Bot));
        }

        /// microsoft/vscode#348236: alexdima approved at 20:39:08; a push
        /// dismissed it, so GitHub's `reviews(states: [APPROVED])` holds
        /// only anthonykim1's at 23:00:15. The dismissal event keeps the
        /// first approval. Opened ready, back to draft once; one queue
        /// entry, 13m26s in the queue.
        #[test]
        fn a_dismissed_approval_is_the_first_approval() {
            let j = of(include_str!(
                "../tests/fixtures/pr_journey_vscode_348236.json"
            ));
            assert_eq!(
                when(&j, Kind::Approved),
                (
                    State::Done,
                    Some(at("2026-11-13T20:39:08Z")),
                    Some(Kind::FirstReview)
                )
            );
            assert_eq!(when(&j, Kind::Ready).0, State::None, "opened ready");
            let drafts = j.drafts.unwrap();
            assert_eq!((drafts.opened_as_draft, drafts.back_to_draft), (false, 1));
            assert_eq!(
                drafts.draft_ms,
                at("2026-11-13T22:52:44Z") - at("2026-11-13T21:47:38Z")
            );
            assert_eq!(j.queue_first_at_ms, Some(Some(at("2026-11-13T23:01:47Z"))));
            assert_eq!(
                j.in_queue_ms,
                Some(at("2026-11-13T23:15:13Z") - at("2026-11-13T23:01:47Z"))
            );
        }

        /// An event type gic does not know, or a time it cannot read,
        /// fails the read: nothing reaches the cache.
        #[test]
        fn an_event_gic_cannot_read_fails_the_read() {
            let page = |typename: &str, at: &str| GqlJourney {
                filtered_count: 1,
                nodes: vec![Some(GqlJourneyItem {
                    typename: typename.into(),
                    created_at: at.into(),
                    reason: None,
                    previous_review_state: None,
                    review: None,
                })],
            };
            let approvals = || {
                Some(Page {
                    total_count: 0,
                    nodes: vec![],
                })
            };
            assert!(
                journey_facts(
                    false,
                    Some(page("Other", "2026-01-01T00:00:00Z")),
                    approvals(),
                    None
                )
                .is_err()
            );
            assert!(
                journey_facts(
                    false,
                    Some(page("ReadyForReviewEvent", "soon")),
                    approvals(),
                    None
                )
                .is_err()
            );
            assert!(
                journey_facts(
                    false,
                    Some(page("ReadyForReviewEvent", "2026-01-01T00:00:00Z")),
                    None,
                    None
                )
                .is_err()
            );
            assert_eq!(
                journey_facts(false, None, None, None),
                Ok(None),
                "not asked"
            );
        }
    }

    /// NEX-383: a real answer cut to the life line's fields
    /// (rust-lang/rust#163731, 2026-11-14, merged). The author replied in
    /// threads 9 minutes after opening; the first other person reviewed
    /// almost 10 days later. That review is the first review.
    #[test]
    fn the_first_review_is_not_the_authors_own() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Cut {
            created_at: String,
            merged_at: Option<String>,
            author: Option<Author>,
            review_history: Page<GqlReview>,
        }
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/pr_life_rust_163731.json"))
                .unwrap();
        let cut: Cut = serde_json::from_value(v["data"]["repository"]["pullRequest"].clone())
            .expect("the life fields");
        let at = |t: &str| parse_ms(t).unwrap();
        let opened = at(&cut.created_at);
        let author = cut.author.map(|a| a.login);
        let life = gic_core::life::Life {
            merged_at_ms: cut.merged_at.as_deref().map(at),
            closed_at_ms: None,
            journey: None,
            reviews_total: cut.review_history.total_count,
            reviews: cut
                .review_history
                .nodes
                .into_iter()
                .flatten()
                .map(review)
                .collect(),
        };
        let first = gic_core::life::first_reviews(&life, author.as_deref());
        assert_eq!(
            first,
            gic_core::life::FirstReviews {
                person_at_ms: Some(at("2026-10-13T17:41:24Z")),
                bot_at_ms: None,
                complete: true,
            }
        );
        // The Journey line's first review (NEX-385) is the same one.
        let journey = gic_core::journey::of(&gic_core::journey::Input {
            merged_at_ms: None,
            created_at_ms: opened,
            state: gic_proto::PrState::Merged,
            author: author.as_deref(),
            life: Some(&life),
            landing: None,
            base: None,
            now_ms: at("2026-11-14T00:00:00Z"),
        });
        assert_eq!(
            journey.stage(gic_core::journey::Kind::FirstReview).at_ms,
            Some(at("2026-10-13T17:41:24Z")),
            "not the author's"
        );
    }

    /// An answer shape from before NEX-161: not asked, not "none".
    #[test]
    fn an_answer_without_them_says_not_asked() {
        let d = record(include_str!("../tests/fixtures/pr_detail_cli_14474.json"));
        assert_eq!(d.conversation, None);
        assert!(
            d.threads
                .iter()
                .flat_map(|t| &t.comments)
                .all(|c| c.minimized.is_none() && c.minimized_reason.is_none())
        );
    }

    #[tokio::test]
    async fn the_cache_gives_back_what_the_answer_said() {
        let d = conversation();
        let want = d.conversation.clone();
        assert!(want.is_some());
        let view = stored("conversation", d).await;
        assert_eq!(view.detail.unwrap().conversation, want);

        let d = minimized_thread();
        let mut want: Vec<_> = d.threads.iter().flat_map(|t| t.comments.clone()).collect();
        let view = stored("minimized-thread", d).await;
        let mut got: Vec<_> = view
            .detail
            .unwrap()
            .threads
            .into_iter()
            .flat_map(|t| t.comments)
            .collect();
        got.sort_by_key(|c| c.db_id);
        want.sort_by_key(|c| c.db_id);
        assert_eq!(got, want);
    }

    /// NEX-33: ratatui/ratatui#1997 (2026-10-23). Each thread names the
    /// commit its first comment was written on; stored and read back, 3
    /// of 12 name a commit a force push took out of the PR, so the tree
    /// puts them under their own node, never under another commit. A
    /// `null` stays "GitHub names none"; an answer from before NEX-33
    /// names nothing: not asked.
    #[tokio::test]
    async fn each_thread_names_its_commit_and_old_answers_say_not_asked() {
        use gic_core::xray::{Kind, Tree, Unknown};
        let text = include_str!("../tests/fixtures/pr_detail_ratatui_1997.json");
        let view = stored("thread-commits", record(text)).await;
        let d = view.detail.as_ref().unwrap();
        assert_eq!((d.threads.len(), d.thread_commits.len()), (12, 12));
        let list = {
            let answer = include_str!("../tests/fixtures/pr_commits_ratatui_1997.json");
            crate::commits::from_answer(answer, 7).unwrap()
        };
        let tree = Tree::build(
            &d.threads,
            &d.thread_commits,
            Some(&list),
            &Default::default(),
            Some(&list.head_oid),
            None,
        );
        let gone: Vec<(&Kind, usize, usize)> = tree
            .groups
            .iter()
            .filter(|g| matches!(g.kind, Kind::Gone(_)))
            .map(|g| (&g.kind, g.threads, g.open))
            .collect();
        assert_eq!(
            gone,
            [(
                &Kind::Gone("9428c2a438aad89269e7be3b8d254f57aca92dad".into()),
                3,
                0
            )]
        );
        let per_commit: Vec<usize> = tree.groups[..8].iter().map(|g| g.threads).collect();
        assert_eq!(per_commit, [0, 1, 4, 0, 0, 2, 2, 0]);
        assert_eq!((tree.threads, tree.open), (12, 4));

        let mut v: serde_json::Value = serde_json::from_str(text).unwrap();
        v["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["comments"]["nodes"]
            [0]["originalCommit"] = serde_json::Value::Null;
        let view = stored("thread-commit-null", record(&v.to_string())).await;
        let d = view.detail.as_ref().unwrap();
        assert_eq!(d.thread_commits.get("PRRT_kwDOI9DLB85VDSp3"), Some(&None));
        let tree = Tree::build(
            &d.threads,
            &d.thread_commits,
            Some(&list),
            &Default::default(),
            Some(&list.head_oid),
            None,
        );
        assert!(
            tree.groups
                .iter()
                .any(|g| g.kind == Kind::NotKnown(Unknown::NoCommit) && g.threads == 1)
        );

        let old = include_str!("../tests/fixtures/pr_detail_abacus_8074_open_threads.json");
        let view = stored("thread-commits-old", record(old)).await;
        let d = view.detail.as_ref().unwrap();
        assert!(!d.threads.is_empty(), "the fixture has threads");
        assert!(d.thread_commits.is_empty(), "not asked, never none");
    }

    /// NEX-199: a real answer from the write sandbox (private, test text
    /// only; saved 2026-10-21, after `gic pr resolve` on one thread).
    /// GitHub gives one permission for each direction. Stored and read
    /// back, the resolved thread can be unresolved and the open one
    /// resolved, each only that way.
    #[tokio::test]
    async fn a_stored_thread_keeps_the_permission_of_each_direction() {
        use gic_core::review::{WriteKind, thread_refusal};
        let d = record(include_str!(
            "../tests/fixtures/pr_detail_sandbox_9_resolved_thread.json"
        ));
        let view = stored("thread-permissions", d).await;
        let threads = &view.detail.as_ref().unwrap().threads;
        let find = |id: &str| threads.iter().find(|t| t.node_id == id).unwrap();
        let (resolved, open) = (find("PRRT_kwDOU-ySdc6ux9VE"), find("PRRT_kwDOU-ySdc6ux9SS"));
        let facts = |t: &gic_core::cache::ThreadRecord| {
            (t.is_resolved, t.viewer_can_resolve, t.viewer_can_unresolve)
        };
        assert_eq!(facts(resolved), (true, Some(false), Some(true)));
        assert_eq!(facts(open), (false, Some(true), Some(false)));
        assert_eq!(thread_refusal(WriteKind::Unresolve, resolved), None);
        assert_eq!(thread_refusal(WriteKind::Resolve, open), None);
        assert!(thread_refusal(WriteKind::Resolve, resolved).is_some());
        assert!(thread_refusal(WriteKind::Unresolve, open).is_some());
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;

    /// cli/cli#15152, read live on 2026-11-25 by `BY_NUMBER` (#676):
    /// the account had no pending review there, so GitHub gave an empty
    /// list. gic may not start a review to record one: the other cases
    /// change the real answer's values, in GitHub's shape
    /// (`PullRequestReview`: `id`, `createdAt`, `updatedAt`,
    /// `comments.totalCount`).
    fn answer() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../tests/fixtures/pr_detail_cli_15152_pending_asked.json"
        ))
        .unwrap()
    }

    fn read(v: &serde_json::Value) -> Result<PrDetailRecord> {
        let data: ByNumberData = serde_json::from_value(v["data"].clone()).unwrap();
        to_record(&Host::github_com(), data.into()).map(|r| r.0)
    }

    fn with_pending(nodes: serde_json::Value) -> serde_json::Value {
        let mut v = answer();
        v["data"]["repository"]["pullRequest"]["pendingReview"]["nodes"] = nodes;
        v
    }

    #[test]
    fn the_detail_reads_the_viewer_s_unsent_review() {
        assert_eq!(read(&answer()).unwrap().pending_review, Some(None), "none");

        let v = with_pending(serde_json::json!([{
            "id": "PRR_kwDODKw3uc7unsent",
            "createdAt": "2026-11-23T10:00:00Z",
            "updatedAt": "2026-11-24T09:30:00Z",
            "comments": { "totalCount": 3 }
        }]));
        assert_eq!(
            read(&v).unwrap().pending_review,
            Some(Some(gic_core::cache::PendingReviewRecord {
                id: "PRR_kwDODKw3uc7unsent".into(),
                comments: 3,
                created_at_ms: parse_ms("2026-11-23T10:00:00Z").unwrap(),
                updated_at_ms: parse_ms("2026-11-24T09:30:00Z").unwrap(),
            }))
        );

        // An answer without the field did not ask: not known, never none.
        let mut v = answer();
        v["data"]["repository"]["pullRequest"]
            .as_object_mut()
            .unwrap()
            .remove("pendingReview");
        assert_eq!(read(&v).unwrap().pending_review, None);
    }

    #[test]
    fn an_unsent_review_gic_cannot_read_fails_the_read() {
        let v = with_pending(serde_json::json!([{
            "id": "PRR_kwDODKw3uc7unsent",
            "createdAt": "yesterday",
            "updatedAt": "2026-11-24T09:30:00Z",
            "comments": { "totalCount": 3 }
        }]));
        assert!(read(&v).is_err());
    }
}
