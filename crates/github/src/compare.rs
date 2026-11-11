//! Compare two versions of a PR (NEX-233, part 2). See
//! `ngt_core::xray::compare` for what each case means.
//!
//! Steps, each a small request:
//! 1. `START` (GraphQL, 1 point): the PR's base, its repo's node ID and
//!    both heads' trees. A head GitHub no longer has stops the compare.
//! 2. Each head's merge base with the base, and its tree: REST
//!    `compare/{base}...{head}` on page 2 with one commit a page. GitHub
//!    sends the merge base and the status on every page but the files
//!    only on page 1 (up to 300 files, 2.7 MB on big repos). This is not
//!    documented: a fixture and the weekly contract guard it, and a page
//!    without a merge base falls back to page 1.
//! 3. One merge base: the same page-2 compare of the two heads says
//!    whether the newer one descends from the older one (`ahead`). Then
//!    page 1 of that compare lists the files with GitHub's counts.
//!    Otherwise the two trees are walked (`since::walk`).
//! 4. Two merge bases: the four trees (each head and its merge base) are
//!    walked together (`walk_bases`), reading only directories where the
//!    heads differ and a head differs from its merge base. A directory
//!    where each head holds what its merge base holds is the base's
//!    alone: it folds as one row, unread. So the base's files never push
//!    the PR's past the cap, and no path is looked up one by one. Then
//!    page 1 of `compare/{merge_base}...{head}` for each version lists its
//!    own change with GitHub's counts and renames (NEX-247, `own_change`),
//!    and `xray::compare::own_files` joins the three.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ngt_core::diff::FileStatus;
use ngt_core::review::FileChangeKind;
use ngt_core::xray::compare::{Ask, Compare, CompareFile, How, Lines, MAX_FILES};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::since::{TreeChange, is_oid, walk};

/// About 1 point.
pub const START: &str = "query ($pr: ID!, $a: GitObjectID!, $b: GitObjectID!) {
  node(id: $pr) {
    __typename
    ... on PullRequest {
      baseRefOid
      repository {
        id
        a: object(oid: $a) { ... on Commit { tree { oid } } }
        b: object(oid: $b) { ... on Commit { tree { oid } } }
      }
    }
  }
}";

/// Trees read per query in the walk of four trees.
const TREES_PER_QUERY: usize = 80;
/// Queries that walk may make.
const MAX_QUERIES: usize = 10;

