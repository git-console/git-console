//! Compare two versions of a PR (NEX-233, part 2): the files that
//! changed between their heads, files first.
//!
//! Founder decisions (2026-10-24): `c` on a version picks the other one;
//! the view lists the files that changed between the two, with their
//! line counts and open threads. Files only a new base changed are
//! counted and folded, and the view says so. After a rebase (the merge
//! bases differ) the counts between the two heads would mix the PR's work
//! with the base's: never shown. NEX-247 (founder, 2026-10-27): there
//! each file the PR changed shows the size of the PR's own change at each
//! version (each head against its merge base, `Lines::Own`), as GitHub's
//! compare of each merge base and its head counts it. A compare of two
//! commits never changes, so it is stored.
//!
//! How each case is read (`How`):
//! - `Pushed`: one merge base, and the newer head descends from the
//!   older one. GitHub's compare of the two heads lists the files with
//!   their counts (at most 300).
//! - `Rewritten`: one merge base, but the history was rewritten (an
//!   amend or a squash). GitHub's three-dot compare would diff from the
//!   merge base, so the files come from the two trees, and gic counts
//!   the lines of the two blobs with `similar` (ADR 0021), in the
//!   background lane.
//! - `NewBase`: the merge bases differ. The four trees (each head and
//!   its merge base) are walked together; a path is the base's only when
//!   each head holds what its merge base holds there, and a directory
//!   where that holds folds unread. A submodule, or a path whose kind
//!   changed (a file became a directory), is "not known", never folded.
//!   Then GitHub's compare of each version's merge base and its head
//!   lists each version's own change (two requests, renames included,
//!   at most 300 files each). A path is the PR's when the two own
//!   changes to it differ, also when both heads hold the same file there
//!   (part of the PR went into the new base); its counts are GitHub's
//!   (`own_files`). A cut list leaves the compare incomplete: no total.
//!   NEX-346 (founder, 2026-11-10): the author's own changes come first.
//!   A file both heads hold the same only moved with the new base
//!   (`only_moved`) and folds; a file whose two own patches differ only
//!   in context is the base's when the older own change merged onto the
//!   new base gives the newer head's file (`same_after_rebase`). With no
//!   file of the PR's left, the compare is a rebase only.
//! - `BaseNotKnown`: a head is in the base (a merged PR), so its merge
//!   base says nothing. The files come from the two trees; nothing is
//!   folded and nothing counted.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::cache::ThreadRecord;
use crate::diff::FileStatus;
use crate::xray::CommitList;
use crate::xray::version_diff::{BlobAt, Fetched};
use crate::xray::versions::Versions;
use crate::{Error, Result};

/// Paths listed at most: GitHub's compare lists 300 files, and the tree
/// walk stops there too.
pub const MAX_FILES: usize = 300;

/// Files counted in one step: their blobs (two each) go in one query.
pub const COUNT_BATCH: usize = 5;

/// Blob text one run of counting reads at most.
pub const COUNT_BUDGET_BYTES: u64 = 20 * 1024 * 1024;

/// A pair of blobs that takes longer to diff is "too slow to count": a
/// diff cut by a deadline is not the smallest, and its counts would be
/// wrong. It depends on the machine's load, so it is not stored: the
/// next run tries again.
pub const COUNT_DEADLINE: Duration = Duration::from_secs(1);

/// What a blob GitHub cut (`isTruncated`) counts against the budget:
/// GitHub sends about this much of it.
pub const TRUNCATED_BLOB_BYTES: u64 = 512 * 1024;

/// How the two versions relate, and so how the files were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum How {
    Pushed,
    Rewritten,
    NewBase,
    BaseNotKnown,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pushed => "pushed",
            Self::Rewritten => "rewritten",
            Self::NewBase => "new_base",
            Self::BaseNotKnown => "base_not_known",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pushed" => Self::Pushed,
            "rewritten" => Self::Rewritten,
            "new_base" => Self::NewBase,
            "base_not_known" => Self::BaseNotKnown,
            _ => return None,
        })
    }

    /// Both versions share a merge base: line counts mean the PR's work.
    pub fn same_base(self) -> bool {
        matches!(self, Self::Pushed | Self::Rewritten)
    }
}

/// Lines a change adds and removes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub additions: u64,
    pub deletions: u64,
}

/// The PR's own change to one file at each version (NEX-247): each head
/// against its merge base. Never a line of the base's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Own {
    /// At the newer version: `merge_base_b → b`.
    pub now: Size,
    /// At the older version: `merge_base_a → a`.
    pub was: Size,
}

/// A file's line counts between the two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lines {
    /// Not counted (yet, or not for this kind of compare).
    NotCounted,
    Counted {
        additions: u64,
        deletions: u64,
    },
    /// After a new base (NEX-247): the size of the PR's own change at
    /// each version, not a count between the two heads.
    Own(Own),
    Binary,
    /// Larger than GitHub sends as text, or too slow to diff.
    TooLarge,
    /// Not a text blob GitHub gave: a submodule, or an answer gic does
    /// not know.
    NotText,
    /// GitHub's compare gave no count: no patch and 0/0 (a binary, or a
    /// diff too large to show), which is not "no change".
    NotGiven,
    /// Text in another encoding: GitHub sends it changed (replacement
    /// characters), so its lines would be counted wrong (NEX-244).
    NotUtf8,
}

impl Lines {
    /// The stored word for a file that cannot be counted.
    pub fn no_count(self) -> Option<&'static str> {
        match self {
            Self::Binary => Some("binary"),
            Self::TooLarge => Some("too_large"),
            Self::NotText => Some("not_text"),
            Self::NotGiven => Some("not_given"),
            Self::NotUtf8 => Some("not_utf8"),
            Self::NotCounted | Self::Counted { .. } | Self::Own(_) => None,
        }
    }

    /// From the stored columns. `None`: a stored word gic does not know,
    /// or columns that do not fit together.
    pub fn from_columns(
        additions: Option<u64>,
        deletions: Option<u64>,
        no_count: Option<&str>,
        own: Option<Own>,
    ) -> Option<Self> {
        if let Some(own) = own {
            return (additions.is_none() && deletions.is_none() && no_count.is_none())
                .then_some(Self::Own(own));
        }
        Some(match (additions, deletions, no_count) {
            (Some(additions), Some(deletions), None) => Self::Counted {
                additions,
                deletions,
            },
            (None, None, None) => Self::NotCounted,
            (None, None, Some("binary")) => Self::Binary,
            (None, None, Some("too_large")) => Self::TooLarge,
            (None, None, Some("not_text")) => Self::NotText,
            (None, None, Some("not_given")) => Self::NotGiven,
            (None, None, Some("not_utf8")) => Self::NotUtf8,
            _ => return None,
        })
    }
}

/// One path that differs between the two versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareFile {
    /// Host text.
    pub path: String,
    /// The old path of a rename GitHub found (only `Pushed`).
    pub previous_path: Option<String>,
    pub status: FileStatus,
    /// A whole directory added or removed: the tree walk does not list
    /// what is inside.
    pub dir: bool,
    /// The object at the older head; `None`: absent there, or not given.
    pub a_blob: Option<String>,
    /// The object at the newer head; `None`: absent there, or not given.
    pub b_blob: Option<String>,
    pub lines: Lines,
    /// `Some(true)`: only the new base changed it; `Some(false)`: the PR
    /// changed it; `None`: not checked (the bases are the same), or not
    /// known.
    pub from_base: Option<bool>,
}

impl CompareFile {
    /// After a new base (NEX-346): both heads hold the same file, but the
    /// PR's own change to it differs, because part of the PR went into the
    /// new base. The author did not change it: it only moved with the
    /// new base (`=`).
    pub fn only_moved(&self) -> bool {
        self.from_base == Some(false) && self.status == FileStatus::Unchanged && !self.dir
    }

    /// A file `same_after_rebase` found to be a rebase only (NEX-346):
    /// the base's, as a file the PR changed the same way in both
    /// versions. The base's files carry no counts.
    pub fn into_base(&mut self) {
        self.from_base = Some(true);
        self.lines = Lines::NotCounted;
    }
}

