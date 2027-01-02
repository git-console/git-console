//! What the PRs of the world changed: their commits with the patches,
//! and their pushes. Every view of a change reads it from here: the
//! size and the areas in a list, the diff, the overlap, the commits, the
//! versions with their compares, and what changed since my review. So
//! two views cannot disagree about a PR.
//!
//! `diffs/<number>.diff` holds a PR's commits as `git log -p` would,
//! without what a reader can compute: `commit <headline>`, then
//! `file <A|M|D> <path>`, then hunks with their first line in the PR's
//! base only (`@@ -12 @@ <section>`). `Change::between` counts the rest.
//! A file that the PR added can change in one later commit: that hunk's
//! first line is the added file's.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use super::world::{self, DAY, HOUR, MIN, Pr, Time, find, head, landing_oid, reviewed_head, sha};
use crate::diff::order::Order;
use crate::diff::rows::DiffRows;
use crate::diff::{FileDiff, FileStatus, PrDiff};
use crate::files::{ChangeType, ChangedFile, FileList};
use crate::xray::compare::{Compare, CompareFile, How, Lines, OwnChange, OwnFile};
use gic_proto::{CiState, PrState};

/// The PRs the world holds a change of: every open one, and the two
/// whose CI on main failed first and last. #4812 has its own history
/// (`versions`).
const DIFFS: [(u64, &str); 13] = [
    (4812, include_str!("diffs/4812.diff")),
    (4815, include_str!("diffs/4815.diff")),
    (4807, include_str!("diffs/4807.diff")),
    (9921, include_str!("diffs/9921.diff")),
    (9935, include_str!("diffs/9935.diff")),
    (1204, include_str!("diffs/1204.diff")),
    (1212, include_str!("diffs/1212.diff")),
    (2214, include_str!("diffs/2214.diff")),
    (2210, include_str!("diffs/2210.diff")),
    (311, include_str!("diffs/311.diff")),
    (318, include_str!("diffs/318.diff")),
    (4809, include_str!("diffs/4809.diff")),
    (4790, include_str!("diffs/4790.diff")),
];

static CHANGES: LazyLock<BTreeMap<u64, Change>> =
    LazyLock::new(|| DIFFS.map(|(n, text)| (n, Change::parse(text))).into());

/// Each PR's files as its diff has them: every list, view and overlap reads
/// them.
static WHOLE: LazyLock<BTreeMap<u64, Vec<Patched>>> =
    LazyLock::new(|| CHANGES.iter().map(|(n, c)| (*n, c.whole())).collect());

fn whole(number: u64) -> Option<&'static [Patched]> {
    WHOLE.get(&number).map(Vec::as_slice)
}

/// #4812 as I reviewed it: the rebase also changed its second commit.
static BEFORE_REBASE: LazyLock<Change> =
    LazyLock::new(|| Change::parse(include_str!("diffs/4812.v1.diff")));

/// The landing #4812 was rebased on, 21 h ago, and the files it changed.
const REBASED: u64 = 4798;
const REBASED_FILES: [(&str, FileStatus); 3] = [
    ("src/health.rs", FileStatus::Added),
    ("src/router.rs", FileStatus::Modified),
    ("tests/health.rs", FileStatus::Added),
];
/// #4812's force push: the rebase, a few minutes after `REBASED` landed.
const FORCE_PUSHED: i64 = 20 * HOUR + 5 * MIN;

/// One hunk: its first line in the PR's base, and its lines with their
/// marks.
#[derive(Debug)]
struct Hunk {
    at: u64,
    section: String,
    lines: Vec<String>,
}

impl Hunk {
    fn count(&self, mark: char) -> u64 {
        self.lines.iter().filter(|l| l.starts_with(mark)).count() as u64
    }

    fn old_lines(&self) -> u64 {
        self.count(' ') + self.count('-')
    }

    fn new_lines(&self) -> u64 {
        self.count(' ') + self.count('+')
    }
}

#[derive(Debug)]
struct File {
    path: String,
    status: FileStatus,
    hunks: Vec<Hunk>,
}

#[derive(Debug)]
struct Commit {
    headline: String,
    files: Vec<File>,
}

/// A PR's commits, oldest first.
#[derive(Debug)]
struct Change(Vec<Commit>);

/// One file between two commits of a PR, as GitHub sends it.
#[derive(Debug, Clone)]
struct Patched {
    path: String,
    status: FileStatus,
    additions: u64,
    deletions: u64,
    patch: String,
}

