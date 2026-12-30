//! The PR's own change to one file across a rebase (NEX-247): a patch of
//! patches, as `git range-diff` shows two versions of a commit.
//!
//! Founder decision (2026-10-27): after a new base the diff of the two
//! heads mixes the base's work into the PR's. So each version's change is
//! read on its own, against its own merge base: patch A (`merge_base_a →
//! a`) and patch B (`merge_base_b → b`), as GitHub's compare of each merge
//! base and its head sends them (review of #294: GitHub's counts and
//! renames, the numbers the compare's row shows). The two patches are
//! then diffed as lists of patch lines, each line its mark and its text.
//! Each line of the result says what happened to it: kept in both
//! changes, new in B's change, or dropped from A's change; and inside it,
//! what it is in its patch (added, removed, context, a hunk's start).
//!
//! As `git range-diff` does:
//! - A hunk's start compares without its numbers (a new base moves the
//!   lines of the file, and the change stays the same), with GitHub's
//!   section text (git's function name).
//! - The lines around a change (three a side) show; the rest fold into
//!   the hunk rows, which say how many lines both changes keep.
//! - A context line of a patch is the base's text near the PR's lines.
//!   When the base changed it, it shows as dropped and new, marked as
//!   context inside. The counts never hold such lines: they are each
//!   patch's own additions and deletions, as GitHub counts them.
//!
//! Line numbers: each line keeps its number in its version's diff: a
//! removed line its number at that version's merge base, any other line
//! its number at that version's head. The older version's numbers show on
//! the left, the newer version's on the right.
//!
//! Syntax colour comes after, from the file's blobs at the four commits:
//! a blob GitHub does not give leaves the lines plain, never changes them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::diff::rows::{DiffRows, Inner, LineRow, Row};
use crate::diff::{
    Blob, DiffLine, FileDiff, FileStatus, Hunk, LineKind, PrDiff, WORD_DIFF_BUDGET, pairs,
};
use crate::text::{hidden_chars, shown_code};
use crate::xray::compare::{Compare, CompareFile, Lines, Own, OwnChange, OwnFile, Size};
use crate::xray::version_diff::{BlobAt, CONTEXT, ColourJob, Fetched, Kind, VersionDiff, compact};
use crate::{Error, Result};

/// One line of a patch: what it is inside the patch, its text without
/// the mark (for a hunk's start, its section text), and its number in
/// that version's diff (`None` for a hunk's start and git's newline
/// note).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchLine {
    pub inner: Inner,
    pub text: String,
    pub line: Option<u32>,
}

impl PatchLine {
    /// The line as its patch writes it, without a hunk's numbers: what
    /// two patches compare (`git range-diff` drops the numbers too).
    pub fn raw(&self) -> String {
        let mark = match self.inner {
            Inner::Context => " ",
            Inner::Added => "+",
            Inner::Removed => "-",
            Inner::NoNewline => "",
            Inner::Hunk if self.text.is_empty() => return "@@".to_owned(),
            Inner::Hunk => return format!("@@ {}", self.text),
        };
        format!("{mark}{}", self.text)
    }
}

/// A hunk header's section text: what follows its second `@@`.
fn section(header: &str) -> String {
    header
        .strip_prefix("@@ ")
        .and_then(|r| r.split_once(" @@"))
        .map_or(String::new(), |(_, rest)| rest.trim_start().to_owned())
}

/// The lines of a patch, a hunk's start first in each hunk.
fn patch_lines(hunks: &[Hunk]) -> Vec<PatchLine> {
    let mut out = Vec::new();
    for h in hunks {
        out.push(PatchLine {
            inner: Inner::Hunk,
            text: section(&h.header),
            line: None,
        });
        for l in &h.lines {
            let (inner, line) = match l.kind {
                LineKind::Context => (Inner::Context, l.new),
                LineKind::Added => (Inner::Added, l.new),
                LineKind::Removed => (Inner::Removed, l.old),
                LineKind::NoNewline => (Inner::NoNewline, None),
            };
            out.push(PatchLine {
                inner,
                text: l.text.clone(),
                line,
            });
        }
    }
    out
}

/// One line of the patch of patches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OuterLine {
    /// Kept in both changes (`Context`), new in B's change (`Added`), or
    /// dropped from A's change (`Removed`).
    pub outer: LineKind,
    /// The patch line: B's for a kept or new line, A's for a dropped one.
    pub line: PatchLine,
    /// Its number in A's diff and in B's.
    pub a_line: Option<u32>,
    pub b_line: Option<u32>,
}

/// The lines around one place where the two changes differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OuterHunk {
    /// Patch lines both changes keep, folded before it.
    pub kept_before: usize,
    pub lines: Vec<OuterLine>,
}

/// A patch of patches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interdiff {
    /// Empty when both changes are the same.
    pub hunks: Vec<OuterHunk>,
    /// Patch lines both changes keep, folded after the last hunk (all of
    /// them when there is none).
    pub kept_after: usize,
}

