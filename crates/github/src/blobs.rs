//! Blob text by oid, for diff syntax colour (NEX-72). One GraphQL query
//! reads a batch of blobs for 1 point; REST needs one request per file
//! (measured on cli/cli#14507: 51 blobs, 646 KB, 1 point, 1.9 s against
//! 19.5 s over REST). GitHub cuts `text` at about 512 KB and says so in
//! `isTruncated`.

use std::collections::HashMap;
use std::fmt::Write as _;

use ngt_core::diff::Blob;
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
            let blob = nodes.remove(&format!("b{i}")).flatten().and_then(|n| {
                match (n.is_truncated, n.is_binary, n.text) {
                    (Some(true), ..) => Some(Blob::TooLarge),
                    (_, Some(true), _) => Some(Blob::Binary),
                    (Some(false), Some(false), Some(text)) => Some(Blob::Text(text)),
                    // Not a blob, or a shape we do not know: unknown.
                    _ => None,
                }
            });
            out.push((oid.clone(), blob));
        }
    }
    Ok(out)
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
