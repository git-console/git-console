//! GitHub's "Viewed" marks of a PR's files, for the viewer (NEX-156).
//! The diff's `V` sets them too (NEX-297, `gic_core::viewed`).
//!
//! `PullRequest.files` gives each file's `viewerViewedState`, 100 files
//! per page, 1 point per page (`rateLimit(dryRun: true)` on cli/cli#14578,
//! 2026-10-05). Like the diff, one read is one snapshot of the head: the
//! head is read with every page, and a read during which it moved fails.
//! The same pages give the PR's changed files, whole up to GitHub's cap
//! (NEX-173): the PR view's change areas and overlap.

use gic_core::diff::{Viewed, ViewedFiles};
use gic_core::files::{ChangedFile, FileList};
use gic_core::{Error, Result};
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
    base_ref_name: String,
    changed_files: Option<u64>,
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
    #[serde(flatten)]
    file: crate::file_lists::FileNode,
    viewer_viewed_state: Option<String>,
}

/// The marks read so far.
#[derive(Debug)]
pub(crate) struct Read {
    /// For errors.
    host: String,
    head: Option<String>,
    base: Option<String>,
    files: Vec<(String, Viewed)>,
    /// Files the pages listed, with a mark gic can read or not.
    listed: u64,
    total: u64,
    /// A page gave no file list (`files: null`) for a PR that changes
    /// files: the marks are not known whole (#931).
    cut: bool,
    /// The files the pages listed (NEX-173); `None` once a page held a
    /// `null` file: the list is cut there.
    changed: Option<Vec<ChangedFile>>,
}