impl Interdiff {
    /// As `git range-diff` writes it: per line the outer mark, then the
    /// patch line with its own mark; a hunk row per place.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for h in &self.hunks {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&hunk_row(h.kept_before));
            for l in &h.lines {
                out.push('\n');
                out.push(match l.outer {
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                    _ => ' ',
                });
                out.push_str(&l.line.raw());
            }
        }
        out
    }
}

/// A hunk row: how many patch lines both changes keep above it. It always
/// says something, so it never reads as a patch's own `@@` line (review of
/// #294). A first place at the start of both patches says so, never "0
/// lines kept" (NEX-346).
fn hunk_row(kept: usize) -> String {
    match kept {
        0 => "@@ from the start of both changes @@".to_owned(),
        1 => "@@ 1 line kept in both changes @@".to_owned(),
        n => format!("@@ {n} lines kept in both changes @@"),
    }
}

/// Patch lines of `lines[from..to]` that are lines (not a hunk's start).
fn lines_in(lines: &[PatchLine], from: usize, to: usize) -> usize {
    lines[from..to]
        .iter()
        .filter(|l| l.inner != Inner::Hunk)
        .count()
}

/// The patch of patches of one file: A's change against B's, each its
/// hunks (no hunks: the version does not change the file). `None` when
/// the diff takes longer than `deadline`: a cut diff is not the smallest.
pub fn interdiff(a: &[Hunk], b: &[Hunk], deadline: Duration) -> Option<Interdiff> {
    interdiff_within(a, b, Some(deadline))
}

/// `interdiff` with an optional deadline; `None`: no limit.
fn interdiff_within(a: &[Hunk], b: &[Hunk], deadline: Option<Duration>) -> Option<Interdiff> {
    use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};
    let la = patch_lines(a);
    let lb = patch_lines(b);
    let ka: Vec<String> = la.iter().map(PatchLine::raw).collect();
    let kb: Vec<String> = lb.iter().map(PatchLine::raw).collect();
    let ra: Vec<&str> = ka.iter().map(String::as_str).collect();
    let rb: Vec<&str> = kb.iter().map(String::as_str).collect();
    let start = Instant::now();
    let end = deadline.map(|d| start + d);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &ra, &rb, end);
    if deadline.is_some_and(|d| start.elapsed() >= d) {
        return None;
    }
    let ops = compact(&ra, &rb, &ops);
    let mut out = Interdiff {
        hunks: Vec::new(),
        kept_after: 0,
    };
    let mut shown_to = 0;
    for group in group_diff_ops(ops, CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let mut h = OuterHunk {
            kept_before: lines_in(&la, shown_to, first.old_range().start),
            lines: Vec::new(),
        };
        shown_to = last.old_range().end;
        let dropped = |h: &mut OuterHunk, from: usize, len: usize| {
            for l in &la[from..from + len] {
                h.lines.push(OuterLine {
                    outer: LineKind::Removed,
                    line: l.clone(),
                    a_line: l.line,
                    b_line: None,
                });
            }
        };
        let new = |h: &mut OuterHunk, from: usize, len: usize| {
            for l in &lb[from..from + len] {
                h.lines.push(OuterLine {
                    outer: LineKind::Added,
                    line: l.clone(),
                    a_line: None,
                    b_line: l.line,
                });
            }
        };
        for op in group {
            match op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for k in 0..len {
                        h.lines.push(OuterLine {
                            outer: LineKind::Context,
                            line: lb[new_index + k].clone(),
                            a_line: la[old_index + k].line,
                            b_line: lb[new_index + k].line,
                        });
                    }
                }
                DiffOp::Delete {
                    old_index, old_len, ..
                } => dropped(&mut h, old_index, old_len),
                DiffOp::Insert {
                    new_index, new_len, ..
                } => new(&mut h, new_index, new_len),
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    dropped(&mut h, old_index, old_len);
                    new(&mut h, new_index, new_len);
                }
            }
        }
        out.hunks.push(h);
    }
    out.kept_after = lines_in(&la, shown_to, la.len());
    Some(out)
}

/// The rows of a patch of patches under its file's header: a hunk row
/// per place, its lines with word changes between a dropped and a new
/// line, and a note for the lines folded after the last place. Each
/// line's text starts with its patch's mark.
pub fn rows_of(d: &Interdiff) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut words = WORD_DIFF_BUDGET;
    for h in &d.hunks {
        rows.push(Row::Hunk(hunk_row(h.kept_before)));
        let raws: Vec<String> = h.lines.iter().map(|l| l.line.raw()).collect();
        let shown: Vec<String> = raws.iter().map(|r| shown_code(r)).collect();
        // Word changes pair a dropped line with a new one (NEX-47).
        let kinds: Vec<DiffLine> = h
            .lines
            .iter()
            .map(|l| DiffLine {
                kind: l.outer,
                old: l.a_line,
                new: l.b_line,
                text: String::new(),
            })
            .collect();
        let mut changed = vec![Vec::new(); h.lines.len()];
        for p in pairs(&kinds, &shown, &mut words) {
            changed[p.removed] = p.old;
            changed[p.added] = p.new;
        }
        for (((l, raw), text), changed) in h.lines.iter().zip(raws).zip(shown).zip(changed) {
            rows.push(Row::Line(LineRow {
                kind: l.outer,
                old: l.a_line,
                new: l.b_line,
                text,
                changed,
                hidden_chars: hidden_chars(&l.line.text, l.line.line == Some(1)),
                raw,
                inner: Some(l.line.inner),
                space_only: false,
                moved: None,
            }));
        }
    }
    if d.kept_after > 0 {
        let lines = if d.kept_after == 1 { "line" } else { "lines" };
        rows.push(Row::Note(format!(
            "{} more {lines} kept in both changes",
            d.kept_after
        )));
    }
    rows
}

