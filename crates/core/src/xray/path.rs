//! `:xray path` (NEX-234): one path of a repo, in four sections.
//!
//! 1. Open PRs that touch it, from the open PRs' stored file lists
//!    (NEX-173): only the open PRs of my sections and searches.
//! 2. PRs merged on the default branch that touched it, in a window of
//!    merge times (30 days by default), with CI on the branch, reverts
//!    and the release from the landed feed when it holds the merge
//!    commit. The merged PRs of the whole repo come from GitHub's search
//!    with their first 100 files; gic stores them, so the other sections
//!    read the cache.
//! 3. Owners: the CODEOWNERS rule that matches (`codeowners`), then the
//!    recent hands: who wrote and who reviewed those merged PRs, with
//!    dates. Facts only: no ranking, no score, no owner beyond CODEOWNERS.
//! 4. Files that change with it: of the merged PRs that touched the path
//!    (at most `MAX_PR_FILES` files each), how many also touched each
//!    other file, from `MIN_CO_CHANGE` on. Counts, never a probability.
//!
//! A path matches a file that is the path or under it, so a folder works
//! too. Renames are not followed: a file under its old name is another
//! path. Each section has its own read time and says whether it is
//! complete, cut, partial, unknown or not read.

use std::collections::{BTreeMap, HashMap};

use crate::cache::{PrSummary, RepoRecord};
use crate::landed::LandedRow;
use crate::overlap::{Input, Why};
use crate::{Error, Result};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The window of merge times by default, and at most.
pub const DEFAULT_SINCE_MS: i64 = 30 * DAY_MS;
pub const MAX_SINCE_MS: i64 = 90 * DAY_MS;

/// Search pages one read takes at most (50 PRs each): about 3 s each.
/// Beyond it the window is read from its newest end and stops there.
pub const PAGE_BUDGET: usize = 20;
/// GitHub's search lists at most 1,000 results of a query.
pub const SEARCH_CAP: u64 = 1_000;
pub const PAGE_SIZE: u64 = 50;
/// A window of more than `SLICE_PAGES + 1` pages is read in slices of
/// about `SLICE_PAGES`, each stored on its own: a read that stops early
/// keeps what it read, and the next one goes on from there (#1054).
const SLICE_PAGES: u64 = 3;
/// A merged PR's files gic reads, and its reviews (each person's last).
pub const FILES_LISTED: u64 = 100;
pub const REVIEWS_LISTED: u64 = 20;
/// The smallest slice of a window: one that still holds more than
/// GitHub lists cannot be read whole.
const MIN_SLICE_MS: i64 = HOUR_MS;
/// A new read starts this far before the end of the stored window:
/// search can list a fresh merge a few minutes late.
pub const MARGIN_MS: i64 = HOUR_MS;
/// The TUI reads again when the stored data is older than this.
pub const FRESH_MS: i64 = HOUR_MS;

/// Files that change with the path: shown from this many PRs on, from
/// PRs with at most this many files (bulk changes swamp the counts).
pub const MIN_CO_CHANGE: usize = 3;
pub const MAX_PR_FILES: u64 = 50;
/// Co-change rows kept at most; the rest are counted.
pub const CO_CHANGE_ROWS: usize = 200;

/// What to show: a repo `owner/name`, a path in it, and how far back the
/// merged PRs reach.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ask {
    pub repo: String,
    pub path: String,
    pub since_ms: i64,
}

impl Ask {
    /// Check and normalize what the user typed: `owner/name`, a path
    /// without a leading or trailing `/`, and `--since`.
    pub fn new(repo: &str, path: &str, since: Option<&str>) -> Result<Self> {
        let repo = repo.trim();
        if !is_repo(repo) {
            return Err(Error::Usage(format!(
                "`{}` is not a repo; use owner/name",
                crate::text::clean(repo)
            )));
        }
        let path = in_repo(path);
        if !is_path(path) {
            return Err(Error::Usage(format!(
                "`{}` is not a path in a repo; use a path such as src/main.rs",
                crate::text::clean(path)
            )));
        }
        let since_ms = since.map_or(Ok(DEFAULT_SINCE_MS), parse_since)?;
        Ok(Self {
            repo: repo.to_owned(),
            path: path.to_owned(),
            since_ms,
        })
    }

    /// Whether `new` takes this repo and path.
    pub fn takes(repo: &str, path: &str) -> bool {
        is_repo(repo.trim()) && is_path(in_repo(path))
    }
}

fn is_repo(repo: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    repo.split_once('/').is_some_and(|(o, n)| ok(o) && ok(n))
}

fn in_repo(path: &str) -> &str {
    path.trim().trim_start_matches("./").trim_matches('/')
}

fn is_path(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(char::is_control)
        && (path.split('/')).all(|p| !p.is_empty() && p != "." && p != "..")
}

/// `--since`: `12h`, `30d` or `2w`, from 1 hour to 90 days.
pub fn parse_since(text: &str) -> Result<i64> {
    let text = text.trim();
    let bad = || {
        Error::Usage(format!(
            "`{}` is not a window; use 12h, 30d or 2w (at most 90d)",
            crate::text::clean(text)
        ))
    };
    let unit_at = text.char_indices().next_back().map_or(0, |(at, _)| at);
    let (n, unit) = text.split_at(unit_at);
    let n: i64 = n.parse().map_err(|_| bad())?;
    let ms = match unit {
        "h" => n.checked_mul(HOUR_MS),
        "d" => n.checked_mul(DAY_MS),
        "w" => n.checked_mul(7 * DAY_MS),
        _ => None,
    }
    .filter(|ms| (HOUR_MS..=MAX_SINCE_MS).contains(ms))
    .ok_or_else(bad)?;
    Ok(ms)
}

/// `since` as it is typed: `30d`, `2w`, `12h`.
pub fn since_text(since_ms: i64) -> String {
    if since_ms % (7 * DAY_MS) == 0 && since_ms % (30 * DAY_MS) != 0 {
        format!("{}w", since_ms / (7 * DAY_MS))
    } else if since_ms % DAY_MS == 0 {
        format!("{}d", since_ms / DAY_MS)
    } else {
        format!("{}h", since_ms / HOUR_MS)
    }
}