#[derive(Debug, Deserialize)]
struct StartData {
    node: Option<StartNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartNode {
    #[serde(rename = "__typename")]
    typename: String,
    base_ref_oid: Option<String>,
    repository: Option<StartRepo>,
}

#[derive(Debug, Deserialize)]
struct StartRepo {
    id: String,
    a: Option<WithTree>,
    b: Option<WithTree>,
}

/// A commit, or `{}` for another kind of object.
#[derive(Debug, Deserialize)]
struct WithTree {
    tree: Option<Oid>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

/// A REST compare, as much as ngt reads of it.
#[derive(Debug, Deserialize)]
struct RestCompare {
    status: String,
    merge_base_commit: Option<Sha>,
    files: Option<Vec<RestFile>>,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
    commit: Option<ShaCommit>,
}

#[derive(Debug, Deserialize)]
struct ShaCommit {
    tree: Option<Tree>,
}

#[derive(Debug, Deserialize)]
struct Tree {
    sha: String,
}

#[derive(Debug, Deserialize)]
struct RestFile {
    filename: String,
    status: String,
    additions: u64,
    deletions: u64,
    previous_filename: Option<String>,
    /// The blob at the head; for a removed file, the old blob.
    sha: Option<String>,
    /// `None`: GitHub gave no patch (a binary, or a diff too large).
    patch: Option<String>,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("the compare answer is missing or has an invalid {what}"),
    }
}

/// How `to` relates to `from`: GitHub's status, their merge base and
/// its tree.
struct Relation {
    status: String,
    merge_base: String,
    tree: Option<String>,
}

/// The status and merge base of `from...to`, without the files.
async fn relation(client: &Client, repo_db_id: u64, from: &str, to: &str) -> Result<Relation> {
    let base = format!("/repositories/{repo_db_id}/compare/{from}...{to}?per_page=1");
    let (mut c, _) = client
        .rest_get::<RestCompare>(&format!("{base}&page=2"))
        .await?;
    if c.merge_base_commit.is_none() {
        // The undocumented page left the merge base out: page 1 has it.
        tracing::warn!("a compare's second page has no merge base; reading the first");
        c = client.rest_get::<RestCompare>(&base).await?.0;
    }
    let base = c
        .merge_base_commit
        .ok_or_else(|| bad(client, "merge base"))?;
    let merge_base = Some(base.sha.to_ascii_lowercase())
        .filter(|s| is_oid(s))
        .ok_or_else(|| bad(client, "merge base"))?;
    let tree = base
        .commit
        .and_then(|c| c.tree)
        .map(|t| t.sha.to_ascii_lowercase())
        .filter(|t| is_oid(t));
    Ok(Relation {
        status: c.status,
        merge_base,
        tree,
    })
}

pub async fn compare_versions(
    client: &Client,
    memo: &OwnMemo,
    ask: &Ask,
    started_ms: i64,
) -> Result<Compare> {
    let (a, b) = (ask.a.as_str(), ask.b.as_str());
    if !is_oid(a) || !is_oid(b) || a == b {
        return Err(Error::Internal("a compare needs two object IDs".into()));
    }
    let answer = client
        .graphql::<StartData>(
            START,
            serde_json::json!({ "pr": ask.pr_node_id, "a": a, "b": b }),
        )
        .await?;
    let node = answer.data.node.ok_or_else(|| Error::NotFound {
        what: "the pull request (deleted, or not visible to this token)".into(),
    })?;
    if node.typename != "PullRequest" {
        return Err(bad(client, "type"));
    }
    let base_oid = node
        .base_ref_oid
        .map(|o| o.to_ascii_lowercase())
        .filter(|o| is_oid(o))
        .ok_or_else(|| bad(client, "base"))?;
    let repo = node.repository.ok_or_else(|| bad(client, "repository"))?;
    use ngt_core::xray::compare::{HEAD_GONE, OLD_HEAD_GONE};
    let tree = |c: Option<WithTree>| c.and_then(|c| c.tree).map(|t| t.oid);
    // Which head is gone (NEX-314): a force push's old head is the one
    // GitHub collects.
    let gone = |what: &str| Error::NotFound { what: what.into() };
    let Some(a_tree) = tree(repo.a) else {
        return Err(gone(OLD_HEAD_GONE));
    };
    let Some(b_tree) = tree(repo.b) else {
        return Err(gone(HEAD_GONE));
    };
    // A head that is its own merge base is in the base (a merged PR):
    // its merge base says nothing.
    let own = |head: &str, r: Relation| (r.merge_base != head).then_some(r);
    let a_rel = relation(client, ask.repo_db_id, &base_oid, a).await;
    let a_rel = own(a, a_rel.map_err(|e| head_gone(e, OLD_HEAD_GONE))?);
    let b_rel = relation(client, ask.repo_db_id, &base_oid, b).await;
    let b_rel = own(b, b_rel.map_err(|e| head_gone(e, HEAD_GONE))?);
    let a_base = a_rel.as_ref().map(|r| r.merge_base.clone());
    let b_base = b_rel.as_ref().map(|r| r.merge_base.clone());
    let how = match (&a_base, &b_base) {
        (Some(x), Some(y)) if x == y => {
            let r = relation(client, ask.repo_db_id, a, b).await?;
            if r.status == "ahead" {
                How::Pushed
            } else {
                How::Rewritten
            }
        }
        (Some(_), Some(_)) => How::NewBase,
        _ => How::BaseNotKnown,
    };
    let (mut files, complete, own_complete) = match how {
        How::Pushed => {
            let (files, complete) = pushed_files(client, ask.repo_db_id, a, b).await?;
            (files, complete, None)
        }
        How::NewBase => {
            let tree = |r: &Option<Relation>| r.as_ref().and_then(|r| r.tree.clone());
            let (Some(ma), Some(mb)) = (tree(&a_rel), tree(&b_rel)) else {
                return Err(bad(client, "merge base tree"));
            };
            let root = Quad {
                path: String::new(),
                a: Some(a_tree),
                b: Some(b_tree),
                ma: Some(ma),
                mb: Some(mb),
            };
            let (walked, walk_complete, bases) = walk_bases(client, &repo.id, root).await?;
            // Each version's own change, against its own merge base.
            let (Some(base_a), Some(base_b)) = (&a_base, &b_base) else {
                return Err(bad(client, "merge base"));
            };
            let own_a = memo.read(client, ask.repo_db_id, base_a, a).await?;
            let own_b = memo.read(client, ask.repo_db_id, base_b, b).await?;
            let (mut files, complete, own_complete) =
                ngt_core::xray::compare::own_files(walked, walk_complete, &own_a, &own_b);
            let commits = [base_a.as_str(), a, base_b.as_str(), b];
            let read = Rebases {
                full_name: &ask.full_name,
                bases: &bases,
                commits,
            };
            fold_rebases(client, &read, &mut files, &own_a, &own_b).await?;
            (files, complete, Some(own_complete))
        }
        How::Rewritten | How::BaseNotKnown => {
            let (mut changes, complete) = walk(client, &repo.id, &a_tree, &b_tree).await?;
            // The walk stops after the directory that reached the cap.
            changes.truncate(MAX_FILES);
            (changes.into_iter().map(file_of).collect(), complete, None)
        }
    };
    files.sort_by(|x: &CompareFile, y| x.path.cmp(&y.path));
    Ok(Compare {
        a: a.to_owned(),
        b: b.to_owned(),
        base_oid,
        a_base,
        b_base,
        how,
        files,
        complete,
        fetched_at_ms: started_ms,
        own_complete,
    })
}

/// The compare of the base and a head that GraphQL still found: REST
/// answers 404 or 422 for a commit GitHub collected (doc 34), so that
/// is the head gone, never a missing repo or base.
///
/// This is an assumption: GitHub documents no reason for a 404 or 422
/// here. It is safe enough because the first query found the PR, its
/// repository, its base and both heads' trees a moment before, so the
/// one thing this compare can still miss is the head itself (collected
/// between the two reads, or answered by REST before GraphQL forgets
/// it). Nothing is stored on this path, and the error says only that
/// the head is gone.
fn head_gone(e: Error, what: &str) -> Error {
    match e {
        Error::NotFound { .. } => Error::NotFound { what: what.into() },
        Error::Host { message, .. } if message.starts_with("HTTP 422") => {
            Error::NotFound { what: what.into() }
        }
        e => e,
    }
}

/// The files of `a...b` when `b` descends from `a`: page 1 of GitHub's
/// compare, with its counts. At 300 files GitHub may have cut the list.
async fn pushed_files(
    client: &Client,
    repo_db_id: u64,
    a: &str,
    b: &str,
) -> Result<(Vec<CompareFile>, bool)> {
    let (c, _) = client
        .rest_get::<RestCompare>(&format!(
            "/repositories/{repo_db_id}/compare/{a}...{b}?per_page=1"
        ))
        .await?;
    let listed = c.files.ok_or_else(|| bad(client, "file list"))?;
    let complete = listed.len() < MAX_FILES;
    let files = listed
        .into_iter()
        .map(|f| {
            let lines = pushed_lines(&f);
            // Only a checked oid reaches the cache.
            let sha = f.sha.map(|s| s.to_ascii_lowercase()).filter(|s| is_oid(s));
            let removed = f.status == "removed";
            CompareFile {
                path: f.filename,
                previous_path: f.previous_filename,
                status: FileStatus::parse(&f.status),
                dir: false,
                a_blob: if removed { sha.clone() } else { None },
                b_blob: if removed { None } else { sha },
                lines,
                from_base: None,
            }
        })
        .collect();
    Ok((files, complete))
}

/// GitHub's patch of `path` in `a...b` and its counts (NEX-233, a plain
/// push), from page 1 of the compare: the request part 2 lists the files
/// with. `None` when GitHub sends no patch for it or does not list it.
pub async fn pushed_patch(
    client: &Client,
    repo_db_id: u64,
    a: &str,
    b: &str,
    path: &str,
) -> Result<Option<ngt_core::xray::version_diff::FilePatch>> {
    if !is_oid(a) || !is_oid(b) || a == b {
        return Err(Error::Internal("a compare needs two object IDs".into()));
    }
    let (c, _) = client
        .rest_get::<RestCompare>(&format!(
            "/repositories/{repo_db_id}/compare/{a}...{b}?per_page=1"
        ))
        .await?;
    let listed = c.files.ok_or_else(|| bad(client, "file list"))?;
    Ok(listed
        .into_iter()
        .find(|f| f.filename == path)
        .and_then(|f| {
            Some(ngt_core::xray::version_diff::FilePatch {
                patch: f.patch?,
                additions: f.additions,
                deletions: f.deletions,
            })
        }))
}

/// Own changes read in this session, by repo, merge base and head: two
/// commits never change, so Enter on a file reads none again (review of
/// #294: a page can be 2.7 MB). Only answers that came whole are kept, at
/// most `OwnMemo::KEPT`, the oldest dropped first.
#[derive(Debug, Default)]
pub struct OwnMemo(std::sync::Mutex<std::collections::VecDeque<(OwnKey, OwnRead)>>);

/// A repo by numeric ID, a merge base and a head.
type OwnKey = (u64, String, String);
type OwnRead = std::sync::Arc<ngt_core::xray::compare::OwnChange>;

impl OwnMemo {
    pub const KEPT: usize = 6;