/// One version's own change to the file, as GitHub listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    /// Its hunks; none: the version does not change the file (or only
    /// renames it).
    Hunks(Vec<Hunk>),
    /// GitHub sends no patch (a binary, or a diff too large to show).
    NotSent,
    /// GitHub's patch does not parse: why.
    Bad(String),
}

/// Version `which`'s own change to the file from its list (`own`, `f`:
/// its entry, paired by path or rename), and its size. `Err`: the list was
/// cut, and the file may be beyond it.
pub fn patch_of(
    own: &OwnChange,
    f: Option<&OwnFile>,
    which: &str,
) -> Result<(Patch, Option<Size>, Option<OwnFile>)> {
    let Some(f) = f else {
        if own.complete {
            return Ok((Patch::Hunks(Vec::new()), Some(Size::default()), None));
        }
        return Err(Error::NotFound {
            what: format!(
                "the file in GitHub's list of the {which} version's own change (GitHub lists at most 300 files)"
            ),
        });
    };
    let size = match f.lines {
        Lines::Counted {
            additions,
            deletions,
        } => Some(Size {
            additions,
            deletions,
        }),
        _ => None,
    };
    let patch = match &f.patch {
        Some(p) => match crate::diff::parse_patch(p) {
            Ok(h) => Patch::Hunks(h),
            Err(e) => Patch::Bad(e),
        },
        // A rename or a copy known to have no change. Any other file with
        // no patch (a binary, a diff too large to show, even with counts:
        // review of #294) has no lines to show, never "no change".
        None if matches!(f.status, FileStatus::Renamed | FileStatus::Copied)
            && size == Some(Size::default()) =>
        {
            Patch::Hunks(Vec::new())
        }
        None => Patch::NotSent,
    };
    Ok((patch, size, Some(f.clone())))
}

/// Why a patch of patches has no lines to show, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoLines {
    pub note: String,
    /// GitHub's sizes of the two changes are still true.
    pub sizes_hold: bool,
}

/// The patch of patches of one file from each version's own change, or
/// why it has no lines. Slow for big patches: never on the UI loop.
pub fn compared(
    a_patch: &Patch,
    b_patch: &Patch,
    deadline: Duration,
) -> std::result::Result<Interdiff, NoLines> {
    let no_lines = |note: String, sizes_hold| NoLines { note, sizes_hold };
    let mut hunks: Vec<&[Hunk]> = Vec::with_capacity(2);
    for (p, which) in [(a_patch, "older"), (b_patch, "newer")] {
        match p {
            Patch::Hunks(h) => hunks.push(h),
            // GitHub's counts stay: they are true without the lines.
            Patch::NotSent => {
                return Err(no_lines(
                    format!(
                        "GitHub sends no patch of this file at the {which} version (a binary, or a diff too large to show): no line view"
                    ),
                    true,
                ));
            }
            Patch::Bad(e) => {
                return Err(no_lines(
                    format!("cannot show GitHub's patch of the {which} version: {e}"),
                    false,
                ));
            }
        }
    }
    let Some(d) = interdiff(hunks[0], hunks[1], deadline) else {
        return Err(no_lines(
            format!("too slow to diff (more than {} s)", deadline.as_secs()),
            true,
        ));
    };
    if d.hunks.is_empty() {
        let note = if hunks[0].is_empty() && hunks[1].is_empty() {
            "the PR's own change to this file has no lines in either version"
        } else {
            "the PR's own change to this file is the same in both versions"
        };
        return Err(no_lines(note.to_owned(), true));
    }
    Ok(d)
}