/// `file` is `path` or under it.
pub fn touches(file: &str, path: &str) -> bool {
    file.strip_prefix(path)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What the path is on the default branch's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    File,
    Folder,
    /// Not there: deleted, renamed, or never there.
    Missing,
    /// A submodule or a link.
    Other,
}

impl PathKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Missing => "missing",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "file" => Self::File,
            "folder" => Self::Folder,
            "missing" => Self::Missing,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

/// The repo's CODEOWNERS file, as one read found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnersFile {
    /// None of the three places holds one.
    None,
    /// The file that applies (`place`) and its text: host text.
    Text { place: String, text: String },
    /// A file that applies, which gic cannot read: `too_large` (GitHub
    /// cut the text, or the file is over GitHub's 3 MB) or `binary`.
    Unreadable { place: String, why: &'static str },
}

/// What one read of a path finds out besides the merged PRs: the repo,
/// its default branch, the path's kind and the CODEOWNERS file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub repo: RepoRecord,
    /// `None`: the repo has no default branch (it is empty).
    pub branch: Option<String>,
    pub kind: PathKind,
    pub owners: OwnersFile,
    /// The lines GitHub reports errors on (`codeowners.errors`); `None`
    /// when GitHub gave no list for a file.
    pub owner_errors: Option<Vec<u32>>,
}

/// One review of a merged PR: each person's last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// `None`: GitHub gave no account. A deleted account is GitHub's
    /// `ghost` user (NEX-237).
    pub login: Option<String>,
    /// How GitHub types the account (NEX-237).
    pub kind: gic_proto::AuthorKind,
    /// GitHub's state, verbatim: `APPROVED`, `CHANGES_REQUESTED`,
    /// `COMMENTED`, `DISMISSED`.
    pub state: String,
    pub at_ms: Option<i64>,
}

/// A merged PR with its first files and reviews, as the search gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPr {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    /// How GitHub types the author (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    pub merged_at_ms: i64,
    /// The commit its merge put on the branch; `None`: GitHub names none.
    pub merge_oid: Option<String>,
    /// Its first `FILES_LISTED` paths, and how many it has.
    pub files: Vec<String>,
    pub files_total: u64,
    pub reviews: Vec<Review>,
    pub reviews_total: u64,
}

impl MergedPr {
    pub fn files_complete(&self) -> bool {
        self.files.len() as u64 >= self.files_total
    }
}

/// One search page of merged PRs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPage {
    pub prs: Vec<MergedPr>,
    /// The results the search counts for the whole query.
    pub count: u64,
    /// The cursor of the next page; `None` on the last.
    pub next: Option<String>,
}

/// A slice of merge times read whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slice {
    pub branch: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub prs: Vec<MergedPr>,
    pub fetched_at_ms: i64,
}

/// The merge times a repo's stored merged PRs cover whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from_ms: i64,
    pub to_ms: i64,
    /// The newest read that added to it.
    pub fetched_at_ms: i64,
}

/// What the cache holds for a path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stored {
    /// `None`: the cache holds no repo of that name.
    pub repo_id: Option<u64>,
    pub facts: Option<StoredFacts>,
    /// The window of merged PRs, for the stored default branch.
    pub window: Option<Window>,
    /// The open PRs of the repo in my sections, with their files.
    pub open: Vec<Input>,
    /// Why the last file-list read of a section failed (NEX-173).
    pub open_problems: Vec<String>,
    /// Merged PRs that touched the path, merged from the window's start
    /// asked for on, newest first, with all their listed files.
    pub merged: Vec<MergedPr>,
    /// Merged PRs in the same time whose file list is cut and does not
    /// name the path: they may have touched it.
    pub merged_cut: Vec<MergedPr>,
    /// The landed rows of the merge commits, by oid (NEX-50).
    pub landed: HashMap<String, LandedRow>,
    /// Open PRs whose cut file list names the path, by repo ID and
    /// number: their files on the path, and when the list was read.
    pub open_cut_touching: HashMap<(u64, u64), (Vec<String>, i64)>,
}

/// The facts as stored, with their read time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFacts {
    pub branch: Option<String>,
    /// The path's kind and when it was read; `None`: never read for this
    /// path (the facts were read for another path of the repo).
    pub kind: Option<(PathKind, i64)>,
    pub owners: OwnersFile,
    pub owner_errors: Option<Vec<u32>>,
    pub fetched_at_ms: i64,
}

/// How whole a section is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Every item gic looked at is known.
    Complete,
    /// Known only from a later time than asked (`covered_from_ms`), or to
    /// an earlier one than the last read (`covered_to_ms`), or some items
    /// are not known.
    Partial,
    /// Whole in time, but some PRs' file lists are cut.
    Cut,
    /// Read, but gic cannot tell.
    Unknown,
    NotRead,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Cut => "cut",
            Self::Unknown => "unknown",
            Self::NotRead => "not_read",
        }
    }
}

/// An open PR that touches the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPr {
    pub pr: PrSummary,
    /// Its files that are the path or under it.
    pub paths: Vec<String>,
    pub files_at_ms: i64,
}

/// An open PR whose files are not known: it may touch the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenNotKnown {
    pub pr: PrSummary,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub state: State,
    pub prs: Vec<OpenPr>,
    pub not_known: Vec<OpenNotKnown>,
    /// The repo's open PRs in my sections that gic looked at.
    pub looked_at: usize,
    /// The oldest file list among the PRs looked at; `None` with none.
    pub read_at_ms: Option<i64>,
    pub problems: Vec<String>,
}

/// A merged PR that touched the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedRow {
    pub pr: MergedPr,
    /// Its files that are the path or under it.
    pub paths: Vec<String>,
    /// Its merge commit in the landed feed: CI on the branch, reverts,
    /// release. `None`: the feed holds no row for it.
    pub landed: Option<LandedRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub state: State,
    /// The default branch the PRs were merged into.
    pub branch: Option<String>,
    pub read_at_ms: Option<i64>,
    /// The merge times shown are whole from here to `covered_to_ms`.
    /// `Partial`: from later than asked, or to before `read_at_ms`.
    pub covered_from_ms: Option<i64>,
    pub covered_to_ms: Option<i64>,
    /// Newest merge first.
    pub rows: Vec<MergedRow>,
    /// PRs in the window with more than `FILES_LISTED` files, none of the
    /// listed ones on the path: they may have touched it.
    pub cut: Vec<MergedPr>,
}

