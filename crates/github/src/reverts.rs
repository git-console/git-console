//! Which commit a revert reverts, when its message does not say.
//!
//! GitHub's revert button writes "Reverts owner/repo#12" in the PR. A
//! squash can keep that line, the commit's own "This reverts commit …",
//! or only the title, by a setting of the repo. In 57 popular repos
//! (October to December 2026) 234 commits named a whole ID, 49 a PR, and
//! 109 had only a title. So a PR that is named is asked for its merge
//! commit, and a title for the text of its own PR. Nothing is taken from
//! a title alone but the number in it, and only where the titles agree.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use gic_core::landed::{
    MainCommit, NamedPr, RevertNames, RevertRead, RevertTitle, revert_names, revert_title,
    without_pr,
};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// Commits or PRs per query. Each costs 1 point for the whole query
/// (2027-01-02).
const PER_QUERY: usize = 20;

/// What this session settled, by commit: a page of history is read again
/// and again, and what its commits revert does not change.
pub type Memo = Mutex<HashMap<String, RevertRead>>;

/// A commit whose message alone does not say what it reverts.
#[derive(Debug)]
pub(crate) struct Open {
    /// Its place in the page.
    at: usize,
    names: RevertNames,
    /// Its whole title, when that says "revert" and its message names
    /// nothing.
    title: Option<String>,
    /// The title that the reverted commit must have, without its PR
    /// number: nothing but the revert's title, or a list in its PR, names
    /// the PR.
    of: Option<String>,
}

/// What the message of the commit at `at` says it reverts, or what is
/// left to ask. `tip`: the message of a merge's merged branch tip.
pub(crate) fn read(
    at: usize,
    headline: &str,
    body: &str,
    tip: &str,
) -> std::result::Result<RevertRead, Open> {
    let names = revert_names(&[body, tip]);
    let open = |names, title| Open {
        at,
        names,
        title,
        of: None,
    };
    if names.unclear {
        return Ok(RevertRead::NotKnown);
    }
    if !names.prs.is_empty() {
        return Err(open(names, None));
    }
    if names.commits.is_empty() {
        let title = whole_title(headline, body);
        if revert_title(&title).is_some() {
            return Err(open(names, Some(title)));
        }
    }
    Ok(RevertRead::of(names.commits))
}

/// GitHub cuts a long title at 72 characters with "…" and starts the body
/// with "…" and the rest of it.
fn whole_title(headline: &str, body: &str) -> String {
    match (headline.strip_suffix('…'), body.strip_prefix('…')) {
        (Some(start), Some(rest)) => format!("{start}{}", rest.lines().next().unwrap_or("")),
        _ => headline.to_owned(),
    }
}

/// Settle each commit of `open` in `commits`. One that GitHub does not
/// answer for stays `NotRead`, which a later sync asks again. `Err`: a
/// rate limit or a refused token.
pub(crate) async fn settle(
    client: &Client,
    repo_node_id: &str,
    memo: &Memo,
    commits: &mut [MainCommit],
    mut open: Vec<Open>,
) -> Result<()> {
    let known = |oid: &str| {
        let memo = memo.lock().unwrap_or_else(|e| e.into_inner());
        memo.get(oid).cloned()
    };
    open.retain(|o| {
        let c = &mut commits[o.at];
        c.reverts = known(&c.oid).unwrap_or(RevertRead::NotRead);
        c.reverts == RevertRead::NotRead
    });
    if open.is_empty() {
        return Ok(());
    }
    let mut done: Vec<(usize, RevertRead)> = Vec::new();
    // First the titles: the text of each revert's own PR names more PRs.
    let titled: Vec<&str> = (open.iter().filter(|o| o.title.is_some()))
        .map(|o| commits[o.at].oid.as_str())
        .collect();
    let texts = or_later(own_texts(client, repo_node_id, &titled).await)?;
    open.retain_mut(|o| {
        let Some(title) = o.title.take() else {
            return true;
        };
        let Some(text) = texts.get(commits[o.at].oid.as_str()) else {
            return false;
        };
        o.names = revert_names(&[text]);
        if o.names.is_empty() {
            match revert_title(&title) {
                Some(RevertTitle::Of(of)) => {
                    let (of, number) = without_pr(of);
                    o.of = Some(of.to_owned());
                    o.names.prs = listed_prs(text);
                    if o.names.prs.is_empty() {
                        let named = number.map(|number| NamedPr { repo: None, number });
                        o.names.prs.extend(named);
                    }
                    o.names.unclear = o.names.prs.is_empty();
                }
                // A person's words, and the PR names nothing either.
                _ => {
                    done.push((o.at, RevertRead::None));
                    return false;
                }
            }
        }
        if o.names.unclear {
            done.push((o.at, RevertRead::NotKnown));
        }
        !o.names.unclear
    });
    let numbers: BTreeSet<u64> = (open.iter().flat_map(|o| &o.names.prs))
        .map(|p| p.number)
        .collect();
    let numbers: Vec<u64> = numbers.into_iter().collect();
    let prs = or_later(landed_prs(client, repo_node_id, &numbers).await)?;
    for o in open {
        // A PR that was not answered: asked again.
        if !o.names.prs.iter().all(|p| prs.contains_key(&p.number)) {
            continue;
        }
        let at = commits[o.at].committed_at_ms;
        let of: Option<Vec<String>> = (o.names.prs.iter())
            .map(|named| {
                let pr = prs.get(&named.number)?.as_ref()?;
                let same_repo =
                    (named.repo.as_ref()).is_none_or(|r| r.eq_ignore_ascii_case(&pr.repo));
                let before = at.is_some_and(|at| pr.merged_ms <= at);
                let titled = (o.of.as_ref()).is_none_or(|t| *t == without_pr(&pr.title).0);
                (same_repo && before && titled).then(|| pr.oid.clone())
            })
            .collect();
        let read = match of {
            Some(oids) => RevertRead::of(o.names.commits.into_iter().chain(oids)),
            None => RevertRead::NotKnown,
        };
        done.push((o.at, read));
    }
    let mut memo = memo.lock().unwrap_or_else(|e| e.into_inner());
    for (at, read) in done {
        memo.insert(commits[at].oid.clone(), read.clone());
        commits[at].reverts = read;
    }
    Ok(())
}

