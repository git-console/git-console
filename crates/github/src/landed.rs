//! What landed on a repo's default branch (NEX-50): its history, the PRs
//! merged into it, and the Actions runs on its commits.
//!
//! Measured on cli/cli, rust-analyzer and next.js (2026-09-26): a history
//! page of 100 commits costs 1 point; the merged-PR list 1 point per page.
//! Check suites per commit are not used: issue and comment workflows add
//! dozens of suites to a commit, and a 100-commit query with them failed
//! with HTTP 502. The REST runs list filters by event on the host.
//!
//! Releases (NEX-65), measured on neovim and cli/cli (2026-09-26): a page
//! of releases or tags costs 1 point. The activity feed has no tag events,
//! so the list is polled. A merge base comes from REST compare
//! `tip...tag`: the reverse order (`tag...tip`) lists the files of every
//! change since the tag (835 KB on cli/cli against 10 KB).

use std::collections::HashMap;

use gic_core::events::{PrRead, PushPr, PushPrs, PushToRead};
use gic_core::landed::{
    BranchPoints, ClosesRead, CommitPr, HistoryPage, MainCommit, MainHistory, Merge, MergedPr,
    MergedPrs, PrCloses, PrFacts, PrLink, PrSize, RepoNow, RunsPage, Tag, TagList, TagSource,
    WorkflowRun,
};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::{Client, Conditional};
use crate::time::{format_ms, parse_ms};
use gic_proto::is_oid;

/// 1 point per page. The bodies are for revert links (NEX-69): same cost,
/// about 5 times the bytes (59 KB for 100 cli/cli commits). The commit
/// time tells a walk below the tip when to stop (NEX-175).
pub const HISTORY: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      nameWithOwner isPrivate
      defaultBranchRef {
        name
        target {
          ... on Commit {
            oid
            history(first: 100, after: $after) {
              pageInfo { hasNextPage endCursor }
              nodes {
                oid committedDate messageHeadline messageBody
                parents(first: 2) { nodes { oid messageBody } }
                author { user { login } }
              }
            }
          }
        }
      }
    }
  }
}";

/// The default branch and its tip's commit time alone (#908), for a repo
/// with no landing to map: no history page.
pub const DEFAULT_TIP: &str = "query ($id: ID!) {
  node(id: $id) {
    __typename
    ... on Repository {
      nameWithOwner isPrivate
      defaultBranchRef {
        name
        target { __typename ... on Commit { oid committedDate } }
      }
    }
  }
}";

/// The same page from a stored commit down (NEX-175): 1 point, about
/// 1.3 s and 200 KB a page on microsoft/vscode (2026-10-10).
pub const HISTORY_FROM: &str = "query ($id: ID!, $oid: GitObjectID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      object(oid: $oid) {
        __typename
        ... on Commit {
          history(first: 100, after: $after) {
            pageInfo { hasNextPage endCursor }
            nodes {
              oid committedDate messageHeadline messageBody
              parents(first: 2) { nodes { oid messageBody } }
              author { user { login } }
            }
          }
        }
      }
    }
  }
}";

/// The IDs of a commit's newest 100 ancestors (founder report
/// 2026-11-06): 1 point, about 0.5 s and 5.5 KB on cli/cli
/// (2026-11-06).
pub const ANCESTORS: &str = "query ($id: ID!, $oid: GitObjectID!) {
  node(id: $id) {
    __typename
    ... on Repository {
      object(oid: $oid) {
        __typename
        ... on Commit { history(first: 100) { nodes { oid } } }
      }
    }
  }
}";

/// A merged PR's last reviews by state, for "a person reviewed it"
/// (#676): `states` leaves out a pending review. `last`: a bot reviews
/// first and a person approves last, so the last page holds a person most
/// often (8 public repos, 400 merged PRs, 2026-11-26: 4 of them more
/// reviews than the page and no person in it, against 14 with `first`).
/// `latestReviews` is cheaper but leaves out some people's reviews
/// (cli/cli#15141, kyverno/kyverno#18707). It costs no point; a page of
/// 50 PRs took about 0.6 s more (cli/cli, median of 6).
macro_rules! reviews {
    () => {
        "reviews(last: 10, states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]) { totalCount nodes { author { __typename login } } }"
    };
}

/// A PR's merge (rule 119): it costs no point.
macro_rules! merge {
    () => {
        "mergedAt mergedBy { __typename login ... on User { databaseId } ... on Bot { databaseId } } "
    };
}

/// PRs merged in a time window (NEX-175): 1 point and about 0.8 s per
/// page of 50 on microsoft/vscode, where `merged_prs` (newest updated
/// first) does not reach landings two weeks old.
pub const MERGED_SEARCH: &str = concat!(
    "query ($q: String!, $after: String) {
  search(type: ISSUE, query: $q, first: 50, after: $after) {
    pageInfo { hasNextPage endCursor }
    nodes {
      __typename
      ... on PullRequest { number baseRefName mergeCommit { oid } title author { __typename login } authorAssociation
        ",
    merge!(),
    reviews!(),
    " }
    }
  }
}"
);

/// 1 point per page. Title and author cost no point and no time
/// (NEX-162, cli/cli, 2026-10-06); the size fields cost no point but up
/// to 2 s a page, so `merged_pr_sizes` reads them after the landings.
pub const MERGED: &str = concat!(
    "query ($id: ID!, $branch: String!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      pullRequests(states: MERGED, baseRefName: $branch, first: 50, after: $after,
                   orderBy: { field: UPDATED_AT, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes { number updatedAt mergeCommit { oid } title author { __typename login } authorAssociation
          ",
    reviews!(),
    " }
      }
    }
  }
}"
);

/// 1 point per page. The newest tags by commit time say whether the repo
/// ships by plain tags beside its releases (`landed::bare_tag`, #1016).
pub const RELEASES: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      releases(first: 50, after: $after, orderBy: { field: CREATED_AT, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes { tagName isDraft isPrerelease isLatest createdAt publishedAt tagCommit { oid } }
      }
      refs(refPrefix: \"refs/tags/\", first: 20,
           orderBy: { field: TAG_COMMIT_DATE, direction: DESC }) {
        totalCount
        nodes {
          name
          target {
            __typename
            ... on Commit { oid committedDate }
            ... on Tag { target { __typename ... on Commit { oid committedDate } } }
          }
        }
      }
    }
  }
}";

/// 1 point per page.
pub const TAGS: &str = "query ($id: ID!, $after: String) {
  node(id: $id) {
    __typename
    ... on Repository {
      refs(refPrefix: \"refs/tags/\", first: 100, after: $after,
           orderBy: { field: TAG_COMMIT_DATE, direction: DESC }) {
        pageInfo { hasNextPage endCursor }
        nodes {
          name
          target {
            __typename
            ... on Commit { oid committedDate }
            ... on Tag { target { __typename ... on Commit { oid committedDate } } }
          }
        }
      }
    }
  }
}";

/// Release and tag pages read at most.
const TAG_PAGES: usize = 4;
/// The same for the first release of one old PR (#42): 500 releases, or
/// 1,000 tags.
const OLD_PAGES: usize = 10;

