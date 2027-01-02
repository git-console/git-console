//! GitHub's rollup of all checks on landed commits (NEX-333): check runs
//! of every app and commit statuses. The runs list holds only push and
//! merge-queue workflows; Buildkite (a status) and CodSpeed (an app) are
//! only here.
//!
//! Measured on oven-sh/bun, astral-sh/ruff and astral-sh/uv (2026-11-11):
//! the state of 100 commits costs 1 point and 0.8 to 2.7 s. Asked alone,
//! `statusCheckRollup { state }` counts the newest run of each check, as
//! the merge box (`ci.graphql`); never ask for `contexts` in the same
//! query. The contexts of 5 commits cost 1 point and 0.6 to 1.6 s; a uv
//! commit has up to 143, so they come in pages. `contexts(first: 100)`
//! on a history page of 100 commits failed with HTTP 504 after 11 s.
//! `checkRunCountsByState` and `statusContextCountsByState` of 100 commits
//! cost 1 point and 1 to 2 s (2027-01-02). They count older runs of a
//! check too. Against the checks by name of 833 failed rollups, "failed
//! and none cancelled" and "cancelled and none failed" were never wrong.
//! REST needs 2 to 3 requests per commit, and its combined `/status`
//! says "pending" with no status at all.

use gic_core::landed::{CommitCounts, Counted, RollupContext, RollupRead};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use gic_proto::is_oid;

/// Commits per state query.
pub const STATES_PER_QUERY: usize = 100;
/// Commits per contexts query.
pub const CONTEXTS_PER_QUERY: usize = 5;
/// Pages of 100 contexts read at most per commit.
pub const CONTEXT_PAGES: usize = 5;

/// One context, a check run or a commit status, by its type name.
const CONTEXT: &str = "__typename
  ... on CheckRun {
    databaseId name conclusion
    checkSuite { app { databaseId name } workflowRun { event workflow { name } } }
  }
  ... on StatusContext { context state }";

