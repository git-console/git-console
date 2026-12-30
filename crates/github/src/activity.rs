//! Repository activity over REST (NEX-48): pushes, force pushes, merges
//! and branch events, newest first. Addressed by the repo's database ID,
//! which survives renames. Answers with an ETag; a 304 is free.

use gic_core::cache::RepoRecord;
use gic_core::events::{ActivityPage, EventRecord};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::{Client, Conditional, encode_cursor};
use crate::files::checked_name;
use crate::time::parse_ms;

#[derive(Debug, Deserialize)]
struct Activity {
    id: u64,
    #[serde(default, deserialize_with = "crate::oid::optional")]
    before: Option<String>,
    #[serde(default, deserialize_with = "crate::oid::optional")]
    after: Option<String>,
    #[serde(rename = "ref")]
    git_ref: String,
    timestamp: String,
    activity_type: String,
    actor: Option<Actor>,
}

#[derive(Debug, Deserialize)]
struct Actor {
    login: String,
    id: u64,
    /// The account's type (NEX-376): `User` or `Bot`, as GraphQL's
    /// `__typename` gives it for the same account (live check on cli/cli,
    /// 2026-11-12).
    #[serde(rename = "type")]
    kind: Option<String>,
}

pub async fn page(
    client: &Client,
    repo_db_id: u64,
    after: Option<String>,
    etag: Option<String>,
) -> Result<ActivityPage> {
    let mut path = format!("/repositories/{repo_db_id}/activity?per_page=100");
    if let Some(cursor) = after {
        path.push_str("&after=");
        path.push_str(&encode_cursor(&cursor));
    }
    let (data, next, etag) = match client
        .rest_get_if::<Vec<Activity>>(&path, etag.as_deref())
        .await?
    {
        Conditional::NotModified => return Ok(ActivityPage::NotModified),
        Conditional::Page { data, next, etag } => (data, next, etag),
    };
    let events = to_events(&client.host().to_string(), repo_db_id, data)?;
    Ok(ActivityPage::Page { events, next, etag })
}

fn to_events(host: &str, repo_db_id: u64, data: Vec<Activity>) -> Result<Vec<EventRecord>> {
    let bad = |what: &str| Error::Host {
        host: host.to_owned(),
        message: format!("activity answer has an invalid {what}"),
    };
    data.into_iter()
        .map(|a| {
            Ok(EventRecord {
                key: format!("activity:{}", a.id),
                repo_db_id,
                occurred_at_ms: parse_ms(&a.timestamp).ok_or_else(|| bad("time"))?,
                occurred_at: a.timestamp,
                kind: a.activity_type,
                git_ref: a.git_ref,
                before_oid: a.before,
                after_oid: a.after,
                actor_login: a.actor.as_ref().map(|x| x.login.clone()),
                actor_kind: crate::search::author_kind(
                    a.actor.as_ref().and_then(|x| x.kind.as_deref()),
                ),
                actor_db_id: a.actor.map(|x| x.id).filter(|id| *id > 0),
            })
        })
        .collect()
}

/// The events of one recorded activity page, for tests that store real
/// answers in a cache.
pub fn from_answer(answer: &str, repo_db_id: u64) -> Result<Vec<EventRecord>> {
    let data: Vec<Activity> = serde_json::from_str(answer)
        .map_err(|e| Error::Internal(format!("not an activity answer: {e}")))?;
    to_events("github.com", repo_db_id, data)
}

#[derive(Debug, Deserialize)]
struct Repo {
    id: u64,
    node_id: String,
    full_name: String,
    private: bool,
}

/// A repo by `owner/name`, for repos listed in the config. For a name it
/// had before, the repo under its name now (#775).
pub async fn repo(client: &Client, full_name: &str) -> Result<RepoRecord> {
    let name = checked_name(full_name)?;
    let r: Repo = client.rest_get_repo(&format!("/repos/{name}")).await?;
    Ok(RepoRecord {
        db_id: r.id,
        node_id: r.node_id,
        full_name: r.full_name,
        is_private: r.private,
    })
}