/// Two versions compared, as one read got them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compare {
    /// The older head.
    pub a: String,
    /// The newer head.
    pub b: String,
    /// The PR's base when the compare was read.
    pub base_oid: String,
    /// Each head's merge base with `base_oid`; `None`: not known.
    pub a_base: Option<String>,
    pub b_base: Option<String>,
    pub how: How,
    /// By path.
    pub files: Vec<CompareFile>,
    /// Every path that differs is listed: `false` when GitHub or the
    /// tree walk stopped at `MAX_FILES`.
    pub complete: bool,
    /// After a new base (NEX-247): GitHub listed each version's whole own
    /// change (`false`: a list stopped at `MAX_FILES`). `None` for one
    /// merge base, and for a compare stored before gic read them.
    pub own_complete: Option<bool>,
    pub fetched_at_ms: i64,
}

impl Compare {
    /// The files the PR changed, by place in `files`: all but the
    /// base's own and those that only moved with the new base (NEX-346).
    pub fn pr_files(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len())
            .filter(|&i| self.files[i].from_base != Some(true) && !self.files[i].only_moved())
    }

    /// The files that only moved with the new base (NEX-346): the same
    /// at both heads (`=`).
    pub fn moved_files(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len()).filter(|&i| self.files[i].only_moved())
    }

    /// After a new base (NEX-346): every path is listed, both own changes
    /// were listed whole, and no file is the PR's. The author changed
    /// nothing; the new version is a rebase only. `false` when that is
    /// not known.
    pub fn rebase_only(&self) -> bool {
        self.how == How::NewBase
            && self.complete
            && self.own_complete == Some(true)
            && self.pr_files().next().is_none()
    }

    /// The files only the new base changed.
    pub fn base_files(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len()).filter(|&i| self.files[i].from_base == Some(true))
    }

    /// The files gic counts itself: a rewritten history's files that are
    /// not counted yet. After a new base GitHub counts the PR's own change
    /// (NEX-247).
    pub fn to_count(&self) -> Vec<usize> {
        self.to_count_but(&BTreeSet::new())
    }

    /// As `to_count`, without the files in `skip` (too slow this run).
    pub fn to_count_but(&self, skip: &BTreeSet<usize>) -> Vec<usize> {
        (0..self.files.len())
            .filter(|&i| self.counts_itself(i) && !skip.contains(&i))
            .filter(|&i| self.files[i].lines == Lines::NotCounted)
            .collect()
    }

    /// gic counts file `i` itself: a rewritten history's file that is not
    /// a directory.
    fn counts_itself(&self, i: usize) -> bool {
        self.how == How::Rewritten && !self.files[i].dir
    }

    /// The sum of the counts over the PR's files, and how many paths
    /// have no count (a directory, a binary, a large file, no count from
    /// GitHub, a base not checked), when every file gic counts is
    /// counted. After a new base the sums are of the PR's own change
    /// (NEX-247), with its size at the older version in `was`. `None`
    /// before that, when a head is in the base, and after a new base when
    /// a list was cut (GitHub lists at most 300 files of a change) or not
    /// read.
    pub fn totals(&self) -> Option<Totals> {
        if self.how == How::BaseNotKnown
            || (self.how == How::NewBase && self.own_complete != Some(true))
        {
            return None;
        }
        let mut t = Totals::default();
        let mut was = Size::default();
        for i in self.pr_files() {
            match self.files[i].lines {
                Lines::Counted {
                    additions,
                    deletions,
                } if self.how.same_base() => {
                    t.additions += additions;
                    t.deletions += deletions;
                }
                Lines::Own(own) if self.how == How::NewBase => {
                    t.additions += own.now.additions;
                    t.deletions += own.now.deletions;
                    was.additions += own.was.additions;
                    was.deletions += own.was.deletions;
                }
                // Still to count (GitHub counts every file of a push).
                Lines::NotCounted
                    if self.counts_itself(i) || (self.how == How::Pushed && !self.files[i].dir) =>
                {
                    return None;
                }
                _ => t.not_counted += 1,
            }
        }
        t.was = (self.how == How::NewBase).then_some(was);
        Some(t)
    }
}

/// What one version changed since the version before it, from their
/// stored compare (NEX-346): the versions tree shows it on the newer
/// version. Never a guess: a pair not compared is `NotCompared`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// No compare of the two heads is stored.
    NotCompared,
    /// One merge base: the lines that changed between the two heads, and
    /// the files; `not_counted` files have no count.
    Size {
        additions: u64,
        deletions: u64,
        files: usize,
        not_counted: usize,
    },
    /// A new base, and `files` of the PR's own changed (the base's lines
    /// are never counted).
    NewBase { files: usize },
    /// A new base and no change of the PR's own.
    RebaseOnly,
    /// The compare cannot say: lines still to count, a list GitHub cut,
    /// or a head in the base.
    NotKnown,
}

impl Step {
    /// The step a stored compare gives.
    pub fn of(c: &Compare) -> Self {
        match c.how {
            How::BaseNotKnown => Self::NotKnown,
            How::NewBase if c.rebase_only() => Self::RebaseOnly,
            How::NewBase if c.complete && c.own_complete == Some(true) => Self::NewBase {
                files: c.pr_files().count(),
            },
            How::NewBase => Self::NotKnown,
            How::Pushed | How::Rewritten => match c.totals() {
                Some(t) if c.complete => Self::Size {
                    additions: t.additions,
                    deletions: t.deletions,
                    files: c.pr_files().count(),
                    not_counted: t.not_counted,
                },
                _ => Self::NotKnown,
            },
        }
    }
}

/// What the PR's files add up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// After a new base: of the PR's own change at the newer version.
    pub additions: u64,
    pub deletions: u64,
    /// Paths with no count.
    pub not_counted: usize,
    /// After a new base (NEX-247): the PR's own change at the older
    /// version. `None` for one merge base.
    pub was: Option<Size>,
}

/// One file of a version's own change (NEX-247), as GitHub's compare of
/// the version's merge base and its head lists it. Host text: `path`,
/// `previous_path`, `patch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnFile {
    pub path: String,
    /// The path at the merge base, when GitHub found a rename or a copy.
    pub previous_path: Option<String>,
    pub status: FileStatus,
    /// The blob at the head; for a removed file, the blob at the merge
    /// base (GitHub's `sha`). `None`: not given.
    pub blob: Option<String>,
    /// `Counted`, or `NotGiven` (no patch and 0/0: a binary, or a diff too
    /// large to show).
    pub lines: Lines,
    /// GitHub's patch; `None`: none sent.
    pub patch: Option<String>,
}

/// A version's own change: its head against its merge base (NEX-247).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnChange {
    /// By path, as GitHub lists them.
    pub files: Vec<OwnFile>,
    /// GitHub listed every file: fewer than `MAX_FILES`.
    pub complete: bool,
}

impl OwnChange {
    pub fn file(&self, path: &str) -> Option<&OwnFile> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// A patch as two changes compare it: its `@@` lines without their
/// numbers (a new base moves them), the rest as GitHub sent it.
fn without_numbers(patch: &str) -> String {
    patch
        .split('\n')
        .map(
            |l| match l.strip_prefix("@@ ").and_then(|r| r.split_once(" @@")) {
                Some((_, section)) => format!("@@{section}"),
                None => l.to_owned(),
            },
        )
        .collect::<Vec<_>>()
        .join("\n")
}

/// How two versions' own changes to one file compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Likeness {
    Same,
    Differ,
    /// GitHub sent no patch to compare (a binary, a diff too large to
    /// show), and the blobs do not tell: not known (review of #294).
    NotKnown,
}

