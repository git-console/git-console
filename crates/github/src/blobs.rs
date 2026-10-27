//! Blob text by oid, for diff syntax colour (NEX-72). One GraphQL query
//! reads a batch of blobs for 1 point; REST needs one request per file
//! (measured on cli/cli#14507: 51 blobs, 646 KB, 1 point, 1.9 s against
//! 19.5 s over REST). GitHub cuts `text` at about 512 KB and says so in
//! `isTruncated`.
//!
//! NEX-233: a version's file by its path at a commit, through
//! `object(expression:)` (`blobs_at`).

use std::collections::HashMap;
use std::fmt::Write as _;

use ngt_core::diff::Blob;
use ngt_core::xray::version_diff::{BlobAt, Fetched};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::files::checked_name;
use crate::since::is_oid;

/// Blobs per query: at most about 5 MB of text in one answer.
pub const BATCH: usize = 10;

#[derive(Debug, Deserialize)]
struct Data {
    repository: Option<HashMap<String, Option<Node>>>,
}

/// A blob, or `{}` for an object that is not one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    is_binary: Option<bool>,
    is_truncated: Option<bool>,
    text: Option<String>,
}

/// The blobs of `oids` in one repo, in batches. An oid the host does not
/// have, or that is not a blob, is `None`.
pub async fn blobs(
    client: &Client,
    full_name: &str,
    oids: &[String],
) -> Result<Vec<(String, Option<Blob>)>> {
    let (owner, name) = checked_name(full_name)?
        .split_once('/')
        .ok_or_else(|| Error::Internal("not owner/repo".into()))?;
    if let Some(bad) = oids.iter().find(|o| !is_oid(o)) {
        return Err(Error::Internal(format!("`{bad}` is not an object ID")));
    }
    let mut out = Vec::with_capacity(oids.len());
    for batch in oids.chunks(BATCH) {
        let (query, vars) = batch_query(owner, name, batch);
        let data = client.graphql::<Data>(&query, vars).await?.data;
        let mut nodes = data.repository.ok_or_else(|| Error::NotFound {
            what: format!("repository {full_name}"),
        })?;
        for (i, oid) in batch.iter().enumerate() {
            let blob = nodes.remove(&format!("b{i}")).flatten().and_then(blob_of);
            out.push((oid.clone(), blob));
        }
    }
    Ok(out)
}

/// A blob node as ngt knows it; `None`: not a blob, or a shape ngt does
/// not know (unknown, never empty).
fn blob_of(n: Node) -> Option<Blob> {
    match (n.is_truncated, n.is_binary, n.text) {
        (Some(true), ..) => Some(Blob::TooLarge),
        (_, Some(true), _) => Some(Blob::Binary),
        (Some(false), Some(false), Some(text)) => Some(Blob::Text(text)),
        _ => None,
    }
}

/// A blob read by expression, with its size in bytes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtNode {
    byte_size: Option<u64>,
    is_binary: Option<bool>,
    is_truncated: Option<bool>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AtData {
    repository: Option<HashMap<String, Option<AtNode>>>,
}

#[derive(Debug, Deserialize)]
struct EntriesData {
    repository: Option<HashMap<String, Option<TreeEntries>>>,
}

#[derive(Debug, Deserialize)]
struct TreeEntries {
    entries: Option<Vec<TreeEntry>>,
}

#[derive(Debug, Deserialize)]
struct TreeEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

/// What a blob read by expression is. GitHub sends a file in another
/// encoding as text with replacement characters and `isBinary: false`
/// (git/git `t/t3900/ISO8859-1.txt`: 15 bytes, 24 bytes of text): a
/// text whose length is not the blob's size is not UTF-8 text. CRLF
/// files keep their size. `None`: not a blob, or a shape ngt does not
/// know.
fn fetched_of(n: AtNode) -> Option<Fetched> {
    match (n.is_truncated, n.is_binary, n.text, n.byte_size) {
        (Some(true), ..) => Some(Fetched::Blob(Blob::TooLarge)),
        (_, Some(true), ..) => Some(Fetched::Blob(Blob::Binary)),
        (Some(false), Some(false), Some(text), Some(size)) if text.len() as u64 == size => {
            Some(Fetched::Blob(Blob::Text(text)))
        }
        (Some(false), Some(false), Some(text), Some(_)) => Some(Fetched::NotUtf8 {
            bytes: text.len() as u64,
        }),
        _ => None,
    }
}

