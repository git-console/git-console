//! Each open PR's changed files (NEX-173): one stored list per PR, for
//! its head and base, with its own fetch time. Change areas and the
//! overlap map (`crate::overlap`) come from it.
//!
//! GitHub lists a PR's files against the merge base, like "Files
//! changed". A list is only good for the head and base it was read for:
//! a new head or a retargeted PR makes it unknown. A list shorter than
//! GitHub's count is cut: what it lists is true, what it leaves out is
//! not known.

use std::collections::BTreeMap;

/// PRs per file-list query. 100 open zephyr PRs with their first 100
/// files each cost 1 point and took 2.5 s (median of 4, 2026-10-06);
/// half of that stays far from GitHub's 10 s limit on bigger PRs.
pub const BATCH: usize = 50;

/// Files the batch read lists per PR: GitHub's first page. A PR with
/// more is cut there; the PR view reads the rest.
pub const FIRST_PAGE: u64 = 100;

/// GitHub's `PatchStatus` of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeType {
    Added,
    Changed,
    Copied,
    Deleted,
    Modified,
    Renamed,
}

impl ChangeType {
    /// GitHub's value. A value gic does not know is `None`: the path is
    /// still known, its kind of change is not.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ADDED" => Some(Self::Added),
            "CHANGED" => Some(Self::Changed),
            "COPIED" => Some(Self::Copied),
            "DELETED" => Some(Self::Deleted),
            "MODIFIED" => Some(Self::Modified),
            "RENAMED" => Some(Self::Renamed),
            _ => None,
        }
    }

    /// The value the cache stores and the records print.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Copied => "copied",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
            Self::Renamed => "renamed",
        }
    }

    pub fn from_stored(s: &str) -> Option<Self> {
        [
            Self::Added,
            Self::Changed,
            Self::Copied,
            Self::Deleted,
            Self::Modified,
            Self::Renamed,
        ]
        .into_iter()
        .find(|c| c.as_str() == s)
    }
}

/// One changed file of a PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    /// `None`: a kind of change new to gic.
    pub change: Option<ChangeType>,
}

/// A PR's changed files, as one read got them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileList {
    /// The head and base branch the list is for.
    pub head_oid: String,
    pub base_ref: String,
    /// In the host's order.
    pub files: Vec<ChangedFile>,
    /// How many files GitHub counts for this head. More than
    /// `files.len()` when the list is cut.
    pub total: u64,
    /// When the read started.
    pub fetched_at_ms: i64,
}

impl FileList {
    /// Every file GitHub counts is in the list.
    pub fn complete(&self) -> bool {
        self.files.len() as u64 >= self.total
    }
}

/// Where a file is, for change areas.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Area {
    /// Its folder, at most two levels deep (`src/api`); `""` for a file
    /// at the top of the repo.
    Dir(String),
    Tests,
    Docs,
    /// Lock files and generated files (`diff::generated`, NEX-156).
    Generated,
    /// GitHub Actions workflows (`.github/workflows`).
    Ci,
}

impl Area {
    /// The name gic shows: a folder ends in `/`, so it never reads as a
    /// bucket.
    pub fn label(&self) -> String {
        match self {
            Self::Dir(d) if d.is_empty() => "/".into(),
            Self::Dir(d) => format!("{d}/"),
            Self::Tests => "tests".into(),
            Self::Docs => "docs".into(),
            Self::Generated => "generated".into(),
            Self::Ci => "ci".into(),
        }
    }

    /// The record's `kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Dir(_) => "dir",
            Self::Tests => "tests",
            Self::Docs => "docs",
            Self::Generated => "generated",
            Self::Ci => "ci",
        }
    }
}

/// Folders whose files are tests, at any depth.
const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "spec",
    "testdata",
    "test_data",
    "testing",
    "e2e",
];

/// Folders whose files are docs, at any depth.
const DOC_DIRS: &[&str] = &["doc", "docs", "documentation"];

/// Extensions of documentation files.
const DOC_EXTS: &[&str] = &[".md", ".mdx", ".markdown", ".rst", ".adoc", ".asciidoc"];