/// The most rules of a folder that a view holds. elastic/kibana, with the
/// most of the public files read on 2027-01-02, has 1,936.
pub const FOLDER_RULES: usize = 5_000;

/// A rule that can decide the owners of files in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRule {
    pub line: usize,
    pub pattern: String,
    /// Empty: it leaves its files without one.
    pub owners: Vec<String>,
    /// It matches every file there can be in the folder.
    pub every: bool,
}

/// What CODEOWNERS says about the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    NotRead,
    /// The repo has no CODEOWNERS file: no one owns any path.
    NoFile,
    /// As `OwnersFile::Unreadable`, or `too_complex`: its patterns take
    /// too long to match (`checked::OWNER_STEPS`).
    Unreadable {
        place: String,
        why: &'static str,
    },
    /// GitHub reports errors in the file: lines it skips. gic cannot
    /// tell how they change the result.
    Errors {
        place: String,
        lines: Vec<u32>,
    },
    /// GitHub gave no error list for the file.
    ErrorsNotRead {
        place: String,
    },
    /// Lines gic cannot read as GitHub does (`!`, `[ ]`).
    Skipped {
        place: String,
        lines: Vec<usize>,
    },
    /// The path is a folder: rules apply to files, so these can decide
    /// the owners of files in it (`codeowners::File::below`).
    Folder {
        place: String,
        /// The first `FOLDER_RULES`, in the file's order: the one that
        /// matches every file comes first. Empty: no file in it has an
        /// owner.
        rules: Vec<FolderRule>,
        /// How many there are.
        total: usize,
    },
    /// The path is not a file on the default branch: not there now
    /// (deleted, renamed, or a folder that went), or a submodule. A rule
    /// for its name would say nothing true about a file.
    NotAFile {
        place: String,
        kind: PathKind,
    },
    /// No rule matches: no owner.
    NoRule {
        place: String,
    },
    /// The rule that decides. No owners: the rule leaves it without one.
    Rule {
        place: String,
        line: usize,
        pattern: String,
        owners: Vec<String>,
    },
}

impl Verdict {
    /// The record's word.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::NoFile => "no_file",
            Self::Unreadable { .. } => "unreadable",
            Self::Errors { .. } => "file_errors",
            Self::ErrorsNotRead { .. } => "errors_not_read",
            Self::Skipped { .. } => "lines_not_read",
            Self::Folder { .. } => "folder",
            Self::NotAFile { .. } => "not_a_file",
            Self::NoRule { .. } => "no_rule",
            Self::Rule { .. } => "rule",
        }
    }

    pub fn state(&self) -> State {
        match self {
            Self::NotRead => State::NotRead,
            Self::NoFile | Self::NoRule { .. } | Self::Rule { .. } | Self::Folder { .. } => {
                State::Complete
            }
            _ => State::Unknown,
        }
    }

    pub fn place(&self) -> Option<&str> {
        match self {
            Self::NotRead | Self::NoFile => None,
            Self::Unreadable { place, .. }
            | Self::Errors { place, .. }
            | Self::ErrorsNotRead { place }
            | Self::Skipped { place, .. }
            | Self::Folder { place, .. }
            | Self::NotAFile { place, .. }
            | Self::NoRule { place }
            | Self::Rule { place, .. } => Some(place),
        }
    }
}

/// One person's hand in the merged PRs on the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hand {
    pub login: String,
    /// How GitHub types the account (NEX-237): a bot's hand is a fact
    /// too, but never a person's.
    pub kind: gic_proto::AuthorKind,
    /// PRs they wrote: number and merge time, newest first.
    pub wrote: Vec<(u64, i64)>,
    /// PRs they reviewed: number, GitHub's state and when, newest first.
    pub reviewed: Vec<(u64, String, Option<i64>)>,
    /// Their newest date of any kind.
    pub last_at_ms: i64,
}

/// A file that changed with the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoRow {
    pub path: String,
    /// The PRs that changed both, newest merge first.
    pub prs: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoChange {
    /// Merged PRs on the path that count: whole file lists of at most
    /// `MAX_PR_FILES` files.
    pub base: usize,
    /// Merged PRs on the path left out for their size.
    pub big: usize,
    /// The most PRs first, then by path; at most `CO_CHANGE_ROWS`.
    pub rows: Vec<CoRow>,
    /// Files at or over `MIN_CO_CHANGE` before the cut.
    pub total: usize,
}

/// The whole view of one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub ask: Ask,
    pub read_at_ms: i64,
    /// The start of the window asked for.
    pub from_ms: i64,
    /// The repo's ID in the cache; `None`: the cache holds no repo of
    /// that name.
    pub repo_id: Option<u64>,
    /// The path's kind on the default branch, and when it was read.
    pub kind: Option<(PathKind, i64)>,
    pub open: Open,
    pub merged: Merged,
    pub owners: Verdict,
    pub owners_at_ms: Option<i64>,
    pub hands: Vec<Hand>,
    /// Reviews left out of `hands`: GitHub listed only each PR's first
    /// `REVIEWS_LISTED` reviewers.
    pub reviews_cut: usize,
    pub co_change: CoChange,
}

impl View {
    /// The TUI reads the path from the host now: never read, older than
    /// `FRESH_MS`, the path's kind was not read (the facts were read for
    /// another path of the repo), or the window does not reach back far
    /// enough.
    pub fn wants_read(&self) -> bool {
        let old = |at: Option<i64>| at.is_none_or(|at| self.read_at_ms - at > FRESH_MS);
        old(self.owners_at_ms)
            || old(self.merged.read_at_ms)
            || self.kind.is_none()
            || self.merged.state == State::Partial
    }
}

