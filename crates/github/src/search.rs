//! The review-queue query (ADR 0013) and its mapping to cache records.
//!
//! Mapping is strict. A missing required field fails the whole fetch, so a
//! half-understood answer never reaches the cache. An enum value we do not
//! know (GitHub may add one) makes that PR's review and CI details unknown
//! instead of guessing.

use gic_core::cache::{Label, PrDetails, PrRecord, RepoRecord, Size};
use gic_core::stack::Place;
use gic_core::{Error, Result};
use gic_proto::{AuthorKind, CiState, Host, Mergeable, PrState, ReviewDecision};
use serde::Deserialize;

use crate::time::parse_ms;

/// GitHub returns at most this many results for one search query.
pub const RESULT_CAP: u64 = 1_000;
/// PRs per page (NEX-99). `reviewDecision`, the head commit and its
/// rollup are slow: 100 zephyr PRs ran past GitHub's 10 s limit, 25 took
/// about 5 s (2026-09-28). gh-dash reads 20 per section.
pub const PAGE_SIZE: u64 = 25;
/// A page that times out is read again with half as many PRs, down to
/// this many; then the sync fails.
pub const MIN_PAGE_SIZE: u64 = 6;

/// The fields of one PR in a list: the search and `BY_IDS` share them, so
/// a check compares like with like.
macro_rules! pr_fields {
    () => {
        "
        id number title body isDraft state createdAt updatedAt
        author { login __typename } authorAssociation
        repository { databaseId id nameWithOwner isPrivate }
        labels(first: 100) { totalCount nodes { name color } }
        comments { totalCount }
        reviewDecision
        latestOpinionatedReviews(first: 20, writersOnly: true) {
          totalCount nodes { state author { __typename } }
        }
        headRefOid headRefName isCrossRepository
        commits(last: 1) { nodes { commit { oid committedDate statusCheckRollup { state } } } }
        viewerLatestReview { submittedAt commit { oid } }
        baseRefName
        isReadByViewer
        additions deletions changedFiles mergeable
        autoMergeRequest { enabledAt }
        "
    };
}

/// `ISSUE_ADVANCED` reads `OR` and parentheses; `ISSUE` returns 0 rows
/// for such a query, with no error (NEX-76, tested 2026-09-27: 316 against
/// 0 on cli/cli). The default sections give the same rows in the same
/// order under both, at the same cost. With each PR's stack, for
/// github.com and GHE.com (NEX-193).
pub const QUERY: &str = concat!(
    "query ($q: String!, $first: Int!, $after: String) {\n",
    "  search(query: $q, type: ISSUE_ADVANCED, first: $first, after: $after) {\n",
    "    issueCount\n",
    "    pageInfo { hasNextPage endCursor }\n",
    "    nodes { __typename ... on PullRequest {",
    pr_fields!(),
    "} ...StackPlace }\n",
    "  }\n",
    "}\n",
    include_str!("stack_place.graphql")
);

/// `QUERY` for a host without native stacks (GitHub Enterprise Server):
/// it refuses a whole query that names `stack` (NEX-193). The stack stays
/// unknown, never "not in a stack".
pub const QUERY_NO_STACK: &str = concat!(
    "query ($q: String!, $first: Int!, $after: String) {\n",
    "  search(query: $q, type: ISSUE_ADVANCED, first: $first, after: $after) {\n",
    "    issueCount\n",
    "    pageInfo { hasNextPage endCursor }\n",
    "    nodes { __typename ... on PullRequest {",
    pr_fields!(),
    "} }\n",
    "  }\n",
    "}\n"
);

/// PRs by node ID with the list's own fields (NEX-92): `doctor --verify`
/// compares them with what the list stored.
pub const BY_IDS: &str = concat!(
    "query ($ids: [ID!]!) {\n",
    "  nodes(ids: $ids) { __typename ... on PullRequest {",
    pr_fields!(),
    "} ...StackPlace }\n",
    "}\n",
    include_str!("stack_place.graphql")
);

/// `BY_IDS` for a host without native stacks (NEX-193).
pub const BY_IDS_NO_STACK: &str = concat!(
    "query ($ids: [ID!]!) {\n",
    "  nodes(ids: $ids) { __typename ... on PullRequest {",
    pr_fields!(),
    "} }\n",
    "}\n"
);