/// A file that the first of `files` adds, with the changes of the later
/// ones in it.
fn added(files: &[&File]) -> Hunk {
    let mut lines = files[0].hunks[0].lines.clone();
    // From the bottom up, so that a hunk moves no other's line.
    for h in files[1..].iter().flat_map(|f| f.hunks.iter().rev()) {
        let (old, new): (Vec<&String>, Vec<&String>) = (
            h.lines.iter().filter(|l| !l.starts_with('+')).collect(),
            h.lines.iter().filter(|l| !l.starts_with('-')).collect(),
        );
        let at = h.at as usize - 1;
        let place = at..at + old.len();
        let held = lines[place.clone()].iter().map(|l| &l[1..]);
        assert!(
            held.eq(old.iter().map(|l| &l[1..])),
            "a hunk at {} that does not fit its file",
            h.at
        );
        lines.splice(place, new.iter().map(|l| format!("+{}", &l[1..])));
    }
    Hunk {
        at: 0,
        section: String::new(),
        lines,
    }
}

impl Change {
    fn parse(text: &str) -> Self {
        let mut commits: Vec<Commit> = Vec::new();
        for l in text.lines() {
            if let Some(headline) = l.strip_prefix("commit ") {
                commits.push(Commit {
                    headline: headline.into(),
                    files: Vec::new(),
                });
                continue;
            }
            let commit = commits.last_mut().expect("a commit comes first");
            if let Some(file) = l.strip_prefix("file ") {
                let (status, path) = file.split_once(' ').expect("a status and a path");
                commit.files.push(File {
                    path: path.into(),
                    status: match status {
                        "A" => FileStatus::Added,
                        "D" => FileStatus::Removed,
                        "M" => FileStatus::Modified,
                        other => panic!("{other} is not a status of the demo's diffs"),
                    },
                    hunks: Vec::new(),
                });
                continue;
            }
            let hunks = &mut commit.files.last_mut().expect("a file comes next").hunks;
            if let Some(h) = l.strip_prefix("@@ -") {
                let (at, section) = h.split_once(" @@").expect("a hunk's head");
                hunks.push(Hunk {
                    at: at.parse().expect("a hunk's first line"),
                    section: section.into(),
                    lines: Vec::new(),
                });
                continue;
            }
            // An empty context line is one space, as GitHub sends it.
            let l = if l.is_empty() { " " } else { l };
            assert!(l.starts_with([' ', '+', '-']), "not a patch line: {l:?}");
            let hunk = hunks.last_mut().expect("a hunk comes before its lines");
            hunk.lines.push(l.into());
        }
        Self(commits)
    }