/// Build the view from what is stored.
pub fn build(ask: &Ask, stored: &Stored, now_ms: i64) -> View {
    let from_ms = now_ms - ask.since_ms;
    let open = open(&ask.path, stored);
    let facts = stored.facts.as_ref();
    let merged = merged(&ask.path, stored, from_ms, facts);
    let owners = verdict(&ask.path, facts);
    let (hands, reviews_cut) = hands(&merged.rows);
    let co_change = co_change(&ask.path, &merged.rows);
    View {
        ask: ask.clone(),
        read_at_ms: now_ms,
        from_ms,
        repo_id: stored.repo_id,
        kind: facts.and_then(|f| f.kind),
        open,
        merged,
        owners,
        owners_at_ms: facts.map(|f| f.fetched_at_ms),
        hands,
        reviews_cut,
        co_change,
    }
}

fn open(path: &str, stored: &Stored) -> Open {
    let mut prs = Vec::new();
    let mut not_known = Vec::new();
    let mut read_at_ms: Option<i64> = None;
    for i in &stored.open {
        match (&i.base, &i.files) {
            (Some(_), Ok(files)) => {
                read_at_ms =
                    Some(read_at_ms.map_or(files.fetched_at_ms, |r| r.min(files.fetched_at_ms)));
                let paths: Vec<String> = files
                    .paths
                    .iter()
                    .filter(|f| touches(f, path))
                    .cloned()
                    .collect();
                if !paths.is_empty() {
                    prs.push(OpenPr {
                        pr: i.pr.clone(),
                        paths,
                        files_at_ms: files.fetched_at_ms,
                    });
                }
            }
            // A cut list that names the path: it touches it.
            (_, Err(Why::Cut { .. }))
                if stored
                    .open_cut_touching
                    .contains_key(&(i.pr.id.repo_db_id, i.pr.id.number)) =>
            {
                let (paths, at) = &stored.open_cut_touching[&(i.pr.id.repo_db_id, i.pr.id.number)];
                prs.push(OpenPr {
                    pr: i.pr.clone(),
                    paths: paths.clone(),
                    files_at_ms: *at,
                });
            }
            (_, Err(why)) => not_known.push(OpenNotKnown {
                pr: i.pr.clone(),
                why: *why,
            }),
            (None, Ok(_)) => not_known.push(OpenNotKnown {
                pr: i.pr.clone(),
                why: Why::NoBase,
            }),
        }
    }
    Open {
        state: if not_known.is_empty() {
            State::Complete
        } else {
            State::Partial
        },
        looked_at: stored.open.len(),
        prs,
        not_known,
        read_at_ms,
        problems: stored.open_problems.clone(),
    }
}

fn merged(path: &str, stored: &Stored, from_ms: i64, facts: Option<&StoredFacts>) -> Merged {
    let branch = facts.and_then(|f| f.branch.clone());
    let Some(w) = stored.window.filter(|w| w.to_ms >= from_ms) else {
        return Merged {
            state: State::NotRead,
            branch,
            read_at_ms: None,
            covered_from_ms: None,
            covered_to_ms: None,
            rows: Vec::new(),
            cut: Vec::new(),
        };
    };
    let covered_from_ms = w.from_ms.max(from_ms);
    let shown = |pr: &&MergedPr| pr.merged_at_ms >= covered_from_ms && pr.merged_at_ms <= w.to_ms;
    let rows: Vec<MergedRow> = stored
        .merged
        .iter()
        .filter(shown)
        .map(|pr| MergedRow {
            paths: pr
                .files
                .iter()
                .filter(|f| touches(f, path))
                .cloned()
                .collect(),
            landed: pr
                .merge_oid
                .as_ref()
                .and_then(|oid| stored.landed.get(oid))
                .cloned(),
            pr: pr.clone(),
        })
        .collect();
    let cut: Vec<MergedPr> = stored.merged_cut.iter().filter(shown).cloned().collect();
    // A read that ended early stored no window up to its own time.
    let state = if w.from_ms > from_ms || w.to_ms < w.fetched_at_ms {
        State::Partial
    } else if !cut.is_empty() {
        State::Cut
    } else {
        State::Complete
    };
    Merged {
        state,
        branch,
        read_at_ms: Some(w.fetched_at_ms),
        covered_from_ms: Some(covered_from_ms),
        covered_to_ms: Some(w.to_ms),
        rows,
        cut,
    }
}

fn verdict(path: &str, facts: Option<&StoredFacts>) -> Verdict {
    verdict_within(
        path,
        facts,
        super::codeowners::Steps(crate::checked::OWNER_STEPS),
    )
}

/// As `verdict`, with what the patterns may cost: past it, the owners are
/// unknown.
fn verdict_within(
    path: &str,
    facts: Option<&StoredFacts>,
    mut left: super::codeowners::Steps,
) -> Verdict {
    let Some(f) = facts else {
        return Verdict::NotRead;
    };
    let (place, text) = match &f.owners {
        OwnersFile::None => return Verdict::NoFile,
        OwnersFile::Unreadable { place, why } => {
            return Verdict::Unreadable {
                place: place.clone(),
                why,
            };
        }
        OwnersFile::Text { place, text } => (place.clone(), text),
    };
    match &f.owner_errors {
        None => return Verdict::ErrorsNotRead { place },
        Some(lines) if !lines.is_empty() => {
            return Verdict::Errors {
                place,
                lines: lines.clone(),
            };
        }
        Some(_) => {}
    }
    let too_complex = |place| Verdict::Unreadable {
        place,
        why: "too_complex",
    };
    let file = super::codeowners::File::parse(text);
    if !file.skipped.is_empty() {
        return Verdict::Skipped {
            place,
            lines: file.skipped,
        };
    }
    // Rules apply to files: only a path read as a file on the default
    // branch gets one.
    match f.kind.map(|(k, _)| k) {
        None => return Verdict::NotRead,
        Some(PathKind::Folder) => {
            let Ok(below) = file.below(path, &mut left) else {
                return too_complex(place);
            };
            let total = below.some.len() + usize::from(below.every.is_some());
            let rule = |r: &super::codeowners::Rule, every| FolderRule {
                line: r.line,
                pattern: r.pattern.clone(),
                owners: r.owners.clone(),
                every,
            };
            let rules = (below.every.iter().map(|r| rule(r, true)))
                .chain(below.some.iter().map(|r| rule(r, false)))
                .take(FOLDER_RULES)
                .collect();
            return Verdict::Folder {
                place,
                rules,
                total,
            };
        }
        Some(kind @ (PathKind::Missing | PathKind::Other)) => {
            return Verdict::NotAFile { place, kind };
        }
        Some(PathKind::File) => {}
    }
    match file.rule_within(path, &mut left) {
        Err(_) => too_complex(place),
        Ok(None) => Verdict::NoRule { place },
        Ok(Some(r)) => Verdict::Rule {
            place,
            line: r.line,
            pattern: r.pattern.clone(),
            owners: r.owners.clone(),
        },
    }
}

