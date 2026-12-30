//! Shipped's census (NEX-440, doc 72 section 2): four searches for my
//! PRs by date (merged, closed without a merge, created in the window,
//! and still open from before it), light fields only.
//!
//! Measured on 2026-11-25 on a busy account: 100 rows a page with state,
//! times, branches, merge commit, repo and URL cost 1 point and about
//! 1.5 s; with reviews and the timeline a page of 50 took 10 s and often
//! timed out. So no review and no timeline here.
//!
//! A row GitHub lists as `null` is hidden from this token (an
//! organization's SAML or IP rule): it is counted, never dropped in
//! silence. The search reads `ISSUE` (plain qualifiers, as `paths.rs`).

use gic_core::cache::RepoRecord;
use gic_core::shipped::{CensusPage, CensusPr, Kind};
use gic_core::{Error, Result};
use gic_proto::PrState;
use serde::Deserialize;

use crate::client::Client;
use crate::issues::is_oid;
use crate::time::{format_ms, parse_ms};

/// 1 point per page of 100 (doc 72).
pub const QUERY: &str = "query ($q: String!, $after: String) {
  search(type: ISSUE, query: $q, first: 100, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      __typename
      ... on PullRequest {
        id number url state isDraft createdAt mergedAt closedAt
        headRefName baseRefName
        mergeCommit { oid }
        repository { databaseId id nameWithOwner isPrivate }
        labels(first: 100) { totalCount nodes { name } }
      }
    }
  }
}";

/// The search of one kind over `from_ms..=to_ms`. Oldest first, so a PR
/// opened while the pages are read comes last. `OpenBefore` is my PRs
/// open now that were created in the range (core asks it for the time
/// before the window).
pub fn query(kind: Kind, from_ms: i64, to_ms: i64) -> String {
    let range = format!("{}..{}", format_ms(from_ms), format_ms(to_ms));
    match kind {
        Kind::Merged => format!("author:@me is:pr is:merged merged:{range} sort:created-asc"),
        Kind::Closed => {
            format!("author:@me is:pr is:closed is:unmerged closed:{range} sort:created-asc")
        }
        Kind::Created => format!("author:@me is:pr created:{range} sort:created-asc"),
        Kind::OpenBefore => format!("author:@me is:pr is:open created:{range} sort:created-asc"),
    }
}

#[derive(Debug, Deserialize)]
struct Data {
    search: Page,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    issue_count: u64,
    page_info: PageInfo,
    nodes: Vec<Option<Node>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(rename = "__typename")]
    typename: String,
    id: Option<String>,
    number: Option<u64>,
    url: Option<String>,
    state: Option<String>,
    is_draft: Option<bool>,
    created_at: Option<String>,
    merged_at: Option<String>,
    closed_at: Option<String>,
    head_ref_name: Option<String>,
    base_ref_name: Option<String>,
    merge_commit: Option<Oid>,
    repository: Option<Repo>,
    labels: Option<Labels>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    database_id: Option<u64>,
    id: String,
    name_with_owner: String,
    is_private: bool,
}

#[derive(Debug, Deserialize)]
struct Labels {
    #[serde(rename = "totalCount")]
    total_count: u64,
    nodes: Vec<Option<Name>>,
}

#[derive(Debug, Deserialize)]
struct Name {
    name: String,
}

fn bad(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!("census answer is missing or has an invalid {what}"),
    }
}

/// One page of the census search of `kind`.
pub async fn page(
    client: &Client,
    kind: Kind,
    from_ms: i64,
    to_ms: i64,
    after: Option<String>,
) -> Result<CensusPage> {
    let q = query(kind, from_ms, to_ms);
    let answer = client
        .graphql_partial::<Data>(QUERY, serde_json::json!({ "q": q, "after": after }))
        .await?;
    let denied = denied_rows(client, &answer.denied_paths)?;
    parse(client, answer.data.search, &denied)
}

/// The rows a denied path names: a row whose node or a part of it (its
/// merge commit, its labels) GitHub kept from the token. Such a row is
/// hidden, never a row with a part quietly missing. A denied path outside
/// the rows fails the page.
fn denied_rows(
    client: &Client,
    paths: &[Vec<serde_json::Value>],
) -> Result<std::collections::HashSet<usize>> {
    let mut rows = std::collections::HashSet::new();
    for p in paths {
        match p.as_slice() {
            [search, nodes, i, ..] if search == "search" && nodes == "nodes" => {
                let i = i.as_u64().ok_or_else(|| bad(client, "denied path"))?;
                rows.insert(usize::try_from(i).map_err(|_| bad(client, "denied path"))?);
            }
            _ => return Err(bad(client, "denied path")),
        }
    }
    Ok(rows)
}