    /// The own change of `base...head`, from memory or from GitHub.
    pub async fn read(
        &self,
        client: &Client,
        repo_db_id: u64,
        base: &str,
        head: &str,
    ) -> Result<std::sync::Arc<ngt_core::xray::compare::OwnChange>> {
        let key = (repo_db_id, base.to_owned(), head.to_owned());
        let kept = |m: &Self| {
            m.0.lock()
                .ok()
                .and_then(|q| q.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()))
        };
        if let Some(v) = kept(self) {
            return Ok(v);
        }
        let read = std::sync::Arc::new(own_change(client, repo_db_id, base, head).await?);
        if let Ok(mut q) = self.0.lock()
            && !q.iter().any(|(k, _)| *k == key)
        {
            if q.len() == Self::KEPT {
                q.pop_front();
            }
            q.push_back((key, read.clone()));
        }
        Ok(read)
    }
}

/// A version's own change (NEX-247): page 1 of GitHub's compare of its
/// merge base and its head, with GitHub's counts, renames and patches
/// (up to 300 files; then the list may be cut).
pub async fn own_change(
    client: &Client,
    repo_db_id: u64,
    base: &str,
    head: &str,
) -> Result<ngt_core::xray::compare::OwnChange> {
    if !is_oid(base) || !is_oid(head) || base == head {
        return Err(Error::Internal("a compare needs two object IDs".into()));
    }
    let (c, _) = client
        .rest_get::<RestCompare>(&format!(
            "/repositories/{repo_db_id}/compare/{base}...{head}?per_page=1"
        ))
        .await?;
    let listed = c.files.ok_or_else(|| bad(client, "file list"))?;
    let complete = listed.len() < MAX_FILES;
    let files = listed
        .into_iter()
        .map(|f| ngt_core::xray::compare::OwnFile {
            lines: pushed_lines(&f),
            blob: f.sha.map(|s| s.to_ascii_lowercase()).filter(|s| is_oid(s)),
            status: FileStatus::parse(&f.status),
            path: f.filename,
            previous_path: f.previous_filename,
            patch: f.patch,
        })
        .collect();
    Ok(ngt_core::xray::compare::OwnChange { files, complete })
}

