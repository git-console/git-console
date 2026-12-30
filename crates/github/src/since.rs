//! What changed since the viewer's latest review (NEX-38).
//!
//! GitHub's REST compare knows only `base...head`, which diffs from the merge
//! base: after a force push it shows changes that are not new. So the files
//! come from the two commits' trees: git trees are content-addressed, and a
//! subtree with the same ID is the same, so only differing directories are
//! read, one query per level. It gives the exact paths, not line counts.
//! Checked on a sandbox repo with a force push (2026-09-25).

use std::collections::BTreeMap;

use gic_core::review::{CommitLine, FileChange, FileChangeKind, ReviewedAt, SinceReview};
use gic_core::{Error, Result};
use gic_proto::is_oid;
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// About 1 point.
pub const START: &str = "query ($id: ID!, $reviewed: GitObjectID!) {
  node(id: $id) {
    __typename
    ... on PullRequest {
      headRefOid
      repository { id reviewed: object(oid: $reviewed) { ... on Commit { tree { oid } } } }
      commits(last: 100) { nodes { commit { oid messageHeadline tree { oid } } } }
      files(first: 100) { totalCount nodes { path changeType } }
      timelineItems(last: 100, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT]) {
        nodes { ... on HeadRefForcePushedEvent { createdAt } }
      }
    }
  }
}";

/// Tree pairs read per query (two aliases each).
const PAIRS_PER_QUERY: usize = 40;
/// Queries the walk may make after the first one.
const MAX_QUERIES: usize = 10;
/// Paths listed at most.
pub const MAX_FILES: usize = 300;