/// How version a's own change `x` and version b's `y` to one file
/// compare: the kind of change, the paths, GitHub's counts, then the
/// patches without their numbers. Without a patch on a side, only the
/// same blob says "same".
pub fn likeness(x: Option<&OwnFile>, y: Option<&OwnFile>) -> Likeness {
    let (x, y) = match (x, y) {
        (None, None) => return Likeness::Same,
        (Some(x), Some(y)) => (x, y),
        _ => return Likeness::Differ,
    };
    if x.status != y.status
        || x.path != y.path
        || x.previous_path != y.previous_path
        || x.lines != y.lines
    {
        return Likeness::Differ;
    }
    match (&x.patch, &y.patch) {
        (Some(p), Some(q)) if without_numbers(p) == without_numbers(q) => Likeness::Same,
        (Some(_), Some(_)) => Likeness::Differ,
        _ if x.blob.is_some() && x.blob == y.blob => Likeness::Same,
        _ => Likeness::NotKnown,
    }
}

/// Version b's entry for the file version a lists as `e`, or the other
/// way: the same path, or a rename on either side (b's `new.rs` from
/// `old.rs` pairs with a's `old.rs`; `old.rs` renamed to `x` in a and to
/// `y` in b pair too).
fn partner<'x>(list: &'x OwnChange, e: &OwnFile) -> Option<&'x OwnFile> {
    let renamed_from = |p: &str| {
        list.files
            .iter()
            .find(|f| f.previous_path.as_deref() == Some(p))
    };
    list.file(&e.path)
        .or_else(|| {
            let old = e.previous_path.as_deref()?;
            list.file(old).or_else(|| renamed_from(old))
        })
        .or_else(|| renamed_from(&e.path))
}

/// Each version's own change to one file, paired (NEX-247): by the newer
/// version's path when it lists the file, else the older's. A pair across
/// two paths is a file the PR moved between the versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPair<'x> {
    pub path: String,
    pub a: Option<&'x OwnFile>,
    pub b: Option<&'x OwnFile>,
}

/// Both lists' entries, paired by path and by rename (review of #294: a
/// path one version renames is never "not changed" in that version).
pub fn own_pairs<'x>(a: &'x OwnChange, b: &'x OwnChange) -> Vec<OwnPair<'x>> {
    let mut out: Vec<OwnPair<'x>> = Vec::new();
    let mut used_a: BTreeSet<&str> = BTreeSet::new();
    for eb in &b.files {
        let ea = partner(a, eb).filter(|ea| !used_a.contains(ea.path.as_str()));
        if let Some(ea) = ea {
            used_a.insert(ea.path.as_str());
        }
        out.push(OwnPair {
            path: eb.path.clone(),
            a: ea,
            b: Some(eb),
        });
    }
    for ea in a
        .files
        .iter()
        .filter(|ea| !used_a.contains(ea.path.as_str()))
    {
        out.push(OwnPair {
            path: ea.path.clone(),
            a: Some(ea),
            b: None,
        });
    }
    out
}

/// After a new base (NEX-247): the compare's paths from the four trees'
/// walk (`walked`, `walk_complete`) and each version's own change (`a`,
/// `b`, GitHub's lists). A path is the PR's when the two own changes to
/// it differ, also when the heads hold the same file there (part of the
/// PR went into the new base); its lines are the size of each change, as
/// GitHub counts it. When GitHub's lists cannot tell (no patches), it is
/// listed as not known. A walked path the PR changed the same way in both
/// versions is the base's: only the base made the heads differ there. A
/// path whose base was not checked stays so. A path a whole list leaves
/// out is not changed by that version; with a cut list it has no count.
/// Returns the files, whether every path is listed, and whether both
/// lists are whole.
pub fn own_files(
    walked: Vec<CompareFile>,
    walk_complete: bool,
    a: &OwnChange,
    b: &OwnChange,
) -> (Vec<CompareFile>, bool, bool) {
    let lists_complete = a.complete && b.complete;
    let size = |f: Option<&OwnFile>, complete: bool| -> Option<Option<Size>> {
        match f {
            Some(f) => match f.lines {
                Lines::Counted {
                    additions,
                    deletions,
                } => Some(Some(Size {
                    additions,
                    deletions,
                })),
                _ => Some(None),
            },
            // Not in a whole list: that version does not change it.
            None if complete => Some(Some(Size::default())),
            None => None,
        }
    };
    let mut out: Vec<CompareFile> = Vec::new();
    let mut pr = 0usize;
    for pair in own_pairs(a, b) {
        let (fa, fb) = (pair.a, pair.b);
        let like = likeness(fa, fb);
        if like == Likeness::Same {
            continue;
        }
        let lines = match (size(fa, a.complete), size(fb, b.complete)) {
            (Some(Some(was)), Some(Some(now))) => Lines::Own(Own { now, was }),
            (Some(None), _) | (_, Some(None)) => Lines::NotGiven,
            _ => Lines::NotCounted,
        };
        let walk = walked.iter().find(|w| w.path == pair.path && !w.dir);
        let head = |f: Option<&OwnFile>| {
            f.filter(|f| f.status != FileStatus::Removed)
                .and_then(|f| f.blob.clone())
        };
        let (a_blob, b_blob, status) = match walk {
            Some(w) => (w.a_blob.clone(), w.b_blob.clone(), w.status.clone()),
            // Not walked: with a whole walk the heads hold the same file
            // there; after a walk that stopped, not known.
            None => {
                let blob = head(fb).or_else(|| head(fa));
                let status = if walk_complete {
                    FileStatus::Unchanged
                } else {
                    FileStatus::Other("not known".into())
                };
                (blob.clone(), blob, status)
            }
        };
        // Moved between the versions: the older version's path.
        let moved = fa.filter(|fa| fb.is_some_and(|fb| fb.path != fa.path));
        pr += 1;
        out.push(CompareFile {
            path: pair.path,
            previous_path: match moved {
                Some(fa) => Some(fa.path.clone()),
                None => fb.or(fa).and_then(|f| f.previous_path.clone()),
            },
            status,
            dir: false,
            a_blob,
            b_blob,
            lines,
            from_base: (like == Likeness::Differ).then_some(false),
        });
    }
    let pairs = own_pairs(a, b);
    for w in walked {
        if out.iter().any(|f| f.path == w.path && !w.dir) {
            continue;
        }
        let mut w = w;
        if w.from_base == Some(false) && !w.dir {
            let pair = pairs.iter().find(|p| p.path == w.path);
            if lists_complete && pair.is_some() {
                // The same change in both versions: only the base moved it.
                w.from_base = Some(true);
            } else {
                // In neither whole list, or a list was cut: not known.
                pr += 1;
            }
        }
        out.push(w);
    }
    out.sort_by(|x, y| x.path.cmp(&y.path));
    // Keep the first `MAX_FILES` of the PR's files.
    let mut kept = 0;
    out.retain(|f| {
        if f.from_base == Some(true) {
            return true;
        }
        kept += 1;
        kept <= MAX_FILES
    });
    (
        out,
        walk_complete && lists_complete && pr <= MAX_FILES,
        lists_complete,
    )
}

/// Files checked at most in one compare for a rebase only (NEX-346):
/// four blobs each. A file past it stays the PR's.
pub const MAX_REBASE_CHECKS: usize = 8;

/// A merge of three blobs that takes longer is not decided: the file
/// stays the PR's.
pub const REBASE_DEADLINE: Duration = Duration::from_secs(1);

/// The lines a patch adds and removes, in order, without its context and
/// its `@@` lines.
fn changed_lines(patch: &str) -> Vec<&str> {
    patch
        .split('\n')
        .filter(|l| l.starts_with('+') || l.starts_with('-') || l.starts_with('\\'))
        .collect()
}