/// The PRs that a list in a PR's text says it reverts ("- Reverts #12."):
/// no place where GitHub writes one, so only a PR with the right title
/// counts.
fn listed_prs(text: &str) -> Vec<NamedPr> {
    let item = |l: &'_ str| {
        let l = l.trim_start();
        (["- ", "* ", "+ "].iter().find_map(|b| l.strip_prefix(b))).map(str::to_owned)
    };
    let items: Vec<String> = text.lines().filter_map(item).collect();
    revert_names(&[&items.join("\n")]).prs
}

/// What a read gave. A failure that can pass leaves its commits for a
/// later sync: it must not fail the read of what landed.
fn or_later<T: Default>(read: Result<T>) -> Result<T> {
    match read {
        Err(e) if !e.stops_all() => {
            tracing::warn!(
                code = e.code().as_str(),
                "what a revert reverts was not read: {}",
                e.log_text()
            );
            Ok(T::default())
        }
        other => other,
    }
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("revert answer is missing or has an invalid {what}"),
    }
}

/// `query ($id: ID!, $n0: T!, …)` with one aliased field of the repo each.
fn batch(n: usize, kind: &str, more: &str, field: impl Fn(usize) -> String) -> String {
    let vars: String = (0..n).map(|i| format!(", $n{i}: {kind}!")).collect();
    let fields: String = (0..n).map(field).collect();
    format!(
        "query ($id: ID!{vars}) {{ node(id: $id) {{ ... on Repository {{\n{more}{fields}}} }} }}"
    )
}

/// The PRs that brought each commit to the branch, with their text.
pub(crate) fn own_query(commits: usize) -> String {
    batch(commits, "GitObjectID", "", |i| {
        format!(
            "n{i}: object(oid: $n{i}) {{ ... on Commit {{ \
             associatedPullRequests(first: 5) {{ nodes {{ body mergeCommit {{ oid }} }} }} }} }}\n"
        )
    })
}

/// Each named PR's merge commit, and what tells how it was merged.
pub(crate) fn prs_query(prs: usize) -> String {
    batch(
        prs,
        "Int",
        "nameWithOwner defaultBranchRef { name }\n",
        |i| {
            format!(
                "n{i}: pullRequest(number: $n{i}) {{ merged mergedAt baseRefName \
                 commits {{ totalCount }} mergeCommit {{ oid messageHeadline messageBody \
                 associatedPullRequests(first: 5) {{ nodes {{ number }} }} \
                 parents(first: 1) {{ totalCount nodes {{ \
                 associatedPullRequests(first: 5) {{ nodes {{ number }} }} }} }} }} }}\n"
            )
        },
    )
}

