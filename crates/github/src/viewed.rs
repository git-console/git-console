//! GitHub's "Viewed" marks of a PR's files, for the viewer (NEX-156).
//! Read only: ngt never calls `markFileAsViewed`.
//!
//! `PullRequest.files` gives each file's `viewerViewedState`, 100 files
//! per page, 1 point per page (`rateLimit(dryRun: true)` on cli/cli#14578,
//! 2026-10-05). Like the diff, one read is one snapshot of the head: the
//! head is read with every page, and a read during which it moved fails.

use ngt_core::diff::{Viewed, ViewedFiles};
use ngt_core::{Error, Result};
use serde::Deserialize;
use serde_json::json;

use crate::client::Client;
use crate::files::checked_name;
use crate::since::is_oid;

pub const QUERY: &str = include_str!("viewed.graphql");

/// GitHub lists at most 3,000 files of a PR (30 pages of 100).
const MAX_PAGES: usize = 30;

#[derive(Debug, Deserialize)]
pub(crate) struct Data {
    repository: Option<Repo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    pull_request: Option<Pull>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    head_ref_oid: String,
    files: Option<Files>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Files {
    total_count: u64,
    page_info: PageInfo,
    nodes: Option<Vec<Option<Node>>>,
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
    path: String,
    viewer_viewed_state: Option<String>,
}

/// The marks read so far.
#[derive(Debug)]
pub(crate) struct Read {
    /// For errors.
    host: String,
    head: Option<String>,
    files: Vec<(String, Viewed)>,
    /// Files the pages listed, with a mark ngt can read or not.
    listed: u64,
    total: u64,
}

impl Read {
    pub(crate) fn new(host: String) -> Self {
        Self {
            host,
            head: None,
            files: Vec::new(),
            listed: 0,
            total: 0,
        }
    }

    /// Take one page. Returns the cursor of the next page, if there is
    /// one.
    pub(crate) fn add(&mut self, data: Data, what: &str) -> Result<Option<String>> {
        let pull = data
            .repository
            .and_then(|r| r.pull_request)
            .ok_or_else(|| Error::NotFound {
                what: what.to_owned(),
            })?;
        if !is_oid(&pull.head_ref_oid) {
            return Err(Error::Internal("the PR's head is not an object ID".into()));
        }
        match &self.head {
            Some(head) if *head != pull.head_ref_oid => {
                return Err(Error::Host {
                    host: self.host.clone(),
                    message: "the PR changed while its files were read; try again".into(),
                });
            }
            Some(_) => {}
            None => self.head = Some(pull.head_ref_oid.to_ascii_lowercase()),
        }
        // No list: every mark stays unknown.
        let Some(files) = pull.files else {
            return Ok(None);
        };
        self.total = files.total_count;
        for node in files.nodes.unwrap_or_default().into_iter().flatten() {
            self.listed += 1;
            // A state ngt cannot read is unknown, never "unviewed".
            if let Some(v) = node.viewer_viewed_state.as_deref().and_then(Viewed::parse) {
                self.files.push((node.path, v));
            }
        }
        Ok(files
            .page_info
            .end_cursor
            .filter(|_| files.page_info.has_next_page))
    }

    pub(crate) fn finish(self, started_ms: i64) -> Result<ViewedFiles> {
        let head_oid = self
            .head
            .ok_or_else(|| Error::Internal("no page was read".into()))?;
        Ok(ViewedFiles {
            head_oid,
            complete: self.listed >= self.total && self.files.len() as u64 == self.listed,
            files: self.files,
            fetched_at_ms: started_ms,
        })
    }
}

pub async fn viewed_files(
    client: &Client,
    full_name: &str,
    number: u64,
    started_ms: i64,
) -> Result<ViewedFiles> {
    let (owner, name) = checked_name(full_name)?
        .split_once('/')
        .ok_or_else(|| Error::Internal("not owner/repo".into()))?;
    let what = format!("pull request {full_name}#{number}");
    let mut read = Read::new(client.host().to_string());
    let mut after: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let vars = json!({ "owner": owner, "name": name, "number": number, "after": after });
        let data = client.graphql::<Data>(QUERY, vars).await?.data;
        match read.add(data, &what)? {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    read.finish(started_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(json: &str) -> Data {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        serde_json::from_value(v["data"].clone()).unwrap()
    }

    const FIXTURE: &str = include_str!("../tests/fixtures/viewed_cli_14578.json");

    /// A real answer (cli/cli#14578, 2026-10-05): every file UNVIEWED for
    /// the account that recorded it. The second case changes two values
    /// by hand, to VIEWED and DISMISSED: ngt may not set marks on a
    /// public PR to record them (read-only).
    #[test]
    fn viewed_marks_are_read_from_a_real_answer() {
        let mut read = Read::new("github.com".into());
        assert_eq!(read.add(page(FIXTURE), "pr").unwrap(), None);
        let v = read.finish(7).unwrap();
        assert_eq!(v.head_oid, "e15e40d099bb09c62c4bc549a0d58397917efb45");
        assert_eq!(v.files.len(), 8);
        assert!(v.files.iter().all(|(_, s)| *s == Viewed::Unviewed));
        assert_eq!(v.files[1].0, "go.sum");
        assert!(v.complete);
        assert_eq!(v.fetched_at_ms, 7);

        let changed = FIXTURE
            .replacen("\"UNVIEWED\"", "\"VIEWED\"", 1)
            .replacen("\"UNVIEWED\"", "\"DISMISSED\"", 1)
            .replacen("\"UNVIEWED\"", "\"SOMETHING_NEW\"", 1);
        let mut read = Read::new("github.com".into());
        read.add(page(&changed), "pr").unwrap();
        let v = read.finish(7).unwrap();
        assert_eq!(v.files[0], ("go.mod".to_owned(), Viewed::Viewed));
        assert_eq!(v.files[1], ("go.sum".to_owned(), Viewed::Changed));
        // A value ngt does not know is left out: unknown, and the list is
        // not complete.
        assert_eq!(v.files.len(), 7);
        assert!(!v.files.iter().any(|(p, _)| p == "internal/build/build.go"));
        assert!(!v.complete);
    }

    /// Pages: the cursor of the next page; a head that moved between
    /// pages fails the read; a list shorter than the total is cut.
    #[test]
    fn pages_follow_the_cursor_and_one_head() {
        let next = FIXTURE
            .replace("\"hasNextPage\": false", "\"hasNextPage\": true")
            .replace("\"totalCount\": 8", "\"totalCount\": 3008");
        let mut read = Read::new("github.com".into());
        assert_eq!(read.add(page(&next), "pr").unwrap().as_deref(), Some("OA"));
        let v = read.finish(1).unwrap();
        assert!(!v.complete, "8 of 3,008 files");

        let mut read = Read::new("github.com".into());
        read.add(page(&next), "pr").unwrap();
        let moved = FIXTURE.replace(
            "e15e40d099bb09c62c4bc549a0d58397917efb45",
            "0000000000000000000000000000000000000001",
        );
        assert!(read.add(page(&moved), "pr").is_err());

        let gone = page(r#"{"data": {"repository": {"pullRequest": null}}}"#);
        assert!(matches!(
            Read::new("github.com".into()).add(gone, "pr"),
            Err(Error::NotFound { .. })
        ));
    }
}