fn parse(
    client: &Client,
    page: Page,
    denied: &std::collections::HashSet<usize>,
) -> Result<CensusPage> {
    let mut prs = Vec::new();
    let mut hidden = 0;
    for (i, node) in page.nodes.into_iter().enumerate() {
        let Some(n) = node.filter(|_| !denied.contains(&i)) else {
            hidden += 1;
            continue;
        };
        // `is:pr` lists only PRs; anything else is an answer gic does not
        // know, never a row.
        if n.typename != "PullRequest" {
            return Err(bad(client, "row type"));
        }
        prs.push(row(client, n)?);
    }
    let next = match (page.page_info.has_next_page, page.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(c)) => Some(c),
        (true, None) => return Err(bad(client, "search cursor")),
    };
    Ok(CensusPage {
        prs,
        count: page.issue_count,
        hidden,
        next,
    })
}

fn row(client: &Client, n: Node) -> Result<CensusPr> {
    let time = |t: Option<&str>, what| t.map(|t| parse_ms(t).ok_or_else(|| bad(client, what)));
    let repo = n.repository.ok_or_else(|| bad(client, "repo"))?;
    let db_id = repo.database_id.ok_or_else(|| bad(client, "repo ID"))?;
    if repo.id.is_empty() || repo.name_with_owner.matches('/').count() != 1 {
        return Err(bad(client, "repo"));
    }
    let state = match n.state.as_deref() {
        Some("OPEN") => PrState::Open,
        Some("CLOSED") => PrState::Closed,
        Some("MERGED") => PrState::Merged,
        _ => return Err(bad(client, "PR state")),
    };
    let merged_at_ms = time(n.merged_at.as_deref(), "merge time").transpose()?;
    if (state == PrState::Merged) != merged_at_ms.is_some() {
        return Err(bad(client, "merge time"));
    }
    let id =
        n.id.filter(|i| !i.is_empty())
            .ok_or_else(|| bad(client, "PR ID"))?;
    let url = n
        .url
        .filter(|u| !u.is_empty())
        .ok_or_else(|| bad(client, "PR URL"))?;
    // A `null` label, or more labels than the page holds: the list is not
    // whole, and a label filter cannot say the PR lacks one.
    let listed = n.labels.ok_or_else(|| bad(client, "labels"))?;
    let all = listed.nodes.len() as u64;
    let labels: Vec<String> = listed.nodes.into_iter().flatten().map(|l| l.name).collect();
    let labels_whole = labels.len() as u64 == all && all >= listed.total_count;
    Ok(CensusPr {
        repo: RepoRecord {
            db_id,
            node_id: repo.id,
            full_name: repo.name_with_owner,
            is_private: repo.is_private,
        },
        number: n
            .number
            .filter(|n| *n > 0)
            .ok_or_else(|| bad(client, "PR number"))?,
        node_id: id,
        url,
        state,
        is_draft: n.is_draft.ok_or_else(|| bad(client, "draft flag"))?,
        created_at_ms: time(n.created_at.as_deref(), "creation time")
            .ok_or_else(|| bad(client, "creation time"))??,
        merged_at_ms,
        closed_at_ms: time(n.closed_at.as_deref(), "close time").transpose()?,
        head_ref: n.head_ref_name.filter(|h| !h.is_empty()),
        base_ref: n.base_ref_name.filter(|b| !b.is_empty()),
        merge_oid: n.merge_commit.map(|m| m.oid).filter(|o| is_oid(o)),
        labels_whole,
        labels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> Client {
        Client::new(
            gic_proto::Host::github_com(),
            secrecy::SecretString::from("x".to_owned()),
        )
        .unwrap()
    }

    fn fixture(name: &str) -> Page {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        serde_json::from_value::<Data>(v["data"].clone())
            .unwrap()
            .search
    }

    /// The three queries: my PRs only, each window end included, oldest
    /// first.
    #[test]
    fn the_queries_name_me_and_the_window() {
        let (from, to) = (1_790_208_000_000, 1_790_244_672_000);
        assert_eq!(
            query(Kind::Merged, from, to),
            "author:@me is:pr is:merged merged:2026-09-24T00:00:00Z..2026-09-24T10:11:12Z \
             sort:created-asc"
        );
        assert_eq!(
            query(Kind::Closed, from, to),
            "author:@me is:pr is:closed is:unmerged \
             closed:2026-09-24T00:00:00Z..2026-09-24T10:11:12Z sort:created-asc"
        );
        assert_eq!(
            query(Kind::Created, from, to),
            "author:@me is:pr created:2026-09-24T00:00:00Z..2026-09-24T10:11:12Z \
             sort:created-asc"
        );
        assert_eq!(
            query(Kind::OpenBefore, 0, from - 1_000),
            "author:@me is:pr is:open created:1970-01-01T00:00:00Z..2026-09-23T23:59:59Z \
             sort:created-asc"
        );
    }

    /// A real page (cli/cli's merged PRs, public): each row with its
    /// repo, state, times, branches and merge commit; the count is
    /// GitHub's; a next page has its cursor.
    #[test]
    fn a_real_page_parses() {
        let page = parse(
            &client(),
            fixture("census_cli_merged.json"),
            &Default::default(),
        )
        .unwrap();
        assert!(page.prs.len() > 1, "{}", page.prs.len());
        assert!(page.count >= page.prs.len() as u64);
        assert_eq!(page.hidden, 0);
        for pr in &page.prs {
            assert_eq!(pr.repo.full_name, "cli/cli");
            assert!(!pr.repo.is_private);
            assert_eq!(pr.state, PrState::Merged);
            assert!(pr.merged_at_ms.is_some() && pr.closed_at_ms.is_some());
            assert!(pr.merge_oid.as_deref().is_some_and(is_oid), "{pr:?}");
            assert_eq!(pr.base_ref.as_deref(), Some("trunk"));
            assert!(pr.url.ends_with(&format!("/pull/{}", pr.number)));
            assert!(pr.labels_whole);
        }
    }

    /// A `null` row is hidden from this token: counted, never a row. A
    /// row with an unknown state, a merged row with no merge time, or a
    /// row of another type fails the page: never a guess.
    #[test]
    fn hidden_rows_count_and_odd_rows_fail() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/census_cli_merged.json");
        let base: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let read = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut v = base.clone();
            change(&mut v["data"]["search"]);
            let page = serde_json::from_value::<Data>(v["data"].clone()).unwrap();
            parse(&client(), page.search, &Default::default())
        };
        let all = read(&|_| {}).unwrap().prs.len();
        let page = read(&|s| s["nodes"][0] = serde_json::Value::Null).unwrap();
        assert_eq!((page.prs.len(), page.hidden), (all - 1, 1));
        for change in [
            &(|s: &mut serde_json::Value| s["nodes"][0]["state"] = "QUEUED".into())
                as &dyn Fn(&mut serde_json::Value),
            &|s| s["nodes"][0]["mergedAt"] = serde_json::Value::Null,
            &|s| s["nodes"][0]["__typename"] = "Issue".into(),
            &|s| s["nodes"][0]["createdAt"] = "yesterday".into(),
            &|s| s["nodes"][0]["repository"] = serde_json::Value::Null,
            &|s| {
                s["pageInfo"]["hasNextPage"] = true.into();
                s["pageInfo"]["endCursor"] = serde_json::Value::Null;
            },
        ] {
            assert!(read(change).is_err());
        }
    }

    /// A row whose node or a part of it (its merge commit, its labels) an
    /// organization kept from the token is hidden, never a row with that
    /// part missing. A denied path outside the rows fails the page.
    #[test]
    fn a_denied_part_hides_its_row() {
        use serde_json::json;
        let page = || fixture("census_cli_merged.json");
        let all = page().nodes.len();
        let rows = denied_rows(
            &client(),
            &[
                vec![
                    json!("search"),
                    json!("nodes"),
                    json!(0),
                    json!("mergeCommit"),
                ],
                vec![json!("search"), json!("nodes"), json!(2)],
            ],
        )
        .unwrap();
        let read = parse(&client(), page(), &rows).unwrap();
        assert_eq!((read.prs.len(), read.hidden), (all - 2, 2));
        assert!(
            read.prs
                .iter()
                .all(|p| p.number != page().nodes[0].as_ref().unwrap().number.unwrap())
        );
        assert!(denied_rows(&client(), &[vec![json!("viewer"), json!("login")]]).is_err());
    }

    /// A `null` label, or more labels than the page lists, leaves the
    /// list not whole: a label filter cannot say the PR lacks a label.
    #[test]
    fn labels_not_read_whole_say_so() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/census_cli_merged.json");
        let base: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let read = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut v = base.clone();
            change(&mut v["data"]["search"]["nodes"][0]["labels"]);
            let page = serde_json::from_value::<Data>(v["data"].clone()).unwrap();
            parse(&client(), page.search, &Default::default())
                .unwrap()
                .prs[0]
                .clone()
        };
        assert!(read(&|_| {}).labels_whole);
        let more = read(&|l| l["totalCount"] = 101.into());
        assert!(!more.labels_whole);
        let hidden = read(&|l| {
            l["nodes"] = serde_json::json!([{ "name": "bug" }, null]);
            l["totalCount"] = 2.into();
        });
        assert_eq!(
            (hidden.labels, hidden.labels_whole),
            (vec!["bug".to_owned()], false)
        );
    }
}