/// Build the patch of patches of compared file `f` from each version's
/// own change (`a_patch`, `b_patch`, and their sizes), and what colours it
/// later from the file's texts at the four commits (`texts`: the older
/// merge base, the older head, the newer merge base, the newer head;
/// `None`: not read, so no colour). Slow for big patches: never on the UI
/// loop.
#[allow(clippy::too_many_arguments)]
pub fn build(
    f: &CompareFile,
    a: &str,
    b: &str,
    (a_patch, a_size): (&Patch, Option<Size>),
    (b_patch, b_size): (&Patch, Option<Size>),
    texts: [Option<String>; 4],
    fetched_at_ms: i64,
    deadline: Duration,
) -> (VersionDiff, Option<ColourJob>) {
    let own = a_size.zip(b_size).map(|(was, now)| Own { now, was });
    let file = |patch: Option<String>| FileDiff {
        path: f.path.clone(),
        previous_path: f.previous_path.clone(),
        status: f.status.clone(),
        additions: own.map_or(0, |o| o.now.additions),
        deletions: own.map_or(0, |o| o.now.deletions),
        patch,
        blob_oid: f.b_blob.clone(),
    };
    let diff = |file: FileDiff| PrDiff {
        head_oid: b.to_owned(),
        base_oid: a.to_owned(),
        base_ref: None,
        files: vec![file],
        files_total: 1,
        fetched_at_ms,
        blob_oids_known: true,
    };
    let noted = |note: String, own: Option<Own>| {
        let rows = DiffRows::with_rows(diff(file(None)), vec![vec![Row::Note(note)]]);
        (
            VersionDiff {
                rows: Arc::new(rows),
                text: None,
                kind: Kind::Changes { own },
                colour_error: None,
            },
            None,
        )
    };
    let d = match compared(a_patch, b_patch, deadline) {
        Ok(d) => d,
        Err(NoLines { note, sizes_hold }) => {
            return noted(note, own.filter(|_| sizes_hold));
        }
    };
    let rows = Arc::new(DiffRows::with_rows(
        diff(file(Some(d.text()))),
        vec![rows_of(&d)],
    ));
    // Each line row's text and line, for its colour.
    let mut from = Vec::new();
    for (at, r) in rows.rows.iter().enumerate() {
        let Row::Line(l) = r else { continue };
        let Some(inner) = l.inner else { continue };
        let removed = inner == Inner::Removed;
        let (k, n) = match (l.kind, removed) {
            (LineKind::Removed, true) => (0, l.old),
            (LineKind::Removed, false) => (1, l.old),
            (_, true) => (2, l.new),
            (_, false) => (3, l.new),
        };
        if let (Some(n), Inner::Context | Inner::Added | Inner::Removed) = (n, inner) {
            from.push((at, k, n));
        }
    }
    let job = ColourJob::changes(rows.clone(), &f.path, texts, from);
    (
        VersionDiff {
            rows,
            text: None,
            kind: Kind::Changes { own },
            colour_error: None,
        },
        Some(job),
    )
}

/// The file at each merge base and head (`ma`, `a`, `mb`, `b`), for
/// colour: known absent from GitHub's kind of change; a removed file's
/// blob is its merge base's. `None`: the version does not change the
/// file (`fa`, `fb`: its entry in each version's own change), so no
/// line comes from it.
fn sides(
    ma: &str,
    mb: &str,
    a: &str,
    b: &str,
    fa: Option<&OwnFile>,
    fb: Option<&OwnFile>,
) -> [Option<BlobAt>; 4] {
    let of = |e: Option<&OwnFile>, base: &str, head: &str| -> [Option<BlobAt>; 2] {
        let Some(e) = e else { return [None, None] };
        let at = |oid: Option<String>, commit: &str, path: &str| {
            Some(BlobAt {
                oid,
                commit: commit.to_owned(),
                path: path.to_owned(),
            })
        };
        let base_path = e.previous_path.as_deref().unwrap_or(&e.path);
        match e.status {
            FileStatus::Added => [None, at(e.blob.clone(), head, &e.path)],
            FileStatus::Removed => [at(e.blob.clone(), base, base_path), None],
            _ => [at(None, base, base_path), at(e.blob.clone(), head, &e.path)],
        }
    };
    let [s0, s1] = of(fa, ma, a);
    let [s2, s3] = of(fb, mb, b);
    [s0, s1, s2, s3]
}

/// The blobs `read` reads for compared file `f` after a new base, for
/// colour (stored ones too; NEX-365: a whole compare reads them ahead).
/// None when its own changes say why it has none.
pub fn blobs_of(
    compare: &Compare,
    f: &CompareFile,
    own_a: &OwnChange,
    own_b: &OwnChange,
) -> Vec<BlobAt> {
    let (Some(ma), Some(mb)) = (&compare.a_base, &compare.b_base) else {
        return Vec::new();
    };
    let pairs = crate::xray::compare::own_pairs(own_a, own_b);
    let pair = pairs.iter().find(|p| p.path == f.path);
    let (Ok((.., fa)), Ok((.., fb))) = (
        patch_of(own_a, pair.and_then(|p| p.a), "older"),
        patch_of(own_b, pair.and_then(|p| p.b), "newer"),
    ) else {
        return Vec::new();
    };
    let mut out: Vec<BlobAt> = Vec::new();
    for at in sides(ma, mb, &compare.a, &compare.b, fa.as_ref(), fb.as_ref())
        .into_iter()
        .flatten()
    {
        if !out.contains(&at) {
            out.push(at);
        }
    }
    out
}