/// Test file names by the conventions of common test runners: Go
/// (`_test.go`), pytest (`test_*.py`, `*_test.py`), Jest and Vitest
/// (`.test.ts`, `.spec.ts`), RSpec (`_spec.rb`), JUnit and xUnit
/// (`FooTest.java`, `FooTests.cs`).
fn test_name(name: &str) -> bool {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    if ext.is_empty() {
        return false;
    }
    stem.ends_with("_test")
        || stem.ends_with("_spec")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || (ext == "py" && stem.starts_with("test_"))
        || (stem.len() > 4 && (stem.ends_with("Test") || stem.ends_with("Tests")))
}

/// The area of one path.
pub fn area_of(path: &str) -> Area {
    if path.starts_with(".github/workflows/") {
        return Area::Ci;
    }
    if crate::diff::generated::generated(path) {
        return Area::Generated;
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or(path);
    if parts.iter().any(|p| TEST_DIRS.contains(p)) || test_name(name) {
        return Area::Tests;
    }
    let lower = name.to_ascii_lowercase();
    if parts.iter().any(|p| DOC_DIRS.contains(p)) || DOC_EXTS.iter().any(|e| lower.ends_with(e)) {
        return Area::Docs;
    }
    Area::Dir(parts.iter().take(2).copied().collect::<Vec<_>>().join("/"))
}

/// Files per area, the biggest first; equal counts by name.
pub fn areas(files: &[ChangedFile]) -> Vec<(Area, u64)> {
    let mut counts: BTreeMap<Area, u64> = BTreeMap::new();
    for f in files {
        *counts.entry(area_of(&f.path)).or_default() += 1;
    }
    let mut out: Vec<(Area, u64)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.label().cmp(&b.0.label())));
    out
}

/// The most files GitHub lists for a PR (30 pages of 100). A longer list
/// stays cut.
pub const MAX_FILES: u64 = 3_000;

/// A PR's change areas, as stored with its file list (NEX-173): the list
/// reads them without the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Areas {
    /// Files per area, the biggest first.
    pub areas: Vec<(Area, u64)>,
    /// Files listed, and GitHub's count: fewer listed means the areas
    /// count only the first files.
    pub listed: u64,
    pub total: u64,
    /// When the file list was read.
    pub fetched_at_ms: i64,
}

impl Areas {
    pub fn of(list: &FileList) -> Self {
        Self {
            areas: areas(&list.files),
            listed: list.files.len() as u64,
            total: list.total,
            fetched_at_ms: list.fetched_at_ms,
        }
    }

    pub fn complete(&self) -> bool {
        self.listed >= self.total
    }

    /// The areas as the cache stores them: `[["dir", "src/api", 3],
    /// ["tests", null, 2]]`.
    pub fn to_json(areas: &[(Area, u64)]) -> String {
        let rows: Vec<serde_json::Value> = areas
            .iter()
            .map(|(a, n)| {
                let path = match a {
                    Area::Dir(d) => serde_json::Value::String(d.clone()),
                    _ => serde_json::Value::Null,
                };
                serde_json::json!([a.kind(), path, n])
            })
            .collect();
        serde_json::Value::Array(rows).to_string()
    }

    /// Stored areas; `None` for a shape gic did not write.
    pub fn from_json(json: &str) -> Option<Vec<(Area, u64)>> {
        let rows: Vec<(String, Option<String>, u64)> = serde_json::from_str(json).ok()?;
        rows.into_iter()
            .map(|(kind, path, n)| {
                let area = match (kind.as_str(), path) {
                    ("dir", Some(d)) => Area::Dir(d),
                    ("tests", None) => Area::Tests,
                    ("docs", None) => Area::Docs,
                    ("generated", None) => Area::Generated,
                    ("ci", None) => Area::Ci,
                    _ => return None,
                };
                Some((area, n))
            })
            .collect()
    }
}