/// GitHub's counts of a file, when it gave them.
fn pushed_lines(f: &RestFile) -> Lines {
    if counted(f.patch.is_some(), f.additions, f.deletions) {
        Lines::Counted {
            additions: f.additions,
            deletions: f.deletions,
        }
    } else {
        Lines::NotGiven
    }
}

/// Whether GitHub counted a file's lines in a REST compare or commit. A
/// binary, and a diff too large to show, come with no patch and 0 added,
/// 0 removed (live on microsoft/vscode d412f89: PNGs): that is no count,
/// never "no change". A rename or a copy with no patch and 0/0 is no
/// count either (review of #294): a renamed binary that changed reads so
/// too (yarnpkg/berry 3ad9e35, `.yarn/cache` zips), and these answers
/// give no old blob to tell it from a rename with no change.
pub(crate) fn counted(has_patch: bool, additions: u64, deletions: u64) -> bool {
    has_patch || additions > 0 || deletions > 0
}

/// A walked change as a compared file. Only git's own object types are
/// kept as objects; counts come later (a rewritten history) or never.
fn file_of(c: TreeChange) -> CompareFile {
    let oid = |o: Option<crate::since::Object>| {
        o.map(|o| o.oid.to_ascii_lowercase()).filter(|o| is_oid(o))
    };
    CompareFile {
        status: match c.kind {
            FileChangeKind::Added => FileStatus::Added,
            FileChangeKind::Removed => FileStatus::Removed,
            FileChangeKind::Modified => FileStatus::Modified,
        },
        path: c.path,
        previous_path: None,
        dir: c.dir,
        a_blob: oid(c.a),
        b_blob: oid(c.b),
        lines: Lines::NotCounted,
        from_base: None,
    }
}