/// The blobs of one repo by oid, or by path at a commit when no oid is
/// known (NEX-233: a version's file; NEX-244: the blobs a compare
/// counts), in the order asked, `BATCH` to a query. GraphQL's
/// `object(expression:)` reads both (`<oid>`, or
/// `<commit>^{tree}:<path>`). A side GitHub has no blob for is looked
/// up in its directory at its commit: a submodule is an entry of type
/// `commit`; else it is missing. The commit is a checked oid, so an
/// expression never names a branch; the path is host text and goes only
/// in a variable.
pub async fn blobs_at(client: &Client, full_name: &str, at: &[BlobAt]) -> Result<Vec<Fetched>> {
    let (owner, name) = checked_name(full_name)?
        .split_once('/')
        .ok_or_else(|| Error::Internal("not owner/repo".into()))?;
    for a in at {
        let oid_ok = a.oid.as_ref().is_none_or(|o| is_oid(o));
        if !oid_ok || !is_oid(&a.commit) || a.path.is_empty() {
            return Err(Error::Internal("not an object ID or a path at one".into()));
        }
    }
    // `<commit>^{tree}:<path>`, never `<commit>:<path>`: GitHub answers
    // `null` to the second for some paths that exist (git/git's `ci` and
    // `t/t3900/ISO8859-1.txt` at v2.50.0, 2026-10-27).
    let expression = |a: &BlobAt| match &a.oid {
        Some(oid) => oid.clone(),
        None => format!("{}^{{tree}}:{}", a.commit, a.path),
    };
    let mut out: Vec<Option<Fetched>> = Vec::with_capacity(at.len());
    for batch in at.chunks(BATCH) {
        let mut vars = serde_json::json!({ "owner": owner, "name": name });
        for (i, a) in batch.iter().enumerate() {
            vars[format!("e{i}")] = expression(a).into();
        }
        let data = client
            .graphql::<AtData>(&at_query(batch.len()), vars)
            .await?
            .data;
        let mut nodes = data.repository.ok_or_else(|| Error::NotFound {
            what: format!("repository {full_name}"),
        })?;
        for i in 0..batch.len() {
            out.push(
                nodes
                    .remove(&format!("b{i}"))
                    .flatten()
                    .and_then(fetched_of),
            );
        }
    }
    // Sides with no blob: their directory says whether they are a
    // submodule.
    let unknown: Vec<usize> = (0..at.len()).filter(|&i| out[i].is_none()).collect();
    for batch in unknown.chunks(BATCH) {
        let mut vars = serde_json::json!({ "owner": owner, "name": name });
        for (k, &i) in batch.iter().enumerate() {
            let dir = at[i].path.rsplit_once('/').map_or("", |(d, _)| d);
            vars[format!("e{k}")] = format!("{}^{{tree}}:{dir}", at[i].commit).into();
        }
        let data = client
            .graphql::<EntriesData>(&entries_query(batch.len()), vars)
            .await?
            .data;
        let mut nodes = data.repository.ok_or_else(|| Error::NotFound {
            what: format!("repository {full_name}"),
        })?;
        for (k, &i) in batch.iter().enumerate() {
            let file = at[i].path.rsplit('/').next().unwrap_or(&at[i].path);
            let submodule = nodes
                .remove(&format!("t{k}"))
                .flatten()
                .and_then(|t| t.entries)
                .is_some_and(|es| es.iter().any(|e| e.name == file && e.kind == "commit"));
            out[i] = Some(if submodule {
                Fetched::Submodule
            } else {
                Fetched::Missing
            });
        }
    }
    Ok(out
        .into_iter()
        .map(|f| f.unwrap_or(Fetched::Missing))
        .collect())
}

/// The query for `n` blobs by expression: blob `i` is alias `b{i}`.
pub(crate) fn at_query(n: usize) -> String {
    let mut query = String::from("query($owner: String!, $name: String!");
    for i in 0..n {
        let _ = write!(query, ", $e{i}: String!");
    }
    query.push_str(") { repository(owner: $owner, name: $name) {");
    for i in 0..n {
        let _ = write!(
            query,
            " b{i}: object(expression: $e{i}) {{ ... on Blob {{ byteSize isBinary isTruncated text }} }}"
        );
    }
    query.push_str(" } }");
    query
}

/// The query for the entries of `n` trees by expression: tree `i` is
/// alias `t{i}`.
pub(crate) fn entries_query(n: usize) -> String {
    let mut query = String::from("query($owner: String!, $name: String!");
    for i in 0..n {
        let _ = write!(query, ", $e{i}: String!");
    }
    query.push_str(") { repository(owner: $owner, name: $name) {");
    for i in 0..n {
        let _ = write!(
            query,
            " t{i}: object(expression: $e{i}) {{ ... on Tree {{ entries {{ name type }} }} }}"
        );
    }
    query.push_str(" } }");
    query
}

/// The query and variables for one batch: blob `i` is alias `b{i}`.
pub(crate) fn batch_query(
    owner: &str,
    name: &str,
    batch: &[String],
) -> (String, serde_json::Value) {
    let mut query = String::from("query($owner: String!, $name: String!");
    let mut vars = serde_json::json!({ "owner": owner, "name": name });
    for (i, oid) in batch.iter().enumerate() {
        let _ = write!(query, ", $o{i}: GitObjectID!");
        vars[format!("o{i}")] = oid.as_str().into();
    }
    query.push_str(") { repository(owner: $owner, name: $name) {");
    for i in 0..batch.len() {
        let _ = write!(
            query,
            " b{i}: object(oid: $o{i}) {{ ... on Blob {{ isBinary isTruncated text }} }}"
        );
    }
    query.push_str(" } }");
    (query, vars)
}