/// Who wrote and who reviewed the merged PRs on the path. A login's
/// case does not matter on GitHub: one person, one hand.
fn hands(rows: &[MergedRow]) -> (Vec<Hand>, usize) {
    let mut by: BTreeMap<String, Hand> = BTreeMap::new();
    let mut cut = 0;
    fn hand<'a>(
        by: &'a mut BTreeMap<String, Hand>,
        login: &str,
        kind: gic_proto::AuthorKind,
    ) -> &'a mut Hand {
        let h = by
            .entry(login.to_ascii_lowercase())
            .or_insert_with(|| Hand {
                login: login.to_owned(),
                kind,
                wrote: Vec::new(),
                reviewed: Vec::new(),
                last_at_ms: i64::MIN,
            });
        if h.kind == gic_proto::AuthorKind::Unknown {
            h.kind = kind;
        }
        h
    }
    for row in rows {
        let pr = &row.pr;
        if let Some(a) = &pr.author {
            let h = hand(&mut by, a, pr.author_kind);
            h.wrote.push((pr.number, pr.merged_at_ms));
            h.last_at_ms = h.last_at_ms.max(pr.merged_at_ms);
        }
        for r in &pr.reviews {
            let Some(login) = &r.login else { continue };
            // A reply of the author is no review of their own PR.
            if pr
                .author
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(login))
            {
                continue;
            }
            let h = hand(&mut by, login, r.kind);
            h.reviewed.push((pr.number, r.state.clone(), r.at_ms));
            h.last_at_ms = h.last_at_ms.max(r.at_ms.unwrap_or(pr.merged_at_ms));
        }
        cut += usize::try_from(pr.reviews_total.saturating_sub(pr.reviews.len() as u64))
            .unwrap_or(usize::MAX);
    }
    let mut out: Vec<Hand> = by.into_values().collect();
    for h in &mut out {
        h.wrote.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
        h.reviewed.sort_by(|a, b| b.2.cmp(&a.2).then(b.0.cmp(&a.0)));
    }
    out.sort_by(|a, b| {
        b.last_at_ms.cmp(&a.last_at_ms).then_with(|| {
            a.login
                .to_ascii_lowercase()
                .cmp(&b.login.to_ascii_lowercase())
        })
    });
    (out, cut)
}

fn co_change(path: &str, rows: &[MergedRow]) -> CoChange {
    let mut base = 0;
    let mut big = 0;
    let mut with: HashMap<&str, Vec<u64>> = HashMap::new();
    for row in rows {
        let pr = &row.pr;
        if !pr.files_complete() || pr.files_total > MAX_PR_FILES {
            big += 1;
            continue;
        }
        base += 1;
        for f in &pr.files {
            if !touches(f, path) {
                with.entry(f.as_str()).or_default().push(pr.number);
            }
        }
    }
    let mut rows: Vec<CoRow> = with
        .into_iter()
        .filter(|(_, prs)| prs.len() >= MIN_CO_CHANGE)
        .map(|(p, prs)| CoRow {
            path: p.to_owned(),
            prs,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.prs
            .len()
            .cmp(&a.prs.len())
            .then_with(|| a.path.cmp(&b.path))
    });
    let total = rows.len();
    rows.truncate(CO_CHANGE_ROWS);
    CoChange {
        base,
        big,
        rows,
        total,
    }
}

/// What one read from the host did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// Search pages read.
    pub pages: usize,
    /// Every merge time asked for is stored whole now.
    pub complete: bool,
}

/// Read the path from the host and store it (NEX-234): the repo, its
/// default branch, the path's kind and CODEOWNERS (1 point), then the
/// merged PRs of the window the cache does not hold yet, newest first,
/// at most `PAGE_BUDGET` pages. Each slice of merge times read whole is
/// stored on its own; a failure stores nothing of the slice it was in,
/// and keeps what came before.
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    ask: &Ask,
    clock: crate::session::Clock,
) -> Result<Outcome> {
    let started = clock();
    let facts = provider.path_facts(&ask.repo, &ask.path).await?;
    let repo_id = facts.repo.db_id;
    let full_name = facts.repo.full_name.clone();
    let branch = facts.branch.clone();
    cache
        .record_path_facts(ask.path.clone(), facts, started)
        .await?;
    // A renamed repo: the host answers with its new name, and the view
    // looks for the one asked for.
    if !full_name.eq_ignore_ascii_case(&ask.repo) {
        cache
            .record_old_name(ask.repo.clone(), repo_id, started)
            .await?;
    }
    let Some(branch) = branch else {
        return Ok(Outcome {
            pages: 0,
            complete: true,
        });
    };
    read_merged(
        provider,
        cache,
        repo_id,
        &full_name,
        &branch,
        started - ask.since_ms..started,
        None,
    )
    .await
}