#[derive(Debug, Deserialize)]
struct StartData {
    node: Option<StartNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartNode {
    #[serde(rename = "__typename")]
    typename: String,
    #[serde(default, deserialize_with = "crate::oid::optional")]
    head_ref_oid: Option<String>,
    repository: Option<Repo>,
    commits: Option<Nodes<CommitNode>>,
    files: Option<PrFiles>,
    timeline_items: Option<Nodes<Pushed>>,
}

#[derive(Debug, Deserialize)]
struct Repo {
    id: String,
    reviewed: Option<WithTree>,
}

#[derive(Debug, Deserialize)]
struct WithTree {
    tree: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrFiles {
    total_count: usize,
    nodes: Vec<Option<PrFile>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrFile {
    path: String,
    change_type: String,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: GqlCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCommit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    message_headline: String,
    tree: Oid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pushed {
    created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
}

#[derive(Debug, Deserialize)]
struct TreeNode {
    entries: Option<Vec<Entry>>,
}

pub async fn since_review(
    client: &Client,
    pr_node_id: &str,
    reviewed: &ReviewedAt,
) -> Result<SinceReview> {
    let host = client.host();
    let bad = |what: &str| Error::Host {
        host: host.to_string(),
        message: format!("review changes answer is missing or has an invalid {what}"),
    };
    if !is_oid(&reviewed.commit_oid) {
        return Err(Error::Internal(
            "the reviewed commit is not an object ID".into(),
        ));
    }
    let answer = client
        .graphql::<StartData>(
            START,
            serde_json::json!({ "id": pr_node_id, "reviewed": reviewed.commit_oid }),
        )
        .await?;
    let node = answer.data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.typename != "PullRequest" {
        return Err(bad("type"));
    }
    let head_oid = node.head_ref_oid.ok_or_else(|| bad("head commit"))?;
    let repo = node.repository.ok_or_else(|| bad("repository"))?;
    let commits: Vec<GqlCommit> = node
        .commits
        .ok_or_else(|| bad("commit list"))?
        .nodes
        .into_iter()
        .flatten()
        .map(|c| c.commit)
        .collect();
    // The list and the head must describe one moment.
    let head = commits.last().ok_or_else(|| bad("commit list"))?;
    if head.oid != head_oid {
        return Err(Error::Host {
            host: host.to_string(),
            message: "the PR's head commit changed during the query; try again".into(),
        });
    }
    let head_tree = head.tree.oid.clone();
    let new_commits = commits
        .iter()
        .position(|c| c.oid == reviewed.commit_oid)
        .map(|at| {
            commits[at + 1..]
                .iter()
                .map(|c| CommitLine {
                    oid: c.oid.clone(),
                    headline: c.message_headline.clone(),
                })
                .collect()
        });
    let mut force_pushes = 0;
    for p in node
        .timeline_items
        .into_iter()
        .flat_map(|t| t.nodes)
        .flatten()
    {
        let at = p.created_at.ok_or_else(|| bad("force push time"))?;
        if parse_ms(&at).ok_or_else(|| bad("force push time"))? > reviewed.submitted_at_ms {
            force_pushes += 1;
        }
    }
    let reviewed_tree = repo.reviewed.and_then(|c| c.tree).map(|t| t.oid);
    let (mut files, files_complete) = match &reviewed_tree {
        Some(a) => {
            let (changes, complete) = walk(client, &repo.id, a, &head_tree).await?;
            let files = changes
                .into_iter()
                .map(|c| FileChange {
                    path: c.path,
                    kind: c.kind,
                    dir: c.dir,
                    in_pr: None,
                })
                .collect();
            (files, complete)
        }
        None => (Vec::new(), false),
    };
    mark_in_pr(&mut files, node.files.ok_or_else(|| bad("file list"))?);
    Ok(SinceReview {
        reviewed: reviewed.clone(),
        head_oid,
        new_commits,
        force_pushes,
        reviewed_found: reviewed_tree.is_some(),
        files,
        files_complete,
    })
}

/// Mark each change that is in the PR's own diff. The host lists at most
/// 100 files; past that, nothing is known. A removal outside the list can
/// be the old side of a rename, whose old path the host does not give.
fn mark_in_pr(files: &mut [FileChange], pr: PrFiles) {
    let listed: Vec<PrFile> = pr.nodes.into_iter().flatten().collect();
    if pr.total_count > listed.len() {
        return;
    }
    let renames = listed.iter().any(|f| f.change_type == "RENAMED");
    for f in files {
        let inside = |p: &str| {
            if f.dir {
                p.strip_prefix(f.path.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            } else {
                p == f.path
            }
        };
        let hit = listed.iter().any(|p| inside(&p.path));
        f.in_pr = if hit || f.kind != FileChangeKind::Removed || !renames {
            Some(hit)
        } else {
            None
        };
    }
}

/// Pairs of trees still to compare: the directory and both tree IDs.
type Frontier = Vec<(String, String, String)>;

/// An object in a tree: its ID and git type (`blob`, `tree`, `commit`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Object {
    pub oid: String,
    pub kind: String,
}

/// One path that differs between two trees, with the object on each
/// side (NEX-233 needs both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeChange {
    pub path: String,
    pub kind: FileChangeKind,
    /// A whole directory added or removed.
    pub dir: bool,
    pub a: Option<Object>,
    pub b: Option<Object>,
}

/// Compare two trees, reading only the directories whose IDs differ.
/// At most `MAX_FILES` changes; `false`: the walk stopped before the
/// end.
pub(crate) async fn walk(
    client: &Client,
    repo_id: &str,
    a: &str,
    b: &str,
) -> Result<(Vec<TreeChange>, bool)> {
    let mut files = Vec::new();
    let mut frontier: Frontier = if a == b {
        Vec::new()
    } else {
        vec![(String::new(), a.to_owned(), b.to_owned())]
    };
    let mut queries = 0;
    while !frontier.is_empty() {
        if queries == MAX_QUERIES || files.len() >= MAX_FILES {
            return Ok((files, false));
        }
        queries += 1;
        let take = frontier.len().min(PAIRS_PER_QUERY);
        let batch: Frontier = frontier.drain(..take).collect();
        let trees = read_trees(client, repo_id, &batch).await?;
        for ((dir, _, _), (left, right)) in batch.into_iter().zip(trees) {
            diff(&dir, left, right, &mut files, &mut frontier);
        }
    }
    let complete = files.len() <= MAX_FILES;
    files.truncate(MAX_FILES);
    Ok((files, complete))
}

/// The query for `pairs` pairs of trees: pair `i` is `a{i}` and `b{i}`.
pub(crate) fn trees_query(pairs: usize) -> String {
    let mut vars = vec!["$repo: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..pairs {
        for side in ["a", "b"] {
            let name = format!("{side}{i}");
            vars.push(format!("${name}: GitObjectID!"));
            fields.push_str(&format!(
                "{name}: object(oid: ${name}) {{ ... on Tree {{ entries {{ name type oid }} }} }}\n"
            ));
        }
    }
    format!(
        "query ({}) {{ node(id: $repo) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// Read both trees of each pair in one query.
async fn read_trees(
    client: &Client,
    repo_id: &str,
    batch: &[(String, String, String)],
) -> Result<Vec<(Vec<Entry>, Vec<Entry>)>> {
    let host = client.host();
    let bad = || Error::Host {
        host: host.to_string(),
        message: "a tree in the review changes answer is missing".into(),
    };
    let mut values = serde_json::Map::new();
    values.insert("repo".into(), repo_id.into());
    for (i, (_, a, b)) in batch.iter().enumerate() {
        for (side, oid) in [("a", a), ("b", b)] {
            if !is_oid(oid) {
                return Err(bad());
            }
            values.insert(format!("{side}{i}"), oid.as_str().into());
        }
    }
    let query = trees_query(batch.len());
    let answer = client
        .graphql::<serde_json::Value>(&query, serde_json::Value::Object(values))
        .await?;
    let repo = answer.data.get("node").ok_or_else(bad)?;
    let entries = |name: String| -> Result<Vec<Entry>> {
        let tree: TreeNode =
            serde_json::from_value(repo.get(&name).cloned().ok_or_else(bad)?).map_err(|_| bad())?;
        tree.entries.ok_or_else(bad)
    };
    (0..batch.len())
        .map(|i| Ok((entries(format!("a{i}"))?, entries(format!("b{i}"))?)))
        .collect()
}

/// Compare one directory's entries: equal IDs are skipped, differing
/// subtrees go to the frontier, everything else is a change.
fn diff(
    dir: &str,
    left: Vec<Entry>,
    right: Vec<Entry>,
    files: &mut Vec<TreeChange>,
    frontier: &mut Frontier,
) {
    let path = |name: &str| {
        if dir.is_empty() {
            name.to_owned()
        } else {
            format!("{dir}/{name}")
        }
    };
    let mut both: BTreeMap<String, (Option<Entry>, Option<Entry>)> = BTreeMap::new();
    for e in left {
        let name = e.name.clone();
        both.entry(name).or_default().0 = Some(e);
    }
    for e in right {
        let name = e.name.clone();
        both.entry(name).or_default().1 = Some(e);
    }
    let object = |e: &Entry| Object {
        oid: e.oid.clone(),
        kind: e.kind.clone(),
    };
    let change = |name: &str, a: Option<&Entry>, b: Option<&Entry>, kind| TreeChange {
        path: path(name),
        kind,
        dir: a.or(b).is_some_and(|e| e.kind == "tree"),
        a: a.map(object),
        b: b.map(object),
    };
    for (name, pair) in both {
        match pair {
            (Some(a), Some(b)) if a.oid == b.oid && a.kind == b.kind => {}
            (Some(a), Some(b)) if a.kind == "tree" && b.kind == "tree" => {
                frontier.push((path(&name), a.oid, b.oid));
            }
            (Some(a), Some(b)) if a.kind == b.kind => {
                files.push(change(&name, Some(&a), Some(&b), FileChangeKind::Modified));
            }
            (Some(a), Some(b)) => {
                files.push(change(&name, Some(&a), None, FileChangeKind::Removed));
                files.push(change(&name, None, Some(&b), FileChangeKind::Added));
            }
            (Some(a), None) => files.push(change(&name, Some(&a), None, FileChangeKind::Removed)),
            (None, Some(b)) => files.push(change(&name, None, Some(&b), FileChangeKind::Added)),
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, kind: &str, oid: &str) -> Entry {
        Entry {
            name: name.into(),
            kind: kind.into(),
            oid: oid.into(),
        }
    }

    #[test]
    fn a_directory_diff_names_every_change_and_walks_only_changed_subtrees() {
        let mut files = Vec::new();
        let mut frontier = Vec::new();
        diff(
            "src",
            vec![
                e("same.rs", "blob", "1"),
                e("edited.rs", "blob", "2"),
                e("gone.rs", "blob", "3"),
                e("old", "tree", "4"),
                e("deep", "tree", "5"),
                e("flip", "blob", "6"),
            ],
            vec![
                e("same.rs", "blob", "1"),
                e("edited.rs", "blob", "2b"),
                e("new.rs", "blob", "7"),
                e("deep", "tree", "5b"),
                e("flip", "tree", "8"),
            ],
            &mut files,
            &mut frontier,
        );
        let got: Vec<(String, FileChangeKind, bool)> =
            files.into_iter().map(|f| (f.path, f.kind, f.dir)).collect();
        use FileChangeKind::*;
        assert_eq!(
            got,
            [
                ("src/edited.rs".into(), Modified, false),
                ("src/flip".into(), Removed, false),
                ("src/flip".into(), Added, true),
                ("src/gone.rs".into(), Removed, false),
                ("src/new.rs".into(), Added, false),
                ("src/old".into(), Removed, true),
            ]
        );
        assert_eq!(frontier, [("src/deep".into(), "5".into(), "5b".into())]);
    }

    /// NEX-60 (P8): a path outside the PR's own diff is marked; an
    /// answer that cannot tell leaves the mark unknown.
    #[test]
    fn changes_outside_the_pr_diff_are_marked() {
        let change = |path: &str, kind, dir| FileChange {
            path: path.into(),
            kind,
            dir,
            in_pr: None,
        };
        let pr = |total: usize, files: &[(&str, &str)]| PrFiles {
            total_count: total,
            nodes: files
                .iter()
                .map(|(p, t)| {
                    Some(PrFile {
                        path: (*p).into(),
                        change_type: (*t).into(),
                    })
                })
                .collect(),
        };
        use FileChangeKind::*;
        let mut files = vec![
            change("src/a.rs", Modified, false),
            change("main.rs", Modified, false),
            change("docs", Added, true),
            change("doc", Added, true),
            change("old.rs", Removed, false),
        ];
        let listed = [("src/a.rs", "MODIFIED"), ("docs/x.md", "ADDED")];
        mark_in_pr(&mut files, pr(2, &listed));
        let marks: Vec<_> = files.iter().map(|f| f.in_pr).collect();
        assert_eq!(
            marks,
            [
                Some(true),
                Some(false),
                Some(true),
                Some(false),
                Some(false)
            ]
        );

        // A rename hides its old path: a removal is not known.
        let renamed = [("src/a.rs", "MODIFIED"), ("new.rs", "RENAMED")];
        mark_in_pr(&mut files, pr(2, &renamed));
        assert_eq!(files[4].in_pr, None);
        assert_eq!(files[1].in_pr, Some(false));

        // More files than listed: nothing is known.
        let mut files = vec![change("main.rs", Modified, false)];
        mark_in_pr(&mut files, pr(101, &listed));
        assert_eq!(files[0].in_pr, None);
    }

    #[test]
    fn only_object_ids_reach_a_query() {
        assert!(is_oid(&"a".repeat(40)));
        assert!(is_oid(&"0".repeat(64)));
        assert!(!is_oid("abc"));
        assert!(!is_oid(&format!("{}\") {{", "a".repeat(37))));
    }
}