/// The query that asks whether each of `tags` releases, and the default
/// branch, holds the commit `$oid` (#42, `holders`): GitHub's status of a
/// compare with it. A tag's name is a variable, as in `points_query`. 1
/// point; 1 to 3 s for 25 releases (2027-01-02).
pub(crate) fn holders_query(tags: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned(), "$oid: String!".to_owned()];
    let mut fields =
        String::from("branch: defaultBranchRef { compare(headRef: $oid) { status } }\n");
    for i in 0..tags {
        vars.push(format!("$t{i}: String!"));
        fields.push_str(&format!(
            "r{i}: ref(qualifiedName: $t{i}) {{ compare(headRef: $oid) {{ status }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ __typename ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// The query that reads the branch points of `tags` releases (#879,
/// `branch_points`): how many commits the branch tip `$tip` has, and how
/// many of them are dated up to `$until` (`history(until:)`); and for tag
/// `i`, as `r{i}`, by its ref (`refs/tags/<name>`, a variable: host text
/// never goes into the query), GitHub's `aheadBy` of a compare with the
/// tip: the tip's commits the tag does not hold. `$head` is the tip's oid
/// again, as the string `compare` takes. 1 point; about 1 s for 7
/// releases and 1.6 to 1.8 s for 25 (2026-12-08).
pub(crate) fn points_query(tags: usize) -> String {
    let mut vars = [
        "$id: ID!",
        "$tip: GitObjectID!",
        "$head: String!",
        "$until: GitTimestamp!",
    ]
    .map(String::from)
    .to_vec();
    let mut fields = String::from(
        "tip: object(oid: $tip) { __typename ... on Commit {\n\
         all: history(first: 0) { totalCount }\n\
         before: history(first: 0, until: $until) { totalCount } } }\n",
    );
    for i in 0..tags {
        vars.push(format!("$t{i}: String!"));
        fields.push_str(&format!(
            "r{i}: ref(qualifiedName: $t{i}) {{ compare(headRef: $head) {{ aheadBy }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ __typename ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// Merged-PR pages read at most.
const MERGED_PAGES: usize = 10;
/// Search pages of merged PRs read at most: commits it does not match
/// fall back to `commit_prs`.
const SEARCH_PAGES: usize = 10;
/// Commits asked in one `commit_prs` query: `associatedPullRequests` is
/// the slow field (about 4 s for 50 commits on next.js). GitHub counts
/// one connection per commit and one per PR for its reviews (#676): 24
/// commits are 144, which costs 1 point; 25 are 150, which costs 2
/// (cli/cli, `rateLimit(dryRun: true)`, 2026-11-26).
pub const COMMITS_PER_QUERY: usize = 24;
/// Runs per page. GitHub builds the whole page before it compares the
/// ETag: a 304 of 100 runs took 2.4 to 2.9 s, of 1 run 0.6 s (bun, uv,
/// 2026-11-11). `exclude_pull_requests=true` makes it about 0.6 s
/// faster (median of 8, 21%); gic does not read the runs' PRs (NEX-338).
const RUNS_PER_PAGE: usize = 100;

#[derive(Debug, Deserialize)]
struct NodeData<T> {
    node: Option<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryRepo {
    #[serde(rename = "__typename")]
    typename: String,
    name_with_owner: Option<String>,
    is_private: Option<bool>,
    default_branch_ref: Option<BranchRef>,
}

#[derive(Debug, Deserialize)]
struct BranchRef {
    name: String,
    target: Option<Tip>,
}

#[derive(Debug, Deserialize)]
struct Tip {
    oid: Option<String>,
    history: Option<History>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TipRepo {
    #[serde(rename = "__typename")]
    typename: String,
    name_with_owner: Option<String>,
    is_private: Option<bool>,
    default_branch_ref: Option<TipRef>,
}

#[derive(Debug, Deserialize)]
struct TipRef {
    name: String,
    target: Option<TipCommit>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TipCommit {
    #[serde(rename = "__typename")]
    typename: String,
    oid: Option<String>,
    committed_date: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FromRepo {
    #[serde(rename = "__typename")]
    typename: String,
    object: Option<FromCommit>,
}

#[derive(Debug, Deserialize)]
struct AncestorsRepo {
    #[serde(rename = "__typename")]
    typename: String,
    object: Option<AncestorsCommit>,
}

#[derive(Debug, Deserialize)]
struct AncestorsCommit {
    #[serde(rename = "__typename")]
    typename: String,
    history: Option<Nodes<Oid>>,
}

#[derive(Debug, Deserialize)]
struct FromCommit {
    #[serde(rename = "__typename")]
    typename: String,
    history: Option<History>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    page_info: PageInfo,
    nodes: Vec<Option<HistoryCommit>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryCommit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    committed_date: Option<String>,
    message_headline: String,
    message_body: String,
    parents: Nodes<Parent>,
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parent {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    message_body: String,
}

#[derive(Debug, Deserialize)]
struct Author {
    user: Option<Login>,
}

#[derive(Debug, Clone, Deserialize)]
struct Login {
    login: String,
    /// `Bot` for an app, `User` for a person (NEX-237).
    #[serde(rename = "__typename")]
    typename: Option<String>,
}

/// Who merged a PR.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergedBy {
    #[serde(rename = "__typename")]
    typename: String,
    login: String,
    database_id: Option<u64>,
}

/// A PR's merge (rule 119). The login is as REST's events write it: an
/// app's ends in `[bot]`, which GraphQL leaves out.
fn merge(at: Option<String>, by: Option<MergedBy>) -> Option<Merge> {
    let at = at?;
    let at_ms = parse_ms(&at)?;
    let by_kind = crate::search::author_kind(by.as_ref().map(|b| b.typename.as_str()));
    let app = by_kind == gic_proto::AuthorKind::Bot;
    let by_db_id = by.as_ref().and_then(|b| b.database_id).filter(|id| *id > 0);
    Some(Merge {
        at,
        at_ms,
        by_login: by.map(|b| match app && !b.login.ends_with("[bot]") {
            true => format!("{}[bot]", b.login),
            false => b.login,
        }),
        by_db_id,
        by_kind,
    })
}

/// A PR's facts from the merged reads (NEX-162, NEX-262, #676).
fn facts(
    title: String,
    author: Option<Login>,
    association: Option<String>,
    reviews: Option<Reviews>,
) -> PrFacts {
    let author_kind =
        crate::search::author_kind(author.as_ref().and_then(|a| a.typename.as_deref()));
    let person_reviewed = person_reviewed(author.as_ref(), reviews.as_ref());
    PrFacts {
        title,
        author_login: author.map(|a| a.login),
        author_kind,
        author_association: association.filter(|a| !a.is_empty()),
        person_reviewed,
    }
}

/// A PR's last reviews (`reviews!`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reviews {
    total_count: u64,
    nodes: Vec<Option<Review>>,
}

#[derive(Debug, Clone, Deserialize)]
struct Review {
    author: Option<Login>,
}

/// A person reviewed the PR (#676): a person's review (`User`, as
/// `search::author_kind` types it) whose login is not the PR author's.
/// `Some(false)` only when the page holds every review and each one is a
/// bot's or the author's own. A page with fewer reviews than the total, a
/// review with no account or of another type, or a PR with no author
/// (no login to compare) is not known: never "no".
fn person_reviewed(author: Option<&Login>, reviews: Option<&Reviews>) -> Option<bool> {
    let reviews = reviews?;
    let mut known = u64::try_from(reviews.nodes.len()).ok()? == reviews.total_count;
    for review in &reviews.nodes {
        let Some(by) = review.as_ref().and_then(|r| r.author.as_ref()) else {
            known = false;
            continue;
        };
        match crate::search::author_kind(by.typename.as_deref()) {
            gic_proto::AuthorKind::Bot => {}
            gic_proto::AuthorKind::User => match author {
                Some(a) if a.login == by.login => {}
                Some(_) => return Some(true),
                None => known = false,
            },
            gic_proto::AuthorKind::Unknown => known = false,
        }
    }
    known.then_some(false)
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("landed answer is missing or has an invalid {what}"),
    }
}

fn gone() -> Error {
    Error::NotFound {
        what: "the repository (deleted, or not visible to this token)".into(),
    }
}

/// The repo's name and visibility, when the answer has both.
fn repo_now(name: Option<String>, private: Option<bool>) -> Option<RepoNow> {
    Some(RepoNow {
        full_name: name?,
        is_private: private?,
    })
}

pub async fn history(
    client: &Client,
    repo_node_id: &str,
    after: Option<String>,
    reverts: &crate::reverts::Memo,
) -> Result<MainHistory> {
    let answer = client
        .graphql::<NodeData<HistoryRepo>>(
            HISTORY,
            serde_json::json!({ "id": repo_node_id, "after": after }),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "type"));
    }
    let branch = repo
        .default_branch_ref
        .ok_or_else(|| bad(client, "default branch"))?;
    let tip = branch.target.ok_or_else(|| bad(client, "branch tip"))?;
    let oid = tip.oid.ok_or_else(|| bad(client, "branch tip"))?;
    let history = tip.history.ok_or_else(|| bad(client, "history"))?;
    let (mut page, open) = page(client, history)?;
    crate::reverts::settle(client, repo_node_id, reverts, &mut page.commits, open).await?;
    Ok(MainHistory {
        repo: repo_now(repo.name_with_owner, repo.is_private),
        branch: branch.name,
        tip: oid,
        commits: page.commits,
        next: page.next,
    })
}

/// The default branch and its tip's commit time (#908). `None`: the repo
/// has no default branch (an empty repo). A branch whose tip is no
/// commit, or an answer with no time, is an error: never a guessed time.
pub async fn default_tip(
    client: &Client,
    repo_node_id: &str,
) -> Result<Option<gic_core::landed::DefaultTip>> {
    let answer = client
        .graphql::<NodeData<TipRepo>>(DEFAULT_TIP, serde_json::json!({ "id": repo_node_id }))
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "type"));
    }
    let Some(branch) = repo.default_branch_ref else {
        return Ok(None);
    };
    let tip = branch.target.ok_or_else(|| bad(client, "branch tip"))?;
    if tip.typename != "Commit" || !tip.oid.as_deref().is_some_and(is_oid) {
        return Err(bad(client, "branch tip"));
    }
    let at = tip
        .committed_date
        .as_deref()
        .and_then(parse_ms)
        .ok_or_else(|| bad(client, "commit time"))?;
    Ok(Some(gic_core::landed::DefaultTip {
        repo: repo_now(repo.name_with_owner, repo.is_private),
        branch: branch.name,
        committed_at_ms: at,
    }))
}

/// One page of the history from `oid` down (NEX-175). `None`: the repo
/// has no such object.
pub async fn history_from(
    client: &Client,
    repo_node_id: &str,
    oid: &str,
    after: Option<String>,
    reverts: &crate::reverts::Memo,
) -> Result<Option<HistoryPage>> {
    if !is_oid(oid) {
        return Err(Error::Internal("a chain commit is not an object ID".into()));
    }
    let answer = client
        .graphql::<NodeData<FromRepo>>(
            HISTORY_FROM,
            serde_json::json!({ "id": repo_node_id, "oid": oid, "after": after }),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "type"));
    }
    let Some(object) = repo.object else {
        return Ok(None);
    };
    if object.typename != "Commit" {
        return Err(bad(client, "commit"));
    }
    let history = object.history.ok_or_else(|| bad(client, "history"))?;
    let (mut page, open) = page(client, history)?;
    crate::reverts::settle(client, repo_node_id, reverts, &mut page.commits, open).await?;
    Ok(Some(page))
}

/// `oid` and its newest ancestors, newest first. `None`: the repo has
/// no such object.
pub async fn ancestors(
    client: &Client,
    repo_node_id: &str,
    oid: &str,
) -> Result<Option<Vec<String>>> {
    if !is_oid(oid) {
        return Err(Error::Internal("ancestors of a non-commit".into()));
    }
    let answer = client
        .graphql::<NodeData<AncestorsRepo>>(
            ANCESTORS,
            serde_json::json!({ "id": repo_node_id, "oid": oid }),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.typename != "Repository" {
        return Err(bad(client, "type"));
    }
    let Some(object) = repo.object else {
        return Ok(None);
    };
    if object.typename != "Commit" {
        return Err(bad(client, "commit"));
    }
    let oids: Vec<String> = object
        .history
        .ok_or_else(|| bad(client, "history"))?
        .nodes
        .into_iter()
        .flatten()
        .map(|c| c.oid)
        .collect();
    if oids.first().map(String::as_str) != Some(oid) || !oids.iter().all(|o| is_oid(o)) {
        return Err(bad(client, "commit ID"));
    }
    Ok(Some(oids))
}

/// A page, and its commits whose message alone does not say what they
/// revert: `reverts::settle` asks.
fn page(client: &Client, h: History) -> Result<(HistoryPage, Vec<crate::reverts::Open>)> {
    let mut open = Vec::new();
    let commits = h
        .nodes
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(at, c)| {
            if !is_oid(&c.oid) {
                return Err(bad(client, "commit ID"));
            }
            let committed_at_ms = match c.committed_date {
                Some(t) => Some(parse_ms(&t).ok_or_else(|| bad(client, "commit time"))?),
                None => None,
            };
            let parents: Vec<Parent> = c.parents.nodes.into_iter().flatten().collect();
            // A merge's revert is on its merged branch tip (cli/cli#14462).
            let tip = parents.get(1).map_or("", |p| p.message_body.as_str());
            let reverts = match crate::reverts::read(at, &c.message_headline, &c.message_body, tip)
            {
                Ok(read) => read,
                Err(ask) => {
                    open.push(ask);
                    gic_core::landed::RevertRead::NotRead
                }
            };
            Ok(MainCommit {
                parent: parents.into_iter().next().map(|p| p.oid),
                reverts,
                oid: c.oid,
                headline: c.message_headline,
                author_login: c.author.and_then(|a| a.user).map(|u| u.login),
                committed_at_ms,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let next = match (h.page_info.has_next_page, h.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(c)) => Some(c),
        (true, None) => return Err(bad(client, "history cursor")),
    };
    Ok((HistoryPage { commits, next }, open))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergedRepo {
    pull_requests: Option<PrPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrPage {
    page_info: PageInfo,
    nodes: Vec<Option<PrNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    number: u64,
    updated_at: String,
    merge_commit: Option<Oid>,
    title: String,
    author: Option<Login>,
    /// Missing: not asked for.
    author_association: Option<String>,
    reviews: Option<Reviews>,
}

/// Merged PRs, newest updated first, until one was last updated before
/// `since_ms`: a PR's update time is never before its merge.
pub async fn merged(
    client: &Client,
    repo_node_id: &str,
    branch: &str,
    since_ms: i64,
) -> Result<MergedPrs> {
    let mut prs = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MERGED_PAGES {
        let answer = client
            .graphql::<NodeData<MergedRepo>>(
                MERGED,
                serde_json::json!({ "id": repo_node_id, "branch": branch, "after": after }),
            )
            .await?;
        let page = answer
            .data
            .node
            .ok_or_else(gone)?
            .pull_requests
            .ok_or_else(|| bad(client, "PR list"))?;
        let mut reached = false;
        for pr in page.nodes.into_iter().flatten() {
            let updated = parse_ms(&pr.updated_at).ok_or_else(|| bad(client, "PR time"))?;
            if updated < since_ms {
                reached = true;
                break;
            }
            if let Some(m) = pr.merge_commit {
                prs.push(MergedPr {
                    number: pr.number,
                    merge_oid: m.oid,
                    facts: facts(pr.title, pr.author, pr.author_association, pr.reviews),
                    merge: None,
                });
            }
        }
        if reached || !page.page_info.has_next_page {
            return Ok(MergedPrs {
                prs,
                complete: true,
            });
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "PR cursor"))?,
        );
    }
    Ok(MergedPrs {
        prs,
        complete: false,
    })
}

#[derive(Debug, Deserialize)]
struct SearchData {
    search: SearchPage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchPage {
    page_info: PageInfo,
    nodes: Vec<Option<SearchNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchNode {
    #[serde(rename = "__typename")]
    typename: String,
    number: Option<u64>,
    base_ref_name: Option<String>,
    merge_commit: Option<Oid>,
    title: Option<String>,
    author: Option<Login>,
    /// Missing: not asked for.
    author_association: Option<String>,
    merged_at: Option<String>,
    merged_by: Option<MergedBy>,
    reviews: Option<Reviews>,
}

/// A name the search query can hold as it is: a repo `owner/name` or a
/// branch. Anything else is not searched.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

/// PRs merged into `branch` of `full_name` from `from_ms` to `to_ms`, by
/// the host's search (NEX-175). Search results can lag and stop at 1,000:
/// the caller matches them on their merge commit and asks `commit_prs`
/// for the rest.
pub async fn merged_between(
    client: &Client,
    full_name: &str,
    branch: &str,
    from_ms: i64,
    to_ms: i64,
) -> Result<MergedPrs> {
    if !plain(full_name) || !plain(branch) || full_name.matches('/').count() != 1 {
        return Ok(MergedPrs {
            prs: Vec::new(),
            complete: false,
        });
    }
    let q = format!(
        "repo:{full_name} is:pr is:merged base:{branch} merged:{}..{}",
        format_ms(from_ms),
        format_ms(to_ms)
    );
    let mut prs = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..SEARCH_PAGES {
        let answer = client
            .graphql::<SearchData>(MERGED_SEARCH, serde_json::json!({ "q": q, "after": after }))
            .await?;
        let page = answer.data.search;
        for pr in page.nodes.into_iter().flatten() {
            if pr.typename != "PullRequest" || pr.base_ref_name.as_deref() != Some(branch) {
                continue;
            }
            let (Some(number), Some(m), Some(title)) = (pr.number, pr.merge_commit, pr.title)
            else {
                continue;
            };
            prs.push(MergedPr {
                number,
                merge_oid: m.oid,
                facts: facts(title, pr.author, pr.author_association, pr.reviews),
                merge: merge(pr.merged_at, pr.merged_by),
            });
        }
        if !page.page_info.has_next_page {
            return Ok(MergedPrs {
                prs,
                complete: true,
            });
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "search cursor"))?,
        );
    }
    Ok(MergedPrs {
        prs,
        complete: false,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Associated {
    associated_pull_requests: Option<Nodes<AssocPr>>,
    message: Option<String>,
    message_headline: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssocPr {
    number: u64,
    merged: bool,
    base_ref_name: String,
    merge_commit: Option<Oid>,
    title: String,
    author: Option<Login>,
    /// Missing: not asked for.
    author_association: Option<String>,
    merged_at: Option<String>,
    merged_by: Option<MergedBy>,
    reviews: Option<Reviews>,
}

/// The query for the PRs of `commits` commits: commit `i` is `c{i}`.
pub(crate) fn commit_prs_query(commits: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..commits {
        vars.push(format!("$o{i}: GitObjectID!"));
        fields.push_str(&format!(
            "c{i}: object(oid: $o{i}) {{ ... on Commit {{ message messageHeadline associatedPullRequests(first: 5) {{ nodes {{ number merged baseRefName mergeCommit {{ oid }} title author {{ __typename login }} authorAssociation {} {} }} }} }} }}\n",
            merge!(),
            reviews!()
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{ nameWithOwner\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// The merged PR of each commit, with its title and author: a PR merged
/// into `branch`, else a PR whose merge commit is the commit. A stacked PR
/// merges with the layer below as its base, yet its merge commit lands on
/// the branch (ratatui#2872, NEX-334). A commit with neither can have
/// closed its PR (`closed_prs`); else it was pushed directly. A commit the
/// host does not find is unknown. `mergeCommit`
/// costs no point and no time we could measure (25 astral-sh/ruff
/// commits, 8 runs each, 2026-11-10).
pub async fn commit_prs(
    client: &Client,
    repo_node_id: &str,
    branch: &str,
    oids: &[String],
) -> Result<Vec<CommitPr>> {
    let mut out = Vec::new();
    let mut named: Vec<Named> = Vec::new();
    for chunk in oids.chunks(COMMITS_PER_QUERY) {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, oid) in chunk.iter().enumerate() {
            if !is_oid(oid) {
                return Err(Error::Internal(
                    "a landed commit is not an object ID".into(),
                ));
            }
            values.insert(format!("o{i}"), oid.as_str().into());
        }
        let query = commit_prs_query(chunk.len());
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &query,
                serde_json::Value::Object(values),
            )
            .await?;
        let repo = answer.data.node.ok_or_else(gone)?;
        let name = repo.get("nameWithOwner").and_then(|n| n.as_str());
        for (i, oid) in chunk.iter().enumerate() {
            let mut message = (None, None);
            let (link, facts, merge) = match repo.get(&format!("c{i}")) {
                Some(serde_json::Value::Null) | None => (PrLink::Unknown, None, None),
                Some(v) => {
                    let a: Associated =
                        serde_json::from_value(v.clone()).map_err(|_| bad(client, "commit PRs"))?;
                    message = (a.message, a.message_headline);
                    let prs = a
                        .associated_pull_requests
                        .ok_or_else(|| bad(client, "commit PRs"))?;
                    let mut merged: Vec<AssocPr> = prs
                        .nodes
                        .into_iter()
                        .flatten()
                        .filter(|p| p.merged)
                        .collect();
                    let into_branch = merged.iter().position(|p| p.base_ref_name == branch);
                    let landed_here = || {
                        merged
                            .iter()
                            .position(|p| p.merge_commit.as_ref().is_some_and(|m| m.oid == *oid))
                    };
                    into_branch
                        .or_else(landed_here)
                        .map(|i| merged.swap_remove(i))
                        .map_or((PrLink::None, None, None), |p| {
                            let own = p.merge_commit.is_some_and(|m| m.oid == *oid);
                            (
                                PrLink::Pr(p.number),
                                Some(facts(p.title, p.author, p.author_association, p.reviews)),
                                merge(p.merged_at, p.merged_by).filter(|_| own),
                            )
                        })
                }
            };
            if link == PrLink::None {
                let (message, headline) = (message.0.unwrap_or_default(), message.1);
                let numbers = named_prs(&message, name.unwrap_or_default());
                if !numbers.is_empty() {
                    named.push(Named {
                        at: out.len(),
                        headline: headline.unwrap_or_default(),
                        numbers,
                    });
                }
            }
            out.push(CommitPr {
                oid: oid.clone(),
                link,
                facts,
                merge,
            });
        }
    }
    closed_prs(client, repo_node_id, &named, &mut out).await?;
    Ok(out)
}

/// A commit that the host links to no PR, and the numbers it names.
struct Named {
    /// Its place in the answer.
    at: usize,
    headline: String,
    numbers: Vec<u64>,
}

/// Links to PRs, and numbers it says it closes, read from one commit
/// message at most, from its end: there a message names its own PR
/// (`PR-URL: …`), under a changelog. A commit can close 18 issues
/// (nodejs/node `54be7cd`).
const NAMED_PER_COMMIT: usize = 25;

/// The issues and PRs of repo `name` that a commit message says it closes
/// (`Closes #12`, `Close GH-12`, `Fixes: owner/name#12`, `Resolved:
/// https://…/pull/12`), and the PRs of the repo it links to. Only a hint
/// of what to ask for: anyone can write a number.
fn named_prs(message: &str, name: &str) -> Vec<u64> {
    let (mut links, mut closes) = (Vec::new(), Vec::new());
    let mut closing = false;
    for word in message.split_whitespace() {
        let word = word.trim_start_matches(['(', '[', '<']);
        let url = in_repo(word, name);
        let link = url.and_then(|rest| rest.strip_prefix("pull/"));
        let found = match (url, word.rsplit_once('#')) {
            (Some(rest), _) => link.or_else(|| rest.strip_prefix("issues/").filter(|_| closing)),
            (None, Some((repo, rest))) if closing => {
                (repo.is_empty() || repo.eq_ignore_ascii_case(name)).then_some(rest)
            }
            _ => word.strip_prefix("GH-").filter(|_| closing),
        };
        let number = found.and_then(|rest| {
            let end = rest.find(|c: char| !c.is_ascii_digit());
            rest[..end.unwrap_or(rest.len())].parse::<u64>().ok()
        });
        let list = if link.is_some() {
            &mut links
        } else {
            &mut closes
        };
        if let Some(n) = number.filter(|n| i32::try_from(*n).is_ok() && *n > 0)
            && !list.contains(&n)
        {
            list.push(n);
        }
        closing = is_closing(word);
    }
    let last = |mut l: Vec<u64>| l.split_off(l.len().saturating_sub(NAMED_PER_COMMIT));
    let mut out = last(links);
    for n in last(closes) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// A URL's path after `/owner/name/`.
fn in_repo<'a>(word: &'a str, name: &str) -> Option<&'a str> {
    let path = word.strip_prefix("https://")?.split_once('/')?.1;
    let (repo, rest) = path.split_at_checked(name.len())?;
    (!name.is_empty() && repo.eq_ignore_ascii_case(name)).then_some(rest)?;
    rest.strip_prefix('/')
}

/// GitHub's closing keywords, with or without a colon, and the trailer that
/// Gerrit's GitHub bot writes (golang/go).
fn is_closing(word: &str) -> bool {
    const KEYWORDS: [&str; 10] = [
        "close",
        "closes",
        "closed",
        "fix",
        "fixes",
        "fixed",
        "resolve",
        "resolves",
        "resolved",
        "github-pull-request",
    ];
    let word = word.strip_suffix(':').unwrap_or(word);
    KEYWORDS.iter().any(|k| word.eq_ignore_ascii_case(k))
}

/// The query for what closed `prs` issues or PRs: number `i` is `p{i}`.
pub(crate) fn closed_prs_query(prs: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..prs {
        vars.push(format!("$n{i}: Int!"));
        fields.push_str(&format!(
            "p{i}: issueOrPullRequest(number: $n{i}) {{ ... on PullRequest {{ merged title author {{ __typename login }} authorAssociation {} commits(last: 50) {{ nodes {{ commit {{ messageHeadline }} }} }} timelineItems(last: 10, itemTypes: [CLOSED_EVENT]) {{ nodes {{ ... on ClosedEvent {{ closer {{ ... on Commit {{ oid }} }} }} }} }} }} }}\n",
            reviews!()
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// A PR and what closed it. An issue answers `{}`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedPr {
    merged: bool,
    title: String,
    author: Option<Login>,
    author_association: Option<String>,
    reviews: Option<Reviews>,
    commits: Nodes<PrCommit>,
    timeline_items: Nodes<ClosedEvent>,
}

#[derive(Debug, Deserialize)]
struct PrCommit {
    commit: Headline,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Headline {
    message_headline: String,
}

#[derive(Debug, Deserialize)]
struct ClosedEvent {
    /// `{}`: closed by a PR. `null`: by a person.
    closer: Option<Closer>,
}

#[derive(Debug, Deserialize)]
struct Closer {
    oid: Option<String>,
}

/// The PR of each commit that the host links to none: some projects land a PR
/// by a push of its commits (pytorch/pytorch, curl/curl, apache/spark), and
/// GitHub then links no PR to them. `named`: commits of `out` with the
/// numbers their messages name. Two facts of GitHub's make the link:
///
/// - the commit closed the PR;
/// - the PR holds a commit with this headline, or has it as its title:
///   only one commit of a push closes the PR (curl/curl#24664), and some
///   projects close it by hand (openssl/openssl, nodejs/node).
///
/// A commit that names a PR which did not merge, with neither, is unknown.
/// A merged PR has its own commit, so a mention of it alone says nothing.
async fn closed_prs(
    client: &Client,
    repo_node_id: &str,
    named: &[Named],
    out: &mut [CommitPr],
) -> Result<()> {
    let mut numbers: Vec<u64> = (named.iter().flat_map(|n| &n.numbers)).copied().collect();
    numbers.sort_unstable();
    numbers.dedup();
    let mut prs = HashMap::new();
    for batch in numbers.chunks(PRS_PER_QUERY) {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, n) in batch.iter().enumerate() {
            values.insert(format!("n{i}"), (*n).into());
        }
        // A number that is no issue and no PR is `null`, and the others
        // come with it. A fork's messages name its upstream's numbers.
        let answer = client
            .graphql_nodes::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &closed_prs_query(batch.len()),
                serde_json::Value::Object(values),
            )
            .await?;
        if let Some(d) = answer.denied.first() {
            return Err(d.error(client.host()));
        }
        let repo = answer.data.node.ok_or_else(gone)?;
        for (i, n) in batch.iter().enumerate() {
            let Some(v) = repo.get(&format!("p{i}")) else {
                continue;
            };
            if v.as_object().is_none_or(serde_json::Map::is_empty) {
                continue;
            }
            let p: ClosedPr =
                serde_json::from_value(v.clone()).map_err(|_| bad(client, "closed PRs"))?;
            prs.insert(*n, p);
        }
    }
    for Named {
        at,
        headline,
        numbers,
    } in named
    {
        let commit = &mut out[*at];
        let closed = |n: &&u64| {
            prs.get(*n).is_some_and(|p| {
                (p.timeline_items.nodes.iter().flatten())
                    .filter_map(|e| e.closer.as_ref()?.oid.as_deref())
                    .any(|oid| oid == commit.oid)
            })
        };
        let holds = |n: &&u64| {
            prs.get(*n).is_some_and(|p: &ClosedPr| {
                let commits = p.commits.nodes.iter().flatten();
                let mut headlines = commits.map(|c| &c.commit.message_headline);
                !headline.is_empty() && (p.title == *headline || headlines.any(|h| h == headline))
            })
        };
        let found = numbers.iter().find(closed);
        if let Some(n) = found.or_else(|| numbers.iter().find(holds)) {
            commit.link = PrLink::Pr(*n);
            commit.facts = prs.get(n).map(|p| {
                facts(
                    p.title.clone(),
                    p.author.clone(),
                    p.author_association.clone(),
                    p.reviews.clone(),
                )
            });
        } else if numbers
            .iter()
            .any(|n| prs.get(n).is_some_and(|p| !p.merged))
        {
            commit.link = PrLink::Unknown;
        }
    }
    Ok(())
}

/// PRs per size query: 1 point and about 1 s for 50 merged
/// PRs (cli/cli, 2026-11-05).
pub const PRS_PER_QUERY: usize = 50;

/// The query for the sizes of `prs` PRs: PR `i` is `p{i}`.
pub(crate) fn pr_sizes_query(prs: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..prs {
        vars.push(format!("$n{i}: Int!"));
        fields.push_str(&format!(
            "p{i}: pullRequest(number: $n{i}) {{ closed additions deletions changedFiles authorAssociation }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SizeNode {
    /// True for a merged PR too.
    closed: bool,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
    /// Missing: not asked for.
    author_association: Option<String>,
}

/// The size of each landed PR in `numbers`, and its author's tie to the
/// repo. An open PR has none: its size can still change. GitHub fails a whole
/// batch when one number is not a PR (`NOT_FOUND`, HTTP 200): such a
/// batch is read in halves, and a single number it cannot find has none.
pub async fn merged_pr_sizes(
    client: &Client,
    repo_node_id: &str,
    numbers: &[u64],
) -> Result<Vec<PrSize>> {
    let mut out = Vec::new();
    let mut todo: Vec<&[u64]> = numbers.chunks(PRS_PER_QUERY).rev().collect();
    while let Some(batch) = todo.pop() {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, n) in batch.iter().enumerate() {
            values.insert(format!("n{i}"), (*n).into());
        }
        let answer = client
            .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &pr_sizes_query(batch.len()),
                serde_json::Value::Object(values),
            )
            .await;
        let repo = match answer {
            Ok(a) => a.data.node.ok_or_else(gone)?,
            Err(Error::NotFound { .. }) if batch.len() > 1 => {
                let (a, b) = batch.split_at(batch.len() / 2);
                todo.extend([b, a]);
                continue;
            }
            Err(Error::NotFound { .. }) => {
                out.push(PrSize {
                    number: batch[0],
                    size: None,
                    author_association: None,
                });
                continue;
            }
            // What was read stays: one batch that fails again and
            // again must not keep every other PR of the repo without a
            // size (review of #423). Its PRs are asked at the next sync.
            Err(e) if !e.stops_all() && !out.is_empty() => return Ok(out),
            Err(e) => return Err(e),
        };
        for (i, n) in batch.iter().enumerate() {
            let (size, author_association) = match repo.get(&format!("p{i}")) {
                Some(serde_json::Value::Null) | None => (None, None),
                Some(v) => {
                    let p: SizeNode =
                        serde_json::from_value(v.clone()).map_err(|_| bad(client, "PR sizes"))?;
                    let size = match (p.closed, p.additions, p.deletions, p.changed_files) {
                        (true, Some(additions), Some(deletions), Some(changed_files)) => {
                            Some(gic_core::cache::Size {
                                additions,
                                deletions,
                                changed_files,
                            })
                        }
                        _ => None,
                    };
                    (size, p.author_association.filter(|a| !a.is_empty()))
                }
            };
            out.push(PrSize {
                number: *n,
                size,
                author_association,
            });
        }
    }
    Ok(out)
}

/// PRs per closing-links query (#613): 1 point and about 0.8 s for 50
/// merged PRs on cli/cli (2026-11-18; 100 also cost 1 point).
pub const CLOSES_PER_QUERY: usize = 50;

/// Issues read per PR: a PR that closes more says so (`more`).
pub const ISSUES_PER_PR: usize = 25;

/// The query for the closing links of `prs` PRs: PR `i` is `p{i}`.
pub(crate) fn pr_closes_query(prs: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..prs {
        vars.push(format!("$n{i}: Int!"));
        fields.push_str(&format!(
            "p{i}: pullRequest(number: $n{i}) {{ merged updatedAt \
             closingIssuesReferences(first: {ISSUES_PER_PR}) {{ totalCount \
             nodes {{ number repository {{ nameWithOwner }} }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosesNode {
    merged: bool,
    updated_at: String,
    closing_issues_references: ClosingRefs,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosingRefs {
    total_count: u64,
    /// `null`: an organization kept the issue from the token.
    nodes: Vec<Option<ClosingIssue>>,
}

#[derive(Debug, Deserialize)]
struct ClosingIssue {
    number: u64,
    repository: ClosingRepo,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosingRepo {
    name_with_owner: String,
}

/// One PR of a closing-links answer (`p{i}`), as `ClosesRead` takes it.
enum ClosesOf {
    Read(PrCloses),
    NotMerged(i64),
    Gone,
    /// An organization kept the PR itself from the token: nothing to
    /// store, no strike.
    Hidden,
    /// A shape gic cannot read: a strike.
    Bad,
}

/// PR `i` of an answer. `denied`: the paths an organization kept from the
/// token; one under `p{i}` makes its list `more` (NEX-63, NEX-400).
fn closes_of(
    repo: &serde_json::Map<String, serde_json::Value>,
    i: usize,
    number: u64,
    denied: &[Vec<serde_json::Value>],
) -> ClosesOf {
    let key = format!("p{i}");
    let under = denied
        .iter()
        .any(|p| p.get(1).and_then(serde_json::Value::as_str) == Some(key.as_str()));
    let p: ClosesNode = match repo.get(&key) {
        Some(serde_json::Value::Null) | None if under => return ClosesOf::Hidden,
        Some(serde_json::Value::Null) | None => return ClosesOf::Gone,
        Some(v) => match serde_json::from_value(v.clone()) {
            Ok(p) => p,
            Err(e) => {
                // The kind only: a serde message can quote host text.
                tracing::warn!(
                    "closing links of a PR: shape does not match: {:?}",
                    e.classify()
                );
                return ClosesOf::Bad;
            }
        },
    };
    let Some(updated_ms) = parse_ms(&p.updated_at) else {
        return ClosesOf::Bad;
    };
    if !p.merged {
        return ClosesOf::NotMerged(updated_ms);
    }
    let refs = p.closing_issues_references;
    let issues: Vec<(String, u64)> = refs
        .nodes
        .into_iter()
        .flatten()
        .map(|i| (i.repository.name_with_owner, i.number))
        .collect();
    ClosesOf::Read(PrCloses {
        number,
        updated_ms,
        more: under || refs.total_count > issues.len() as u64,
        issues,
    })
}

/// The issues each merged PR in `numbers` closes (#613), as
/// `merged_pr_sizes` reads sizes: `CLOSES_PER_QUERY` a query. A batch
/// GitHub fails for a number that is no PR (`NOT_FOUND`) is read in
/// halves, and that number alone is gone. An organization that keeps an
/// issue from the token (SAML, OAuth app restrictions) marks that PR
/// `more`, as the `:next` links read does (NEX-143). A PR that is not
/// merged or gone has no links to read. A PR of a shape gic cannot read,
/// or every PR of a query that fails for a reason the same query meets
/// again, takes a strike; the other queries still go. A network or
/// server failure ends the read with what was read. `Err`: a rate limit
/// or a refused token.
pub async fn merged_pr_closes(
    client: &Client,
    repo_node_id: &str,
    numbers: &[u64],
) -> Result<ClosesRead> {
    let mut out = ClosesRead::default();
    let mut todo: Vec<&[u64]> = numbers.chunks(CLOSES_PER_QUERY).rev().collect();
    while let Some(batch) = todo.pop() {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, n) in batch.iter().enumerate() {
            values.insert(format!("n{i}"), (*n).into());
        }
        let answer = client
            .graphql_partial::<NodeData<serde_json::Map<String, serde_json::Value>>>(
                &pr_closes_query(batch.len()),
                serde_json::Value::Object(values),
            )
            .await;
        let (repo, denied) = match answer {
            Ok(a) => (a.data.node.ok_or_else(gone)?, a.denied_paths),
            Err(Error::NotFound { .. }) if batch.len() > 1 => {
                let (a, b) = batch.split_at(batch.len() / 2);
                todo.extend([b, a]);
                continue;
            }
            Err(Error::NotFound { .. }) => {
                out.unreadable.push((batch[0], None));
                continue;
            }
            Err(e) if e.stops_all() => return Err(e),
            Err(e) if e.is_transient() || e.is_org_denial() => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "closing links: a query failed; its PRs wait: {}",
                    e.log_text()
                );
                return Ok(out);
            }
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "closing links: a query failed; a strike for its PRs: {}",
                    e.log_text()
                );
                out.failed.extend_from_slice(batch);
                continue;
            }
        };
        for (i, n) in batch.iter().enumerate() {
            match closes_of(&repo, i, *n, &denied) {
                ClosesOf::Read(c) => out.reads.push(c),
                ClosesOf::NotMerged(at) => out.unreadable.push((*n, Some(at))),
                ClosesOf::Gone => out.unreadable.push((*n, None)),
                ClosesOf::Hidden => {}
                ClosesOf::Bad => out.failed.push(*n),
            }
        }
    }
    Ok(out)
}

/// Pushed commits per PR query: 1 point and about 1.7 s for 50
/// (cli/cli, 2026-11-06). A repo where GitHub takes longer reads fewer
/// (`push_prs`): on oven-sh/bun a commit took about 0.4 s, and 50 timed
/// out in every sync (NEX-358).
pub const PUSHES_PER_QUERY: usize = 50;

/// PRs read per pushed commit. A commit in a stack is in every PR above
/// it (5 on cli/cli, 2026-11-06).
const PRS_PER_COMMIT: usize = 10;

/// The query for the PRs of `pushes` pushed commits: commit `i` is `c{i}`.
pub(crate) fn push_prs_query(pushes: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..pushes {
        vars.push(format!("$o{i}: GitObjectID!"));
        fields.push_str(&format!(
            "c{i}: object(oid: $o{i}) {{ ... on Commit {{ associatedPullRequests(first: {PRS_PER_COMMIT}) {{ nodes {{ number headRefName headRefOid isCrossRepository additions deletions changedFiles }} }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PushAssociated {
    associated_pull_requests: Option<Nodes<PushPrNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PushPrNode {
    number: u64,
    head_ref_name: String,
    head_ref_oid: String,
    is_cross_repository: bool,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
}

/// Failed queries one read of push PRs spends before it gives up
/// (review of #430). One bad push in a batch of 50 costs at most 7 while
/// the halves cut it out.
const MISSES_PER_READ: usize = 8;

/// Queries GitHub stopped as too slow (`TIMED_OUT`) that one read of
/// push PRs spends before it gives up (second review of #430): each
/// takes about 10 s.
const TIMEOUTS_PER_READ: usize = 3;

/// The PR of each push (founder report 2026-11-06), with its head and
/// size now. The branch's own PRs are read first (`branch_pr`, NEX-319):
/// the one PR that GitHub records with the pushed commit as a head. That
/// query is fast (NEX-367: 50 bun pushes in 2.9 s). Only for the pushes
/// it links to no PR, a second query asks GitHub for the PRs that hold
/// the commit (about 0.4 s per commit on oven-sh/bun, NEX-358): the one
/// from the pushed branch in this repo. A commit in a stack is in every
/// PR above it: the branch picks one. Two such PRs give none.
///
/// Pushes go in queries of `size`, in their order. A query that GitHub
/// stops as too slow makes `size` half that query's (NEX-358): the caller
/// keeps it for the repo, so the next read does not send it again. A new
/// query starts only while the read has spent less than `budget`; the
/// pushes not reached are in no list, and are read later (NEX-358).
///
/// What was read stays, whatever fails after it (review of #430). A batch
/// that fails is read in halves, down to one push, as `merged_pr_sizes`
/// does. Only a push that fails alone in its own query, for a reason
/// the same query meets again, is named in `failed` (second review of
/// #430). A rate limit or a refused token ends the read. So do a
/// transient failure (`Error::is_transient`) that the client already
/// tried again, a repo the host no longer shows, `MISSES_PER_READ`
/// failures and `TIMEOUTS_PER_READ` timeouts: the pushes not read then
/// are `held`, at no fault of their own.
pub async fn push_prs(
    client: &Client,
    repo_node_id: &str,
    pushes: &[PushToRead],
    budget: std::time::Duration,
    size: &mut usize,
) -> Result<PushPrs> {
    let began = std::time::Instant::now();
    let mut out = PushPrs::default();
    let (pushes, bad_oids): (Vec<&PushToRead>, Vec<&PushToRead>) =
        pushes.iter().partition(|p| is_oid(&p.oid));
    out.failed
        .extend(bad_oids.iter().map(|p| p.event_key.clone()));
    let (mut misses, mut timeouts, mut sent) = (0, 0, false);
    // Halves of a failed batch, read before the rest.
    let mut todo: Vec<&[&PushToRead]> = Vec::new();
    let mut rest: &[&PushToRead] = &pushes;
    loop {
        if sent && began.elapsed() >= budget {
            break;
        }
        let batch = match todo.pop() {
            Some(b) => b,
            None if rest.is_empty() => break,
            None => {
                let (b, r) = rest.split_at((*size).clamp(1, rest.len()));
                rest = r;
                b
            }
        };
        sent = true;
        let e = match push_prs_batch(client, repo_node_id, batch).await {
            Ok(Some(reads)) => {
                out.reads.extend(reads);
                continue;
            }
            // No batch can be read then.
            Ok(None) => {
                let left = todo.iter().flat_map(|b| b.iter()).chain(rest);
                out.held
                    .extend(batch.iter().chain(left).map(|p| p.event_key.clone()));
                out.error = Some(gone());
                break;
            }
            // Its organization keeps the whole repo: no batch can read.
            Err(e) if e.stops_all() || e.is_org_denial() => {
                out.error = Some(e);
                break;
            }
            Err(e) => e,
        };
        misses += 1;
        if crate::client::timed_out(&e) {
            timeouts += 1;
            *size = (*size).min(batch.len() / 2).max(1);
        }
        let transient = e.is_transient();
        // A push alone in its query failed for its own reason.
        let alone = batch.len() == 1 && !transient;
        if alone {
            out.failed.push(batch[0].event_key.clone());
        }
        if transient || misses >= MISSES_PER_READ || timeouts >= TIMEOUTS_PER_READ {
            let this = batch.iter().filter(|_| !alone);
            let left = todo.iter().flat_map(|b| b.iter()).chain(rest);
            out.held
                .extend(this.chain(left).map(|p| p.event_key.clone()));
            out.error = Some(e);
            break;
        }
        if !alone {
            let (a, b) = batch.split_at(batch.len() / 2);
            todo.extend([b, a]);
        }
        out.error = Some(e);
    }
    Ok(out)
}

/// One query of the branches' PRs, and one more by commit for the pushes
/// the branches link to no PR (NEX-367). `None`: the host does not show
/// the repo.
async fn push_prs_batch(
    client: &Client,
    repo_node_id: &str,
    batch: &[&PushToRead],
) -> Result<Option<Vec<PushPr>>> {
    let mut branches: Vec<&str> = batch.iter().map(|p| p.branch.as_str()).collect();
    branches.sort_unstable();
    branches.dedup();
    let Some(prs) = branch_prs(client, repo_node_id, &branches).await? else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(batch.len());
    // Pushes the branch rule links to no PR.
    let mut gaps = Vec::new();
    for (i, push) in batch.iter().enumerate() {
        let at = branches
            .binary_search(&push.branch.as_str())
            .map_err(|_| bad(client, "branch PRs"))?;
        let pr = match branch_pr(&prs[at], &push.oid) {
            Some(p) => Some(pr_read(
                client,
                p.number,
                &p.head_ref_oid,
                (p.additions, p.deletions, p.changed_files),
            )?),
            None => {
                gaps.push(i);
                None
            }
        };
        out.push(PushPr {
            event_key: push.event_key.clone(),
            pr,
        });
    }
    if gaps.is_empty() {
        return Ok(Some(out));
    }
    let mut values = serde_json::Map::new();
    values.insert("id".into(), repo_node_id.into());
    for (j, &i) in gaps.iter().enumerate() {
        values.insert(format!("o{j}"), batch[i].oid.as_str().into());
    }
    let answer = client
        .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
            &push_prs_query(gaps.len()),
            serde_json::Value::Object(values),
        )
        .await?;
    let Some(repo) = answer.data.node else {
        return Ok(None);
    };
    for (j, &i) in gaps.iter().enumerate() {
        let push = batch[i];
        let nodes: Vec<PushPrNode> = match repo.get(&format!("c{j}")) {
            Some(serde_json::Value::Null) | None => Vec::new(),
            Some(v) => {
                let a: PushAssociated =
                    serde_json::from_value(v.clone()).map_err(|_| bad(client, "push PRs"))?;
                a.associated_pull_requests
                    .ok_or_else(|| bad(client, "push PRs"))?
                    .nodes
                    .into_iter()
                    .flatten()
                    .filter(|p| !p.is_cross_repository && p.head_ref_name == push.branch)
                    .collect()
            }
        };
        if let Ok([p]) = <[PushPrNode; 1]>::try_from(nodes) {
            out[i].pr = Some(pr_read(
                client,
                p.number,
                &p.head_ref_oid,
                (p.additions, p.deletions, p.changed_files),
            )?);
        }
    }
    Ok(Some(out))
}

/// A PR as a push read found it, from the host's head and counts.
fn pr_read(
    client: &Client,
    number: u64,
    head: &str,
    counts: (Option<u64>, Option<u64>, Option<u64>),
) -> Result<PrRead> {
    if !is_oid(head) {
        return Err(bad(client, "push PRs"));
    }
    let size = match counts {
        (Some(additions), Some(deletions), Some(changed_files)) => Some(gic_core::cache::Size {
            additions,
            deletions,
            changed_files,
        }),
        _ => None,
    };
    Ok(PrRead {
        number,
        head_oid: head.to_owned(),
        size,
    })
}

/// PRs read per branch (NEX-319). A branch with more is not read for a
/// PR: the rule needs every PR of the branch. On astral-sh/uv in 30 days,
/// 11 of 1,218 pushes were to such a branch (bots that reuse one branch).
const PRS_PER_BRANCH: usize = 10;

/// Force pushes read per PR (NEX-319). None of 1,401 PRs read on cli/cli,
/// ratatui and uv had more.
const FORCE_PUSHES_PER_PR: usize = 100;

/// The query for the PRs from `branches` branches: branch `i` is `b{i}`.
/// With 50 branches it costs 6 points and takes 1.5 to 6 s (cli/cli,
/// astral-sh/uv, 2026-11-11).
pub(crate) fn branch_prs_query(branches: usize) -> String {
    let mut vars = vec!["$id: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..branches {
        vars.push(format!("$h{i}: String!"));
        fields.push_str(&format!(
            "b{i}: pullRequests(headRefName: $h{i}, first: {PRS_PER_BRANCH}) {{ totalCount nodes {{ number headRefOid isCrossRepository additions deletions changedFiles timelineItems(last: {FORCE_PUSHES_PER_PR}, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT]) {{ pageInfo {{ hasPreviousPage }} nodes {{ ... on HeadRefForcePushedEvent {{ beforeCommit {{ oid }} afterCommit {{ oid }} }} }} }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $id) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BranchPrs {
    total_count: u64,
    nodes: Vec<Option<BranchPr>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BranchPr {
    number: u64,
    head_ref_oid: String,
    is_cross_repository: bool,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
    timeline_items: ForcePushes,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForcePushes {
    page_info: Earlier,
    nodes: Vec<Option<ForcePush>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Earlier {
    has_previous_page: bool,
}

/// A commit is `null` once GitHub lost the force-pushed commits.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForcePush {
    before_commit: Option<Oid>,
    after_commit: Option<Oid>,
}

/// The PRs from each of `branches` in a repo, in that order (NEX-319).
/// `None`: the host does not show the repo.
async fn branch_prs(
    client: &Client,
    repo_node_id: &str,
    branches: &[&str],
) -> Result<Option<Vec<BranchPrs>>> {
    let mut values = serde_json::Map::new();
    values.insert("id".into(), repo_node_id.into());
    for (i, b) in branches.iter().enumerate() {
        values.insert(format!("h{i}"), (*b).into());
    }
    let answer = client
        .graphql::<NodeData<serde_json::Map<String, serde_json::Value>>>(
            &branch_prs_query(branches.len()),
            serde_json::Value::Object(values),
        )
        .await?;
    let Some(mut repo) = answer.data.node else {
        return Ok(None);
    };
    (0..branches.len())
        .map(|i| {
            repo.remove(&format!("b{i}"))
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or_else(|| bad(client, "branch PRs"))
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// The PR of a push to a branch, from the branch's PRs (NEX-319), asked
/// before the pushed commit's own PRs (NEX-367). GitHub gives a commit
/// on the default branch only the PR that brought it there: a stacked PR
/// merged into the layer below links that layer's PR (cli/cli `0f95a906`
/// gives #14951, not #14952).
///
/// A PR from the branch in this repo is the push's when GitHub recorded
/// the pushed commit as a head of that PR: its head now, or the head a
/// force push made (`afterCommit`). Else when a force push on the PR
/// replaced it (`beforeCommit`): a branch that a closed PR left at a
/// commit, and a new PR opened from, has that commit as the new PR's
/// first `beforeCommit` too (astral-sh/uv #22506 and #22511). Never by
/// time or by the newest PR: a branch name is reused (cli/cli
/// `bagtoad/triage-ghmock-skill` has 4 PRs). Two PRs, a PR not read, or
/// force pushes not read give none.
fn branch_pr<'a>(prs: &'a BranchPrs, oid: &str) -> Option<&'a BranchPr> {
    if prs.total_count > prs.nodes.len() as u64 || prs.nodes.iter().any(Option::is_none) {
        return None;
    }
    let own: Vec<&BranchPr> = prs
        .nodes
        .iter()
        .flatten()
        .filter(|p| !p.is_cross_repository)
        .collect();
    if own
        .iter()
        .any(|p| p.timeline_items.page_info.has_previous_page)
    {
        return None;
    }
    let is = |c: &Option<Oid>| c.as_ref().is_some_and(|c| c.oid.eq_ignore_ascii_case(oid));
    let pushed = |p: &BranchPr, side: fn(&ForcePush) -> &Option<Oid>| {
        p.timeline_items.nodes.iter().flatten().any(|e| is(side(e)))
    };
    let made: Vec<&BranchPr> = own
        .iter()
        .copied()
        .filter(|p| p.head_ref_oid.eq_ignore_ascii_case(oid) || pushed(p, |e| &e.after_commit))
        .collect();
    let picked = if made.is_empty() {
        own.into_iter()
            .filter(|p| pushed(p, |e| &e.before_commit))
            .collect()
    } else {
        made
    };
    <[&BranchPr; 1]>::try_from(picked).ok().map(|[p]| p)
}

#[derive(Debug, Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Debug, Deserialize)]
struct Run {
    id: u64,
    workflow_id: u64,
    name: Option<String>,
    event: String,
    head_sha: String,
    head_branch: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    run_attempt: Option<u32>,
    created_at: String,
    run_started_at: Option<String>,
    updated_at: Option<String>,
}

/// Percent-encode a query value: only unreserved characters pass.
pub(crate) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub async fn runs(
    client: &Client,
    repo_db_id: u64,
    event: &str,
    branch: &str,
    from_day: &str,
    page: u32,
    etag: Option<String>,
) -> Result<RunsPage> {
    let day_ok = from_day.len() == 10
        && from_day.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !matches!(event, "push" | "merge_group") || !day_ok || page == 0 {
        return Err(Error::Internal("bad workflow runs request".into()));
    }
    let mut path = format!(
        "/repositories/{repo_db_id}/actions/runs?event={event}&per_page={RUNS_PER_PAGE}&page={page}&created=%3E%3D{from_day}&exclude_pull_requests=true"
    );
    if event == "push" {
        path.push_str("&branch=");
        path.push_str(&encode(branch));
    }
    let (data, etag) = match client.rest_get_if::<Runs>(&path, etag.as_deref()).await? {
        Conditional::NotModified => return Ok(RunsPage::NotModified),
        Conditional::Page { data, etag, .. } => (data, etag),
    };
    let last = data.workflow_runs.len() < RUNS_PER_PAGE;
    // Merge-queue runs run on `gh-readonly-queue/<branch>/…`; their commit
    // is the one that lands on the branch.
    let queue = format!("gh-readonly-queue/{branch}/");
    let runs = data
        .workflow_runs
        .into_iter()
        .filter(|r| match r.event.as_str() {
            "push" => r.head_branch.as_deref() == Some(branch),
            "merge_group" => r
                .head_branch
                .as_deref()
                .is_some_and(|b| b.starts_with(&queue)),
            _ => false,
        })
        .map(|r| {
            if !is_oid(&r.head_sha) || r.id == 0 || r.workflow_id == 0 {
                return Err(bad(client, "workflow run"));
            }
            let time = |t: Option<&str>| {
                t.map(|t| parse_ms(t).ok_or_else(|| bad(client, "run time")))
                    .transpose()
            };
            Ok(WorkflowRun {
                created_at_ms: parse_ms(&r.created_at).ok_or_else(|| bad(client, "run time"))?,
                started_at_ms: time(r.run_started_at.as_deref())?,
                updated_at_ms: time(r.updated_at.as_deref())?,
                run_id: r.id,
                workflow_id: r.workflow_id,
                name: r.name.unwrap_or_default(),
                event: r.event,
                head_sha: r.head_sha,
                status: r
                    .status
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| bad(client, "run status"))?,
                conclusion: r.conclusion.filter(|c| !c.is_empty()),
                // A host that gives no attempt stores 1, as before; only a
                // given 1 is attempt 1 (NEX-440).
                attempt: r.run_attempt.unwrap_or(1).max(1),
                attempt_given: r.run_attempt.is_some_and(|a| a >= 1),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RunsPage::Page { runs, last, etag })
}

#[derive(Debug, Deserialize)]
struct AttemptRow {
    status: Option<String>,
    conclusion: Option<String>,
}

/// How attempt `attempt` of a run ended (NEX-335): REST
/// `actions/runs/{id}/attempts/{n}`, about 19 KB (astral-sh/uv,
/// 2026-11-10). An attempt GitHub does not have answers 404.
pub async fn run_attempt(
    client: &Client,
    repo_db_id: u64,
    run_id: u64,
    attempt: u32,
) -> Result<gic_core::landed::RunAttempt> {
    if run_id == 0 || attempt == 0 {
        return Err(Error::Internal("bad run attempt request".into()));
    }
    let (a, _) = client
        .rest_get::<AttemptRow>(&format!(
            "/repositories/{repo_db_id}/actions/runs/{run_id}/attempts/{attempt}"
        ))
        .await?;
    Ok(gic_core::landed::RunAttempt {
        status: a
            .status
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad(client, "run status"))?,
        conclusion: a.conclusion.filter(|c| !c.is_empty()),
    })
}

#[derive(Debug, Deserialize)]
struct JobCount {
    total_count: u64,
}

/// How many jobs attempt `attempt` of a run has (NEX-335): REST
/// `actions/runs/{id}/attempts/{n}/jobs` with one job a page, about 2 KB.
/// A run cancelled before it started has none (astral-sh/uv
/// 42730816480, 2026-11-10).
pub async fn attempt_jobs(
    client: &Client,
    repo_db_id: u64,
    run_id: u64,
    attempt: u32,
) -> Result<u64> {
    if run_id == 0 || attempt == 0 {
        return Err(Error::Internal("bad run jobs request".into()));
    }
    let (c, _) = client
        .rest_get::<JobCount>(&format!(
            "/repositories/{repo_db_id}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=1"
        ))
        .await?;
    Ok(c.total_count)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleasesRepo {
    #[serde(rename = "__typename")]
    typename: String,
    releases: Option<ReleasePage>,
    refs: Option<NewestTags>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewestTags {
    total_count: u64,
    nodes: Vec<Option<TagRef>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleasePage {
    page_info: PageInfo,
    nodes: Vec<Option<ReleaseNode>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseNode {
    tag_name: String,
    is_draft: bool,
    is_prerelease: bool,
    /// GitHub marks it the repo's Latest release: stable, whatever its
    /// name (#904). Every supported host has it (`Boolean!`).
    is_latest: bool,
    created_at: String,
    published_at: Option<String>,
    tag_commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagsRepo {
    refs: Option<TagPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagPage {
    page_info: PageInfo,
    nodes: Vec<Option<TagRef>>,
}

#[derive(Debug, Deserialize)]
struct TagRef {
    name: String,
    target: Option<Target>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    #[serde(rename = "__typename")]
    typename: String,
    oid: Option<String>,
    committed_date: Option<String>,
    target: Option<Box<Target>>,
}

impl TagRef {
    /// The tag with its commit's time; `None`: it names no commit.
    fn tag(self, client: &Client) -> Result<Option<Tag>> {
        let Some((oid, date)) = self.target.and_then(Target::commit) else {
            return Ok(None);
        };
        if !is_oid(&oid) || self.name.is_empty() {
            return Err(bad(client, "tag"));
        }
        Ok(Some(Tag {
            name: self.name,
            commit_oid: oid,
            at_ms: parse_ms(&date).ok_or_else(|| bad(client, "tag time"))?,
            prerelease: false,
            latest: false,
        }))
    }
}

impl Target {
    /// The commit an annotated tag or a lightweight one points to. A tag
    /// of a tree or a blob has none.
    fn commit(self) -> Option<(String, String)> {
        match self.typename.as_str() {
            "Commit" => Some((self.oid?, self.committed_date?)),
            "Tag" => self.target?.commit(),
            _ => None,
        }
    }
}

/// Published releases, newest created first, until one was created before
/// `from_ms` and the release rhythm has its line starts (#879,
/// `release_rhythm::read_enough`: 6 batches of releases that can start a
/// line), whatever their age. The release that completes them is the
/// last; the older ones on its page are left out. At most `TAG_PAGES`
/// pages: the list is then whole only from the oldest release read. A
/// repo without a published release gives its tags instead, newest commit
/// first. `moved`: the names stored as moving (`release_rhythm::moves`).
pub async fn tags(
    client: &Client,
    repo_node_id: &str,
    from_ms: i64,
    moved: &std::collections::HashSet<String>,
) -> Result<TagList> {
    use gic_core::release_rhythm::read_enough;
    let enough = |out: &[Tag], last: &Tag| read_enough(out, last, moved);
    release_list(client, repo_node_id, from_ms, TAG_PAGES, enough).await
}

/// `tags` for the first release of one old PR (#42): it stops at the first
/// release created before `from_ms`, and reads up to `OLD_PAGES` pages.
pub async fn releases_from(client: &Client, repo_node_id: &str, from_ms: i64) -> Result<TagList> {
    release_list(client, repo_node_id, from_ms, OLD_PAGES, |_, _| true).await
}

/// The pages of `tags`: at most `pages`, until a release created before
/// `from_ms` came and `enough` says so of the list and its last release.
async fn release_list(
    client: &Client,
    repo_node_id: &str,
    from_ms: i64,
    pages: usize,
    enough: impl Fn(&[Tag], &Tag) -> bool,
) -> Result<TagList> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    let mut tag_count = 0;
    let mut newest: Option<Vec<Tag>> = None;
    // The oldest release looked at, by creation: the list holds every
    // release created from then on.
    let mut oldest = i64::MAX;
    let mut reached = false;
    // The pages ended: the list holds every release ever published.
    let mut whole = false;
    'pages: for _ in 0..pages {
        let answer = client
            .graphql::<NodeData<ReleasesRepo>>(
                RELEASES,
                serde_json::json!({ "id": repo_node_id, "after": after }),
            )
            .await?;
        let repo = answer.data.node.ok_or_else(gone)?;
        if repo.typename != "Repository" {
            return Err(bad(client, "type"));
        }
        let refs = repo.refs.ok_or_else(|| bad(client, "tag count"))?;
        tag_count = refs.total_count;
        if newest.is_none() {
            let tags = refs.nodes.into_iter().flatten();
            let tags = tags.filter_map(|t| t.tag(client).transpose());
            newest = Some(tags.collect::<Result<_>>()?);
        }
        let page = repo.releases.ok_or_else(|| bad(client, "release list"))?;
        for r in page.nodes.into_iter().flatten() {
            let created = parse_ms(&r.created_at).ok_or_else(|| bad(client, "release time"))?;
            oldest = oldest.min(created);
            reached |= created < from_ms;
            // Drafts are not releases. A release whose tag is gone holds
            // nothing we can check.
            let (false, Some(published), Some(commit)) = (r.is_draft, r.published_at, r.tag_commit)
            else {
                continue;
            };
            if !is_oid(&commit.oid) || r.tag_name.is_empty() {
                return Err(bad(client, "release"));
            }
            out.push(Tag {
                name: r.tag_name,
                commit_oid: commit.oid,
                at_ms: parse_ms(&published).ok_or_else(|| bad(client, "release time"))?,
                prerelease: r.is_prerelease,
                latest: r.is_latest,
            });
            if reached && out.last().is_some_and(|last| enough(&out, last)) {
                break 'pages;
            }
        }
        if !page.page_info.has_next_page {
            reached = true;
            whole = true;
            break;
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "release cursor"))?,
        );
    }
    if !out.is_empty() {
        let since = if whole { i64::MIN } else { oldest };
        let bare = gic_core::landed::bare_tag(&out, &newest.unwrap_or_default(), since);
        return Ok(TagList {
            source: TagSource::Releases,
            bare,
            tags: out,
            // A whole list holds every release; else only those created
            // from the oldest one looked at.
            complete_from_ms: if whole { oldest.min(from_ms) } else { oldest },
            whole,
        });
    }
    if !reached {
        // Only drafts in the pages read: whether a release follows is not
        // known.
        return Err(bad(
            client,
            "release list (only drafts in the newest pages)",
        ));
    }
    if tag_count == 0 {
        return Ok(TagList {
            source: TagSource::None,
            bare: None,
            tags: Vec::new(),
            complete_from_ms: from_ms,
            whole: true,
        });
    }
    let mut after: Option<String> = None;
    let mut oldest = i64::MAX;
    for _ in 0..pages {
        let answer = client
            .graphql::<NodeData<TagsRepo>>(
                TAGS,
                serde_json::json!({ "id": repo_node_id, "after": after }),
            )
            .await?;
        let page = answer
            .data
            .node
            .ok_or_else(gone)?
            .refs
            .ok_or_else(|| bad(client, "tag list"))?;
        let mut reached = false;
        for t in page.nodes.into_iter().flatten() {
            let Some(tag) = t.tag(client)? else {
                continue;
            };
            oldest = oldest.min(tag.at_ms);
            reached |= tag.at_ms < from_ms;
            out.push(tag);
        }
        if reached || !page.page_info.has_next_page {
            return Ok(TagList {
                source: TagSource::Tags,
                bare: None,
                tags: out,
                complete_from_ms: from_ms,
                whole: !page.page_info.has_next_page,
            });
        }
        after = Some(
            page.page_info
                .end_cursor
                .ok_or_else(|| bad(client, "tag cursor"))?,
        );
    }
    Ok(TagList {
        source: TagSource::Tags,
        bare: None,
        tags: out,
        complete_from_ms: oldest,
        whole: false,
    })
}

/// Which of `tags`, and whether the default branch, hold the commit `oid`
/// (#42), in one query (`holders_query`). A ref holds the commit when the
/// commit is behind it or the same. GitHub cannot compare with a commit it
/// does not have: it then sends a `NOT_FOUND` error, which fails the read.
pub async fn holders(
    client: &Client,
    repo_node_id: &str,
    oid: &str,
    tags: &[String],
) -> Result<gic_core::first_release::Holders> {
    use serde_json::Value;
    let mut values = serde_json::Map::new();
    values.insert("id".into(), repo_node_id.into());
    values.insert("oid".into(), oid.into());
    for (i, t) in tags.iter().enumerate() {
        values.insert(format!("t{i}"), format!("refs/tags/{t}").into());
    }
    let answer = client
        .graphql::<NodeData<serde_json::Map<String, Value>>>(
            &holders_query(tags.len()),
            Value::Object(values),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.get("__typename").and_then(Value::as_str) != Some("Repository") {
        return Err(bad(client, "type"));
    }
    let holds = |name: &str| match repo.get(name) {
        // Not asked: the answer is not this query's.
        None => Err(bad(client, "release compare")),
        Some(Value::Null) => Ok(None),
        Some(r) => match (r.get("compare"))
            .and_then(|c| c.get("status"))
            .and_then(Value::as_str)
        {
            Some("BEHIND" | "IDENTICAL") => Ok(Some(true)),
            Some("AHEAD" | "DIVERGED") => Ok(Some(false)),
            _ => Err(bad(client, "release compare")),
        },
    };
    Ok(gic_core::first_release::Holders {
        default_branch: holds("branch")?,
        tags: (0..tags.len())
            .map(|i| holds(&format!("r{i}")))
            .collect::<Result<_>>()?,
    })
}

/// Where releases left the default branch (#879), in one query
/// (`points_query`): for each of `tags`, the commits of the branch it
/// holds, as the count of the tip's history less GitHub's `aheadBy` of a
/// compare with the tip (`None`: the tag's ref is gone), and how many of
/// the tip's commits are dated up to `until_ms`. `tip` is a commit oid:
/// GitHub cannot compare with a name it does not find, and then sends
/// `"compare": null` with a `NOT_FOUND` error, which fails the read.
pub async fn branch_points(
    client: &Client,
    repo_node_id: &str,
    tip: &str,
    until_ms: i64,
    tags: &[String],
) -> Result<BranchPoints> {
    use serde_json::Value;
    let mut values = serde_json::Map::new();
    values.insert("id".into(), repo_node_id.into());
    values.insert("tip".into(), tip.into());
    values.insert("head".into(), tip.into());
    values.insert("until".into(), format_ms(until_ms).into());
    for (i, t) in tags.iter().enumerate() {
        values.insert(format!("t{i}"), format!("refs/tags/{t}").into());
    }
    let answer = client
        .graphql::<NodeData<serde_json::Map<String, Value>>>(
            &points_query(tags.len()),
            Value::Object(values),
        )
        .await?;
    let repo = answer.data.node.ok_or_else(gone)?;
    if repo.get("__typename").and_then(Value::as_str) != Some("Repository") {
        return Err(bad(client, "type"));
    }
    let count = |c: &Value, field: &str| {
        c.get(field)
            .and_then(|h| h.get("totalCount"))
            .and_then(Value::as_i64)
    };
    let tip = repo
        .get("tip")
        .filter(|t| t.get("__typename").and_then(Value::as_str) == Some("Commit"))
        .ok_or_else(|| bad(client, "branch tip"))?;
    let (Some(all), Some(before)) = (count(tip, "all"), count(tip, "before")) else {
        return Err(bad(client, "branch tip history"));
    };
    let points = (0..tags.len())
        .map(|i| match repo.get(&format!("r{i}")) {
            // Not asked: the answer is not this query's.
            None => Err(bad(client, "release compare")),
            Some(Value::Null) => Ok(None),
            Some(r) => (r.get("compare"))
                .and_then(|c| c.get("aheadBy"))
                .and_then(Value::as_i64)
                .filter(|ahead| (0..=all).contains(ahead))
                .map(|ahead| Some(all - ahead))
                .ok_or_else(|| bad(client, "release compare")),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(BranchPoints {
        points,
        until_commits: before,
    })
}

#[derive(Debug, Deserialize)]
struct Compare {
    merge_base_commit: Sha,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
}

/// The merge base of `tip` and `other`, from page 2 of their compare:
/// GitHub lists the changed files on page 1 only (founder report
/// 2026-11-06). Page 1 of a release against a chain commit on
/// a private repo took up to 1 MB; page 2 took 11 to 14 KB, with the same
/// merge base.
pub async fn merge_base(
    client: &Client,
    repo_db_id: u64,
    tip: &str,
    other: &str,
) -> Result<String> {
    if !is_oid(tip) || !is_oid(other) {
        return Err(Error::Internal("a merge base of a non-commit".into()));
    }
    let (c, _) = client
        .rest_get::<Compare>(&format!(
            "/repositories/{repo_db_id}/compare/{tip}...{other}?per_page=1&page=2"
        ))
        .await?;
    if !is_oid(&c.merge_base_commit.sha) {
        return Err(bad(client, "merge base"));
    }
    Ok(c.merge_base_commit.sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines are of pytorch/pytorch, curl/curl, apache/spark, php/php-src,
    /// openssl/openssl and golang/go (2027-01-02), or GitHub's documented forms.
    #[test]
    fn a_message_names_the_prs_it_closes_or_links_to() {
        let named = |m: &str| named_prs(m, "pytorch/pytorch");
        let url = "https://github.com/pytorch/pytorch/pull/208623";
        assert_eq!(
            named(&format!("x\n\nPull Request resolved: {url}\nby: a")),
            [208_623]
        );
        assert_eq!(named("x\n\nFixes #24660\nCloses #24664"), [24_660, 24_664]);
        assert_eq!(named("Closes #53210 from a/b.\n\nAuthored-by: a"), [53_210]);
        assert_eq!(
            named("x\n\nFixes GH-25964\nClose GH-25983"),
            [25_964, 25_983]
        );
        assert_eq!(named("fixed: PyTorch/pytorch#12."), [12]);
        let go = "x\n\nFixes #84277\n\nChange-Id: I6a\nGitHub-Last-Rev: 1f2e\nGitHub-Pull-Request: golang/go#84280";
        assert_eq!(named_prs(go, "golang/go"), [84_277, 84_280]);
        assert_eq!(named(&format!("(Merged from {url})")), [208_623]);
        assert_eq!(
            named("RESOLVES https://github.com/pytorch/pytorch/issues/7#x"),
            [7]
        );
        // Each number once.
        assert_eq!(
            named(&format!("closes #208623, closes #208623 {url}")),
            [208_623]
        );
        // No closing word, another repo, no number.
        let none = [
            "Update the pager (#12)",
            "See #12 and https://github.com/pytorch/pytorch/issues/12",
            "ghstack dependencies: #208620, #208621",
            "GH-24203 follow-up, see GH-12",
            "Closes other/repo#12",
            "Closes https://github.com/pytorch/pytorch-x/pull/12",
            "Closes https://github.com/pytorch/pytorch",
            "Close the socket",
            "fixes #",
            "fixes #0",
            "fixes #99999999999",
            "prefix #12",
        ];
        for m in none {
            assert_eq!(named(m), [0; 0], "{m}");
        }
        assert_eq!(named_prs("Closes https:////pull/12", ""), [0; 0]);
        let many: String = (1..=99).map(|n| format!("closes #{n}\n")).collect();
        assert_eq!(named(&many), (75..=99).collect::<Vec<u64>>());
        // A link to a PR goes first, and no list of issues hides it.
        assert_eq!(named(&format!("PR-URL: {url}\n{many}"))[..2], [208_623, 75]);
    }

    #[test]
    fn branch_names_are_encoded() {
        assert_eq!(encode("main"), "main");
        assert_eq!(encode("release/1.0+x&y=z"), "release%2F1.0%2Bx%26y%3Dz");
    }

    /// #676: a person's review that is not the author's says yes. "No"
    /// needs every review read, each a bot's or the author's own. A page
    /// short of the total, a review with no account or of another type,
    /// a PR with no author, or no reviews in the answer is not known.
    #[test]
    fn a_person_reviewed_only_on_a_person_review_by_another_account() {
        let login =
            |kind: &str, login: &str| serde_json::json!({ "__typename": kind, "login": login });
        let pr_author = || {
            Some(Login {
                login: "sam".into(),
                typename: Some("User".into()),
            })
        };
        let reviewed = |author: Option<Login>, total: u64, by: Vec<serde_json::Value>| {
            let nodes: Vec<serde_json::Value> = by
                .into_iter()
                .map(|a| serde_json::json!({ "author": a }))
                .collect();
            let reviews: Reviews =
                serde_json::from_value(serde_json::json!({ "totalCount": total, "nodes": nodes }))
                    .unwrap();
            person_reviewed(author.as_ref(), Some(&reviews))
        };
        let (bot, me, lena) = (
            login("Bot", "coderabbitai"),
            login("User", "sam"),
            login("User", "lena"),
        );
        assert_eq!(reviewed(pr_author(), 1, vec![lena.clone()]), Some(true));
        assert_eq!(
            reviewed(pr_author(), 3, vec![bot.clone(), me.clone(), lena.clone()]),
            Some(true)
        );
        // An imported account (`Mannequin`) is a person's.
        assert_eq!(
            reviewed(pr_author(), 1, vec![login("Mannequin", "old")]),
            Some(true)
        );
        // A person in a page short of the total still says yes.
        assert_eq!(
            reviewed(pr_author(), 40, vec![bot.clone(), lena]),
            Some(true)
        );
        assert_eq!(reviewed(pr_author(), 0, vec![]), Some(false), "no review");
        assert_eq!(
            reviewed(pr_author(), 2, vec![bot.clone(), bot.clone()]),
            Some(false)
        );
        assert_eq!(
            reviewed(pr_author(), 2, vec![me.clone(), me.clone()]),
            Some(false),
            "the author's own replies"
        );
        assert_eq!(
            reviewed(pr_author(), 2, vec![bot.clone(), me.clone()]),
            Some(false)
        );
        // Not known.
        assert_eq!(
            reviewed(pr_author(), 12, vec![bot.clone(), me.clone()]),
            None,
            "more reviews than the page"
        );
        assert_eq!(
            reviewed(pr_author(), 1, vec![serde_json::Value::Null]),
            None
        );
        assert_eq!(
            reviewed(pr_author(), 1, vec![login("Organization", "o")]),
            None
        );
        assert_eq!(reviewed(None, 1, vec![me]), None, "no author to compare");
        assert_eq!(reviewed(None, 1, vec![bot]), Some(false));
        assert_eq!(person_reviewed(pr_author().as_ref(), None), None);
    }

    /// NEX-319, a real answer (astral-sh/uv, 2026-11-11): #22506 closed at
    /// `6c908230`, and #22511 opened from the same branch there, so its
    /// first force push replaced `6c908230`. A PR whose head was the
    /// commit wins over one where a force push replaced it: the push of
    /// `6c908230` is #22506's. A commit only a force push replaced, its
    /// head, or a head a force push made is #22511's. An unknown commit
    /// has none, and so has a branch whose PRs or force pushes were not
    /// all read, or a commit two PRs hold.
    #[test]
    fn a_branch_pr_is_picked_by_the_pushed_commit() {
        let answer: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/push_branch_prs_uv.json"))
                .unwrap();
        let branch = &answer["data"]["node"]["b0"];
        let prs =
            |v: &serde_json::Value| -> BranchPrs { serde_json::from_value(v.clone()).unwrap() };
        let pick = |v: &serde_json::Value, oid: &str| branch_pr(&prs(v), oid).map(|p| p.number);
        let closed_head = "6c9082309d1034946a265ed90cbf6fe7dcc0163a";
        assert_eq!(pick(branch, closed_head), Some(22506));
        assert_eq!(pick(branch, &closed_head.to_uppercase()), Some(22506));
        for oid in [
            "2eb459ab", // replaced by a force push only
            "9e26ce4f", // the head now
            "298b85d2", // made by a force push
        ] {
            let full = full_oid(branch, oid);
            assert_eq!(pick(branch, &full), Some(22511), "{oid}");
        }
        assert_eq!(pick(branch, &"1".repeat(40)), None);

        let mut more = branch.clone();
        more["totalCount"] = 3.into();
        assert_eq!(pick(&more, closed_head), None, "a PR not read");
        let mut earlier = branch.clone();
        earlier["nodes"][1]["timelineItems"]["pageInfo"]["hasPreviousPage"] = true.into();
        assert_eq!(pick(&earlier, closed_head), None, "force pushes not read");
        let mut gap = branch.clone();
        gap["nodes"][1] = serde_json::Value::Null;
        assert_eq!(pick(&gap, closed_head), None, "a PR hidden");
        let mut twice = branch.clone();
        twice["nodes"][1]["headRefOid"] = closed_head.into();
        assert_eq!(pick(&twice, closed_head), None, "two PRs");
        let mut fork = twice;
        fork["nodes"][1]["isCrossRepository"] = true.into();
        assert_eq!(pick(&fork, closed_head), Some(22506), "a fork's PR");
    }

    /// The one commit of `branch` whose OID starts with `prefix`.
    fn full_oid(branch: &serde_json::Value, prefix: &str) -> String {
        let text = branch.to_string();
        let at = text.find(&format!("\"{prefix}")).unwrap() + 1;
        text[at..at + 40].to_owned()
    }
}