/// After a new base (NEX-346): the PR's files whose two own changes add
/// and remove the same lines in the same order, and differ only in their
/// context (the new base changed a line near the PR's). Only a file both
/// versions modify at one path, with a blob at each head and a patch
/// from GitHub on each side. These files may be a rebase only:
/// `same_after_rebase` decides with their blobs.
pub fn rebase_candidates(files: &[CompareFile], a: &OwnChange, b: &OwnChange) -> Vec<usize> {
    let plain = |f: &OwnFile| f.status == FileStatus::Modified && f.previous_path.is_none();
    (0..files.len())
        .filter(|&i| {
            let f = &files[i];
            if f.from_base != Some(false)
                || f.dir
                || f.status != FileStatus::Modified
                || f.previous_path.is_some()
                || f.a_blob.is_none()
                || f.b_blob.is_none()
            {
                return false;
            }
            let (Some(x), Some(y)) = (a.file(&f.path), b.file(&f.path)) else {
                return false;
            };
            match (&x.patch, &y.patch) {
                (Some(p), Some(q)) => {
                    plain(x)
                        && plain(y)
                        && x.lines == y.lines
                        && changed_lines(p) == changed_lines(q)
                }
                _ => false,
            }
        })
        .collect()
}

/// A text's lines, each with its newline.
fn lines(t: &str) -> Vec<&str> {
    t.split_inclusive('\n').collect()
}

/// One place where a diff changes the old text: lines `start..end` of
/// it become `new`.
#[derive(Debug, PartialEq, Eq)]
struct Edit<'x> {
    start: usize,
    end: usize,
    new: Vec<&'x str>,
}

/// The edits from `old` to `new`, each a run of changed lines. `None`
/// past `deadline`.
fn edits<'x>(old: &[&'x str], new: &[&'x str], deadline: Instant) -> Option<Vec<Edit<'x>>> {
    use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
    let ops = capture_diff_slices_deadline(Algorithm::Myers, old, new, Some(deadline));
    if Instant::now() >= deadline {
        return None;
    }
    let mut out: Vec<Edit<'x>> = Vec::new();
    let mut new_end = 0;
    for op in ops {
        if let DiffOp::Equal { .. } = op {
            continue;
        }
        let (o, n) = (op.old_range(), op.new_range());
        match out.last_mut() {
            // A delete and an insert at one place are one edit.
            Some(last) if last.end == o.start && new_end == n.start => {
                last.end = o.end;
                last.new.extend_from_slice(&new[n.clone()]);
            }
            _ => out.push(Edit {
                start: o.start,
                end: o.end,
                new: new[n.clone()].to_vec(),
            }),
        }
        new_end = n.end;
    }
    Some(out)
}

/// After a new base (NEX-346): whether the newer head's file is exactly
/// the older version's own change applied to the new base, as Gerrit
/// decides a trivial rebase (it cherry-picks the old patch set onto the
/// new parent and compares the trees). `base_a` and `head_a` are the
/// file at the older version's merge base and head, `base_b` and
/// `head_b` at the newer one's. A three-way merge from `base_a` takes
/// the base's edits (`base_a → base_b`) and the PR's (`base_a →
/// head_a`). Two edits that overlap or touch must be the same edit, else
/// it is a conflict. A conflict, a merge that does not give `head_b`, or
/// a diff past `deadline` is `false`: the file stays the PR's. So a real
/// change is never called a rebase only.
pub fn same_after_rebase(
    base_a: &str,
    base_b: &str,
    head_a: &str,
    head_b: &str,
    deadline: Duration,
) -> bool {
    let (o, x, y) = (lines(base_a), lines(base_b), lines(head_a));
    let until = Instant::now() + deadline;
    let (Some(base), Some(pr)) = (edits(&o, &x, until), edits(&o, &y, until)) else {
        return false;
    };
    let mut merged: Vec<&str> = Vec::with_capacity(y.len() + x.len());
    let (mut i, mut j, mut at) = (0, 0, 0);
    loop {
        let next = match (base.get(i), pr.get(j)) {
            (None, None) => break,
            (Some(e), None) => {
                i += 1;
                e
            }
            (None, Some(e)) => {
                j += 1;
                e
            }
            (Some(e), Some(f)) if e.start <= f.end && f.start <= e.end => {
                if e != f {
                    return false;
                }
                i += 1;
                j += 1;
                e
            }
            (Some(e), Some(f)) if e.start < f.start => {
                i += 1;
                e
            }
            (Some(_), Some(f)) => {
                j += 1;
                f
            }
        };
        merged.extend_from_slice(&o[at..next.start]);
        merged.extend_from_slice(&next.new);
        at = next.end;
    }
    merged.extend_from_slice(&o[at..]);
    merged.concat() == head_b
}

/// Lines added and removed from `old` to `new`, as git counts them: a
/// line is its text with its newline, so a missing last newline counts
/// as a change. `None` when the diff takes longer than `deadline`: a cut
/// diff is not the smallest, and its counts would be wrong.
pub fn count_lines(old: &str, new: &str, deadline: Duration) -> Option<(u64, u64)> {
    use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let start = Instant::now();
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(start + deadline));
    if start.elapsed() >= deadline {
        return None;
    }
    let (mut added, mut removed) = (0u64, 0u64);
    for op in ops {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete { old_len, .. } => removed += old_len as u64,
            DiffOp::Insert { new_len, .. } => added += new_len as u64,
            DiffOp::Replace {
                old_len, new_len, ..
            } => {
                removed += old_len as u64;
                added += new_len as u64;
            }
        }
    }
    Some((added, removed))
}

/// What a compare is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The PR's host ID.
    pub pr_node_id: String,
    /// The repo's numeric ID (REST paths by ID survive renames).
    pub repo_db_id: u64,
    /// The repo as `owner/name`: blobs are read by it (NEX-346).
    pub full_name: String,
    pub a: String,
    pub b: String,
}

/// What `Error::NotFound` says when the newer head `b` is gone from the
/// host (collected after a force push). The diff since my review
/// (NEX-299) tells this case apart by it (`head_gone`).
pub const HEAD_GONE: &str = "a version's head on GitHub (collected after a force push)";

/// What `Error::NotFound` says when the older head `a` is gone from the
/// host (NEX-314): GitHub's GraphQL gives `null` for it, its REST
/// compare 404 or 422 (doc 34). A force push's old head is the one at
/// risk.
pub const OLD_HEAD_GONE: &str = "the old head on GitHub (collected after a force push)";

/// What a failed compare says when a head is gone: a read again finds
/// nothing, so the view offers none.
pub const OLD_HEAD_GONE_TEXT: &str =
    "the old head is gone from GitHub (collected after a force push)";
pub const NEW_HEAD_GONE_TEXT: &str =
    "the new head is gone from GitHub (collected after a force push)";

/// A head of the compare is gone from the host.
pub fn head_gone(e: &Error) -> bool {
    matches!(e, Error::NotFound { what } if what == HEAD_GONE || what == OLD_HEAD_GONE)
}

/// What a failed compare says to the user: a head that is gone in plain
/// words (NEX-314), else the error as it is.
pub fn failure_text(e: &Error) -> String {
    match e {
        Error::NotFound { what } if what == OLD_HEAD_GONE => OLD_HEAD_GONE_TEXT.to_owned(),
        Error::NotFound { what } if what == HEAD_GONE => NEW_HEAD_GONE_TEXT.to_owned(),
        e => e.to_string(),
    }
}

/// A 40- or 64-character lower-case hex object ID.
pub fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Compare versions `a` (older) and `b` of PR `id` on the host and store
/// the result. A failed read stores nothing. Returns whether it was
/// stored.
pub async fn read<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    a: &str,
    b: &str,
    clock: crate::session::Clock,
) -> Result<bool> {
    if !is_oid(a) || !is_oid(b) || a == b {
        return Err(Error::Internal("a compare needs two object IDs".into()));
    }
    let pr = cache
        .get_pr(id.clone())
        .await?
        .ok_or_else(|| Error::NotFound {
            what: "the PR in the cache".into(),
        })?;
    let started = clock();
    let ask = Ask {
        pr_node_id: pr.node_id,
        repo_db_id: id.repo_db_id,
        full_name: pr.summary.pr_ref.full_name,
        a: a.to_owned(),
        b: b.to_owned(),
    };
    let compare = provider.compare_versions(&ask, started).await?;
    if compare.a != a || compare.b != b {
        return Err(Error::Internal("the compare is for other versions".into()));
    }
    cache.record_version_compare(id.clone(), compare).await
}

