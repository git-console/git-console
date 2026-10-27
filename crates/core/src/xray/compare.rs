//! Compare two versions of a PR (NEX-233, part 2): the files that
//! changed between their heads, files first.
//!
//! Founder decisions (2026-10-24): `c` on a version picks the other one;
//! the view lists the files that changed between the two, with their
//! line counts and open threads. Files only a new base changed are
//! counted and folded, and the view says so. After a rebase (the merge
//! bases differ) the files show without line counts ("base moved"):
//! never numbers that mix the PR's work with the base's. A compare of
//! two commits never changes, so it is stored.
//!
//! How each case is read (`How`):
//! - `Pushed`: one merge base, and the newer head descends from the
//!   older one. GitHub's compare of the two heads lists the files with
//!   their counts (at most 300).
//! - `Rewritten`: one merge base, but the history was rewritten (an
//!   amend or a squash). GitHub's three-dot compare would diff from the
//!   merge base, so the files come from the two trees, and ngt counts
//!   the lines of the two blobs with `similar` (ADR 0021), in the
//!   background lane.
//! - `NewBase`: the merge bases differ. The four trees (each head and
//!   its merge base) are walked together; a path is the base's only when
//!   each head holds what its merge base holds there, and a directory
//!   where that holds folds unread. A submodule, or a path whose kind
//!   changed (a file became a directory), is "not known", never folded.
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

/// A file's line counts between the two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lines {
    /// Not counted (yet, or not for this kind of compare).
    NotCounted,
    Counted {
        additions: u64,
        deletions: u64,
    },
    Binary,
    /// Larger than GitHub sends as text, or too slow to diff.
    TooLarge,
    /// Not a text blob GitHub gave: a submodule, or an answer ngt does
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
            Self::NotCounted | Self::Counted { .. } => None,
        }
    }

    /// From the stored columns. `None`: a stored word ngt does not know.
    pub fn from_columns(
        additions: Option<u64>,
        deletions: Option<u64>,
        no_count: Option<&str>,
    ) -> Option<Self> {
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
    pub fetched_at_ms: i64,
}

impl Compare {
    /// The files the PR changed, by place in `files`: all but the
    /// base's own.
    pub fn pr_files(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len()).filter(|&i| self.files[i].from_base != Some(true))
    }

    /// The files only the new base changed.
    pub fn base_files(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.files.len()).filter(|&i| self.files[i].from_base == Some(true))
    }

    /// The files ngt counts itself: a rewritten history's files that are
    /// not counted yet.
    pub fn to_count(&self) -> Vec<usize> {
        self.to_count_but(&BTreeSet::new())
    }

    /// As `to_count`, without the files in `skip` (too slow this run).
    pub fn to_count_but(&self, skip: &BTreeSet<usize>) -> Vec<usize> {
        if self.how != How::Rewritten {
            return Vec::new();
        }
        (0..self.files.len())
            .filter(|&i| {
                !self.files[i].dir && self.files[i].lines == Lines::NotCounted && !skip.contains(&i)
            })
            .collect()
    }

    /// The sum of the counts over the PR's files, and how many paths
    /// have no count (a directory, a binary, a large file, no count from
    /// GitHub), when every file ngt counts is counted. `None` before that,
    /// and after a new base.
    pub fn totals(&self) -> Option<Totals> {
        if !self.how.same_base() {
            return None;
        }
        let mut t = Totals::default();
        for i in self.pr_files() {
            match self.files[i].lines {
                Lines::Counted {
                    additions,
                    deletions,
                } => {
                    t.additions += additions;
                    t.deletions += deletions;
                }
                Lines::NotCounted if !self.files[i].dir => return None,
                _ => t.not_counted += 1,
            }
        }
        Some(t)
    }
}

/// What the PR's files add up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub additions: u64,
    pub deletions: u64,
    /// Paths with no count.
    pub not_counted: usize,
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
    pub a: String,
    pub b: String,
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
    id: &ngt_proto::PrId,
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
        a: a.to_owned(),
        b: b.to_owned(),
    };
    let compare = provider.compare_versions(&ask, started).await?;
    if compare.a != a || compare.b != b {
        return Err(Error::Internal("the compare is for other versions".into()));
    }
    cache.record_version_compare(id.clone(), compare).await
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
    id: &ngt_proto::PrId,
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
    let bytes: u64 = blobs
        .values()
        .map(|b| match b {
            Fetched::Blob(crate::diff::Blob::Text(t)) => t.len() as u64,
            Fetched::Blob(crate::diff::Blob::TooLarge) => TRUNCATED_BLOB_BYTES,
            // Not counted, but GitHub sent the text all the same.
            Fetched::NotUtf8 { bytes } => *bytes,
            _ => 0,
        })
        .sum();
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
        }
    }

    /// Only a rewritten history is counted by ngt; totals come only when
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
                not_counted: 1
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
        assert!(moved.to_count().is_empty());
        assert_eq!(moved.totals(), None, "no numbers after a new base");
        assert_eq!(
            moved.pr_files().collect::<Vec<_>>(),
            [0, 2],
            "not known stays"
        );
        assert_eq!(moved.base_files().collect::<Vec<_>>(), [1]);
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
            assert_eq!(Lines::from_columns(a, d, l.no_count()), Some(l));
        }
        assert_eq!(Lines::from_columns(Some(1), None, None), None);
        assert_eq!(Lines::from_columns(None, None, Some("huge")), None);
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