/// The patch of patches of compared file `f` between versions `a` and
/// `b` of PR `id` after a new base (`compare`), from each version's own
/// change (`own_a`, `own_b`: GitHub's compare of its merge base and its
/// head), then the file's blobs for syntax colour (stored ones from the
/// cache, the rest in one query). Stores nothing. Also returns the blob
/// text read from the host (NEX-347: the whole compare's budget).
#[allow(clippy::too_many_arguments)]
pub async fn read<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    compare: &Compare,
    f: CompareFile,
    own_a: &OwnChange,
    own_b: &OwnChange,
    ahead: &crate::xray::version_diff::Ahead,
    clock: crate::session::Clock,
) -> Result<(VersionDiff, Option<ColourJob>, u64)> {
    // `version_diff::no_lines` refused the files with no line diff.
    let (Some(ma), Some(mb)) = (&compare.a_base, &compare.b_base) else {
        return Err(Error::Internal(
            "a compare after a new base without its merge bases".into(),
        ));
    };
    let provider = provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
    let (a, b) = (compare.a.as_str(), compare.b.as_str());
    let started = clock();
    // Each version's entry, paired as the compare pairs them (by path or
    // rename).
    let pairs = crate::xray::compare::own_pairs(own_a, own_b);
    let pair = pairs.iter().find(|p| p.path == f.path);
    let (a_patch, a_size, fa) = patch_of(own_a, pair.and_then(|p| p.a), "older")?;
    let (b_patch, b_size, fb) = patch_of(own_b, pair.and_then(|p| p.b), "newer")?;
    let wanted = sides(ma, mb, a, b, fa.as_ref(), fb.as_ref());
    let oids: Vec<String> = wanted
        .iter()
        .flatten()
        .filter_map(|s| s.oid.clone())
        .collect();
    // The texts only colour the lines: a failed read leaves them plain,
    // and says why (review of #294).
    let (texts, colour_error) = match colour_texts(
        provider,
        cache,
        id,
        &wanted,
        oids,
        ahead,
        [fa.is_some(), fa.is_some(), fb.is_some(), fb.is_some()],
        clock,
    )
    .await
    {
        Ok(read) => (read, None),
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "reading a file for syntax colour failed: {}",
                e.log_text()
            );
            ((Default::default(), 0), Some(e.to_string()))
        }
    };
    let (texts, bytes) = texts;
    let (a, b) = (a.to_owned(), b.to_owned());
    let (mut diff, job) = tokio::task::spawn_blocking(move || {
        build(
            &f,
            &a,
            &b,
            (&a_patch, a_size),
            (&b_patch, b_size),
            texts,
            started,
            crate::xray::version_diff::DIFF_DEADLINE,
        )
    })
    .await
    .map_err(|e| Error::stopped("the diff worker", &e))?;
    diff.colour_error = colour_error;
    Ok((diff, job, bytes))
}