impl Read {
    pub(crate) fn new(host: String) -> Self {
        Self {
            host,
            head: None,
            base: None,
            files: Vec::new(),
            listed: 0,
            total: 0,
            cut: false,
            changed: Some(Vec::new()),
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
        match &self.base {
            Some(base) if *base != pull.base_ref_name => {
                return Err(Error::Host {
                    host: self.host.clone(),
                    message: "the PR changed while its files were read; try again".into(),
                });
            }
            Some(_) => {}
            None => self.base = Some(pull.base_ref_name),
        }
        // No list: every mark stays unknown, and so do the files. It is
        // not "no marks" (#931): only a PR that GitHub says changes no
        // file has none.
        let Some(files) = pull.files else {
            if pull.changed_files != Some(0) {
                self.cut = true;
                self.changed = None;
            }
            return Ok(None);
        };
        self.total = crate::file_lists::total(files.total_count, pull.changed_files);
        for node in files.nodes.unwrap_or_default() {
            let Some(node) = node else {
                self.changed = None;
                continue;
            };
            self.listed += 1;
            if let Some(changed) = &mut self.changed {
                changed.push(node.file.changed());
            }
            // A state gic cannot read is unknown, never "unviewed".
            if let Some(v) = node.viewer_viewed_state.as_deref().and_then(Viewed::parse) {
                self.files.push((node.file.path, v));
            }
        }
        Ok(files
            .page_info
            .end_cursor
            .filter(|_| files.page_info.has_next_page))
    }

    /// The marks, and the files when every page listed them.
    pub(crate) fn finish(self, started_ms: i64) -> Result<(ViewedFiles, Option<FileList>)> {
        let (Some(head_oid), Some(base_ref)) = (self.head, self.base) else {
            return Err(Error::Internal("no page was read".into()));
        };
        let list = self.changed.map(|changed| FileList {
            head_oid: head_oid.clone(),
            base_ref,
            total: self.total.max(changed.len() as u64),
            files: changed,
            fetched_at_ms: started_ms,
        });
        let viewed = ViewedFiles {
            head_oid,
            complete: !self.cut
                && self.listed >= self.total
                && self.files.len() as u64 == self.listed,
            files: self.files,
            fetched_at_ms: started_ms,
        };
        Ok((viewed, list))
    }
}

/// The mutation that sets or takes back each mark (`true`: Viewed), one
/// field per file, with its path as a variable. GitHub runs the fields in
/// order, and answers each on its own.
pub fn marks_mutation(viewed: &[bool]) -> String {
    let vars: String = (0..viewed.len())
        .map(|i| format!(", $p{i}: String!"))
        .collect();
    let fields: String = viewed
        .iter()
        .enumerate()
        .map(|(i, on)| {
            let field = if *on { "markFileAsViewed" } else { "unmarkFileAsViewed" };
            format!(
                "  f{i}: {field}(input: {{pullRequestId: $id, path: $p{i}}}) {{ pullRequest {{ headRefOid }} }}\n"
            )
        })
        .collect();
    format!("mutation ($id: ID!{vars}) {{\n{fields}}}")
}

/// Set the marks, sent once (NEX-297).
pub async fn set_viewed(
    client: &Client,
    node_id: &str,
    marks: &[gic_core::viewed::Mark],
) -> Result<gic_core::viewed::Answer> {
    let viewed: Vec<bool> = marks.iter().map(|m| m.viewed).collect();
    let mut vars = serde_json::Map::new();
    vars.insert("id".into(), json!(node_id));
    for (i, m) in marks.iter().enumerate() {
        vars.insert(format!("p{i}"), json!(m.path));
    }
    let fields: Vec<String> = (0..marks.len()).map(|i| format!("f{i}")).collect();
    let answers = client
        .mutate_each(&marks_mutation(&viewed), vars.into(), &fields)
        .await?;
    let mut head_oid = None;
    let files = answers
        .into_iter()
        .map(|answer| {
            let value = answer?;
            let head = &value["pullRequest"]["headRefOid"];
            if let Some(head) = head.as_str().filter(|h| is_oid(h)) {
                head_oid = Some(head.to_ascii_lowercase());
            }
            Ok(())
        })
        .collect();
    Ok(gic_core::viewed::Answer { files, head_oid })
}

pub async fn viewed_files(
    client: &Client,
    full_name: &str,
    number: u64,
    started_ms: i64,
) -> Result<(ViewedFiles, Option<FileList>)> {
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
    /// by hand, to VIEWED and DISMISSED: gic may not set marks on a
    /// public PR to record them (read-only).
    #[test]
    fn viewed_marks_are_read_from_a_real_answer() {
        let mut read = Read::new("github.com".into());
        assert_eq!(read.add(page(FIXTURE), "pr").unwrap(), None);
        let (v, list) = read.finish(7).unwrap();
        assert_eq!(v.head_oid, "e15e40d099bb09c62c4bc549a0d58397917efb45");
        assert_eq!(v.files.len(), 8);
        assert!(v.files.iter().all(|(_, s)| *s == Viewed::Unviewed));
        assert_eq!(v.files[1].0, "go.sum");
        assert!(v.complete);
        assert_eq!(v.fetched_at_ms, 7);
        // The same pages give the files (NEX-173).
        let list = list.expect("every page listed the files");
        assert_eq!(list.head_oid, v.head_oid);
        assert_eq!(list.base_ref, "trunk");
        assert_eq!((list.files.len(), list.total), (8, 8));
        assert!(list.complete());
        assert_eq!(list.files[1].path, "go.sum");
        assert_eq!((list.files[1].additions, list.files[1].deletions), (0, 14));
        assert_eq!(
            list.files[1].change,
            Some(gic_core::files::ChangeType::Modified)
        );
        assert_eq!(list.fetched_at_ms, 7);

        let changed = FIXTURE
            .replacen("\"UNVIEWED\"", "\"VIEWED\"", 1)
            .replacen("\"UNVIEWED\"", "\"DISMISSED\"", 1)
            .replacen("\"UNVIEWED\"", "\"SOMETHING_NEW\"", 1);
        let mut read = Read::new("github.com".into());
        read.add(page(&changed), "pr").unwrap();
        let (v, list) = read.finish(7).unwrap();
        assert_eq!(v.files[0], ("go.mod".to_owned(), Viewed::Viewed));
        assert_eq!(v.files[1], ("go.sum".to_owned(), Viewed::Changed));
        // A value gic does not know is left out: unknown, and the list is
        // not complete.
        assert_eq!(v.files.len(), 7);
        assert!(!v.files.iter().any(|(p, _)| p == "internal/build/build.go"));
        assert!(!v.complete);
        // An unknown mark leaves the file list whole.
        assert!(list.is_some_and(|l| l.complete()));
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
        let (v, list) = read.finish(1).unwrap();
        assert!(!v.complete, "8 of 3,008 files");
        assert!(list.is_some_and(|l| !l.complete() && l.total == 3008));

        // A `null` file: the files are not known, the marks stay.
        let holed = FIXTURE.replacen("\"nodes\": [", "\"nodes\": [null, ", 1);
        assert_ne!(holed, FIXTURE);
        let mut read = Read::new("github.com".into());
        read.add(page(&holed), "pr").unwrap();
        let (v, list) = read.finish(1).unwrap();
        assert_eq!(v.files.len(), 8);
        assert!(list.is_none());

        // A base that moved between pages fails the read, as a head does.
        let mut read = Read::new("github.com".into());
        read.add(page(&next), "pr").unwrap();
        let retargeted = FIXTURE.replace("\"trunk\"", "\"release\"");
        assert!(read.add(page(&retargeted), "pr").is_err());

        let mut read = Read::new("github.com".into());
        read.add(page(&next), "pr").unwrap();
        let moved = FIXTURE.replace(
            "e15e40d099bb09c62c4bc549a0d58397917efb45",
            "0000000000000000000000000000000000000001",
        );
        assert!(read.add(page(&moved), "pr").is_err());

        // No file list (#931): not "no marks", and the files are not
        // known. Only a PR that changes no file has no marks.
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(v["data"]["repository"]["pullRequest"]["changedFiles"], 8);
        v["data"]["repository"]["pullRequest"]["files"] = serde_json::Value::Null;
        let mut read = Read::new("github.com".into());
        assert_eq!(read.add(page(&v.to_string()), "pr").unwrap(), None);
        let (marks, list) = read.finish(1).unwrap();
        assert!(marks.files.is_empty());
        assert!(!marks.complete, "a null list with 8 changed files");
        assert!(list.is_none());
        v["data"]["repository"]["pullRequest"]["changedFiles"] = 0.into();
        let mut read = Read::new("github.com".into());
        read.add(page(&v.to_string()), "pr").unwrap();
        let (marks, list) = read.finish(1).unwrap();
        assert!(marks.files.is_empty() && marks.complete, "no file changed");
        assert!(list.is_some_and(|l| l.files.is_empty() && l.complete()));

        let gone = page(r#"{"data": {"repository": {"pullRequest": null}}}"#);
        assert!(matches!(
            Read::new("github.com".into()).add(gone, "pr"),
            Err(Error::NotFound { .. })
        ));
    }
}