    /// The files that the commits of `range` changed together, by path,
    /// as GitHub sends them: each hunk head counts its lines from the
    /// commit before the range.
    fn between(&self, range: Range<usize>) -> Vec<Patched> {
        let mut paths: BTreeMap<&str, Vec<(usize, &File)>> = BTreeMap::new();
        for (i, commit) in self.0.iter().enumerate() {
            for f in &commit.files {
                paths.entry(&f.path).or_default().push((i, f));
            }
        }
        paths
            .into_iter()
            .filter_map(|(path, all)| {
                let within: Vec<&File> = (all.iter())
                    .filter(|(i, _)| range.contains(i))
                    .map(|(_, f)| *f)
                    .collect();
                let before: Vec<&Hunk> = (all.iter())
                    .filter(|(i, f)| *i < range.start && f.status != FileStatus::Added)
                    .flat_map(|(_, f)| &f.hunks)
                    .collect();
                let status = within.first()?.status.clone();
                let added = (status == FileStatus::Added).then(|| added(&within));
                let mut hunks: Vec<&Hunk> = match &added {
                    Some(one) => vec![one],
                    None => within.iter().flat_map(|f| &f.hunks).collect(),
                };
                hunks.sort_by_key(|h| h.at);
                let mut out = Vec::new();
                // Lines that the range's hunks above added and removed.
                let (mut added, mut removed) = (0, 0);
                for h in hunks {
                    let above = before.iter().filter(|b| b.at < h.at);
                    let (more, less) =
                        above.fold((0, 0), |(m, l), b| (m + b.count('+'), l + b.count('-')));
                    let old = h.at + more - less;
                    let new = match status {
                        FileStatus::Added => 1,
                        FileStatus::Removed => 0,
                        _ => old + added - removed,
                    };
                    out.push(format!(
                        "@@ -{old},{} +{new},{} @@{}",
                        h.old_lines(),
                        h.new_lines(),
                        h.section
                    ));
                    out.extend(h.lines.iter().cloned());
                    added += h.count('+');
                    removed += h.count('-');
                }
                Some(Patched {
                    path: path.into(),
                    status,
                    additions: added,
                    deletions: removed,
                    patch: out.join("\n"),
                })
            })
            .collect()
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn whole(&self) -> Vec<Patched> {
        self.between(0..self.len())
    }
}

/// The world holds the change of PR `number`.
pub fn holds(number: u64) -> bool {
    whole(number).is_some()
}

/// The world holds the commits and the versions of PR `number`: the open
/// PRs'.
pub fn holds_history(number: u64) -> bool {
    holds(number) && find(number).state == PrState::Open
}

/// Lines added and removed, and files.
pub fn size(number: u64) -> Option<(u64, u64, u64)> {
    let files = whole(number)?;
    Some((
        files.iter().map(|f| f.additions).sum(),
        files.iter().map(|f| f.deletions).sum(),
        files.len() as u64,
    ))
}

/// The paths PR `number` changes, sorted.
pub fn paths(number: u64) -> Vec<String> {
    (whole(number).into_iter().flatten())
        .map(|f| f.path.clone())
        .collect()
}

/// The files PR `number` changes, as the host lists them.
pub fn files(now: Time, number: u64) -> Option<FileList> {
    let files: Vec<ChangedFile> = (whole(number)?.iter())
        .map(|f| ChangedFile {
            path: f.path.clone(),
            additions: f.additions,
            deletions: f.deletions,
            change: Some(match f.status {
                FileStatus::Added => ChangeType::Added,
                FileStatus::Removed => ChangeType::Deleted,
                _ => ChangeType::Modified,
            }),
        })
        .collect();
    Some(FileList {
        head_oid: head(number),
        base_ref: "main".into(),
        total: files.len() as u64,
        files,
        fetched_at_ms: now.read(MIN),
    })
}

/// The new-side line of the first line of `path` in PR `number` that
/// holds `needle`, and the diff hunk GitHub sends with a comment on it:
/// its hunk up to there.
pub fn at_line(number: u64, path: &str, needle: &str) -> (u64, String) {
    let file = (whole(number).into_iter().flatten())
        .find(|f| f.path == path)
        .expect("a file of the PR");
    let mut hunk: Vec<&str> = Vec::new();
    let mut new = 0;
    for l in file.patch.lines() {
        if let Some(span) = l
            .starts_with("@@ -")
            .then(|| crate::diff::Span::of(l))
            .flatten()
        {
            new = u64::from(span.new_first()) - 1;
            hunk = vec![l];
            continue;
        }
        hunk.push(l);
        if !l.starts_with('-') {
            new += 1;
            if l.contains(needle) {
                return (new, hunk.join("\n"));
            }
        }
    }
    panic!("{needle} is not in #{number}'s change of {path}")
}

fn file_diff(number: u64, f: Patched) -> FileDiff {
    FileDiff {
        previous_path: None,
        blob_oid: (f.status != FileStatus::Removed).then(|| blob(number, &f)),
        path: f.path,
        status: f.status,
        additions: f.additions,
        deletions: f.deletions,
        patch: Some(f.patch),
    }
}

/// The blob of a file as PR `number` changes it.
fn blob(number: u64, f: &Patched) -> String {
    sha(&format!("{number} {} {}", f.path, f.patch))
}

/// PR `number`'s diff, its files by path, as GitHub sends them.
pub fn diff(now: Time, number: u64) -> Option<PrDiff> {
    let files: Vec<FileDiff> = (whole(number)?.iter())
        .map(|f| file_diff(number, f.clone()))
        .collect();
    Some(PrDiff {
        head_oid: head(number),
        base_oid: base(find(number)),
        base_ref: Some("main".into()),
        files_total: files.len() as u64,
        files,
        fetched_at_ms: now.read(MIN),
        blob_oids_known: true,
    })
}

/// GitHub's Viewed marks of PR `number`: I looked at the tests.
pub fn viewed(now: Time, number: u64) -> crate::diff::ViewedFiles {
    use crate::diff::Viewed;
    crate::diff::ViewedFiles {
        head_oid: head(number),
        files: (paths(number).into_iter())
            .map(|path| {
                let v = match number == 4812 && path.starts_with("tests") {
                    true => Viewed::Viewed,
                    false => Viewed::Unviewed,
                };
                (path, v)
            })
            .collect(),
        complete: true,
        fetched_at_ms: now.read(MIN),
    }
}

/// Syntax colour of each line of PR `number`'s diff, as the session
/// sends it: each hunk's lines coloured in order.
pub fn colours(number: u64, paths: &[String]) -> Vec<(String, Vec<crate::syntax::LineColours>)> {
    (whole(number).into_iter().flatten())
        .filter(|f| paths.contains(&f.path))
        .filter_map(|f| {
            let hunks = crate::diff::parse_patch(&f.patch).ok()?;
            let texts: Vec<&str> = (hunks.iter().flat_map(|h| &h.lines))
                .map(|l| l.text.as_str())
                .collect();
            Some((f.path.clone(), crate::syntax::colour_text(&f.path, &texts)?))
        })
        .collect()
}

// ---- commits and pushes ----

/// The tip of main that a PR's branch starts from: the newest landing of
/// its repo when it opened. #4812 was rebased since.
fn base(p: &Pr) -> String {
    match p.number {
        4812 => landing_oid(REBASED),
        _ => base_when(p, p.opened),
    }
}

/// The tip of the main of `p`'s repo, `ago`.
fn base_when(p: &Pr, ago: i64) -> String {
    (world::PRS.iter())
        .filter(|l| l.state == PrState::Merged && l.repo == p.repo && l.upd > ago)
        .min_by_key(|l| l.upd)
        .map_or_else(
            || sha(&format!("{} main before", p.repo)),
            |l| landing_oid(l.number),
        )
}

/// One push of a PR's branch: a version of the PR.
struct Version {
    ago: i64,
    kind: &'static str,
    head: String,
    /// Its merge base with main.
    base: String,
    /// The PR's commits at this version: the first `commits` of `change`.
    change: &'static Change,
    commits: usize,
}

/// The versions of an open PR, oldest first: what the host's push events,
/// the commits and the reviews read.
fn versions(p: &Pr) -> Vec<Version> {
    let n = p.number;
    let change = &CHANGES[&n];
    let all = change.len();
    let v = |ago, kind, head: String, base: String, commits| Version {
        ago,
        kind,
        head,
        base,
        change,
        commits,
    };
    if n == 4812 {
        // Created, rebased, then two pushes.
        let main = || landing_oid(REBASED);
        return vec![
            Version {
                change: &BEFORE_REBASE,
                ..v(
                    p.opened + MIN,
                    "branch_creation",
                    reviewed_head(n),
                    base_when(p, p.opened),
                    2,
                )
            },
            v(FORCE_PUSHED, "force_push", commit_oid(n, 1), main(), 2),
            v(3 * HOUR, "push", commit_oid(n, 2), main(), 3),
            v(p.pushed, "push", head(n), main(), 4),
        ];
    }
    let created = p.opened + MIN;
    if p.pushed == p.opened {
        return vec![v(created, "branch_creation", head(n), base(p), all)];
    }
    // Mine, after the changes asked for: the first commit was amended.
    let kind = if n == 9935 { "force_push" } else { "push" };
    let first = first_push(n);
    vec![
        v(created, "branch_creation", first_head(n), base(p), first),
        v(p.pushed, kind, head(n), base(p), all),
    ]
}

/// The head of a PR's first push.
fn first_head(number: u64) -> String {
    match number {
        1204 => reviewed_head(number),
        _ => sha(&format!("first head {number}")),
    }
}

/// How many commits a PR's first push had: all but the last, or for
/// #1204, all but the three that answer the review.
fn first_push(number: u64) -> usize {
    match number {
        1204 => 1,
        _ => CHANGES[&number].len() - 1,
    }
}

/// PRs whose first push failed its CI: code of a commit that came with
/// the next push was missing.
const FIRST_FAILED: [u64; 5] = [4807, 9921, 9935, 2210, 318];

/// The CI of commit `i` (from 0) of a PR. GitHub runs it on the head of a
/// push only: a commit between two pushes has none.
fn commit_ci(p: &Pr, i: usize) -> Option<crate::xray::versions::CiState> {
    use crate::xray::versions::CiState as Cs;
    if i + 1 == CHANGES[&p.number].len() {
        return Some(match p.ci {
            CiState::Failure => Cs::Failure,
            CiState::Pending => Cs::Pending,
            _ => Cs::Success,
        });
    }
    let pushed = versions(p).iter().any(|v| v.commits == i + 1);
    pushed.then(|| match FIRST_FAILED.contains(&p.number) {
        true => Cs::Failure,
        false => Cs::Success,
    })
}

/// The ID of commit `i` (from 0) of a PR.
fn commit_oid(number: u64, i: usize) -> String {
    let plain = !matches!(number, 4812 | 9935);
    match i {
        _ if i + 1 == CHANGES[&number].len() => head(number),
        _ if plain && i + 1 == first_push(number) => first_head(number),
        _ => sha(&format!("{number} commit {}", i + 1)),
    }
}

/// The commit of #4812 that a comment was written on, from 1.
pub(super) fn commit_4812(n: usize) -> String {
    commit_oid(4812, n - 1)
}

/// The branch events of an open PR, oldest first, as the host gives
/// them: how long ago, the kind, and the heads before and after.
pub(super) fn pushes(p: &Pr) -> Vec<(i64, &'static str, Option<String>, String)> {
    let mut before = None;
    (versions(p).into_iter())
        .map(|v| (v.ago, v.kind, before.replace(v.head.clone()), v.head))
        .collect()
}

/// The head of an open PR `ago`: the commit a review of then is on.
pub(super) fn head_at(p: &Pr, ago: i64) -> Option<String> {
    let vs = versions(p);
    let v = vs.iter().rev().find(|v| v.ago >= ago)?;
    Some(v.head.clone())
}

/// When commit `i` (from 0) of a PR was authored and committed: how long
/// ago. A push's last commit was made just before it.
fn commit_times(p: &Pr, i: usize) -> (i64, i64) {
    if p.number == 4812 {
        return [
            (2 * DAY + 40 * MIN, FORCE_PUSHED),
            (2 * DAY + 15 * MIN, FORCE_PUSHED),
            (3 * HOUR, 3 * HOUR),
            (p.pushed, p.pushed),
        ][i];
    }
    let vs = versions(p);
    let v = (vs.iter().find(|v| v.commits > i)).expect("a commit of a version");
    let at = |v: &Version| v.ago + (v.commits - 1 - i) as i64 * 25 * MIN;
    match vs.last() {
        // An amend keeps the day a commit was written.
        Some(last) if last.kind == "force_push" => (at(v), last.ago),
        _ => (at(v), at(v)),
    }
}

/// A person's name as git holds it, from the login.
fn person(login: &str) -> String {
    if login == world::RENOVATE {
        return "renovate[bot]".into();
    }
    (login.split('-'))
        .map(|w| w[..1].to_ascii_uppercase() + &w[1..])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A commit's files, with their patches.
fn commit_files(now: Time, number: u64, i: usize) -> crate::xray::CommitFiles {
    use crate::xray::{CommitFile, CommitFiles, LineCounts};
    CommitFiles {
        files: (CHANGES[&number].between(i..i + 1).into_iter())
            .map(|f| CommitFile {
                path: f.path,
                previous_path: None,
                status: f.status,
                lines: Some(LineCounts {
                    additions: f.additions,
                    deletions: f.deletions,
                }),
                patch: Some(f.patch),
            })
            .collect(),
        complete: true,
        fetched_at_ms: now.read(MIN),
        patches: true,
    }
}

fn commit_list(now: Time, p: &Pr) -> crate::xray::CommitList {
    use crate::xray::versions::CommitFacts;
    let change = &CHANGES[&p.number];
    let commits: Vec<crate::xray::Commit> = (change.0.iter().enumerate())
        .map(|(i, c)| {
            let files = change.between(i..i + 1);
            let (authored, committed) = commit_times(p, i);
            crate::xray::Commit {
                oid: commit_oid(p.number, i),
                headline: c.headline.clone(),
                author_name: Some(person(p.author)),
                author_login: Some(p.author.into()),
                authored_at_ms: Some(now - authored),
                committed_at_ms: now - committed,
                additions: files.iter().map(|f| f.additions).sum(),
                deletions: files.iter().map(|f| f.deletions).sum(),
                changed_files: Some(files.len() as u64),
                facts: Some(CommitFacts {
                    ci: commit_ci(p, i),
                    parent_count: 1,
                    first_parent: Some(match i {
                        0 => base(p),
                        _ => commit_oid(p.number, i - 1),
                    }),
                }),
            }
        })
        .collect();
    crate::xray::CommitList {
        head_oid: head(p.number),
        total: commits.len() as u64,
        commits,
        fetched_at_ms: now.read(MIN),
        versions: None,
    }
}

/// The history of an open PR: its commits with their files, its versions
/// and what each changed.
pub fn xray(now: Time, number: u64) -> Option<crate::xray::Stored> {
    use crate::xray::versions::{
        BranchEvents, BranchPush, EventKind, Facts, MyReview, PushKind, Review, ReviewState,
        TimelineEvent,
    };
    if !holds_history(number) {
        return None;
    }
    let p = find(number);
    let mut list = commit_list(now, p);
    let vs = versions(p);
    let files = (0..CHANGES[&number].len())
        .map(|i| (commit_oid(number, i), commit_files(now, number, i)))
        .collect();
    let reviews: Vec<Review> = world::reviewed(p)
        .into_iter()
        .enumerate()
        .map(|(i, (who, state, ago, commit))| Review {
            id: format!("PRR_{number}_{}", i + 1),
            author: Some(who.into()),
            state: ReviewState::parse(state).expect("a state GitHub knows"),
            submitted_at_ms: Some(now - ago),
            commit: commit.or_else(|| head_at(p, ago)),
        })
        .collect();
    let events: Vec<TimelineEvent> = (vs.windows(2))
        .filter(|v| v[1].kind == "force_push")
        .map(|v| TimelineEvent {
            id: format!("HRFPE_{number}"),
            kind: EventKind::HeadForcePush,
            at_ms: now - v[1].ago,
            actor: Some(p.author.into()),
            before: Some(v[0].head.clone()),
            before_headline: (v[0].change.0.get(v[0].commits - 1)).map(|c| c.headline.clone()),
            before_ci: commit_ci(p, v[0].commits - 1),
            after: Some(v[1].head.clone()),
            after_ci: (list.commits.iter())
                .find(|c| c.oid == v[1].head)
                .and_then(|c| c.facts.as_ref()?.ci),
            from_ref: None,
            to_ref: None,
            automatic: false,
        })
        .collect();
    let facts = Facts {
        base_oid: base(p),
        base_ref: None,
        opened_at_ms: now - p.opened,
        events_listed: events.len() as u64,
        events_total: events.len() as u64,
        events,
        reviews_listed: reviews.len() as u64,
        reviews_total: reviews.len() as u64,
        reviews,
    };
    let mine = match world::my_review(now, number) {
        Some(r) => MyReview::At {
            oid: r.commit_oid,
            at_ms: r.submitted_at_ms,
        },
        None => MyReview::NoReview,
    };
    let branch = BranchEvents {
        covered_from_ms: now - 90 * DAY,
        covered_to_ms: now.read(40_000),
        pushes: pushes(p)
            .into_iter()
            .map(|(ago, kind, before, after)| BranchPush {
                at_ms: now - ago,
                kind: match kind {
                    "branch_creation" => PushKind::Created,
                    "force_push" => PushKind::ForcePush,
                    _ => PushKind::Push,
                },
                before,
                after,
                actor: Some(p.author.into()),
            })
            .collect(),
    };
    let versions = crate::xray::Versions::derive(&list, &facts, Some(&branch), &mine);
    list.versions = Some(facts);
    let steps = (vs.windows(2))
        .filter_map(|v| {
            let c = compare(now, number, &v[0].head, &v[1].head)?;
            let step = crate::xray::compare::Step::of(&c);
            Some(((c.a, c.b), step))
        })
        .collect();
    Some(crate::xray::Stored {
        left: Default::default(),
        steps,
        commits: Some(list),
        versions: Some(versions),
        files,
    })
}

/// Commit `oid` of PR `number` (`None`: its first) as a diff, with its
/// place among the PR's commits.
pub fn commit_diff(
    now: Time,
    number: u64,
    oid: Option<&str>,
    order: Order,
) -> Option<crate::xray::commit_diff::CommitDiff> {
    use crate::xray::commit_diff::{CommitDiff, Step, as_diff, pick};
    if !holds_history(number) {
        return None;
    }
    let commits = commit_list(now, find(number)).commits;
    let steps: Vec<Step> = (commits.iter())
        .map(|c| Step {
            oid: c.oid.clone(),
            headline: c.headline.clone(),
            author: c.author_login.clone(),
            at_ms: c.authored_at_ms.unwrap_or(c.committed_at_ms),
            merge: false,
            additions: c.additions,
            deletions: c.deletions,
            files: c.changed_files,
        })
        .collect();
    let at = pick(&steps, oid)?;
    if oid.is_some_and(|oid| steps[at].oid != oid) {
        return None;
    }
    let commit = &commits[at];
    let parent = (commit.facts.as_ref()).and_then(|f| f.first_parent.as_deref());
    let files = commit_files(now, number, at);
    let rows = DiffRows::ordered(
        as_diff(&commit.oid, parent, &files, commit.changed_files),
        order,
    );
    Some(CommitDiff {
        total: steps.len() as u64,
        steps,
        at,
        rows,
    })
}

// ---- two versions of a PR ----

fn own(number: u64, files: Vec<Patched>) -> OwnChange {
    OwnChange {
        files: files
            .into_iter()
            .map(|f| OwnFile {
                previous_path: None,
                blob: Some(blob(number, &f)),
                lines: Lines::Counted {
                    additions: f.additions,
                    deletions: f.deletions,
                },
                path: f.path,
                status: f.status,
                patch: Some(f.patch),
            })
            .collect(),
        complete: true,
    }
}

/// Two versions of a PR, by their heads, the older first.
fn pair(number: u64, a: &str, b: &str) -> Option<(Version, Version)> {
    if !holds_history(number) {
        return None;
    }
    let mut vs = versions(find(number));
    let at = |oid: &str| vs.iter().position(|v| v.head == oid);
    let (ia, ib) = (at(a)?, at(b)?);
    if ia >= ib {
        return None;
    }
    let vb = vs.swap_remove(ib);
    Some((vs.swap_remove(ia), vb))
}

/// Each version's own change, or after a plain push or an amend, what
/// came between the two.
enum Owns {
    Between(OwnChange),
    Each(OwnChange, OwnChange),
}

fn owns(number: u64, va: &Version, vb: &Version) -> Owns {
    if std::ptr::eq(va.change, vb.change) {
        return Owns::Between(own(number, vb.change.between(va.commits..vb.commits)));
    }
    let each = |v: &Version| own(number, v.change.between(0..v.commits));
    Owns::Each(each(va), each(vb))
}

/// Versions `a` (older) and `b` of PR `number` compared, by the rules of
/// `xray::compare`.
pub fn compare(now: Time, number: u64, a: &str, b: &str) -> Option<Compare> {
    let (va, vb) = pair(number, a, b)?;
    let file = |path: &str, status: &FileStatus, lines, from_base| CompareFile {
        path: path.into(),
        previous_path: None,
        status: status.clone(),
        dir: false,
        a_blob: (*status != FileStatus::Added).then(|| sha(&format!("{a} {path}"))),
        b_blob: (*status != FileStatus::Removed).then(|| sha(&format!("{b} {path}"))),
        lines,
        from_base,
    };
    let (how, (files, complete, own_complete)) = match owns(number, &va, &vb) {
        Owns::Between(own) => {
            let vs = versions(find(number));
            let since = vs.iter().skip_while(|v| v.head != a).skip(1);
            let rewritten = (since.take_while(|v| v.ago >= vb.ago)).any(|v| v.kind == "force_push");
            let how = match rewritten {
                true => How::Rewritten,
                false => How::Pushed,
            };
            let files = (own.files.iter())
                .map(|f| file(&f.path, &f.status, f.lines, None))
                .collect();
            (how, (files, true, None))
        }
        Owns::Each(own_a, own_b) => {
            // What the walk of the two trees finds: the files of the new
            // base, and those the PR changed in one version or not alike.
            let base = (REBASED_FILES.iter())
                .map(|(path, status)| file(path, status, Lines::NotCounted, Some(true)));
            let changed = (own_b.files.iter())
                .filter(|f| own_a.file(&f.path).is_none_or(|a| a.patch != f.patch))
                .map(|f| {
                    let status = match own_a.file(&f.path) {
                        Some(_) => &FileStatus::Modified,
                        None => &f.status,
                    };
                    file(&f.path, status, Lines::NotCounted, Some(false))
                });
            let walked = base.chain(changed).collect();
            let (files, complete, lists) =
                crate::xray::compare::own_files(walked, true, &own_a, &own_b);
            (How::NewBase, (files, complete, Some(lists)))
        }
    };
    Some(Compare {
        a: a.into(),
        b: b.into(),
        base_oid: base(find(number)),
        a_base: Some(va.base),
        b_base: Some(vb.base),
        how,
        files,
        complete,
        own_complete,
        fetched_at_ms: now.read(MIN),
    })
}

/// The files `paths` of that compare as one diff, and each file's
/// colours.
pub fn compare_diff(
    now: Time,
    number: u64,
    a: &str,
    b: &str,
    paths: &[String],
) -> Option<(
    crate::xray::compare_diff::WholeDiff,
    Vec<crate::xray::compare_diff::FileColours>,
)> {
    use crate::xray::version_diff::{DIFF_DEADLINE, FilePatch, Text, build};
    use crate::xray::{compare_diff, interdiff};
    let c = compare(now, number, a, b)?;
    let (va, vb) = pair(number, a, b)?;
    let owns = owns(number, &va, &vb);
    let at = now.read(MIN);
    let mut colours = Vec::new();
    let files = paths
        .iter()
        .map(|path| {
            let f = c.files.iter().find(|f| f.path == *path)?;
            let (diff, job) = match &owns {
                Owns::Between(own) => {
                    let own = own.file(path)?;
                    let patch = own.patch.clone().map(|patch| FilePatch {
                        additions: patch.lines().filter(|l| l.starts_with('+')).count() as u64,
                        deletions: patch.lines().filter(|l| l.starts_with('-')).count() as u64,
                        patch,
                    });
                    // With a patch, the texts are not needed.
                    build(
                        f,
                        a,
                        b,
                        &Text::Absent,
                        &Text::Absent,
                        patch,
                        at,
                        DIFF_DEADLINE,
                    )
                }
                Owns::Each(own_a, own_b) => {
                    let (pa, sa, _) = interdiff::patch_of(own_a, own_a.file(path), "older").ok()?;
                    let (pb, sb, _) = interdiff::patch_of(own_b, own_b.file(path), "newer").ok()?;
                    let no_texts = [None, None, None, None];
                    interdiff::build(f, a, b, (&pa, sa), (&pb, sb), no_texts, at, DIFF_DEADLINE)
                }
            };
            colours.extend(job.map(|job| compare_diff::FileColours {
                path: path.clone(),
                colours: job.run(),
            }));
            Some((f.clone(), Some(diff)))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((compare_diff::of(a, b, files, false), colours))
}

/// The change from head `from` to head `to` of PR `number`, by the rules
/// of `xray::since`.
pub fn since_diff(
    now: Time,
    number: u64,
    from: &str,
    to: &str,
    order: Order,
) -> Option<crate::xray::since::Since> {
    use crate::xray::since::{Pushes, Shown, Since, patches, pushed};
    let c = compare(now, number, from, to)?;
    let (va, vb) = pair(number, from, to)?;
    let at = now.read(MIN);
    let rows = match owns(number, &va, &vb) {
        Owns::Between(own) => DiffRows::ordered(pushed(&own, from, to, at), order),
        Owns::Each(own_a, own_b) => patches(
            &c,
            &own_a,
            &own_b,
            at,
            order,
            crate::xray::version_diff::DIFF_DEADLINE,
        ),
    };
    Some(Since {
        shown: Shown::Rows {
            how: c.how,
            rows: Arc::new(rows),
        },
        pushes: since_review(now, number)
            .filter(|s| s.reviewed.commit_oid == from && s.head_oid == to)
            .map(|s| Pushes {
                commits: s.new_commits.map(|c| c.len() as u64),
                force_pushes: s.force_pushes,
            }),
    })
}

/// What changed in PR `number` since my review; `None`: I did not review
/// it, or not before its last push.
pub fn since_review(now: Time, number: u64) -> Option<crate::review::SinceReview> {
    use crate::review::{CommitLine, FileChange, FileChangeKind, SinceReview};
    let reviewed = world::my_review(now, number)?;
    let c = compare(now, number, &reviewed.commit_oid, &head(number))?;
    let p = find(number);
    let vs = versions(p);
    let (at, seen) = (vs.iter().enumerate()).find(|(_, v)| v.head == reviewed.commit_oid)?;
    let force_pushes = (vs[at + 1..].iter())
        .filter(|v| v.kind == "force_push")
        .count() as u64;
    // A force push leaves the reviewed commit out of the PR.
    let new_commits = (force_pushes == 0).then(|| {
        (CHANGES[&number].0.iter().enumerate())
            .skip(seen.commits)
            .map(|(i, c)| CommitLine {
                oid: commit_oid(number, i),
                headline: c.headline.clone(),
            })
            .collect()
    });
    Some(SinceReview {
        head_oid: head(number),
        new_commits,
        force_pushes,
        reviewed_found: true,
        files: (c.files.iter())
            .filter(|f| !f.only_moved())
            .map(|f| FileChange {
                path: f.path.clone(),
                kind: match f.status {
                    FileStatus::Added => FileChangeKind::Added,
                    FileStatus::Removed => FileChangeKind::Removed,
                    _ => FileChangeKind::Modified,
                },
                dir: false,
                in_pr: Some(f.from_base != Some(true)),
            })
            .collect(),
        files_complete: c.complete,
        reviewed,
    })
}

// ---- overlap ----

/// The other open PRs of the repo that change a file of PR `number`, by
/// the lists every view reads.
pub fn overlap(now: Time, number: u64) -> Option<crate::overlap::ForPr> {
    let p = find(number);
    if p.state != PrState::Open {
        return None;
    }
    let mine = paths(number);
    let others: Vec<&Pr> = (world::PRS.iter())
        .filter(|o| o.state == PrState::Open && o.repo == p.repo && o.number != number)
        .collect();
    let mut with: Vec<(crate::cache::PrSummary, Vec<String>)> = others
        .iter()
        .map(|o| {
            let mut shared = paths(o.number);
            shared.retain(|path| mine.contains(path));
            (world::pr(now, o.number), shared)
        })
        .filter(|(_, shared)| !shared.is_empty())
        .collect();
    with.sort_by_key(|(o, shared)| (std::cmp::Reverse(shared.len()), -o.updated_at_ms));
    Some(crate::overlap::ForPr {
        base: "main".into(),
        with,
        compared: others.len(),
        not_known: 0,
        complete: true,
    })
}

/// The map of the open PRs that change the same files, of `repo` or of
/// each repo that `scope` holds.
pub fn overlap_map(
    now: Time,
    repo: Option<&str>,
    scope: &crate::scope::Active,
) -> crate::overlap::Map {
    use crate::overlap::{Files, Input};
    let (shown, outside): (Vec<&Pr>, Vec<&Pr>) = (world::PRS.iter())
        .filter(|p| p.state == PrState::Open)
        .filter(|p| repo.is_none_or(|r| world::full(p.repo).eq_ignore_ascii_case(r)))
        .partition(|p| scope.holds(&world::full(p.repo)));
    let inputs = (shown.iter())
        .map(|p| Input {
            pr: world::pr(now, p.number),
            base: Some("main".into()),
            files: Ok(Files {
                paths: paths(p.number),
                fetched_at_ms: now.read(MIN),
            }),
        })
        .collect();
    crate::overlap::Map {
        outside: outside.len(),
        ..crate::overlap::map(inputs, now.ms(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each patch is one that GitHub could send: it parses, its hunks go
    /// down the file without meeting, and it does not remove a line that
    /// it adds again.
    #[test]
    fn each_patch_is_a_true_one() {
        for (n, change) in CHANGES.iter().chain([(&4812, &*BEFORE_REBASE)]) {
            let ranges = (0..change.len())
                .map(|i| i..i + 1)
                .chain(std::iter::once(0..change.len()));
            for f in ranges.flat_map(|r| change.between(r)) {
                let what = format!("#{n} {}", f.path);
                let hunks = crate::diff::parse_patch(&f.patch).expect(&what);
                let spans: Vec<_> = (hunks.iter())
                    .map(|h| crate::diff::Span::of(&h.header).expect(&what))
                    .collect();
                for s in spans.windows(2) {
                    assert!(s[0].old_end() < s[1].old_start, "{what}: {s:?}");
                }
                for run in f.patch.split("\n ") {
                    let of = |mark: char| -> Vec<&str> {
                        run.lines().filter_map(|l| l.strip_prefix(mark)).collect()
                    };
                    let (gone, new) = (of('-'), of('+'));
                    let same = gone.iter().find(|l| new.contains(l));
                    assert_eq!(same, None, "{what}");
                }
            }
        }
    }
}