/// The blob text one answer of the host cost: a blob GitHub cut counts
/// as `TRUNCATED_BLOB_BYTES`, changed text (not UTF-8) its length.
pub fn fetched_bytes(b: &Fetched) -> u64 {
    match b {
        Fetched::Blob(crate::diff::Blob::Text(t)) => t.len() as u64,
        Fetched::Blob(crate::diff::Blob::TooLarge) => TRUNCATED_BLOB_BYTES,
        // Not counted, but GitHub sent the text all the same.
        Fetched::NotUtf8 { bytes } => *bytes,
        _ => 0,
    }
}

/// What one step of counting did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    /// Blob text read; a blob GitHub cut counts as
    /// `TRUNCATED_BLOB_BYTES`, changed text (not UTF-8) its length.
    pub bytes: u64,
    /// Files are left to count.
    pub more: bool,
    /// Files whose diff ran past `COUNT_DEADLINE`, by place: not stored.
    pub slow: Vec<usize>,
}

/// Count the lines of the next `COUNT_BATCH` files of a stored compare
/// (a rewritten history) from their blobs, and store the counts. One
/// query, and one more when a side is no blob (a submodule); the diffs
/// run on the blocking pool. Counts only fill files not counted yet.
/// `skip`: files too slow to count in this run.
pub async fn count_step<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    a: &str,
    b: &str,
    skip: &BTreeSet<usize>,
) -> Result<Counted> {
    let Some(compare) = cache
        .version_compare(id.clone(), a.to_owned(), b.to_owned())
        .await?
    else {
        return Ok(Counted {
            bytes: 0,
            more: false,
            slow: Vec::new(),
        });
    };
    let todo = compare.to_count_but(skip);
    let batch: Vec<usize> = todo.iter().copied().take(COUNT_BATCH).collect();
    if batch.is_empty() {
        return Ok(Counted {
            bytes: 0,
            more: false,
            slow: Vec::new(),
        });
    }
    let pr = cache
        .get_pr(id.clone())
        .await?
        .ok_or_else(|| Error::NotFound {
            what: "the PR in the cache".into(),
        })?;
    // Each side by its oid, with its head and path: GitHub says with
    // the blob's size whether its text came whole (NEX-244), and the
    // path names a submodule.
    let mut at: Vec<BlobAt> = Vec::new();
    for &i in &batch {
        let f = &compare.files[i];
        let old_path = f.previous_path.as_ref().unwrap_or(&f.path);
        for (o, commit, path) in [(&f.a_blob, a, old_path), (&f.b_blob, b, &f.path)] {
            let Some(o) = o else { continue };
            if !at.iter().any(|x| x.oid.as_ref() == Some(o)) {
                at.push(BlobAt {
                    oid: Some(o.clone()),
                    commit: commit.to_owned(),
                    path: path.clone(),
                });
            }
        }
    }
    let read = provider.blobs_at(&pr.summary.pr_ref.full_name, &at).await?;
    if read.len() != at.len() {
        return Err(Error::Internal(
            "the host answered for other blobs than asked".into(),
        ));
    }
    let blobs: BTreeMap<String, Fetched> = at
        .into_iter()
        .zip(read)
        .filter_map(|(x, f)| Some((x.oid?, f)))
        .collect();
    let bytes: u64 = blobs.values().map(fetched_bytes).sum();
    let jobs: Vec<(usize, CompareFile)> = batch
        .iter()
        .map(|&i| (i, compare.files[i].clone()))
        .collect();
    let counts = tokio::task::spawn_blocking(move || {
        jobs.into_iter()
            .map(|(i, f)| (i, f.clone(), lines_of(&f, &blobs, COUNT_DEADLINE)))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| Error::Internal(format!("counting lines stopped: {e}")))?;
    let slow: Vec<usize> = counts
        .iter()
        .filter(|(_, _, l)| l.is_none())
        .map(|(i, ..)| *i)
        .collect();
    let counts = counts
        .into_iter()
        .filter_map(|(i, f, l)| Some((i, f, l?)))
        .collect();
    cache
        .record_compare_counts(id.clone(), a.to_owned(), b.to_owned(), counts)
        .await?;
    Ok(Counted {
        bytes,
        more: todo.len() > batch.len(),
        slow,
    })
}

/// A file's counts from its blobs. A side with no object is empty (an
/// added or removed file). `None`: the diff took longer than
/// `deadline` (too slow to count).
fn lines_of(
    f: &CompareFile,
    blobs: &BTreeMap<String, Fetched>,
    deadline: Duration,
) -> Option<Lines> {
    use crate::diff::Blob;
    let side = |o: &Option<String>| -> std::result::Result<&str, Lines> {
        match o {
            None => Ok(""),
            Some(o) => match blobs.get(o) {
                Some(Fetched::Blob(Blob::Text(t))) => Ok(t.as_str()),
                Some(Fetched::Blob(Blob::Binary)) => Err(Lines::Binary),
                Some(Fetched::Blob(Blob::TooLarge)) => Err(Lines::TooLarge),
                Some(Fetched::NotUtf8 { .. }) => Err(Lines::NotUtf8),
                // A submodule, or a blob the host does not have.
                Some(Fetched::Submodule | Fetched::Missing) | None => Err(Lines::NotText),
            },
        }
    };
    match (side(&f.a_blob), side(&f.b_blob)) {
        (Ok(old), Ok(new)) => {
            count_lines(old, new, deadline).map(|(additions, deletions)| Lines::Counted {
                additions,
                deletions,
            })
        }
        (Err(l), _) | (_, Err(l)) => Some(l),
    }
}

/// The open threads on one path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PathThreads {
    pub open: usize,
    /// Of those, written on a version after the older one, up to the
    /// newer one.
    pub between: usize,
}