#[derive(Debug, Deserialize)]
pub struct NodesData {
    pub nodes: Vec<Option<Node>>,
}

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
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    number: Option<u64>,
    title: Option<String>,
    body: Option<String>,
    is_draft: Option<bool>,
    state: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    author: Option<Author>,
    /// Missing: not asked for.
    author_association: Option<String>,
    repository: Option<Repository>,
    labels: Option<Labels>,
    comments: Option<Count>,
    review_decision: Option<String>,
    #[serde(default, deserialize_with = "crate::oid::optional")]
    head_ref_oid: Option<String>,
    /// NEX-170. Missing: not asked for.
    head_ref_name: Option<String>,
    /// The head branch is in a fork: its name is not a branch of this repo.
    is_cross_repository: Option<bool>,
    base_ref_name: Option<String>,
    commits: Option<Nodes<CommitNode>>,
    /// Missing: not asked for (unknown). `null`: never reviewed.
    #[serde(default, deserialize_with = "present")]
    viewer_latest_review: Option<Option<GqlReview>>,
    /// Native stacks (NEX-39). Missing: not asked for; `null`: not in a
    /// stack.
    #[serde(default, deserialize_with = "present")]
    stack: Option<Option<GqlStack>>,
    #[serde(default, deserialize_with = "present")]
    stack_entry: Option<Option<GqlStackEntry>>,
    /// NEX-119. Missing: not asked for; `null`: GitHub did not say.
    #[serde(default, deserialize_with = "present")]
    is_read_by_viewer: Option<Option<bool>>,
    /// NEX-151. Missing: not asked for; `null`: GitHub did not say.
    #[serde(default, deserialize_with = "present")]
    latest_opinionated_reviews: Option<Option<Opinions>>,
    /// NEX-160. Missing: not asked for. GitHub's schema has no `null`
    /// for these; one makes that part unknown.
    #[serde(default, deserialize_with = "present")]
    additions: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    deletions: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    changed_files: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    mergeable: Option<Option<String>>,
    /// #928. Missing: not asked for; `null`: auto-merge is off.
    #[serde(default, deserialize_with = "present")]
    auto_merge_request: Option<Option<AutoMergeRequest>>,
}

/// GitHub's `autoMergeRequest`, with only its time asked for (#928).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoMergeRequest {
    enabled_at: Option<String>,
}

/// Distinct null search rows named by access errors. Missing paths are
/// unknown; several errors on one row still name only one hidden row.
pub(crate) fn denied_rows(paths: &[Vec<serde_json::Value>], page: &Search) -> usize {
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

/// Each writer's latest approval or change request; the detail asks for
/// more fields, which this mapping does not read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Opinions {
    total_count: u64,
    nodes: Vec<Option<Opinion>>,
}

#[derive(Debug, Deserialize)]
struct Opinion {
    state: String,
    /// NEX-237. Missing: not asked for; `null`: GitHub gave no account.
    #[serde(default, deserialize_with = "present")]
    author: Option<Option<Typed>>,
}