/// Areas as one line: `src/api/ 3 · tests 2 · generated 1`, at most
/// `max` areas, then `+N more`.
pub fn areas_line(areas: &[(Area, u64)], max: usize) -> String {
    let mut parts: Vec<String> = areas
        .iter()
        .take(max)
        .map(|(a, n)| format!("{} {n}", a.label()))
        .collect();
    if areas.len() > max {
        parts.push(format!("+{} more", areas.len() - max));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            additions: 1,
            deletions: 0,
            change: Some(ChangeType::Modified),
        }
    }

    /// Each bucket, and folders at most two levels deep. A bucket wins
    /// over the folder; CI over generated over tests over docs.
    #[test]
    fn each_path_falls_in_one_area() {
        let cases = [
            ("src/api/handler.rs", Area::Dir("src/api".into())),
            ("src/api/v2/deep/handler.rs", Area::Dir("src/api".into())),
            ("src/main.rs", Area::Dir("src".into())),
            ("Makefile", Area::Dir(String::new())),
            ("CMakeLists.txt", Area::Dir(String::new())),
            ("requirements.txt", Area::Dir(String::new())),
            ("pkg/cmd/pr/list/list_test.go", Area::Tests),
            ("crates/tui/tests/render.rs", Area::Tests),
            ("lib/__tests__/a.js", Area::Tests),
            ("app/models/user_spec.rb", Area::Tests),
            ("src/button.test.tsx", Area::Tests),
            ("src/button.spec.ts", Area::Tests),
            ("tests.py", Area::Dir(String::new())),
            ("pkg/test_utils.py", Area::Tests),
            ("src/main/java/FooTest.java", Area::Tests),
            ("src/Test.java", Area::Dir("src".into())),
            ("README.md", Area::Docs),
            ("docs/specs/cli.md", Area::Docs),
            ("docs/images/logo.png", Area::Docs),
            ("guide/INSTALL.RST", Area::Docs),
            ("go.sum", Area::Generated),
            ("Cargo.lock", Area::Generated),
            ("web/node_modules/x/index.js", Area::Generated),
            (".github/workflows/ci.yml", Area::Ci),
            (".github/CODEOWNERS", Area::Dir(".github".into())),
            ("tests/fixtures/go.sum", Area::Generated),
        ];
        for (path, want) in cases {
            assert_eq!(area_of(path), want, "{path}");
        }
    }

    /// Counts per area, the biggest first, equal counts by name; the
    /// line cuts after `max` areas.
    #[test]
    fn areas_are_counted_and_ordered() {
        let files: Vec<ChangedFile> = [
            "src/api/a.rs",
            "src/api/b.rs",
            "src/api/c.rs",
            "tests/a.rs",
            "tests/b.rs",
            "Cargo.lock",
            ".github/workflows/ci.yml",
        ]
        .into_iter()
        .map(file)
        .collect();
        let a = areas(&files);
        assert_eq!(
            a,
            [
                (Area::Dir("src/api".into()), 3),
                (Area::Tests, 2),
                (Area::Ci, 1),
                (Area::Generated, 1),
            ]
        );
        assert_eq!(
            areas_line(&a, 4),
            "src/api/ 3 · tests 2 · ci 1 · generated 1"
        );
        assert_eq!(areas_line(&a, 2), "src/api/ 3 · tests 2 · +2 more");
        assert_eq!(areas_line(&[], 3), "");
        let root = [(Area::Dir(String::new()), 2), (Area::Docs, 1)];
        assert_eq!(areas_line(&root, 3), "/ 2 · docs 1");
        // As stored, and back.
        let json = Areas::to_json(&a);
        assert_eq!(
            json,
            r#"[["dir","src/api",3],["tests",null,2],["ci",null,1],["generated",null,1]]"#
        );
        assert_eq!(Areas::from_json(&json), Some(a));
        assert_eq!(Areas::from_json(&Areas::to_json(&root)).unwrap(), root);
        assert_eq!(Areas::from_json(r#"[["dir",null,1]]"#), None);
        assert_eq!(Areas::from_json(r#"[["new",null,1]]"#), None);
    }

    #[test]
    fn a_list_shorter_than_the_count_is_cut() {
        let mut l = FileList {
            head_oid: "a".repeat(40),
            base_ref: "main".into(),
            files: vec![file("a"), file("b")],
            total: 2,
            fetched_at_ms: 1,
        };
        assert!(l.complete());
        l.total = 3;
        assert!(!l.complete());
        for c in [
            ChangeType::Added,
            ChangeType::Changed,
            ChangeType::Copied,
            ChangeType::Deleted,
            ChangeType::Modified,
            ChangeType::Renamed,
        ] {
            assert_eq!(ChangeType::from_stored(c.as_str()), Some(c));
            assert_eq!(ChangeType::parse(&c.as_str().to_ascii_uppercase()), Some(c));
        }
        assert_eq!(ChangeType::parse("SOMETHING_NEW"), None);
    }
}