/// The query for `n` trees: tree `i` is alias `t{i}`.
pub(crate) fn trees_query(n: usize) -> String {
    let mut vars = vec!["$repo: ID!".to_owned()];
    let mut fields = String::new();
    for i in 0..n {
        vars.push(format!("$t{i}: GitObjectID!"));
        fields.push_str(&format!(
            "t{i}: object(oid: $t{i}) {{ ... on Tree {{ entries {{ name type oid }} }} }}\n"
        ));
    }
    format!(
        "query ({}) {{ node(id: $repo) {{ ... on Repository {{\n{fields}}} }} }}",
        vars.join(", ")
    )
}

/// An entry of a tree, as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Entry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    oid: String,
}

#[derive(Debug, Deserialize)]
struct TreeNode {
    entries: Option<Vec<Entry>>,
}

/// One directory's four trees: each head (`a`, `b`) and its merge base
/// (`ma`, `mb`). `None`: no tree there.
#[derive(Debug, Clone)]
struct Quad {
    path: String,
    a: Option<String>,
    b: Option<String>,
    ma: Option<String>,
    mb: Option<String>,
}

/// Read the trees `oids` in one query.
async fn read_trees(
    client: &Client,
    repo_id: &str,
    oids: &[String],
) -> Result<HashMap<String, Vec<Entry>>> {
    let mut values = serde_json::Map::new();
    values.insert("repo".into(), repo_id.into());
    for (i, oid) in oids.iter().enumerate() {
        if !is_oid(oid) {
            return Err(bad(client, "tree"));
        }
        values.insert(format!("t{i}"), oid.as_str().into());
    }
    let answer = client
        .graphql::<serde_json::Value>(&trees_query(oids.len()), values.into())
        .await?;
    let node = answer
        .data
        .get("node")
        .filter(|n| n.is_object())
        .ok_or_else(|| bad(client, "repository"))?;
    let mut out = HashMap::new();
    for (i, oid) in oids.iter().enumerate() {
        let tree: TreeNode = node
            .get(format!("t{i}"))
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or_else(|| bad(client, "tree"))?;
        out.insert(
            oid.clone(),
            tree.entries.ok_or_else(|| bad(client, "tree"))?,
        );
    }
    Ok(out)
}