/// An account with only its type asked for.
#[derive(Debug, Deserialize)]
struct Typed {
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlStack {
    number: u64,
    size: u64,
    base_ref_name: String,
}

#[derive(Debug, Deserialize)]
struct GqlStackEntry {
    position: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReview {
    submitted_at: Option<String>,
    commit: Option<GqlOid>,
}

#[derive(Debug, Deserialize)]
struct GqlOid {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

/// Tells a field that is `null` from one that is missing.
pub(crate) fn present<'de, D, T>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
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
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

/// `labels(first: 100) { totalCount nodes { .. } }`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Labels {
    /// Missing: an answer that did not give it; the list is not known
    /// whole.
    total_count: Option<u64>,
    nodes: Vec<Option<GqlLabel>>,
}

#[derive(Debug, Deserialize)]
struct GqlLabel {
    name: String,
    color: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    /// For "CI history may have expired" (NEX-75).
    committed_date: Option<String>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
}

/// `search` for a host without `ISSUE_ADVANCED` (an older GitHub
/// Enterprise Server, not verified).
pub fn basic_query(search: &str) -> String {
    search.replace("type: ISSUE_ADVANCED,", "type: ISSUE,")
}

/// A query the basic search would answer with 0 rows and no error.
pub fn is_boolean(query: &str) -> bool {
    query.contains('(') || query.split_whitespace().any(|w| w == "OR")
}

/// `query` as `ISSUE_ADVANCED` needs it. GitHub's basic search reads
/// `repo:a repo:b` as either repo. The advanced search reads it as both,
/// which nothing matches: 0 rows and no error, where the basic search
/// finds 882 (tested 2027-01-02; the sum of 25 repos holds too). gh
/// groups such terms with `OR`, and so does this. Only for what an item
/// has one of, so that "both" can never be meant: its repo, its author,
/// a PR's CI status. Terms in parentheses, in quotes, excluded (`-`,
/// `NOT`) or joined by `OR` or `AND` stay as the user wrote them.
pub fn advanced(query: &str) -> String {
    let words = top_words(query);
    if words.iter().any(|w| matches!(*w, "OR" | "AND")) {
        return query.to_owned();
    }
    let is_pr = (words.iter())
        .any(|w| w.eq_ignore_ascii_case("is:pr") || w.eq_ignore_ascii_case("type:pr"));
    // The group of each word: words of one group go together.
    let group = |i: usize| {
        let (name, value) = words[i].split_once(':')?;
        if value.is_empty() || (i > 0 && words[i - 1] == "NOT") {
            return None;
        }
        match name.to_ascii_lowercase().as_str() {
            "repo" | "org" | "user" => Some("place"),
            "author" => Some("author"),
            "status" if is_pr => Some("status"),
            _ => None,
        }
    };
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    for (i, word) in words.iter().enumerate() {
        let Some(g) = group(i) else {
            out.push((*word).to_owned());
            continue;
        };
        let same: Vec<usize> = (0..words.len()).filter(|j| group(*j) == Some(g)).collect();
        if same.len() == 1 {
            out.push((*word).to_owned());
        } else if same[0] == i {
            let any: Vec<&str> = same.iter().map(|j| words[*j]).collect();
            out.push(format!("({})", any.join(" OR ")));
        }
    }
    out.join(" ")
}

/// A `repo:owner/name` that a query names, outside quotes.
#[derive(Debug, PartialEq, Eq)]
struct RepoTerm<'a> {
    name: &'a str,
    /// Where the name starts in the query.
    at: usize,
    /// `-repo:` or `NOT repo:`.
    excluded: bool,
}

fn repo_terms(query: &str) -> Vec<RepoTerm<'_>> {
    let mut terms = Vec::new();
    let (mut quoted, mut before, mut word) = (false, ' ', 0);
    let mut last = "";
    for (i, c) in query.char_indices() {
        if !quoted && (before.is_whitespace() || before == '(') && !c.is_whitespace() {
            last = query[word..i].trim();
            word = i;
            let term = query[i..].strip_prefix('-');
            let rest = term.unwrap_or(&query[i..]);
            if rest
                .get(..5)
                .is_some_and(|q| q.eq_ignore_ascii_case("repo:"))
            {
                let value = rest[5..].trim_start_matches('"');
                let end = value.find(|c: char| c.is_whitespace() || matches!(c, ')' | '"'));
                let name = &value[..end.unwrap_or(value.len())];
                if crate::files::checked_name(name).is_ok() {
                    terms.push(RepoTerm {
                        name,
                        at: query.len() - value.len(),
                        excluded: term.is_some() || last == "NOT",
                    });
                }
            }
        }
        quoted ^= c == '"';
        before = c;
    }
    terms
}

/// The most repos of a query that one search asks for beside its rows.
const MAX_NAMED: usize = 50;

/// The repos a query names, each once, with whether it asks for their rows
/// (and not only for rows outside them).
pub(crate) fn repos_named(query: &str) -> Vec<(String, bool)> {
    let mut named: Vec<(String, bool)> = Vec::new();
    for t in repo_terms(query) {
        match named
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(t.name))
        {
            Some((_, wanted)) => *wanted |= !t.excluded,
            None => named.push((t.name.to_owned(), !t.excluded)),
        }
    }
    named.truncate(MAX_NAMED);
    named
}

/// `query` with each repo name that `now` knows a newer one for.
pub(crate) fn renamed(query: &str, now: impl Fn(&str) -> Option<String>) -> String {
    let (mut out, mut from) = (String::with_capacity(query.len()), 0);
    for t in repo_terms(query) {
        if let Some(name) = now(t.name) {
            out.push_str(&query[from..t.at]);
            out.push_str(&name);
            from = t.at + t.name.len();
        }
    }
    out.push_str(&query[from..]);
    out
}