/// The open threads on each path. A thread counts as "between" when its
/// commit is in a version after `older` up to `newer` (places in
/// `versions`): a listed commit there, or a replaced head.
pub fn threads_by_path(
    threads: &[ThreadRecord],
    commits_of: &BTreeMap<String, Option<String>>,
    versions: &Versions,
    list: &CommitList,
    older: usize,
    newer: usize,
) -> BTreeMap<String, PathThreads> {
    let mut out: BTreeMap<String, PathThreads> = BTreeMap::new();
    for t in threads.iter().filter(|t| crate::xray::is_open(t)) {
        let e = out.entry(t.path.clone()).or_default();
        e.open += 1;
        let at = commits_of
            .get(&t.node_id)
            .and_then(|o| o.as_deref())
            .and_then(|oid| versions.version_of(oid, list));
        if at.is_some_and(|v| v > older && v <= newer) {
            e.between += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pair of versions of cli/cli#14356, cut from GitHub's answers
    /// (2026-11-11): each version's own change (REST compare of its merge
    /// base and its head, page 1) and the paths where the heads differ,
    /// with the blob of each of the four commits (from git). In the v8..v9
    /// fixture the patches of files both heads hold the same are stand-ins
    /// (a hash of the patch without its numbers), so equal patches stay
    /// equal; the file stays small.
    struct Pair {
        walked: Vec<CompareFile>,
        a: OwnChange,
        b: OwnChange,
        blobs: Option<serde_json::Value>,
    }

    fn pair(name: &str) -> Pair {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let s = |x: &serde_json::Value| x.as_str().map(str::to_owned);
        let own = |o: &serde_json::Value| OwnChange {
            complete: o["files"].as_array().unwrap().len() < MAX_FILES,
            files: o["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| OwnFile {
                    path: s(&f["filename"]).unwrap(),
                    previous_path: s(&f["previous_filename"]),
                    status: FileStatus::parse(f["status"].as_str().unwrap()),
                    blob: s(&f["sha"]),
                    lines: Lines::Counted {
                        additions: f["additions"].as_u64().unwrap(),
                        deletions: f["deletions"].as_u64().unwrap(),
                    },
                    patch: s(&f["patch"]),
                })
                .collect(),
        };
        let same = |h: &serde_json::Value, m: &serde_json::Value| h == m;
        let walked = v["walked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| CompareFile {
                path: s(&w["path"]).unwrap(),
                previous_path: None,
                status: match (w["a"].is_null(), w["b"].is_null()) {
                    (true, _) => FileStatus::Added,
                    (_, true) => FileStatus::Removed,
                    _ => FileStatus::Modified,
                },
                dir: false,
                a_blob: s(&w["a"]),
                b_blob: s(&w["b"]),
                lines: Lines::NotCounted,
                from_base: Some(same(&w["a"], &w["ma"]) && same(&w["b"], &w["mb"])),
            })
            .collect();
        Pair {
            walked,
            a: own(&v["own_a"]),
            b: own(&v["own_b"]),
            blobs: v.get("blobs").cloned(),
        }
    }

    fn joined(p: &Pair) -> Compare {
        let (files, complete, own_complete) = own_files(p.walked.clone(), true, &p.a, &p.b);
        Compare {
            files,
            complete,
            own_complete: Some(own_complete),
            ..compare(How::NewBase, Vec::new())
        }
    }

    /// cli/cli#14356 v8..v9 (NEX-346): 157 files differ in the PR's own
    /// change, but the heads hold the same file at 156 of them: part of
    /// the PR went into the new base. Only AGENTS.md is the author's: v9
    /// no longer changes it (the base rewrote the file).
    #[test]
    fn files_the_same_at_both_heads_only_moved_with_the_base() {
        let p = pair("compare_cli_14356_v8_v9.json");
        let c = joined(&p);
        assert_eq!(c.moved_files().count(), 156);
        assert!(
            c.moved_files()
                .all(|i| c.files[i].status == FileStatus::Unchanged)
        );
        let pr: Vec<&str> = c.pr_files().map(|i| c.files[i].path.as_str()).collect();
        assert_eq!(pr, ["AGENTS.md"]);
        let agents = &c.files[c.pr_files().next().unwrap()];
        let size = |additions, deletions| Size {
            additions,
            deletions,
        };
        assert_eq!(
            agents.lines,
            Lines::Own(Own {
                now: size(0, 0),
                was: size(4, 0)
            })
        );
        assert_eq!(c.base_files().count(), 42);
        // The totals hold the author's files only.
        let t = c.totals().unwrap();
        assert_eq!((t.additions, t.deletions, t.was), (0, 0, Some(size(4, 0))));
        assert!(!c.rebase_only());
        // v9 does not change AGENTS.md: no three-way merge to try.
        assert!(rebase_candidates(&c.files, &p.a, &p.b).is_empty());
        // The tree's tag for v9 (NEX-346).
        assert_eq!(Step::of(&c), Step::NewBase { files: 1 });
    }

    /// cli/cli#14356 v17..v18 (NEX-346): a pure rebase. GitHub's two
    /// patches of acceptance/README.md add and remove the same lines, but
    /// one context line differs: the new base changed it. `git range-diff`
    /// marks the pair `!`. The three-way merge of the four blobs gives
    /// v18's file exactly, so it is the base's, and the compare is a
    /// rebase only.
    #[test]
    fn a_context_line_the_base_changed_is_a_rebase_only() {
        let p = pair("compare_cli_14356_v17_v18.json");
        let mut c = joined(&p);
        let pr: Vec<&str> = c.pr_files().map(|i| c.files[i].path.as_str()).collect();
        assert_eq!(pr, ["acceptance/README.md"], "the patches differ");
        let found = rebase_candidates(&c.files, &p.a, &p.b);
        assert_eq!(found.len(), 1);
        assert_eq!(c.files[found[0]].path, "acceptance/README.md");
        let blobs = p.blobs.unwrap();
        let blob = |k: &str| blobs[k].as_str().unwrap().to_owned();
        let (ma, a, mb, b) = (blob("ma"), blob("a"), blob("mb"), blob("b"));
        let long = Duration::from_secs(5);
        assert!(same_after_rebase(&ma, &mb, &a, &b, long));
        assert_eq!(Step::of(&c), Step::NewBase { files: 1 });
        c.files[found[0]].into_base();
        assert!(c.rebase_only());
        assert_eq!(Step::of(&c), Step::RebaseOnly);
        // A list GitHub cut: not known, never "rebase only".
        let mut cut = c.clone();
        cut.own_complete = Some(false);
        assert_eq!(Step::of(&cut), Step::NotKnown);
        assert_eq!(c.pr_files().count(), 0);

        // Changes of the author's own never pass, on the same text.
        // One added line changed:
        let edited = b.replacen("Users with write access", "Users with admin access", 1);
        assert_ne!(edited, b);
        assert!(!same_after_rebase(&ma, &mb, &a, &edited, long));
        // The PR's new paragraph moved to the end of the file: the same
        // lines added, at another place.
        let para = b
            .split("\n\n")
            .find(|p| p.starts_with("Users with write access"))
            .unwrap()
            .to_owned();
        let moved = format!("{}{para}\n\n", b.replacen(&format!("{para}\n\n"), "", 1));
        assert_ne!(moved, b);
        assert!(!same_after_rebase(&ma, &mb, &a, &moved, long));
        // The author also took the base's line back out.
        assert!(!same_after_rebase(&ma, &mb, &a, &a, long));
        // A merge past its deadline decides nothing.
        assert!(!same_after_rebase(&ma, &mb, &a, &b, Duration::ZERO));
    }

    /// The three-way merge on small texts (NEX-346): edits apart merge;
    /// edits that overlap or touch must be the same edit.
    #[test]
    fn a_merge_of_three_blobs_takes_both_sides_or_none() {
        let long = Duration::from_secs(5);
        let o = "1\n2\n3\n4\n5\n6\n";
        // The base changes 1, the PR changes 5: apart.
        let base = "one\n2\n3\n4\n5\n6\n";
        let pr = "1\n2\n3\n4\nfive\n6\n";
        assert!(same_after_rebase(
            o,
            base,
            pr,
            "one\n2\n3\n4\nfive\n6\n",
            long
        ));
        assert!(!same_after_rebase(
            o,
            base,
            pr,
            "1\n2\n3\n4\nfive\n6\n",
            long
        ));
        // Next to each other: a conflict, never a guess.
        let base = "1\n2\nthree\n4\n5\n6\n";
        let pr = "1\n2\n3\nfour\n5\n6\n";
        assert!(!same_after_rebase(
            o,
            base,
            pr,
            "1\n2\nthree\nfour\n5\n6\n",
            long
        ));
        // Both made the same edit: taken once, as git takes it.
        let both = "1\n2\n3\nfour\n5\n6\n";
        assert!(same_after_rebase(o, both, both, both, long));
        // Two inserts at one place: their order is not known.
        let base = "1\n2\nb\n3\n4\n5\n6\n";
        let pr = "1\n2\np\n3\n4\n5\n6\n";
        assert!(!same_after_rebase(
            o,
            base,
            pr,
            "1\n2\nb\np\n3\n4\n5\n6\n",
            long
        ));
        // A missing last newline counts.
        assert!(!same_after_rebase(o, o, o, "1\n2\n3\n4\n5\n6", long));
    }

    /// Only a plain modification with the same added and removed lines on
    /// both sides is a candidate (NEX-346).
    #[test]
    fn candidates_add_and_remove_the_same_lines() {
        let walked = |path: &str| CompareFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines: Lines::NotCounted,
            from_base: Some(false),
        };
        let a = OwnChange {
            files: vec![
                own("ctx.rs", "@@ -1,2 +1,3 @@ fn x\n a\n+b\n c", 1, 0),
                own("real.rs", "@@ -1,2 +1,3 @@\n a\n+b\n c", 1, 0),
            ],
            complete: true,
        };
        let b = OwnChange {
            files: vec![
                own("ctx.rs", "@@ -9,2 +9,3 @@ fn y\n A\n+b\n c", 1, 0),
                own("real.rs", "@@ -1,2 +1,3 @@\n a\n+B\n c", 1, 0),
            ],
            complete: true,
        };
        let files = vec![walked("ctx.rs"), walked("real.rs")];
        assert_eq!(rebase_candidates(&files, &a, &b), [0]);
    }

    #[test]
    fn lines_count_as_git_counts_them() {
        let d = Duration::from_secs(5);
        assert_eq!(count_lines("a\nb\nc\n", "a\nB\nc\nd\n", d), Some((2, 1)));
        assert_eq!(count_lines("", "one\ntwo\n", d), Some((2, 0)));
        assert_eq!(count_lines("one\ntwo\n", "", d), Some((0, 2)));
        // A missing last newline is a change of that line.
        assert_eq!(count_lines("a\nb", "a\nb\n", d), Some((1, 1)));
        assert_eq!(count_lines("same\n", "same\n", d), Some((0, 0)));
    }

    /// A diff that runs past its deadline gives no count, never a cut one.
    #[test]
    fn a_slow_diff_gives_no_count() {
        let old: String = (0..20_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..20_000).map(|i| format!("b{i}\n")).collect();
        assert_eq!(count_lines(&old, &new, Duration::ZERO), None);
    }

    fn file(path: &str, lines: Lines, from_base: Option<bool>) -> CompareFile {
        CompareFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines,
            from_base,
        }
    }

    fn compare(how: How, files: Vec<CompareFile>) -> Compare {
        Compare {
            a: "a".repeat(40),
            b: "b".repeat(40),
            base_oid: "0".repeat(40),
            a_base: Some("0".repeat(40)),
            b_base: Some("0".repeat(40)),
            how,
            files,
            complete: true,
            fetched_at_ms: 1,
            own_complete: (how == How::NewBase).then_some(true),
        }
    }

    /// Only a rewritten history is counted by gic; totals come only when
    /// every file is counted, and never for a new base.
    #[test]
    fn counting_and_totals_follow_the_kind_of_compare() {
        let counted = Lines::Counted {
            additions: 3,
            deletions: 1,
        };
        let c = compare(
            How::Rewritten,
            vec![
                file("a.rs", counted, None),
                file("b.rs", Lines::NotCounted, None),
                file("c.png", Lines::Binary, None),
            ],
        );
        assert_eq!(c.to_count(), [1]);
        assert_eq!(c.totals(), None, "b.rs is not counted yet");
        let mut done = c.clone();
        done.files[1].lines = counted;
        // NEX-233 review: the binary is said, never skipped silently.
        assert_eq!(
            done.totals(),
            Some(Totals {
                additions: 6,
                deletions: 2,
                not_counted: 1,
                was: None,
            })
        );
        let pushed = compare(How::Pushed, vec![file("b.rs", Lines::NotCounted, None)]);
        assert!(pushed.to_count().is_empty(), "GitHub counts a push");
        let moved = compare(
            How::NewBase,
            vec![
                file("a.rs", Lines::NotCounted, Some(false)),
                file("b.rs", Lines::NotCounted, Some(true)),
                file("c.rs", Lines::NotCounted, None),
            ],
        );
        // NEX-247: after a new base GitHub counts the PR's own change; a
        // file it gave no count for is said, never summed.
        assert!(moved.to_count().is_empty());
        assert_eq!(
            moved.totals().map(|t| t.not_counted),
            Some(2),
            "a.rs has no count, c.rs could not be checked"
        );
        let mut own = moved.clone();
        own.files[0].lines = Lines::Own(Own {
            now: Size {
                additions: 5,
                deletions: 2,
            },
            was: Size {
                additions: 4,
                deletions: 0,
            },
        });
        assert_eq!(
            own.totals(),
            Some(Totals {
                additions: 5,
                deletions: 2,
                not_counted: 1,
                was: Some(Size {
                    additions: 4,
                    deletions: 0
                }),
            }),
            "c.rs could not be checked: said, never counted"
        );
        // A list GitHub cut at 300 files, or none read: no total.
        for whole in [Some(false), None] {
            let mut cut = own.clone();
            cut.own_complete = whole;
            assert_eq!(cut.totals(), None, "{whole:?}");
        }
        // The walk stopped, but both lists are whole: the PR's files are
        // all there, so the total stands.
        let mut walk_cut = own.clone();
        walk_cut.complete = false;
        assert!(walk_cut.totals().is_some());
        let mut merged = moved.clone();
        merged.how = How::BaseNotKnown;
        assert!(merged.to_count().is_empty());
        assert_eq!(
            merged.totals(),
            None,
            "no numbers when a head is in the base"
        );
        assert_eq!(
            moved.pr_files().collect::<Vec<_>>(),
            [0, 2],
            "not known stays"
        );
        assert_eq!(moved.base_files().collect::<Vec<_>>(), [1]);
    }

    fn own(path: &str, patch: &str, add: u64, del: u64) -> OwnFile {
        OwnFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            blob: Some("3".repeat(40)),
            lines: Lines::Counted {
                additions: add,
                deletions: del,
            },
            patch: Some(patch.into()),
        }
    }

    /// NEX-247 review: the PR's files after a new base come from each
    /// version's own change. A file whose heads are the same but whose
    /// own change differs is the PR's ('='); the same change with other
    /// numbers is not; a walked file changed the same way is the base's; a
    /// cut list counts nothing it may leave out and makes the compare
    /// incomplete.
    #[test]
    fn the_prs_files_come_from_each_versions_own_change() {
        let walked = vec![
            file("moved.rs", Lines::NotCounted, Some(false)),
            file("same.rs", Lines::NotCounted, Some(false)),
            file("vendor", Lines::NotCounted, Some(true)),
        ];
        let a = OwnChange {
            files: vec![
                own("moved.rs", "@@ -1 +1 @@ fn x\n-a\n+b", 1, 1),
                own("same.rs", "@@ -5 +5 @@\n-a\n+b", 1, 1),
                own("upstreamed.rs", "@@ -1,2 +1,3 @@\n x\n+y\n+z", 2, 0),
            ],
            complete: true,
        };
        let b = OwnChange {
            files: vec![
                own("moved.rs", "@@ -1 +1 @@ fn x\n-a\n+c", 1, 1),
                own("same.rs", "@@ -9 +9 @@\n-a\n+b", 1, 1),
                own("upstreamed.rs", "@@ -1,2 +1,2 @@\n x\n+z", 1, 0),
            ],
            complete: true,
        };
        let (files, complete, whole) = own_files(walked.clone(), true, &a, &b);
        assert!(whole);
        assert!(complete);
        let row = |p: &str| files.iter().find(|f| f.path == p).unwrap();
        let mine = |now: (u64, u64), was: (u64, u64)| {
            Lines::Own(Own {
                now: Size {
                    additions: now.0,
                    deletions: now.1,
                },
                was: Size {
                    additions: was.0,
                    deletions: was.1,
                },
            })
        };
        assert_eq!(row("moved.rs").lines, mine((1, 1), (1, 1)));
        assert_eq!(row("moved.rs").from_base, Some(false));
        assert_eq!(
            row("same.rs").from_base,
            Some(true),
            "only the base moved it"
        );
        let up = row("upstreamed.rs");
        assert_eq!((up.status.letter(), up.from_base), ('=', Some(false)));
        assert_eq!(up.lines, mine((1, 0), (2, 0)));
        assert_eq!(row("vendor").from_base, Some(true));
        // A file only one version changes: the other's change is empty.
        let mut only_b = b.clone();
        only_b.files.push(own("new.rs", "@@ -0,0 +1 @@\n+n", 1, 0));
        let (files, ..) = own_files(walked.clone(), true, &a, &only_b);
        let n = files.iter().find(|f| f.path == "new.rs").unwrap();
        assert_eq!(n.lines, mine((1, 0), (0, 0)));
        // GitHub gave no count (a binary): said, never summed.
        let mut binary = only_b.clone();
        binary.files.last_mut().unwrap().lines = Lines::NotGiven;
        let (files, ..) = own_files(walked.clone(), true, &a, &binary);
        assert_eq!(
            files.iter().find(|f| f.path == "new.rs").unwrap().lines,
            Lines::NotGiven
        );
        // A cut list: a file it may leave out has no count, and the
        // compare is not complete.
        let mut cut = a.clone();
        cut.complete = false;
        let (files, complete, whole) = own_files(walked, true, &cut, &only_b);
        assert!(!complete && !whole);
        assert_eq!(
            files.iter().find(|f| f.path == "new.rs").unwrap().lines,
            Lines::NotCounted
        );
        assert_eq!(
            files
                .iter()
                .find(|f| f.path == "same.rs")
                .unwrap()
                .from_base,
            Some(false),
            "not known with a cut list: stays the PR's"
        );
    }

    fn renamed(path: &str, from: &str, patch: Option<&str>, add: u64, del: u64) -> OwnFile {
        OwnFile {
            previous_path: Some(from.into()),
            status: FileStatus::Renamed,
            patch: patch.map(String::from),
            ..own(path, "", add, del)
        }
    }

    /// Review of #294: renames pair across the versions. Version a
    /// changes `old.rs`, version b renames it to `new.rs` and changes it:
    /// one row, `old.rs › new.rs`, never `old.rs` as "+0 −0" in b. A file
    /// renamed to `x.rs` in a and to `y.rs` in b pairs too, as moved.
    #[test]
    fn renames_pair_across_the_versions() {
        let mine = |now: (u64, u64), was: (u64, u64)| {
            Lines::Own(Own {
                now: Size {
                    additions: now.0,
                    deletions: now.1,
                },
                was: Size {
                    additions: was.0,
                    deletions: was.1,
                },
            })
        };
        let a = OwnChange {
            files: vec![own("old.rs", "@@ -1 +1 @@\n-a\n+b", 1, 1)],
            complete: true,
        };
        let b = OwnChange {
            files: vec![renamed(
                "new.rs",
                "old.rs",
                Some("@@ -1 +1 @@\n-a\n+c"),
                1,
                1,
            )],
            complete: true,
        };
        let (files, ..) = own_files(Vec::new(), true, &a, &b);
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].path, "new.rs");
        assert_eq!(files[0].previous_path.as_deref(), Some("old.rs"));
        assert_eq!(files[0].lines, mine((1, 1), (1, 1)));
        let a = OwnChange {
            files: vec![renamed("x.rs", "old.rs", Some("@@ -1 +1 @@\n-a\n+b"), 1, 1)],
            complete: true,
        };
        let b = OwnChange {
            files: vec![renamed("y.rs", "old.rs", Some("@@ -1 +1 @@\n-a\n+b"), 1, 1)],
            complete: true,
        };
        let (files, ..) = own_files(Vec::new(), true, &a, &b);
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].path, "y.rs");
        assert_eq!(files[0].previous_path.as_deref(), Some("x.rs"), "moved");
        assert_eq!(files[0].lines, mine((1, 1), (1, 1)));
        let pairs = own_pairs(&a, &b);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].a.map(|f| f.path.as_str()), Some("x.rs"));
    }

    /// Review of #294: without patches GitHub's lists cannot tell whether
    /// two changes differ; other blobs make it not known, never the PR's.
    /// The same blob makes it the same. `=` (both heads hold the same
    /// file) only after a whole walk.
    #[test]
    fn without_patches_a_change_is_not_known() {
        let big = |blob: char| OwnFile {
            patch: None,
            blob: Some(blob.to_string().repeat(40)),
            ..own("dom.d.ts", "", 6645, 3113)
        };
        let one = |f: OwnFile| OwnChange {
            files: vec![f],
            complete: true,
        };
        assert_eq!(likeness(Some(&big('1')), Some(&big('1'))), Likeness::Same);
        assert_eq!(
            likeness(Some(&big('1')), Some(&big('2'))),
            Likeness::NotKnown
        );
        let (files, ..) = own_files(Vec::new(), true, &one(big('1')), &one(big('2')));
        assert_eq!(files[0].from_base, None, "not known");
        assert_eq!(files[0].status, FileStatus::Unchanged);
        let (files, ..) = own_files(Vec::new(), false, &one(big('1')), &one(big('2')));
        assert_eq!(files[0].status.letter(), '?', "the walk stopped: not known");
    }

    #[test]
    fn stored_counts_round_trip() {
        for l in [
            Lines::NotCounted,
            Lines::Counted {
                additions: 1,
                deletions: 0,
            },
            Lines::Binary,
            Lines::TooLarge,
            Lines::NotText,
            Lines::NotGiven,
            Lines::NotUtf8,
        ] {
            let (a, d) = match l {
                Lines::Counted {
                    additions,
                    deletions,
                } => (Some(additions), Some(deletions)),
                _ => (None, None),
            };
            assert_eq!(Lines::from_columns(a, d, l.no_count(), None), Some(l));
        }
        assert_eq!(Lines::from_columns(Some(1), None, None, None), None);
        assert_eq!(Lines::from_columns(None, None, Some("huge"), None), None);
        // NEX-247: the PR's own change after a new base, alone.
        let own = Own {
            now: Size {
                additions: 1,
                deletions: 1,
            },
            was: Size {
                additions: 3,
                deletions: 3,
            },
        };
        assert_eq!(
            Lines::from_columns(None, None, None, Some(own)),
            Some(Lines::Own(own))
        );
        assert_eq!(Lines::from_columns(Some(1), Some(1), None, Some(own)), None);
        assert_eq!(
            Lines::from_columns(None, None, Some("binary"), Some(own)),
            None
        );
        for h in [How::Pushed, How::Rewritten, How::NewBase, How::BaseNotKnown] {
            assert_eq!(How::parse(h.as_str()), Some(h));
        }
    }

    /// A side with no object is empty; a binary or missing blob says why.
    /// NEX-244: text GitHub sent changed (another encoding) is not
    /// counted.
    #[test]
    fn a_file_is_counted_from_its_blobs() {
        use crate::diff::Blob;
        let (one, two) = ("1".repeat(40), "2".repeat(40));
        let mut blobs = BTreeMap::new();
        blobs.insert(one.clone(), Fetched::Blob(Blob::Text("a\n".into())));
        blobs.insert(two.clone(), Fetched::Blob(Blob::Text("a\nb\n".into())));
        let mut f = file("x", Lines::NotCounted, None);
        assert_eq!(
            lines_of(&f, &blobs, Duration::from_secs(5)),
            Some(Lines::Counted {
                additions: 1,
                deletions: 0
            })
        );
        f.a_blob = None;
        assert_eq!(
            lines_of(&f, &blobs, Duration::from_secs(5)),
            Some(Lines::Counted {
                additions: 2,
                deletions: 0
            })
        );
        blobs.insert(two.clone(), Fetched::Blob(Blob::Binary));
        assert_eq!(
            lines_of(&f, &blobs, Duration::from_secs(5)),
            Some(Lines::Binary)
        );
        blobs.insert(two.clone(), Fetched::Blob(Blob::TooLarge));
        assert_eq!(
            lines_of(&f, &blobs, Duration::from_secs(5)),
            Some(Lines::TooLarge)
        );
        blobs.insert(two.clone(), Fetched::NotUtf8 { bytes: 24 });
        assert_eq!(
            lines_of(&f, &blobs, Duration::from_secs(5)),
            Some(Lines::NotUtf8)
        );
        for gone in [Fetched::Submodule, Fetched::Missing] {
            blobs.insert(two.clone(), gone);
            assert_eq!(
                lines_of(&f, &blobs, Duration::from_secs(5)),
                Some(Lines::NotText)
            );
        }
        // Too slow: no count at all, never a "too large" one to store
        // (review of #277: the deadline depends on the machine's load).
        let long = |c: char| (0..20_000).map(|i| format!("{c}{i}\n")).collect::<String>();
        blobs.insert(one, Fetched::Blob(Blob::Text(long('a'))));
        blobs.insert(two, Fetched::Blob(Blob::Text(long('b'))));
        f.a_blob = Some("1".repeat(40));
        assert_eq!(lines_of(&f, &blobs, Duration::ZERO), None);
    }
}