/// Walk the four trees of two versions with different merge bases. A
/// path is listed when the heads differ there. A directory where each
/// head holds what its merge base holds is the base's alone: one row,
/// not read. A path where a head and its merge base hold different kinds
/// of object, or a submodule (an object of another repo), is not known:
/// never folded. At most `MAX_FILES` of the PR's paths and as many of the
/// base's; `false`: the walk stopped before the end.
async fn walk_bases(
    client: &Client,
    repo_id: &str,
    root: Quad,
) -> Result<(Vec<CompareFile>, bool, BaseBlobs)> {
    let mut files: Vec<CompareFile> = Vec::new();
    let mut bases = BaseBlobs::new();
    let (mut pr, mut base) = (0usize, 0usize);
    let mut frontier = vec![root];
    let mut queries = 0;
    let mut complete = true;
    while !frontier.is_empty() {
        if queries == MAX_QUERIES || pr >= MAX_FILES || base >= MAX_FILES {
            complete = false;
            break;
        }
        queries += 1;
        // Directories whose trees fit in one query.
        let mut batch: Vec<Quad> = Vec::new();
        let mut oids: BTreeSet<String> = BTreeSet::new();
        while let Some(q) = frontier.first() {
            let more: BTreeSet<String> = [&q.a, &q.b, &q.ma, &q.mb]
                .into_iter()
                .flatten()
                .filter(|o| !oids.contains(*o))
                .cloned()
                .collect();
            if !batch.is_empty() && oids.len() + more.len() > TREES_PER_QUERY {
                break;
            }
            oids.extend(more);
            batch.push(frontier.remove(0));
        }
        let oids: Vec<String> = oids.into_iter().collect();
        let trees = read_trees(client, repo_id, &oids).await?;
        for q in batch {
            let side = |o: &Option<String>| -> BTreeMap<&str, &Entry> {
                o.as_ref()
                    .and_then(|o| trees.get(o))
                    .map(|es| es.iter().map(|e| (e.name.as_str(), e)).collect())
                    .unwrap_or_default()
            };
            let (ea, eb, ema, emb) = (side(&q.a), side(&q.b), side(&q.ma), side(&q.mb));
            let names: BTreeSet<&str> = ea.keys().chain(eb.keys()).copied().collect();
            for name in names {
                let (x, y) = (ea.get(name).copied(), eb.get(name).copied());
                if x == y
                    || x.zip(y)
                        .is_some_and(|(x, y)| x.oid == y.oid && x.kind == y.kind)
                {
                    continue;
                }
                let (mx, my) = (ema.get(name).copied(), emb.get(name).copied());
                let path = if q.path.is_empty() {
                    name.to_owned()
                } else {
                    format!("{}/{name}", q.path)
                };
                let same = |h: Option<&Entry>, m: Option<&Entry>| match (h, m) {
                    (None, None) => true,
                    (Some(h), Some(m)) => h.oid == m.oid && h.kind == m.kind,
                    _ => false,
                };
                let tree =
                    |e: Option<&Entry>| e.filter(|e| e.kind == "tree").map(|e| e.oid.clone());
                let both_trees = x
                    .zip(y)
                    .is_some_and(|(x, y)| x.kind == "tree" && y.kind == "tree");
                if both_trees {
                    if same(x, mx) && same(y, my) {
                        base += 1;
                        files.push(listed(path, x, y, true, Some(true)));
                    } else {
                        frontier.push(Quad {
                            path,
                            a: tree(x),
                            b: tree(y),
                            ma: tree(mx),
                            mb: tree(my),
                        });
                    }
                    continue;
                }
                // A submodule, or a kind that changed between a head and
                // its merge base or between the heads: not known.
                let kinds_differ = |h: Option<&Entry>, m: Option<&Entry>| {
                    h.zip(m).is_some_and(|(h, m)| h.kind != m.kind)
                };
                let unknown = [x, y, mx, my]
                    .into_iter()
                    .flatten()
                    .any(|e| e.kind == "commit")
                    || kinds_differ(x, y)
                    || kinds_differ(x, mx)
                    || kinds_differ(y, my);
                let from_base = (!unknown).then(|| same(x, mx) && same(y, my));
                if from_base == Some(true) {
                    base += 1;
                } else {
                    pr += 1;
                }
                if kinds_differ(x, y) {
                    // A file became a directory, or the other way.
                    files.push(listed(path.clone(), x, None, false, from_base));
                    files.push(listed(path, None, y, false, from_base));
                } else {
                    let dir = x.or(y).is_some_and(|e| e.kind == "tree");
                    let blob = |e: Option<&Entry>| {
                        e.filter(|e| e.kind == "blob")
                            .map(|e| e.oid.to_ascii_lowercase())
                            .filter(|o| is_oid(o))
                    };
                    if !dir && from_base == Some(false) {
                        bases.insert(path.clone(), (blob(mx), blob(my)));
                    }
                    files.push(listed(path, x, y, dir, from_base));
                }
            }
        }
    }
    // Keep the first `MAX_FILES` of each kind.
    let (mut pr_kept, mut base_kept) = (0, 0);
    files.retain(|f| {
        let n = if f.from_base == Some(true) {
            &mut base_kept
        } else {
            &mut pr_kept
        };
        *n += 1;
        *n <= MAX_FILES
    });
    Ok((
        files,
        complete && pr <= MAX_FILES && base <= MAX_FILES,
        bases,
    ))
}