/// A search document that also asks for the repos its query names (#54).
/// GitHub's search follows no rename: for an old name it gives 0 rows and
/// no error, as it does for a repo that does not exist. `repository`
/// follows one, and says when there is none. In the same request: 1 point
/// as before, and no time that we could measure (8 runs each, 2027-01-02).
pub fn with_repos(document: &str, names: &[(String, bool)]) -> String {
    let mut ask = String::from("{\n");
    for (i, (name, _)) in names.iter().enumerate() {
        if let Some((owner, name)) = name.split_once('/') {
            ask.push_str(&format!(
                "  {NAMED}{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner }}\n"
            ));
        }
    }
    document.replacen("{\n", &ask, 1)
}

/// The alias of each repo that `with_repos` asks for, before its number.
pub(crate) const NAMED: &str = "named";

/// A search page and the repos its query names, by alias.
#[derive(Debug, Deserialize)]
pub(crate) struct WithRepos<T> {
    #[serde(flatten)]
    pub page: T,
    #[serde(flatten)]
    named: std::collections::HashMap<String, serde_json::Value>,
}

impl<T> WithRepos<T> {
    /// The name now of the `i`th repo.
    pub fn name(&self, i: usize) -> Option<&str> {
        self.named
            .get(&format!("{NAMED}{i}"))?
            .get("nameWithOwner")?
            .as_str()
    }
}

/// How many rows a search found in all.
pub(crate) trait Found {
    fn found(&self) -> u64;
}

impl Found for SearchData {
    fn found(&self) -> u64 {
        self.search.issue_count
    }
}

/// The words of a query outside parentheses and quotes. A part in
/// parentheses, or with a quoted value, is one word.
fn top_words(query: &str) -> Vec<&str> {
    let (mut words, mut start) = (Vec::new(), None);
    let (mut depth, mut quoted) = (0_usize, false);
    for (i, c) in query.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c.is_whitespace() && depth == 0 && !quoted {
            words.extend(start.take().map(|s| &query[s..i]));
        } else {
            start.get_or_insert(i);
        }
    }
    words.extend(start.map(|s| &query[s..]));
    words
}