/// Read the PRs merged into a repo's default branch `branch` in `want`
/// that the cache does not hold yet, newest first, at most `PAGE_BUDGET`
/// pages, and store each slice read whole (NEX-234; base drift reads its
/// PRs here too, NEX-387). `want` ends when this read started. The store
/// drops a slice of another branch than the stored path facts'.
/// What is newer than the stored window comes oldest first: each slice
/// then meets the window, and a read that stops early never replaces a
/// long window with a short one. `limit`: start no slice after this long,
/// but store at least one, so that repeated reads finish (#1054).
pub async fn read_merged<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_id: u64,
    full_name: &str,
    branch: &str,
    want: std::ops::Range<i64>,
    limit: Option<std::time::Duration>,
) -> Result<Outcome> {
    let (want_from, started) = (want.start, want.end);
    let stored = cache
        .merged_window(repo_id, branch.to_owned())
        .await?
        .filter(|w| w.to_ms >= want_from);
    let mut walk = Walk {
        provider,
        cache,
        repo_id,
        full_name: full_name.to_owned(),
        branch: branch.to_owned(),
        started,
        budget: PAGE_BUDGET,
        pages: 0,
        stop_at: limit.map(|l| tokio::time::Instant::now() + l),
    };
    let mut complete = match stored {
        Some(w) => {
            let from = want_from.max(w.to_ms - MARGIN_MS);
            walk.slices(from, started, Order::OldestFirst).await?
        }
        None => walk.slices(want_from, started, Order::NewestFirst).await?,
    };
    if complete {
        // The window as stored now. What it lacks is read from its start
        // back.
        let now = cache.merged_window(repo_id, walk.branch.clone()).await?;
        complete = match now {
            Some(w) if w.to_ms >= started && w.from_ms <= want_from => true,
            Some(w) if w.to_ms >= started => {
                walk.slices(want_from, w.from_ms + MARGIN_MS, Order::NewestFirst)
                    .await?
                    && cache
                        .merged_window(repo_id, walk.branch.clone())
                        .await?
                        .is_some_and(|w| w.from_ms <= want_from && w.to_ms >= started)
            }
            _ => false,
        };
    }
    Ok(Outcome {
        pages: walk.pages,
        complete,
    })
}

struct Walk<'a, P> {
    provider: &'a P,
    cache: &'a crate::cache::Cache,
    repo_id: u64,
    full_name: String,
    branch: String,
    started: i64,
    budget: usize,
    pages: usize,
    /// No slice starts after this, once `slices` stored one.
    stop_at: Option<tokio::time::Instant>,
}

/// Which slice of a window goes first: the one that meets the stored
/// window, or the newest when nothing is stored.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    OldestFirst,
    NewestFirst,
}