/// Each PR file's blob at the older and at the newer merge base, by
/// path, from the walk of four trees (NEX-346). `None`: no blob there.
type BaseBlobs = HashMap<String, (Option<String>, Option<String>)>;

/// What `fold_rebases` reads the blobs with.
struct Rebases<'x> {
    /// The repo as `owner/name`.
    full_name: &'x str,
    bases: &'x BaseBlobs,
    /// The older merge base, the older head, the newer merge base and the
    /// newer head.
    commits: [&'x str; 4],
}

/// After a new base (NEX-346): each PR file whose two own changes differ
/// only in their context is the base's when the older version's own
/// change, merged onto the new base, gives the newer head's file exactly
/// (`xray::compare::same_after_rebase`, Gerrit's trivial rebase). The
/// four blobs of the first `MAX_REBASE_CHECKS` such files are read in one
/// query (or a few); a blob that is not whole UTF-8 text decides
/// nothing, and the file stays the PR's.
async fn fold_rebases(
    client: &Client,
    read: &Rebases<'_>,
    files: &mut [CompareFile],
    own_a: &ngt_core::xray::compare::OwnChange,
    own_b: &ngt_core::xray::compare::OwnChange,
) -> Result<()> {
    use ngt_core::diff::Blob;
    use ngt_core::xray::compare::{
        MAX_REBASE_CHECKS, REBASE_DEADLINE, rebase_candidates, same_after_rebase,
    };
    use ngt_core::xray::version_diff::{BlobAt, Fetched};
    let todo: Vec<(usize, [String; 4])> = rebase_candidates(files, own_a, own_b)
        .into_iter()
        .filter_map(|i| {
            let f = &files[i];
            let (Some(ma), Some(mb)) = read.bases.get(&f.path)?.clone() else {
                return None;
            };
            Some((i, [ma, f.a_blob.clone()?, mb, f.b_blob.clone()?]))
        })
        .take(MAX_REBASE_CHECKS)
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    let at: Vec<BlobAt> = todo
        .iter()
        .flat_map(|(i, oids)| {
            oids.iter().zip(read.commits).map(|(oid, commit)| BlobAt {
                oid: Some(oid.clone()),
                commit: commit.to_owned(),
                path: files[*i].path.clone(),
            })
        })
        .collect();
    let got = crate::blobs::blobs_at(client, read.full_name, &at).await?;
    if got.len() != at.len() {
        return Err(bad(client, "blobs"));
    }
    let texts: Vec<(usize, Vec<String>)> = todo
        .iter()
        .zip(got.chunks(4))
        .filter_map(|((i, _), four)| {
            let text = |f: &Fetched| match f {
                Fetched::Blob(Blob::Text(t)) => Some(t.clone()),
                _ => None,
            };
            Some((*i, four.iter().map(text).collect::<Option<Vec<_>>>()?))
        })
        .collect();
    let rebased = tokio::task::spawn_blocking(move || {
        texts
            .into_iter()
            .filter(|(_, t)| same_after_rebase(&t[0], &t[2], &t[1], &t[3], REBASE_DEADLINE))
            .map(|(i, _)| i)
            .collect::<Vec<usize>>()
    })
    .await
    .map_err(|e| Error::Internal(format!("merging blobs stopped: {e}")))?;
    for i in rebased {
        files[i].into_base();
    }
    Ok(())
}

/// A path that differs between the heads (`x` at the older, `y` at the
/// newer).
fn listed(
    path: String,
    x: Option<&Entry>,
    y: Option<&Entry>,
    dir: bool,
    from_base: Option<bool>,
) -> CompareFile {
    let oid = |e: Option<&Entry>| e.map(|e| e.oid.to_ascii_lowercase()).filter(|o| is_oid(o));
    let dir = dir || x.or(y).is_some_and(|e| e.kind == "tree");
    CompareFile {
        status: match (x, y) {
            (None, _) => FileStatus::Added,
            (_, None) => FileStatus::Removed,
            _ => FileStatus::Modified,
        },
        path,
        previous_path: None,
        dir,
        a_blob: oid(x),
        b_blob: oid(y),
        lines: Lines::NotCounted,
        from_base,
    }
}