/// Convert one search page. Nodes that are not pull requests are skipped.
/// PRs by node ID with the list's fields (NEX-92). GitHub fails a whole
/// batch when one PR is gone: such a batch is read in halves, and a PR it
/// cannot find is left out.
pub async fn by_ids(
    client: &crate::client::Client,
    query: &str,
    node_ids: &[String],
) -> Result<Vec<PrRecord>> {
    let host = client.host().clone();
    let mut out = Vec::new();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        match client
            .graphql::<NodesData>(query, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => {
                for n in answer.data.nodes.into_iter().flatten() {
                    if n.typename == "PullRequest" {
                        out.push(to_record(&host, n)?);
                    }
                }
            }
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

pub fn to_records(host: &Host, search: Search) -> Result<Vec<PrRecord>> {
    search
        .nodes
        .into_iter()
        .flatten()
        .filter(|n| n.typename == "PullRequest")
        .map(|n| to_record(host, n))
        .collect()
}

pub(crate) fn to_record(host: &Host, n: Node) -> Result<PrRecord> {
    let bad = |what: &str| Error::Host {
        host: host.to_string(),
        message: format!("search answer is missing or has an invalid {what}"),
    };
    let repo = n.repository.ok_or_else(|| bad("repository"))?;
    let number = n
        .number
        .filter(|v| *v > 0)
        .ok_or_else(|| bad("PR number"))?;
    let state = match n.state.as_deref() {
        Some("OPEN") => PrState::Open,
        Some("CLOSED") => PrState::Closed,
        Some("MERGED") => PrState::Merged,
        _ => return Err(bad("PR state")),
    };
    let updated_raw = n.updated_at.ok_or_else(|| bad("update time"))?;
    let updated_at_ms = parse_ms(&updated_raw).ok_or_else(|| bad("update time"))?;
    // A submitted review has a time and a commit; anything else is invalid,
    // not "never reviewed".
    let my_review = match n.viewer_latest_review {
        None => None,
        Some(None) => Some(None),
        Some(Some(r)) => {
            let at = r
                .submitted_at
                .as_deref()
                .and_then(parse_ms)
                .ok_or_else(|| bad("review time"))?;
            let oid = r
                .commit
                .map(|c| c.oid)
                .ok_or_else(|| bad("review commit"))?;
            Some(Some(gic_core::review::ReviewedAt {
                commit_oid: oid,
                submitted_at_ms: at,
            }))
        }
    };
    let created_at_ms = n
        .created_at
        .as_deref()
        .and_then(parse_ms)
        .ok_or_else(|| bad("creation time"))?;
    let labels_known = n.labels.is_some();
    let (labels, labels_whole) = labels(n.labels);

    Ok(PrRecord {
        repo: RepoRecord {
            db_id: repo
                .database_id
                .filter(|v| *v > 0)
                .ok_or_else(|| bad("repository ID"))?,
            node_id: repo.id,
            full_name: repo.name_with_owner,
            is_private: repo.is_private,
        },
        number,
        node_id: n.id.filter(|v| !v.is_empty()).ok_or_else(|| bad("PR ID"))?,
        title: n.title.ok_or_else(|| bad("title"))?,
        // A body the answer did not give is not "" (#931).
        body_known: n.body.is_some(),
        body: n.body.unwrap_or_default(),
        author_kind: author_kind(n.author.as_ref().map(|a| a.typename.as_str())),
        author_association: n.author_association.filter(|a| !a.is_empty()),
        author_login: n.author.map(|a| a.login),
        state,
        is_draft: n.is_draft.ok_or_else(|| bad("draft flag"))?,
        labels,
        labels_known,
        labels_whole,
        // Conversation comments only (not review threads). Required: an
        // unknown count is not 0.
        comments_count: n.comments.ok_or_else(|| bad("comment count"))?.total_count,
        created_at_ms,
        updated_at_ms,
        host_updated_at: updated_raw,
        details: Some(PrDetails {
            my_review,
            base_ref: n.base_ref_name.filter(|b| !b.is_empty()),
            // Only a branch of this repo: a fork's branch name (often
            // `main`) would copy a name that is not here.
            head_ref: n
                .head_ref_name
                .filter(|b| !b.is_empty() && n.is_cross_repository == Some(false)),
            stack: stack(n.stack, n.stack_entry),
            read_by_viewer: n.is_read_by_viewer,
            opinions: n.latest_opinionated_reviews.map(opinions),
            size: size(n.additions, n.deletions, n.changed_files),
            mergeable: n.mergeable.map(|m| mergeable(m.as_deref())),
            auto_merge: n.auto_merge_request.map(auto_merge),
            ..details(n.review_decision.as_deref(), n.commits, n.head_ref_oid)
        }),
    })
}

/// The labels the answer gave, and whether they are all the PR's
/// (#931): every label GitHub counts (`totalCount`), none of them `null`.
/// No list, a `null` label, or more labels than the page holds is not
/// whole: a missing label is then not known.
fn labels(list: Option<Labels>) -> (Vec<Label>, bool) {
    let Some(list) = list else {
        return (Vec::new(), false);
    };
    let mut whole = list
        .total_count
        .is_some_and(|total| list.nodes.len() as u64 >= total);
    let mut out = Vec::with_capacity(list.nodes.len());
    for node in list.nodes {
        match node {
            Some(l) => out.push(Label {
                name: l.name,
                color: l.color,
            }),
            None => whole = false,
        }
    }
    (out, whole)
}

/// Approvals and change requests (NEX-151), and those by bots (NEX-237).
/// A cut list or a state new to gic cannot say: the counts are unknown,
/// never 0. An author GitHub gave no type for makes only the bots unknown.
fn opinions(list: Option<Opinions>) -> Option<gic_core::review::Opinions> {
    let list = list?;
    if list.total_count > list.nodes.len() as u64 {
        return None;
    }
    let mut said = Vec::with_capacity(list.nodes.len());
    for o in list.nodes {
        let o = o?;
        match o.state.as_str() {
            "APPROVED" | "CHANGES_REQUESTED" => {}
            // Not an opinion, but a known review state.
            "COMMENTED" | "DISMISSED" | "PENDING" => continue,
            _ => {
                tracing::warn!(
                    "unknown review state in latestOpinionatedReviews; it stays unknown"
                );
                return None;
            }
        }
        // Missing: not asked (an answer from before NEX-237).
        let kind = o.author.map_or(AuthorKind::Unknown, |a| {
            author_kind(a.as_ref().map(|a| a.typename.as_str()))
        });
        said.push((o.state, kind));
    }
    Some(gic_core::review::Opinions::count(
        said.iter().map(|(s, k)| (s.as_str(), *k)),
    ))
}

/// The kind of an account as GitHub types it (NEX-237), never from its
/// login: `User` and `Mannequin` (a user from an import) are users,
/// `Bot` (an app) a bot. No account, or a type new to gic: unknown.
/// GitHub gives a deleted account as the `ghost` user.
pub(crate) fn author_kind(typename: Option<&str>) -> AuthorKind {
    match typename {
        Some("User" | "Mannequin") => AuthorKind::User,
        Some("Bot") => AuthorKind::Bot,
        _ => AuthorKind::Unknown,
    }
}

/// The PR's size (NEX-160): asked when any part is in the answer; known
/// only when every part is.
fn size(
    additions: Option<Option<u64>>,
    deletions: Option<Option<u64>>,
    changed_files: Option<Option<u64>>,
) -> Option<Option<Size>> {
    if additions.is_none() && deletions.is_none() && changed_files.is_none() {
        return None;
    }
    Some(
        match (
            additions.flatten(),
            deletions.flatten(),
            changed_files.flatten(),
        ) {
            (Some(additions), Some(deletions), Some(changed_files)) => Some(Size {
                additions,
                deletions,
                changed_files,
            }),
            _ => None,
        },
    )
}

/// GitHub's `autoMergeRequest` as one read saw it (#928): `null` is off;
/// on, since `enabledAt` (`None`: GitHub gave no time it can read).
fn auto_merge(request: Option<AutoMergeRequest>) -> gic_core::merge::AutoMerge {
    use gic_core::merge::AutoMerge;
    match request {
        None => AutoMerge::Off,
        Some(r) => AutoMerge::On {
            enabled_at_ms: r.enabled_at.as_deref().and_then(parse_ms),
        },
    }
}

/// GitHub's `mergeable` (NEX-160). A value new to gic is unknown, never
/// "no conflicts".
pub(crate) fn mergeable(value: Option<&str>) -> Option<Mergeable> {
    match value {
        Some("MERGEABLE") => Some(Mergeable::Mergeable),
        Some("CONFLICTING") => Some(Mergeable::Conflicting),
        Some("UNKNOWN") => Some(Mergeable::Unknown),
        None => None,
        Some(_) => {
            tracing::warn!("unknown mergeable state; it stays unknown");
            None
        }
    }
}

/// The PR's place in its stack. An answer gic cannot read leaves it
/// unknown, so the stored place stays; a stack is a public preview, and
/// must not fail the list.
fn stack(
    stack: Option<Option<GqlStack>>,
    entry: Option<Option<GqlStackEntry>>,
) -> Option<Option<Place>> {
    match (stack?, entry?) {
        (None, None) => Some(None),
        (Some(s), Some(e))
            if s.number > 0
                && (1..=s.size).contains(&e.position)
                && !s.base_ref_name.is_empty() =>
        {
            Some(Some(Place {
                number: s.number,
                size: s.size,
                position: e.position,
                base_ref: s.base_ref_name,
            }))
        }
        _ => {
            tracing::warn!("stack and stack entry do not agree; the stack stays unknown");
            None
        }
    }
}

/// Review and CI from the same answer. A value new to us leaves only that
/// field unknown; the rest of the answer, such as the viewer's review,
/// stays (NEX-52).
fn details(
    review: Option<&str>,
    commits: Option<Nodes<CommitNode>>,
    head_sha: Option<String>,
) -> PrDetails {
    // A value new to us is unknown, never "no review required" (NEX-90).
    let (review_decision, review_known) = match review {
        None => (None, true),
        Some("APPROVED") => (Some(ReviewDecision::Approved), true),
        Some("CHANGES_REQUESTED") => (Some(ReviewDecision::ChangesRequested), true),
        Some("REVIEW_REQUIRED") => (Some(ReviewDecision::ReviewRequired), true),
        Some(_) => {
            tracing::warn!("unknown reviewDecision; it stays unknown");
            (None, false)
        }
    };
    let last = commits.and_then(|c| c.nodes.into_iter().flatten().next());
    // The CI state must belong to the head commit. The last listed commit is
    // normally the head; if not (for example mid force-push), we do not know.
    let on_head = match (&last, &head_sha) {
        (Some(last), Some(head)) if &last.commit.oid != head => {
            tracing::warn!("last listed commit is not the head commit; CI stays unknown");
            false
        }
        _ => true,
    };
    // No commit listed, or not the head: CI is unknown, never "none"
    // (NEX-75); stored as `ci_known = false`.
    let head = last.filter(|_| on_head).map(|c| c.commit);
    let head_at_ms = head
        .as_ref()
        .and_then(|c| c.committed_date.as_deref())
        .and_then(parse_ms);
    let (ci_state, ci_known) = match head.as_ref() {
        None => (None, false),
        Some(c) => rollup_state(c.status_check_rollup.as_ref().map(|r| r.state.as_str())),
    };
    PrDetails {
        review_decision,
        review_known,
        ci_state,
        head_sha,
        base_ref: None,
        head_ref: None,
        my_review: None,
        stack: None,
        read_by_viewer: None,
        opinions: None,
        size: None,
        mergeable: None,
        auto_merge: None,
        ci_known,
        head_at_ms,
    }
}

/// GitHub's rollup state of a head: `None` is no rollup (no checks). A
/// value new to gic is unknown (`false`), never "none" (NEX-75).
pub(crate) fn rollup_state(state: Option<&str>) -> (Option<CiState>, bool) {
    match state {
        None => (None, true),
        Some("SUCCESS") => (Some(CiState::Success), true),
        Some("FAILURE") => (Some(CiState::Failure), true),
        Some("PENDING") => (Some(CiState::Pending), true),
        Some("ERROR") => (Some(CiState::Error), true),
        Some("EXPECTED") => (Some(CiState::Expected), true),
        Some(_) => {
            tracing::warn!("unknown statusCheckRollup state; it stays unknown");
            (None, false)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// #54: the repos a query names, wherever they stand, and their new
    /// names in their place. What is in quotes is text.
    #[test]
    fn the_repos_of_a_query_are_found_and_renamed() {
        let query = "is:pr (repo:a/b OR REPO:\"c/d\") -repo:e/f NOT repo:g/h repo:A/B \
                     \"see repo:x/y\" label:repo:x/y repo:bad repo:a/b/c xrepo:x/y";
        let named: Vec<_> = super::repos_named(query);
        let named: Vec<(&str, bool)> = named.iter().map(|(n, w)| (n.as_str(), *w)).collect();
        let want = [("a/b", true), ("c/d", true), ("e/f", false), ("g/h", false)];
        assert_eq!(named, want);
        let new = super::renamed(query, |n| {
            (!n.eq_ignore_ascii_case("g/h"))
                .then(|| format!("new/{}", n.to_lowercase().replace('/', "-")))
        });
        assert_eq!(
            new,
            "is:pr (repo:new/a-b OR REPO:\"new/c-d\") -repo:new/e-f NOT repo:g/h repo:new/a-b \
             \"see repo:x/y\" label:repo:x/y repo:bad repo:a/b/c xrepo:x/y"
        );
        assert_eq!(super::renamed("is:pr", |_| Some("x/y".into())), "is:pr");
    }

    use std::sync::{Arc, Mutex};
    use tracing::{Event, Metadata, Subscriber, field::Visit, span};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<String>>);

    impl Visit for Capture {
        fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write;
            write!(self.0.lock().unwrap(), "{value:?}").unwrap();
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    /// The log lines `run` writes on this thread.
    ///
    /// tracing keeps one interest per log line for all threads. While
    /// only one subscriber is registered, it asks only the default of
    /// the thread that meets a line first: on another test's thread that
    /// is no subscriber, and the line stays off for this capture too
    /// (NEX-364). A second subscriber that lives for the whole run makes
    /// tracing ask every live subscriber, this capture too.
    pub(crate) fn captured(run: impl FnOnce()) -> String {
        static QUIET: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        QUIET.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
        let capture = Capture::default();
        tracing::subscriber::with_default(capture.clone(), run);
        capture.0.lock().unwrap().clone()
    }

    /// NEX-364: another test's thread can meet a log line first, with no
    /// capture there; the capture must still get the line.
    #[test]
    fn captured_gets_a_line_another_thread_met_first() {
        fn warn() {
            tracing::warn!("a line two threads write");
        }
        let log = captured(|| {
            std::thread::spawn(warn).join().unwrap();
            warn();
        });
        assert!(log.contains("a line two threads write"), "{log}");
    }

    /// Unknown enum values remain unknown without putting host text in logs.
    #[test]
    fn unknown_search_enums_do_not_log_host_text() {
        let marker = "private-host-marker\u{1b}[31m";
        let log = captured(|| {
            let details = super::details(Some(marker), None, None);
            assert!(!details.review_known);
            assert_eq!(super::rollup_state(Some(marker)), (None, false));
            assert_eq!(super::mergeable(Some(marker)), None);
        });
        assert!(log.contains("mergeable"), "{log}");
        assert!(log.contains("reviewDecision"), "{log}");
        assert!(log.contains("statusCheckRollup"), "{log}");
        assert!(!log.contains("private-host-marker"), "{log}");
    }

    /// NEX-151: approvals and change requests are counted only from a
    /// whole list of states gic knows; otherwise they stay unknown, never 0.
    #[test]
    fn opinions_are_counted_only_from_a_whole_known_list() {
        use gic_core::review::{Bots, Opinions};
        let read = |list: serde_json::Value| super::opinions(serde_json::from_value(list).unwrap());
        let states = |s: &[&str], total: usize| {
            serde_json::json!({ "totalCount": total,
                "nodes": s.iter().map(|s| serde_json::json!({ "state": s })).collect::<Vec<_>>() })
        };
        assert_eq!(
            read(states(&["APPROVED", "CHANGES_REQUESTED", "APPROVED"], 3)),
            Some(Opinions {
                approved: 2,
                changes_requested: 1,
                bots: None,
            })
        );
        assert_eq!(
            read(states(&[], 0)),
            Some(Opinions {
                approved: 0,
                changes_requested: 0,
                bots: Some(Bots {
                    approved: 0,
                    changes_requested: 0
                }),
            })
        );
        assert_eq!(read(states(&["APPROVED"], 21)), None, "a cut list");
        assert_eq!(read(serde_json::Value::Null), None, "GitHub did not say");
        let marker = "private-host-marker";
        let log = captured(|| assert_eq!(read(states(&[marker], 1)), None));
        assert!(log.contains("latestOpinionatedReviews"), "{log}");
        assert!(!log.contains(marker), "{log}");
    }

    /// NEX-237: approvals by bots are counted apart, from the type GitHub
    /// gives each author, never from its login. A user named like a bot
    /// is a user; an author with no type makes the bots unknown, not 0.
    #[test]
    fn bot_opinions_are_counted_from_the_host_type() {
        use gic_core::review::{Bots, Opinions};
        let read = |list: serde_json::Value| super::opinions(serde_json::from_value(list).unwrap());
        let said = |s: &[(&str, serde_json::Value)]| {
            serde_json::json!({ "totalCount": s.len(),
                "nodes": s.iter()
                    .map(|(s, a)| serde_json::json!({ "state": s, "author": a }))
                    .collect::<Vec<_>>() })
        };
        let of = |t: &str| serde_json::json!({ "__typename": t });
        assert_eq!(
            read(said(&[
                ("APPROVED", of("Bot")),
                ("APPROVED", of("User")),
                ("APPROVED", of("Mannequin")),
                ("CHANGES_REQUESTED", of("Bot")),
                ("COMMENTED", serde_json::Value::Null),
            ])),
            Some(Opinions {
                approved: 3,
                changes_requested: 1,
                bots: Some(Bots {
                    approved: 1,
                    changes_requested: 1
                }),
            })
        );
        let only_bot = read(said(&[("APPROVED", of("Bot"))])).unwrap();
        assert!(only_bot.only_bots_approved());
        assert_eq!(only_bot.approved_by_people(), Some(0));
        for unknown in [serde_json::Value::Null, of("SomethingNew")] {
            let o = read(said(&[("APPROVED", of("Bot")), ("APPROVED", unknown)])).unwrap();
            assert_eq!((o.approved, o.bots), (2, None));
            assert!(!o.only_bots_approved(), "not known is not bots only");
        }
    }
}