impl<P: crate::provider::Provider> Walk<'_, P> {
    /// Read `from..to` whole in slices, and store each. `false`: the
    /// budget or the time ended first. It stores at least one slice also
    /// when the time is over: the last hours read again would else take
    /// all of a short read, each time.
    async fn slices(&mut self, from: i64, to: i64, order: Order) -> Result<bool> {
        let mut todo = vec![(from, to)];
        let mut stored_one = false;
        while let Some((a, b)) = todo.pop() {
            let late = self
                .stop_at
                .is_some_and(|at| tokio::time::Instant::now() >= at);
            if self.budget == 0 || (late && stored_one) {
                return Ok(false);
            }
            let first = self.page(a, b, None).await?;
            let pages = first.count.div_ceil(PAGE_SIZE);
            let most = (b - a) / MIN_SLICE_MS;
            if pages > SLICE_PAGES + 1 && most >= 2 {
                let n = i64::try_from(pages.div_ceil(SLICE_PAGES))
                    .unwrap_or(i64::MAX)
                    .clamp(2, most);
                let at = |i: i64| if i == n { b } else { a + (b - a) / n * i };
                let parts = (0..n).map(|i| (at(i), at(i + 1)));
                // The last one pushed is read first.
                match order {
                    Order::NewestFirst => todo.extend(parts),
                    Order::OldestFirst => todo.extend(parts.rev()),
                }
                continue;
            }
            if first.count > SEARCH_CAP || pages > self.budget as u64 + 1 {
                return Ok(false);
            }
            let mut prs = first.prs;
            let mut next = first.next;
            while let Some(after) = next {
                if self.budget == 0 {
                    return Ok(false);
                }
                let page = self.page(a, b, Some(after)).await?;
                prs.extend(page.prs);
                next = page.next;
            }
            self.cache
                .record_merged_slice(
                    self.repo_id,
                    Slice {
                        branch: self.branch.clone(),
                        from_ms: a,
                        to_ms: b,
                        prs,
                        fetched_at_ms: self.started,
                    },
                )
                .await?;
            stored_one = true;
        }
        Ok(true)
    }

    async fn page(&mut self, a: i64, b: i64, after: Option<String>) -> Result<MergedPage> {
        self.budget -= 1;
        self.pages += 1;
        self.provider
            .merged_with_files(&self.full_name, &self.branch, a, b, after)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64, at: i64, files: &[&str], total: u64) -> MergedPr {
        MergedPr {
            number,
            title: format!("PR {number}"),
            author: Some(format!("a{}", number % 3)),
            author_kind: gic_proto::AuthorKind::User,
            merged_at_ms: at,
            merge_oid: None,
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            files_total: total,
            reviews: vec![Review {
                login: Some("Rev".into()),
                kind: gic_proto::AuthorKind::Bot,
                state: "APPROVED".into(),
                at_ms: Some(at - 1),
            }],
            reviews_total: 1,
        }
    }

    fn rows(prs: Vec<MergedPr>) -> Vec<MergedRow> {
        prs.into_iter()
            .map(|pr| MergedRow {
                paths: Vec::new(),
                landed: None,
                pr,
            })
            .collect()
    }

    #[test]
    fn ask_checks_and_normalizes() {
        let a = Ask::new("cli/cli", "./pkg/cmd/", Some("2w")).unwrap();
        assert_eq!((a.repo.as_str(), a.path.as_str()), ("cli/cli", "pkg/cmd"));
        assert_eq!(a.since_ms, 14 * DAY_MS);
        assert_eq!(
            Ask::new("cli/cli", "x", None).unwrap().since_ms,
            DEFAULT_SINCE_MS
        );
        for bad in ["cli", "cli/cli/x", "cli/ cli", "a/b c"] {
            assert!(Ask::new(bad, "x", None).is_err(), "{bad}");
        }
        for bad in ["", "/", "a/../b", "a//b", "a\u{1b}b"] {
            assert!(Ask::new("cli/cli", bad, None).is_err(), "{bad:?}");
        }
        for bad in ["0d", "91d", "13w", "30", "d", "30m", "-1d"] {
            assert!(parse_since(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_since("90d").unwrap(), MAX_SINCE_MS);
        assert_eq!(since_text(DEFAULT_SINCE_MS), "30d");
        assert_eq!(since_text(14 * DAY_MS), "2w");
        assert_eq!(since_text(12 * HOUR_MS), "12h");
    }

    #[test]
    fn a_path_touches_itself_and_what_is_under_it() {
        assert!(touches("pkg/cmd/pr/list.go", "pkg/cmd"));
        assert!(touches("pkg/cmd", "pkg/cmd"));
        assert!(!touches("pkg/cmdx/a.go", "pkg/cmd"));
        assert!(!touches("pkg", "pkg/cmd"));
    }

    /// "7 of 9": only PRs with a whole list of at most 50 files count;
    /// a file shows from 3 PRs on; the path's own files never show.
    #[test]
    fn co_change_counts_prs_with_its_thresholds() {
        let mut prs = vec![
            pr(1, 10, &["a.rs", "b.rs", "c.rs"], 3),
            pr(2, 20, &["a.rs", "b.rs", "c.rs"], 3),
            // Lists 2 of 3 files: not whole, left out.
            pr(3, 30, &["a.rs", "b.rs"], 3),
            pr(4, 40, &["a.rs", "c.rs"], 2),
        ];
        // Over the size limit: left out, even though it holds b.rs.
        let many: Vec<String> = (0..60).map(|i| format!("f{i}")).collect();
        let mut big = pr(5, 50, &["a.rs", "b.rs"], 62);
        big.files.extend(many.iter().cloned());
        prs.push(big);
        // A cut list: left out too.
        prs.push(pr(6, 60, &["a.rs", "b.rs"], 150));
        let c = co_change("a.rs", &rows(prs));
        assert_eq!((c.base, c.big), (3, 3));
        // b.rs is in 1 and 2 only: below the minimum.
        assert_eq!(c.total, 1);
        assert_eq!(c.rows[0].path, "c.rs");
        assert_eq!(c.rows[0].prs, vec![1, 2, 4]);
    }

    #[test]
    fn co_change_stops_at_its_row_cap_and_counts_the_rest() {
        // Five groups of 49 files, each group in three PRs with the path:
        // 245 files at the minimum, more than the cap.
        let mut prs = Vec::new();
        for g in 0..5u64 {
            let files: Vec<String> = (0..49).map(|i| format!("g{g}/f{i:02}")).collect();
            let mut list: Vec<&str> = files.iter().map(String::as_str).collect();
            list.push("x");
            for copy in 0..3 {
                prs.push(pr(g * 3 + copy, (g * 3 + copy) as i64, &list, 50));
            }
        }
        let c = co_change("x", &rows(prs));
        assert_eq!((c.base, c.total), (15, 245));
        assert_eq!(c.rows.len(), CO_CHANGE_ROWS);
        assert_eq!(c.rows[0].path, "g0/f00");
    }

    #[test]
    fn hands_are_dated_facts_newest_first_one_per_person() {
        let mut a = pr(1, 100, &["x"], 1);
        a.author = Some("Lena".into());
        a.reviews.push(Review {
            login: Some("lena".into()),
            kind: gic_proto::AuthorKind::User,
            state: "COMMENTED".into(),
            at_ms: Some(101),
        });
        a.reviews_total = 25;
        let mut b = pr(2, 200, &["x"], 1);
        b.author = Some("sam".into());
        b.reviews = vec![Review {
            login: Some("LENA".into()),
            kind: gic_proto::AuthorKind::User,
            state: "APPROVED".into(),
            at_ms: Some(150),
        }];
        let (hands, cut) = hands(&rows(vec![b, a]));
        // Lena wrote #1 (100), reviewed #2 (150); sam wrote #2 (200);
        // Rev reviewed #1 (99). No self review.
        let names: Vec<&str> = hands.iter().map(|h| h.login.as_str()).collect();
        assert_eq!(names, ["sam", "LENA", "Rev"]);
        assert_eq!(hands[1].wrote, vec![(1, 100)]);
        assert_eq!(hands[1].reviewed, vec![(2, "APPROVED".into(), Some(150))]);
        // GitHub's type, never read from a login.
        assert_eq!(hands[2].kind, gic_proto::AuthorKind::Bot);
        assert_eq!(hands[0].kind, gic_proto::AuthorKind::User);
        assert_eq!(cut, 23);
    }

    fn facts(owners: OwnersFile, errors: Option<Vec<u32>>, kind: PathKind) -> StoredFacts {
        StoredFacts {
            branch: Some("trunk".into()),
            kind: Some((kind, 5)),
            owners,
            owner_errors: errors,
            fetched_at_ms: 5,
        }
    }

    #[test]
    fn owners_say_unknown_unless_github_and_gic_both_read_the_file() {
        let text = |t: &str| OwnersFile::Text {
            place: ".github/CODEOWNERS".into(),
            text: t.into(),
        };
        let v = |f: StoredFacts| verdict("pkg/a.go", Some(&f));
        assert_eq!(verdict("x", None), Verdict::NotRead);
        assert_eq!(
            v(facts(OwnersFile::None, None, PathKind::File)),
            Verdict::NoFile
        );
        assert!(matches!(
            v(facts(text("* @a"), Some(vec![]), PathKind::File)),
            Verdict::Rule { line: 1, .. }
        ));
        assert!(matches!(
            v(facts(text("docs/ @a"), Some(vec![]), PathKind::File)),
            Verdict::NoRule { .. }
        ));
        assert_eq!(
            v(facts(text("* @a"), Some(vec![3]), PathKind::File)).state(),
            State::Unknown
        );
        assert_eq!(
            v(facts(text("* @a"), None, PathKind::File)).state(),
            State::Unknown
        );
        assert!(matches!(
            v(facts(text("* @a\n!x @b"), Some(vec![]), PathKind::File)),
            Verdict::Skipped { .. }
        ));
        // A folder gets the rules that can decide for its files, and only
        // when the whole file is read as GitHub reads it.
        let folder = |t: &str, errors| {
            let f = facts(text(t), errors, PathKind::Folder);
            verdict("pkg", Some(&f))
        };
        let Verdict::Folder { rules, total, .. } = folder(
            "x @z\n* @a\n/docs/ @b\n*.go @c @d\n/pkg/gen/\n",
            Some(vec![]),
        ) else {
            panic!("a folder's rules");
        };
        let said: Vec<_> = (rules.iter())
            .map(|r| (r.line, r.pattern.as_str(), r.owners.len(), r.every))
            .collect();
        let want = [
            (2, "*", 1, true),
            (4, "*.go", 2, false),
            (5, "/pkg/gen/", 0, false),
        ];
        assert_eq!((said.as_slice(), total), (&want[..], 3));
        let none = folder("/docs/ @b", Some(vec![]));
        assert!(matches!(&none, Verdict::Folder { rules, total: 0, .. } if rules.is_empty()));
        assert_eq!(none.state(), State::Complete);
        // Patterns that cost more than the budget: unknown, not "no owner".
        for kind in [PathKind::File, PathKind::Folder] {
            let f = facts(text("*b @a\n*c @a"), Some(vec![]), kind);
            let v = verdict_within("pkg", Some(&f), crate::xray::codeowners::Steps(5));
            assert!(
                matches!(
                    &v,
                    Verdict::Unreadable {
                        why: "too_complex",
                        ..
                    }
                ),
                "{v:?}"
            );
            assert_eq!(v.state(), State::Unknown);
        }
        assert_eq!(folder("* @a", Some(vec![1])).state(), State::Unknown);
        assert_eq!(folder("* @a\n!x @b", Some(vec![])).state(), State::Unknown);
        // Only a path read as a file gets a rule: a kind not read for
        // this path is not read; a path not on the branch, or a
        // submodule, is unknown.
        let mut f = facts(text("* @a"), Some(vec![]), PathKind::File);
        f.kind = None;
        assert_eq!(v(f.clone()), Verdict::NotRead);
        for kind in [PathKind::Missing, PathKind::Other] {
            f.kind = Some((kind, 5));
            assert_eq!(
                v(f.clone()),
                Verdict::NotAFile {
                    place: ".github/CODEOWNERS".into(),
                    kind
                }
            );
            assert_eq!(v(f.clone()).state(), State::Unknown);
        }
        // No file says "no owner" whatever the path is.
        let mut f = facts(OwnersFile::None, None, PathKind::File);
        f.kind = None;
        assert_eq!(v(f), Verdict::NoFile);
    }

    /// A path whose kind was not read (the repo's facts came with another
    /// path) is read again, as is one never read or old; a fresh one is
    /// not.
    #[test]
    fn the_tui_reads_a_path_again_when_part_of_it_is_missing_or_old() {
        let ask = Ask::new("o/r", "x", Some("10d")).unwrap();
        let now = 100 * DAY_MS;
        let mut stored = Stored {
            facts: Some(StoredFacts {
                fetched_at_ms: now,
                ..facts(OwnersFile::None, None, PathKind::File)
            }),
            window: Some(Window {
                from_ms: now - 30 * DAY_MS,
                to_ms: now,
                fetched_at_ms: now,
            }),
            ..Stored::default()
        };
        assert!(!build(&ask, &stored, now).wants_read());
        assert!(build(&ask, &stored, now + 2 * HOUR_MS).wants_read());
        stored.facts.as_mut().unwrap().kind = None;
        assert!(build(&ask, &stored, now).wants_read());
        assert!(build(&ask, &Stored::default(), now).wants_read());
    }

    /// An open PR whose cut file list names the path touches it; one
    /// whose cut list does not may, and is not known.
    #[test]
    fn a_cut_list_that_names_the_path_touches_it() {
        use crate::overlap::Input;
        let pr = |n: u64| crate::overlap::tests::summary(7, n, 1);
        let cut = Err(Why::Cut {
            listed: 100,
            total: 300,
        });
        let stored = Stored {
            open: vec![
                Input {
                    pr: pr(1),
                    base: Some("main".into()),
                    files: cut.clone(),
                },
                Input {
                    pr: pr(2),
                    base: Some("main".into()),
                    files: cut,
                },
            ],
            open_cut_touching: [((7, 1), (vec!["x".to_owned()], 9))].into_iter().collect(),
            ..Stored::default()
        };
        let o = open("x", &stored);
        assert_eq!(o.prs.len(), 1);
        assert_eq!((o.prs[0].pr.id.number, o.prs[0].files_at_ms), (1, 9));
        assert_eq!(o.not_known.len(), 1);
        assert_eq!(o.not_known[0].pr.id.number, 2);
    }

    /// The window decides: not read, partial (starts later than asked),
    /// cut (a cut list may hold the path), complete.
    #[test]
    fn merged_state_follows_the_window() {
        let ask = Ask::new("o/r", "x", Some("10d")).unwrap();
        let now = 100 * DAY_MS;
        let mut stored = Stored {
            facts: Some(facts(OwnersFile::None, None, PathKind::File)),
            merged: vec![
                pr(1, now - DAY_MS, &["x"], 1),
                pr(2, now - 20 * DAY_MS, &["x"], 1),
            ],
            ..Stored::default()
        };
        assert_eq!(build(&ask, &stored, now).merged.state, State::NotRead);
        stored.window = Some(Window {
            from_ms: now - 5 * DAY_MS,
            to_ms: now,
            fetched_at_ms: now,
        });
        let v = build(&ask, &stored, now);
        assert_eq!(v.merged.state, State::Partial);
        assert_eq!(v.merged.rows.len(), 1);
        stored.window = Some(Window {
            from_ms: now - 30 * DAY_MS,
            to_ms: now,
            fetched_at_ms: now,
        });
        let v = build(&ask, &stored, now);
        assert_eq!(v.merged.state, State::Complete);
        // Only the asked window shows.
        assert_eq!(v.merged.rows.len(), 1);
        stored.merged_cut = vec![pr(3, now - 2 * DAY_MS, &["y"], 300)];
        assert_eq!(build(&ask, &stored, now).merged.state, State::Cut);
        // A window that ended before the asked start covers nothing.
        stored.window = Some(Window {
            from_ms: now - 40 * DAY_MS,
            to_ms: now - 20 * DAY_MS,
            fetched_at_ms: now - 20 * DAY_MS,
        });
        assert_eq!(build(&ask, &stored, now).merged.state, State::NotRead);
    }
}