/// The query for the rollup state of `commits` commits: commit `i` is
/// `c{i}`.
pub(crate) fn states_query(commits: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..commits {
        vars.push(format!("$o{i}: GitObjectID!"));
        fields.push_str(&format!(
            "c{i}: object(oid: $o{i}) {{ ... on Commit {{ statusCheckRollup {{ state }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// The query for the number of checks by state of `commits` commits: 1
/// point and about 1 s for 100 commits, where the contexts of 5 cost that
/// (home-assistant/core, 2027-01-02).
pub(crate) fn counts_query(commits: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..commits {
        vars.push(format!("$o{i}: GitObjectID!"));
        fields.push_str(&format!(
            "c{i}: object(oid: $o{i}) {{ ... on Commit {{ statusCheckRollup {{ contexts(first: 1) {{ checkRunCountsByState {{ state count }} statusContextCountsByState {{ state count }} }} }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// The query for the first page of contexts of `commits` commits.
pub(crate) fn contexts_query(commits: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..commits {
        vars.push(format!("$o{i}: GitObjectID!"));
        fields.push_str(&format!(
            "c{i}: object(oid: $o{i}) {{ ... on Commit {{ id statusCheckRollup {{ contexts(first: 100) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {CONTEXT} }} }} }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// The next page of one commit's contexts, by the commit's node ID.
pub(crate) fn page_query() -> String {
    format!(
        "query ($id: ID!, $after: String!) {{ node(id: $id) {{ __typename ... on Commit {{ statusCheckRollup {{ contexts(first: 100, after: $after) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {CONTEXT} }} }} }} }} }} }}"
    )
}

#[derive(Debug, Deserialize)]
struct NodeData<T> {
    node: Option<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateCommit {
    /// Outer `None`: not a commit; inner `None`: no rollup, no checks.
    #[serde(default, deserialize_with = "crate::search::present")]
    status_check_rollup: Option<Option<State>>,
}

#[derive(Debug, Deserialize)]
struct State {
    state: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CountsCommit {
    status_check_rollup: Option<CountsRollup>,
}

#[derive(Debug, Deserialize)]
struct CountsRollup {
    contexts: Counts,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    /// `null`: no check run.
    check_run_counts_by_state: Option<Vec<StateCount>>,
    status_context_counts_by_state: Option<Vec<StateCount>>,
}

#[derive(Debug, Deserialize)]
struct StateCount {
    state: String,
    count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextsCommit {
    id: Option<String>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    contexts: Contexts,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    page_info: PageInfo,
    nodes: Vec<Option<Context>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        database_id: Option<u64>,
        name: String,
        conclusion: Option<String>,
        check_suite: Option<Suite>,
    },
    StatusContext {
        context: String,
        state: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    app: Option<App>,
    workflow_run: Option<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct App {
    database_id: Option<u64>,
    name: String,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    event: String,
    workflow: Option<Workflow>,
}

#[derive(Debug, Deserialize)]
struct Workflow {
    name: String,
}

impl Context {
    fn into_core(self) -> RollupContext {
        match self {
            Self::CheckRun {
                database_id,
                name,
                conclusion,
                check_suite,
            } => {
                let (app, run) = match check_suite {
                    Some(s) => (s.app, s.workflow_run),
                    None => (None, None),
                };
                RollupContext::Run {
                    id: database_id.unwrap_or(0),
                    name,
                    conclusion,
                    app_id: app
                        .as_ref()
                        .and_then(|a| a.database_id)
                        .filter(|id| *id > 0),
                    app: app.map(|a| a.name),
                    workflow: run
                        .as_ref()
                        .and_then(|r| r.workflow.as_ref())
                        .map(|w| w.name.clone()),
                    event: run.map(|r| r.event),
                }
            }
            Self::StatusContext { context, state } => RollupContext::Status { context, state },
        }
    }
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("rollup answer is missing or has an invalid {what}"),
    }
}

fn gone() -> Error {
    Error::NotFound {
        what: "the repository (deleted, or not visible to this token)".into(),
    }
}

/// The values of a query over `oids`: the repo and `o{i}` per commit.
fn values(repo_node_id: &str, oids: &[String]) -> Result<serde_json::Value> {
    let mut values = serde_json::Map::new();
    values.insert("id".into(), repo_node_id.into());
    for (i, oid) in oids.iter().enumerate() {
        if !is_oid(oid) {
            return Err(Error::Internal(
                "a landed commit is not an object ID".into(),
            ));
        }
        values.insert(format!("o{i}"), oid.as_str().into());
    }
    Ok(serde_json::Value::Object(values))
}

/// The rollup state of each commit. A commit GitHub does not find is
/// marked missing (NEX-356). A batch that fails after others were read ends the read with
/// what was read; its commits are asked at the next sync.
pub async fn states(
    client: &Client,
    repo_node_id: &str,
    oids: &[String],
) -> Result<Vec<RollupRead>> {
    let mut out = Vec::new();
    for chunk in oids.chunks(STATES_PER_QUERY) {
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &states_query(chunk.len()),
                values(repo_node_id, chunk)?,
            )
            .await;
        let repo = match answer {
            Ok(a) => a.data.node.ok_or_else(gone)?,
            Err(e) if !e.stops_all() && !out.is_empty() => return Ok(out),
            Err(e) => return Err(e),
        };
        for (i, oid) in chunk.iter().enumerate() {
            // NEX-356: `null` is GitHub's answer for a commit the repo
            // does not hold (no error with it, oven-sh/bun 2026-11-11).
            // An answer without the alias says nothing.
            let Some(v) = repo.get(&format!("c{i}")) else {
                continue;
            };
            if v.is_null() {
                out.push(RollupRead::missing(oid.clone()));
                continue;
            }
            let c: StateCommit =
                serde_json::from_value(v.clone()).map_err(|_| bad(client, "a rollup"))?;
            // Not a commit: no such commit either.
            let Some(rollup) = c.status_check_rollup else {
                out.push(RollupRead::missing(oid.clone()));
                continue;
            };
            out.push(RollupRead::found(oid.clone(), rollup.map(|r| r.state)));
        }
    }
    Ok(out)
}

/// What the counts of each commit's checks say of its failed rollup (rule
/// 120). A commit with no answer or no rollup is left out. A batch that
/// fails after others were read ends the read with what was read.
pub async fn counts(client: &Client, repo_node_id: &str, oids: &[String]) -> Result<CommitCounts> {
    let mut out = Vec::new();
    for chunk in oids.chunks(STATES_PER_QUERY) {
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &counts_query(chunk.len()),
                values(repo_node_id, chunk)?,
            )
            .await;
        let repo = match answer {
            Ok(a) => a.data.node.ok_or_else(gone)?,
            Err(e) if !e.stops_all() && !out.is_empty() => return Ok(out),
            Err(e) => return Err(e),
        };
        for (i, oid) in chunk.iter().enumerate() {
            let Some(v) = repo.get(&format!("c{i}")).filter(|v| !v.is_null()) else {
                continue;
            };
            let c: CountsCommit =
                serde_json::from_value(v.clone()).map_err(|_| bad(client, "check counts"))?;
            let Some(rollup) = c.status_check_rollup else {
                continue;
            };
            // The states that `landed::failing_checks` counts.
            let (mut failed, mut cancelled) = (0, 0);
            for s in rollup.contexts.check_run_counts_by_state.iter().flatten() {
                match s.state.as_str() {
                    "FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED" => {
                        failed += s.count;
                    }
                    "CANCELLED" => cancelled += s.count,
                    _ => {}
                }
            }
            for s in rollup
                .contexts
                .status_context_counts_by_state
                .iter()
                .flatten()
            {
                if matches!(s.state.as_str(), "FAILURE" | "ERROR") {
                    failed += s.count;
                }
            }
            out.push((oid.clone(), Counted::of(failed, cancelled)));
        }
    }
    Ok(out)
}

/// The contexts of each commit's rollup, up to `CONTEXT_PAGES` pages
/// each (past them, the ones read). A commit GitHub does not find, or
/// whose next page failed, is left out; one with no rollup has none. A
/// batch that fails after others were read ends the read with what was
/// read.
pub async fn contexts(
    client: &Client,
    repo_node_id: &str,
    oids: &[String],
) -> Result<gic_core::landed::CommitContexts> {
    let mut out = Vec::new();
    for chunk in oids.chunks(CONTEXTS_PER_QUERY) {
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &contexts_query(chunk.len()),
                values(repo_node_id, chunk)?,
            )
            .await;
        let repo = match answer {
            Ok(a) => a.data.node.ok_or_else(gone)?,
            Err(e) if !e.stops_all() && !out.is_empty() => return Ok(out),
            Err(e) => return Err(e),
        };
        'commits: for (i, oid) in chunk.iter().enumerate() {
            let Some(v) = repo.get(&format!("c{i}")).filter(|v| !v.is_null()) else {
                continue;
            };
            let c: ContextsCommit =
                serde_json::from_value(v.clone()).map_err(|_| bad(client, "rollup contexts"))?;
            let Some(id) = c.id else {
                continue;
            };
            let Some(rollup) = c.status_check_rollup else {
                out.push((oid.clone(), Vec::new()));
                continue;
            };
            let mut found: Vec<RollupContext> = Vec::new();
            let mut page = rollup.contexts;
            let mut pages = 1;
            loop {
                // A check this token may not read (#1067): a part is not
                // the list.
                if page.nodes.iter().any(Option::is_none) {
                    continue 'commits;
                }
                found.extend(page.nodes.into_iter().flatten().map(Context::into_core));
                let next = match (page.page_info.has_next_page, page.page_info.end_cursor) {
                    (true, Some(after)) if pages < CONTEXT_PAGES => after,
                    _ => break,
                };
                let answer = client
                    .graphql::<NodeData<ContextsCommit>>(
                        &page_query(),
                        serde_json::json!({ "id": id, "after": next }),
                    )
                    .await;
                page = match answer {
                    Ok(a) => match a.data.node.and_then(|n| n.status_check_rollup) {
                        Some(r) => r.contexts,
                        None => break,
                    },
                    Err(e) if e.stops_all() => return Err(e),
                    // A part is not the list (review of #497): the commit
                    // is left out, and its names are asked again later.
                    Err(e) => {
                        tracing::warn!(
                            code = e.code().as_str(),
                            "rollup contexts after page {pages}: {}",
                            e.log_text()
                        );
                        continue 'commits;
                    }
                };
                pages += 1;
            }
            out.push((oid.clone(), found));
        }
    }
    Ok(out)
}

/// The query for a branch's tip (NEX-386): its first parents, 4 deep
/// (`origin::LOOK_BACK` with the tip), and the first page of its
/// rollup's contexts. Measured 2026-11-14 on cli/cli, rust-lang/rust,
/// kubernetes/kubernetes, bevyengine/bevy and oven-sh/bun: 1 point each.
/// A PR's `baseRefOid` is not the tip now: it is the base at the PR's
/// last update (months old on idle cli/cli PRs).
pub(crate) fn tip_query() -> String {
    format!(
        "query ($id: ID!, $ref: String!) {{ node(id: $id) {{ __typename ... on Repository {{ ref(qualifiedName: $ref) {{ target {{ __typename ... on Commit {{ id oid committedDate parents(first: 1) {{ nodes {{ oid parents(first: 1) {{ nodes {{ oid parents(first: 1) {{ nodes {{ oid parents(first: 1) {{ nodes {{ oid }} }} }} }} }} }} }} }} statusCheckRollup {{ contexts(first: 100) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {CONTEXT} }} }} }} }} }} }} }} }} }}"
    )
}

#[derive(Debug, Deserialize)]
struct TipRepo {
    #[serde(rename = "__typename")]
    typename: String,
    #[serde(rename = "ref")]
    branch: Option<TipRef>,
}

#[derive(Debug, Deserialize)]
struct TipRef {
    target: Option<TipCommit>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TipCommit {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    oid: Option<String>,
    committed_date: Option<String>,
    parents: Option<Parents>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Parents {
    nodes: Vec<Option<Parent>>,
}

#[derive(Debug, Deserialize)]
struct Parent {
    oid: String,
    parents: Option<Parents>,
}

/// The tip of `branch` now, its first parents and its contexts, up to
/// `CONTEXT_PAGES` pages. A later page that fails, or a page past them,
/// leaves the contexts not complete; a rate limit or a refused token
/// fails the read. `None`: no such branch.
pub async fn branch_tip(
    client: &Client,
    repo_node_id: &str,
    branch: &str,
) -> Result<Option<gic_core::origin::BranchTip>> {
    if branch.is_empty() {
        return Err(Error::Internal("an empty branch name".into()));
    }
    let answer = client
        .graphql::<NodeData<TipRepo>>(
            &tip_query(),
            serde_json::json!({ "id": repo_node_id, "ref": format!("refs/heads/{branch}") }),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "repository"));
    }
    let Some(tip) = repo.branch.and_then(|b| b.target) else {
        return Ok(None);
    };
    if tip.typename != "Commit" {
        return Err(bad(client, "branch tip"));
    }
    let (Some(id), Some(oid)) = (tip.id, tip.oid.filter(|o| is_oid(o))) else {
        return Err(bad(client, "branch tip"));
    };
    let committed_at_ms = match tip.committed_date {
        Some(t) => Some(crate::time::parse_ms(&t).ok_or_else(|| bad(client, "commit time"))?),
        None => None,
    };
    let mut parents = Vec::new();
    let mut next = tip.parents;
    while let Some(p) = next.and_then(|p| p.nodes.into_iter().flatten().next()) {
        if !is_oid(&p.oid) {
            return Err(bad(client, "parent"));
        }
        parents.push(p.oid);
        next = p.parents;
    }
    let mut contexts = Vec::new();
    let mut complete = true;
    if let Some(rollup) = tip.status_check_rollup {
        let mut page = rollup.contexts;
        let mut pages = 1;
        loop {
            // A check this token may not read (#1067).
            complete &= page.nodes.iter().all(Option::is_some);
            contexts.extend(page.nodes.into_iter().flatten().map(Context::into_core));
            let after = match (page.page_info.has_next_page, page.page_info.end_cursor) {
                (false, _) => break,
                (true, Some(after)) if pages < CONTEXT_PAGES => after,
                (true, _) => {
                    complete = false;
                    break;
                }
            };
            let answer = client
                .graphql::<NodeData<ContextsCommit>>(
                    &page_query(),
                    serde_json::json!({ "id": id, "after": after }),
                )
                .await;
            page = match answer {
                Ok(a) => match a.data.node.and_then(|n| n.status_check_rollup) {
                    Some(r) => r.contexts,
                    None => {
                        complete = false;
                        break;
                    }
                },
                Err(e) if e.stops_all() => return Err(e),
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "base tip contexts after page {pages}: {}",
                        e.log_text()
                    );
                    complete = false;
                    break;
                }
            };
            pages += 1;
        }
    }
    Ok(Some(gic_core::origin::BranchTip {
        oid,
        committed_at_ms,
        parents,
        contexts,
        complete,
    }))
}