#[derive(Debug, Deserialize)]
struct NodeData {
    node: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnCommit {
    associated_pull_requests: Nodes<OwnPr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnPr {
    body: String,
    merge_commit: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

/// By commit: the text of the PR that it merged. Empty: it merged none.
async fn own_texts(
    client: &Client,
    repo_node_id: &str,
    oids: &[&str],
) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    for part in oids.chunks(PER_QUERY) {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, oid) in part.iter().enumerate() {
            values.insert(format!("n{i}"), (*oid).into());
        }
        let mut repo = client
            .graphql::<NodeData>(&own_query(part.len()), values.into())
            .await?
            .data
            .node
            .ok_or_else(|| bad(client, "repository"))?;
        for (i, oid) in part.iter().enumerate() {
            let commit = repo.remove(&format!("n{i}")).unwrap_or_default();
            let commit: OwnCommit =
                serde_json::from_value(commit).map_err(|_| bad(client, "commit"))?;
            let own = (commit.associated_pull_requests.nodes.into_iter().flatten())
                .find(|p| p.merge_commit.as_ref().is_some_and(|m| m.oid == *oid));
            out.insert((*oid).to_owned(), own.map_or(String::new(), |p| p.body));
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrNode {
    merged: bool,
    merged_at: Option<String>,
    base_ref_name: String,
    commits: Count,
    merge_commit: Option<MergeCommit>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
struct Number {
    number: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeCommit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    message_headline: String,
    message_body: String,
    associated_pull_requests: Nodes<Number>,
    parents: Parents,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parents {
    total_count: u64,
    nodes: Vec<Option<Parent>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Parent {
    associated_pull_requests: Nodes<Number>,
}

/// A PR that is one commit of the default branch.
#[derive(Debug)]
struct LandedPr {
    /// `owner/repo`, as GitHub writes it.
    repo: String,
    oid: String,
    /// The whole title of that commit.
    title: String,
    merged_ms: i64,
}

/// By number: the one commit of the default branch that each PR is.
/// `None`: it is not one for sure. It did not merge there, GitHub names
/// another PR for the commit, or it landed as several (a rebase), of
/// which GitHub names the last only. GitHub fails a whole query for a
/// number that is no PR: such a query is read in halves.
async fn landed_prs(
    client: &Client,
    repo_node_id: &str,
    numbers: &[u64],
) -> Result<HashMap<u64, Option<LandedPr>>> {
    let mut out = HashMap::new();
    let mut todo: Vec<&[u64]> = numbers.chunks(PER_QUERY).collect();
    while let Some(part) = todo.pop() {
        let mut values = serde_json::Map::new();
        values.insert("id".into(), repo_node_id.into());
        for (i, n) in part.iter().enumerate() {
            values.insert(format!("n{i}"), (*n).into());
        }
        let answer = client
            .graphql::<NodeData>(&prs_query(part.len()), values.into())
            .await;
        let mut repo = match answer {
            Ok(a) => a.data.node.ok_or_else(|| bad(client, "repository"))?,
            Err(Error::NotFound { .. }) if part.len() > 1 => {
                let (a, b) = part.split_at(part.len() / 2);
                todo.extend([a, b]);
                continue;
            }
            Err(Error::NotFound { .. }) => {
                out.insert(part[0], None);
                continue;
            }
            Err(e) => return Err(e),
        };
        let text = |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).map(str::to_owned);
        let name = text(repo.get("nameWithOwner")).ok_or_else(|| bad(client, "name"))?;
        let branch = text(repo.get("defaultBranchRef").and_then(|b| b.get("name")));
        for (i, n) in part.iter().enumerate() {
            let pr = repo.remove(&format!("n{i}")).unwrap_or_default();
            let pr: PrNode = serde_json::from_value(pr).map_err(|_| bad(client, "PR"))?;
            out.insert(*n, landed_pr(*n, pr, &name, branch.as_deref()));
        }
    }
    Ok(out)
}

fn landed_pr(number: u64, pr: PrNode, repo: &str, branch: Option<&str>) -> Option<LandedPr> {
    let merged_ms = pr.merged_at.as_deref().and_then(parse_ms)?;
    let c = pr.merge_commit?;
    let of = |prs: &Nodes<Number>| -> Vec<u64> {
        prs.nodes.iter().flatten().map(|p| p.number).collect()
    };
    let under = c.parents.nodes.iter().flatten().next();
    let several = c.parents.total_count < 2
        && pr.commits.total_count > 1
        && under.is_some_and(|p| of(&p.associated_pull_requests).contains(&number));
    (pr.merged
        && branch == Some(pr.base_ref_name.as_str())
        && of(&c.associated_pull_requests) == [number]
        && !several)
        .then(|| LandedPr {
            repo: repo.to_owned(),
            title: whole_title(&c.message_headline, &c.message_body),
            oid: c.oid,
            merged_ms,
        })
}