/// The file's texts at the four commits (`wanted`), for syntax colour:
/// stored blobs from the cache, the rest from the host in one query. A
/// side with no blob to read is empty when its version changes the file
/// (`changes`: the change added or removed it), else not needed; a blob
/// the host does not give as text is not known. Also returns the blob
/// text read from the host.
#[allow(clippy::too_many_arguments)]
async fn colour_texts<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    wanted: &[Option<BlobAt>; 4],
    oids: Vec<String>,
    ahead: &crate::xray::version_diff::Ahead,
    changes: [bool; 4],
    clock: crate::session::Clock,
) -> Result<([Option<String>; 4], u64)> {
    let stored = cache.get_blobs(oids).await?;
    let stored_of = |at: &BlobAt| -> Option<Blob> {
        let oid = at.oid.as_ref()?;
        stored
            .iter()
            .find(|(s, _)| s == oid)
            .map(|(_, b)| b.clone())
    };
    // Both heads first, then both merge bases.
    let mut missing: Vec<BlobAt> = Vec::new();
    for at in [1, 3, 0, 2].into_iter().filter_map(|k| wanted[k].as_ref()) {
        if stored_of(at).is_none() && !ahead.contains_key(at) && !missing.contains(at) {
            missing.push(at.clone());
        }
    }
    let read: Vec<Fetched> = if missing.is_empty() {
        Vec::new()
    } else {
        let name = cache
            .get_pr(id.clone())
            .await?
            .map(|pr| pr.summary.pr_ref.full_name)
            .ok_or_else(|| Error::NotFound {
                what: "the PR in the cache".into(),
            })?;
        crate::events::not_held(cache, clock).await?;
        let read = provider.blobs_at(&name, &missing).await?;
        if read.len() != missing.len() {
            return Err(Error::Internal("the host answered for other blobs".into()));
        }
        read
    };
    // A side GitHub gives no text for leaves its lines plain: a missing
    // blob is not known, never an empty file.
    let text_of = |at: &Option<BlobAt>, absent_known: bool| -> Option<String> {
        let Some(at) = at else {
            return absent_known.then(String::new);
        };
        let blob = match stored_of(at) {
            Some(b) => b,
            None => {
                let fetched = match ahead.get(at) {
                    Some(f) => f,
                    None => &read[missing.iter().position(|m| m == at)?],
                };
                match fetched {
                    Fetched::Blob(b) => b.clone(),
                    _ => return None,
                }
            }
        };
        match blob {
            Blob::Text(t) => Some(t),
            _ => None,
        }
    };
    let bytes = read.iter().map(crate::xray::compare::fetched_bytes).sum();
    Ok((
        std::array::from_fn(|k| text_of(&wanted[k], changes[k])),
        bytes,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    fn lines(n: usize, f: impl Fn(usize) -> String) -> String {
        (1..=n).map(|i| format!("{}\n", f(i))).collect()
    }

    /// Lines 1..=40 of a file, `line i` each.
    fn base() -> String {
        lines(40, |i| format!("line {i}"))
    }

    /// A change's hunks, as `git diff` writes them.
    fn change(old: &str, new: &str) -> Vec<Hunk> {
        crate::xray::version_diff::hunks(old, new, LONG)
            .unwrap()
            .hunks
    }

    fn of(a_base: &str, a: &str, b_base: &str, b: &str) -> Interdiff {
        interdiff(&change(a_base, a), &change(b_base, b), LONG).unwrap()
    }

    fn outer(d: &Interdiff) -> Vec<(char, String)> {
        d.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .map(|l| {
                let mark = match l.outer {
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                    _ => ' ',
                };
                (mark, l.line.raw())
            })
            .collect()
    }

    fn changed(d: &Interdiff) -> Vec<(char, String)> {
        outer(d).into_iter().filter(|(m, _)| *m != ' ').collect()
    }

    fn pair(m: char, s: &str) -> (char, String) {
        (m, s.to_owned())
    }

    /// The same change in both versions: nothing differs, every patch
    /// line is kept.
    #[test]
    fn identical_changes_keep_every_line() {
        let a = base().replace("line 20\n", "line twenty\n");
        let d = of(&base(), &a, &base(), &a);
        assert!(d.hunks.is_empty());
        // Three lines of context a side, the removed and the added line.
        assert_eq!(d.kept_after, 8);
    }

    /// The same change on a base that moved its lines (twenty lines added
    /// at the top): the hunk's numbers differ, the change does not.
    #[test]
    fn a_moved_base_keeps_the_same_change() {
        let a = base().replace("line 20\n", "line twenty\n");
        let top = lines(20, |i| format!("new {i}"));
        let d = of(
            &base(),
            &a,
            &format!("{top}{}", base()),
            &format!("{top}{a}"),
        );
        assert!(d.hunks.is_empty(), "{:?}", d.text());
    }

    /// A hunk's start compares with its section text (git's function
    /// name), as `git range-diff` does; never with its numbers.
    #[test]
    fn a_hunk_start_compares_by_its_section() {
        let parse = |p: &str| crate::diff::parse_patch(p).unwrap();
        let a = parse("@@ -10,2 +10,2 @@ fn load() {\n x\n-y\n+z");
        let b = parse("@@ -40,2 +40,2 @@ fn load() {\n x\n-y\n+z");
        assert!(interdiff(&a, &b, LONG).unwrap().hunks.is_empty());
        let moved = parse("@@ -40,2 +40,2 @@ fn save() {\n x\n-y\n+z");
        assert_eq!(
            changed(&interdiff(&a, &moved, LONG).unwrap()),
            [pair('-', "@@ fn load() {"), pair('+', "@@ fn save() {")]
        );
    }

    /// B adds a hunk A did not have: its lines are new, A's hunk is kept.
    #[test]
    fn an_added_hunk_is_new() {
        let a = base().replace("line 5\n", "line five\n");
        let b = a.replace("line 30\n", "line thirty\n");
        let d = of(&base(), &a, &base(), &b);
        assert_eq!(
            changed(&d),
            [
                pair('+', "@@"),
                pair('+', " line 27"),
                pair('+', " line 28"),
                pair('+', " line 29"),
                pair('+', "-line 30"),
                pair('+', "+line thirty"),
                pair('+', " line 31"),
                pair('+', " line 32"),
                pair('+', " line 33"),
            ]
        );
        // Three kept lines before the place, A's hunk folded above them.
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.hunks[0].kept_before, 5);
    }

    /// A drops a hunk B no longer has (the new base took it): its lines
    /// are dropped.
    #[test]
    fn a_dropped_hunk_is_dropped() {
        let b = base().replace("line 5\n", "line five\n");
        let a = b.replace("line 30\n", "line thirty\n");
        let d = of(&base(), &a, &base(), &b);
        let marks: Vec<char> = changed(&d).iter().map(|(m, _)| *m).collect();
        assert!(marks.iter().all(|m| *m == '-'), "{marks:?}");
        assert!(changed(&d).contains(&pair('-', "+line thirty")));
    }

    /// A line the author wrote differently inside one hunk: A's line is
    /// dropped, B's is new, and the rest of the hunk is kept around them.
    /// The hunk row counts the kept lines above, also none.
    #[test]
    fn a_changed_line_inside_a_hunk() {
        let a = base().replace("line 20\n", "let x = 1;\n");
        let b = base().replace("line 20\n", "let x = 2;\n");
        let d = of(&base(), &a, &base(), &b);
        assert_eq!(
            outer(&d),
            [
                pair(' ', " line 18"),
                pair(' ', " line 19"),
                pair(' ', "-line 20"),
                pair('-', "+let x = 1;"),
                pair('+', "+let x = 2;"),
                pair(' ', " line 21"),
                pair(' ', " line 22"),
                pair(' ', " line 23"),
            ]
        );
        // Each line keeps its number in its own version's diff.
        let line = |m: LineKind| {
            d.hunks[0]
                .lines
                .iter()
                .find(|l| l.outer == m)
                .map(|l| (l.a_line, l.b_line))
        };
        assert_eq!(line(LineKind::Removed), Some((Some(20), None)));
        assert_eq!(line(LineKind::Added), Some((None, Some(20))));
        assert_eq!(
            d.text(),
            "@@ 1 line kept in both changes @@\n  line 18\n  line 19\n -line 20\n-+let x = 1;\n++let x = 2;\n  line 21\n  line 22\n  line 23"
        );
        // Changed at the first patch line: the row still counts (review
        // of #294: never a bare `@@` like a patch's own).
        let d = of("", "a\n", "", "b\n");
        assert!(
            d.text()
                .starts_with("@@ from the start of both changes @@\n")
        );
    }

    /// A base that changed a line next to the PR's: the context line is
    /// dropped and new, marked as context inside.
    #[test]
    fn a_base_change_next_to_the_pr_shows_as_context() {
        let a = base().replace("line 20\n", "pr line\n");
        let b_base = base().replace("line 18\n", "base line\n");
        let b = b_base.replace("line 20\n", "pr line\n");
        let d = of(&base(), &a, &b_base, &b);
        assert_eq!(
            changed(&d),
            [pair('-', " line 18"), pair('+', " base line")]
        );
    }

    /// A file the PR adds in one version only: the other change is empty,
    /// so every line of it is new; no newline at the end is noted.
    #[test]
    fn an_added_file_and_a_missing_newline() {
        let d = of("", "", "", "one\ntwo");
        assert_eq!(
            outer(&d),
            [
                pair('+', "@@"),
                pair('+', "+one"),
                pair('+', "+two"),
                pair('+', "\\ No newline at end of file"),
            ]
        );
    }

    /// A diff past its deadline gives nothing, never a cut one (review of
    /// #294: a deadline the diff does start under, so the check after it
    /// is what fails).
    #[test]
    fn a_slow_interdiff_gives_nothing() {
        // Two added files of 3,000 lines that share none: every patch line
        // differs.
        let a = change("", &lines(3_000, |i| format!("a{i}")));
        let b = change("", &lines(3_000, |i| format!("b{i}")));
        assert_eq!(interdiff(&a, &b, Duration::from_millis(1)), None);
        // With no limit the same diff completes. No time limit here: 30 s
        // failed under heavy load (NEX-366).
        assert!(interdiff_within(&a, &b, None).is_some());
    }

    fn compared() -> CompareFile {
        CompareFile {
            path: "src/x.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines: Lines::NotCounted,
            from_base: Some(false),
        }
    }

    fn size(additions: u64, deletions: u64) -> Option<Size> {
        Some(Size {
            additions,
            deletions,
        })
    }

    fn built(
        a: (&Patch, Option<Size>),
        b: (&Patch, Option<Size>),
        texts: [Option<String>; 4],
        deadline: Duration,
    ) -> (VersionDiff, Option<ColourJob>) {
        build(
            &compared(),
            &"a".repeat(40),
            &"b".repeat(40),
            a,
            b,
            texts,
            1,
            deadline,
        )
    }

    fn note(d: &VersionDiff) -> Option<String> {
        d.rows.rows.iter().find_map(|r| match r {
            Row::Note(n) => Some(n.clone()),
            _ => None,
        })
    }

    /// A version GitHub sends no patch for says which and why, with no
    /// counts; the same change says so, with GitHub's counts; too slow
    /// keeps them.
    #[test]
    fn changes_without_lines_say_why() {
        let one = Patch::Hunks(change("a\n", "b\n"));
        let (d, job) = built(
            (&Patch::NotSent, None),
            (&one, size(1, 1)),
            [None, None, None, None],
            LONG,
        );
        assert!(note(&d).is_some_and(|n| {
            n.starts_with("GitHub sends no patch of this file at the older version")
        }));
        assert_eq!(
            d.kind,
            Kind::Changes { own: None },
            "no count for the older"
        );
        assert!(job.is_none());
        // GitHub's counts of both versions stay with the note.
        let (d, _) = built(
            (&Patch::NotSent, size(6645, 3113)),
            (&one, size(1, 1)),
            [None, None, None, None],
            LONG,
        );
        assert!(matches!(d.kind, Kind::Changes { own: Some(o) } if o.was.additions == 6645));
        let (d, _) = built(
            (&one, size(1, 1)),
            (&Patch::Bad("bad hunk header".into()), size(1, 1)),
            [None, None, None, None],
            LONG,
        );
        assert!(note(&d).is_some_and(|n| n.contains("newer version: bad hunk header")));
        let (d, _) = built(
            (&one, size(1, 1)),
            (&one, size(1, 1)),
            [None, None, None, None],
            LONG,
        );
        assert_eq!(
            note(&d).as_deref(),
            Some("the PR's own change to this file is the same in both versions")
        );
        assert!(matches!(d.kind, Kind::Changes { own: Some(o) } if o.now.additions == 1));
        let other = Patch::Hunks(change("a\n", "c\n"));
        let (d, _) = built(
            (&one, size(1, 1)),
            (&other, size(1, 1)),
            [None, None, None, None],
            Duration::ZERO,
        );
        assert!(note(&d).is_some_and(|n| n.starts_with("too slow")));
    }

    /// A list cut before the file: not known, never "no change"; a whole
    /// list without it: that version does not change the file. A rename
    /// with no change has no lines and keeps its count.
    #[test]
    fn a_change_comes_from_its_list() {
        let file = |path: &str, lines: Lines, patch: Option<&str>| OwnFile {
            path: path.into(),
            previous_path: Some("old.rs".into()),
            status: FileStatus::Renamed,
            blob: None,
            lines,
            patch: patch.map(String::from),
        };
        let mut own = OwnChange {
            files: vec![file(
                "x.rs",
                Lines::Counted {
                    additions: 0,
                    deletions: 0,
                },
                None,
            )],
            complete: true,
        };
        let (p, s, f) = patch_of(&own, own.file("x.rs"), "older").unwrap();
        assert_eq!((p, s), (Patch::Hunks(Vec::new()), size(0, 0)));
        assert!(f.is_some());
        let (p, s, f) = patch_of(&own, None, "older").unwrap();
        assert_eq!((p, s, f), (Patch::Hunks(Vec::new()), size(0, 0), None));
        own.complete = false;
        let e = patch_of(&own, None, "older").unwrap_err();
        assert!(e.to_string().contains("at most 300 files"), "{e}");
        own.files.push(file("bin.png", Lines::NotGiven, None));
        assert_eq!(
            patch_of(&own, own.file("bin.png"), "newer").unwrap().0,
            Patch::NotSent
        );
        // Review of #294: a file GitHub counts but sends no patch for (too
        // large: TypeScript 2407979 dom.generated.d.ts, +6645 −3113) has
        // no lines to show, never "no change"; its counts stay.
        let mut big = file(
            "dom.d.ts",
            Lines::Counted {
                additions: 6645,
                deletions: 3113,
            },
            None,
        );
        big.status = FileStatus::Modified;
        own.files.push(big);
        let (p, s, _) = patch_of(&own, own.file("dom.d.ts"), "newer").unwrap();
        assert_eq!((p, s), (Patch::NotSent, size(6645, 3113)));
    }

    /// The rows: a hunk row, each line with its patch's mark first, word
    /// changes between the dropped and the new line, GitHub's counts, and
    /// the colour of each line from the text it comes from. A text that
    /// does not hold a patch's line leaves the file plain.
    #[test]
    fn rows_carry_both_marks_and_their_colour() {
        let base = "fn a() {}\nfn b() {}\nfn c() {}\n";
        let a = base.replace("fn b() {}", "fn b() { one() }");
        let b = base.replace("fn b() {}", "fn b() { two() }");
        let (pa, pb) = (
            Patch::Hunks(change(base, &a)),
            Patch::Hunks(change(base, &b)),
        );
        let texts = || {
            [
                Some(base.to_owned()),
                Some(a.clone()),
                Some(base.to_owned()),
                Some(b.clone()),
            ]
        };
        let (d, job) = built((&pa, size(1, 1)), (&pb, size(1, 1)), texts(), LONG);
        let rows: Vec<&LineRow> = d
            .rows
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => Some(l),
                _ => None,
            })
            .collect();
        let dropped = rows.iter().find(|l| l.kind == LineKind::Removed).unwrap();
        assert_eq!(dropped.inner, Some(Inner::Added));
        assert_eq!(dropped.text, "+fn b() { one() }");
        assert!(!dropped.changed.is_empty(), "word changes");
        let file = &d.rows.diff.files[0];
        assert_eq!((file.additions, file.deletions), (1, 1));
        let painted = job.unwrap().run().painted.expect("Rust takes colour");
        let lines: Vec<usize> = (0..d.rows.rows.len())
            .filter(|&i| matches!(&d.rows.rows[i], Row::Line(l) if l.inner != Some(Inner::Hunk)))
            .collect();
        assert_eq!(painted.iter().map(|(at, _)| *at).collect::<Vec<_>>(), lines);
        // The mark takes no syntax colour.
        assert!(
            painted
                .iter()
                .all(|(_, p)| p.iter().all(|(start, _, _)| *start >= 1))
        );
        // A text that is not the one the patch came from: plain.
        let mut wrong = texts();
        wrong[3] = Some(base.replace("fn b() {}", "fn b() { three() }"));
        let (_, job) = built((&pa, size(1, 1)), (&pb, size(1, 1)), wrong, LONG);
        assert_eq!(job.unwrap().run().painted, None);
        // A text not read: plain too.
        let mut gone = texts();
        gone[1] = None;
        let (_, job) = built((&pa, size(1, 1)), (&pb, size(1, 1)), gone, LONG);
        assert_eq!(job.unwrap().run().painted, None);
    }
}
