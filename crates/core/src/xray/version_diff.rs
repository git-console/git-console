//! The line diff of one file between two versions of a PR (NEX-233,
//! part 3): each file of the whole compare's diff that Enter in the
//! compare view opens (NEX-347, `xray::compare_diff`).
//!
//! Founder decisions (2026-10-24): "files first, lines next"; line
//! counts and line diffs between blobs use `similar` (ADR 0021). Versions
//! that share a merge base get a line diff of the file: there every
//! changed line is the PR's work. After a rebase the diff of the two
//! heads mixes the new base's changes into the PR's, so gic shows the
//! PR's own change at each version instead, as a patch of patches
//! (NEX-247, `xray::interdiff`).
//!
//! How, by kind of compare:
//! - A plain push: GitHub's compare patch of the file, with GitHub's
//!   counts, so the diff and the compare's row show the same numbers.
//!   The compare of the two heads is read once for all files (`Owns`).
//!   Only the newer blob is read, for syntax colour and the lines around
//!   the hunks. A file GitHub sends no patch for (a binary, a diff too
//!   large to show) is diffed from both blobs, as below.
//! - An amend or a squash: GitHub has no patch of the two heads (its
//!   three-dot compare diffs from the merge base). Both blobs are read
//!   (stored ones from the cache, the rest in one query) and diffed with
//!   Myers over lines with their newlines, as the compare counts them
//!   (`compare::count_lines`), so the row and the diff agree. The runs
//!   of changes are then moved as git moves them (`compact`); a moved
//!   run keeps its counts. Myers in `similar` breaks ties unlike git's
//!   xdiff, so on larger edits the hunks and counts can differ from
//!   `git diff` (they equal `git diff --minimal` where checked).
//!
//! Hunks have three lines of context, as `git diff` writes them. The
//! diff view lays them out as it does a PR's diff: word changes, syntax
//! colour, hidden-character marks, and the lines around each hunk from
//! the newer text.

use std::time::{Duration, Instant};

use crate::diff::rows::{DiffRows, Row};
use crate::diff::{Blob, DiffLine, FileDiff, FileStatus, FileText, Hunk, LineKind, PrDiff};
use crate::syntax::LineColours;
use crate::xray::compare::{Compare, CompareFile, How, Lines, OwnChange};
use crate::{Error, Result};

/// A diff that takes longer is "too slow to diff": a diff cut by a
/// deadline is not the smallest, and its counts would differ from the
/// compare's. Longer than the counting deadline: the user waits for
/// this one.
pub const DIFF_DEADLINE: Duration = Duration::from_secs(3);

/// Unchanged lines around each change, as `git diff` shows.
pub const CONTEXT: usize = 3;

/// Where one side's blob is: its object ID when the compare names one
/// (a plain push's compare names only the newer blob), and its path at
/// its head, to find it without one or to tell a submodule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlobAt {
    pub oid: Option<String>,
    pub commit: String,
    pub path: String,
}

/// One side as the host gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    Blob(Blob),
    /// Text GitHub sent changed: its length is not the blob's size (a
    /// file in another encoding, sent with replacement characters).
    /// `bytes`: the length of the text it sent, which a read still pays
    /// for (NEX-244: compare counting's budget).
    NotUtf8 {
        bytes: u64,
    },
    /// A submodule: a commit of another repository, with no text.
    Submodule,
    /// The host has no such object.
    Missing,
}

/// GitHub's patch of one file of a plain push, with its counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub patch: String,
    pub additions: u64,
    pub deletions: u64,
}

/// One side of the file: absent (added or removed), or a blob to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    Absent,
    At(BlobAt),
}

/// The sides of compared file `f`: `a` and `b` are the two heads.
pub fn sides(f: &CompareFile, how: How, a: &str, b: &str) -> (Side, Side) {
    let side = |blob: &Option<String>, absent: bool, commit: &str, path: &str| {
        let at = |oid: Option<String>| {
            Side::At(BlobAt {
                oid,
                commit: commit.to_owned(),
                path: path.to_owned(),
            })
        };
        match blob {
            Some(oid) => at(Some(oid.clone())),
            None if absent => Side::Absent,
            // GitHub's compare of a push names only one blob of a file;
            // the other is found by its path.
            None if how == How::Pushed => at(None),
            // The tree walk names every object it found: none is absent.
            None => Side::Absent,
        }
    };
    let old_path = f.previous_path.as_deref().unwrap_or(&f.path);
    (
        side(&f.a_blob, f.status == FileStatus::Added, a, old_path),
        side(&f.b_blob, f.status == FileStatus::Removed, b, &f.path),
    )
}

/// A file's unified hunks and their counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unified {
    /// The hunks as `git diff` writes them, without the file header and
    /// without a newline at the end (as GitHub sends a patch).
    pub patch: String,
    pub additions: u64,
    pub deletions: u64,
}

/// The unified diff from `old` to `new`: Myers over lines with their
/// newlines, so a missing last newline is a change, as git counts it.
/// `None` when the diff takes longer than `deadline`.
pub fn unified(old: &str, new: &str, deadline: Duration) -> Option<Unified> {
    let h = hunks(old, new, deadline)?;
    let mut patch = String::new();
    for hunk in &h.hunks {
        if !patch.is_empty() {
            patch.push('\n');
        }
        patch.push_str(&hunk.header);
        for l in &hunk.lines {
            patch.push('\n');
            match l.kind {
                LineKind::Context => patch.push(' '),
                LineKind::Added => patch.push('+'),
                LineKind::Removed => patch.push('-'),
                LineKind::NoNewline => {}
            }
            patch.push_str(&l.text);
        }
    }
    Some(Unified {
        patch,
        additions: h.additions,
        deletions: h.deletions,
    })
}

/// A file's hunks, as `parse_patch` reads them, and their counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunks {
    pub hunks: Vec<Hunk>,
    pub additions: u64,
    pub deletions: u64,
}

/// The hunks of the diff from `old` to `new` (see `unified`), with the
/// numbers of their lines. `None` when the diff takes longer than
/// `deadline`.
pub fn hunks(old: &str, new: &str, deadline: Duration) -> Option<Hunks> {
    use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let start = Instant::now();
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(start + deadline));
    if start.elapsed() >= deadline {
        return None;
    }
    let ops = compact(&a, &b, &ops);
    let mut out = Hunks {
        hunks: Vec::new(),
        additions: 0,
        deletions: 0,
    };
    // A line without its newline, numbered from 1 on each side it is
    // on, and git's note when it had no newline.
    let number = |i: Option<usize>| i.and_then(|i| u32::try_from(i + 1).ok());
    let push = |lines: &mut Vec<DiffLine>,
                kind: LineKind,
                (old, new): (Option<usize>, Option<usize>),
                line: &str| {
        let (old, new) = (number(old), number(new));
        let text = line.strip_suffix('\n');
        lines.push(DiffLine {
            kind,
            old,
            new,
            text: text.unwrap_or(line).to_owned(),
        });
        if text.is_none() {
            lines.push(DiffLine {
                kind: LineKind::NoNewline,
                old: None,
                new: None,
                text: "\\ No newline at end of file".to_owned(),
            });
        }
    };
    for group in group_diff_ops(ops, CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old_range = first.old_range().start..last.old_range().end;
        let new_range = first.new_range().start..last.new_range().end;
        let header = format!(
            "@@ -{} +{} @@",
            range(old_range.start, old_range.len()),
            range(new_range.start, new_range.len())
        );
        let mut lines = Vec::new();
        for op in group {
            match op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for k in 0..len {
                        let at = (Some(old_index + k), Some(new_index + k));
                        push(&mut lines, LineKind::Context, at, a[old_index + k]);
                    }
                }
                DiffOp::Delete {
                    old_index, old_len, ..
                } => {
                    out.deletions += old_len as u64;
                    for (k, line) in a[old_index..old_index + old_len].iter().enumerate() {
                        let at = (Some(old_index + k), None);
                        push(&mut lines, LineKind::Removed, at, line);
                    }
                }
                DiffOp::Insert {
                    new_index, new_len, ..
                } => {
                    out.additions += new_len as u64;
                    for (k, line) in b[new_index..new_index + new_len].iter().enumerate() {
                        let at = (None, Some(new_index + k));
                        push(&mut lines, LineKind::Added, at, line);
                    }
                }
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    out.deletions += old_len as u64;
                    out.additions += new_len as u64;
                    for (k, line) in a[old_index..old_index + old_len].iter().enumerate() {
                        let at = (Some(old_index + k), None);
                        push(&mut lines, LineKind::Removed, at, line);
                    }
                    for (k, line) in b[new_index..new_index + new_len].iter().enumerate() {
                        let at = (None, Some(new_index + k));
                        push(&mut lines, LineKind::Added, at, line);
                    }
                }
            }
        }
        out.hunks.push(Hunk { header, lines });
    }
    Some(out)
}

/// Myers finds a smallest diff, but where a run of changes sits among
/// equal lines is a choice: a removed block that ends in `}` can keep the
/// first `}` or the last. git moves each run as `xdl_change_compact`
/// does (git's `xdiff/xdiffi.c`, with its default indent heuristic), so
/// the hunks a reviewer knows from GitHub come out the same. Moving a run
/// never changes the counts.
pub(crate) fn compact<'x>(
    a: &[&'x str],
    b: &[&'x str],
    ops: &[similar::DiffOp],
) -> Vec<similar::DiffOp> {
    use similar::DiffOp;
    let mut old = Changes::new(a);
    let mut new = Changes::new(b);
    for op in ops {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index, old_len, ..
            } => old.mark(old_index, old_len),
            DiffOp::Insert {
                new_index, new_len, ..
            } => new.mark(new_index, new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                old.mark(old_index, old_len);
                new.mark(new_index, new_len);
            }
        }
    }
    change_compact(&mut old, &new);
    change_compact(&mut new, &old);
    // The runs again as operations: lines unchanged on both sides pair
    // in order.
    let (n, m) = (a.len(), b.len());
    let (mut i, mut j) = (0, 0);
    let mut out: Vec<DiffOp> = Vec::new();
    while i < n || j < m {
        let (di, dj) = (old.run_from(i), new.run_from(j));
        if di == 0 && dj == 0 {
            match out.last_mut() {
                Some(DiffOp::Equal { len, .. }) => *len += 1,
                _ => out.push(DiffOp::Equal {
                    old_index: i,
                    new_index: j,
                    len: 1,
                }),
            }
            i += 1;
            j += 1;
            continue;
        }
        out.push(match (di, dj) {
            (_, 0) => DiffOp::Delete {
                old_index: i,
                old_len: di,
                new_index: j,
            },
            (0, _) => DiffOp::Insert {
                old_index: i,
                new_index: j,
                new_len: dj,
            },
            _ => DiffOp::Replace {
                old_index: i,
                old_len: di,
                new_index: j,
                new_len: dj,
            },
        });
        i += di;
        j += dj;
    }
    out
}

/// One side's lines and which of them changed (git's `rchg`), with an
/// unchanged line before the first and after the last.
struct Changes<'s, 'x> {
    lines: &'s [&'x str],
    changed: Vec<bool>,
}

impl<'s, 'x> Changes<'s, 'x> {
    fn new(lines: &'s [&'x str]) -> Self {
        Self {
            lines,
            changed: vec![false; lines.len() + 2],
        }
    }

    fn n(&self) -> i64 {
        self.lines.len() as i64
    }

    fn get(&self, i: i64) -> bool {
        self.changed[(i + 1) as usize]
    }

    fn set(&mut self, i: i64, v: bool) {
        self.changed[(i + 1) as usize] = v;
    }

    fn mark(&mut self, from: usize, len: usize) {
        for i in from..from + len {
            self.changed[i + 1] = true;
        }
    }

    /// Changed lines from `i` on.
    fn run_from(&self, i: usize) -> usize {
        (i..self.lines.len())
            .take_while(|&k| self.changed[k + 1])
            .count()
    }

    fn line(&self, i: i64) -> &'x str {
        self.lines[i as usize]
    }
}

/// A run of changed lines, `start..end` (git's `xdlgroup`).
#[derive(Clone, Copy)]
struct Group {
    start: i64,
    end: i64,
}

impl Group {
    fn first(c: &Changes<'_, '_>) -> Self {
        let mut end = 0;
        while c.get(end) {
            end += 1;
        }
        Self { start: 0, end }
    }

    /// To the next run; `false` at the end of the file.
    fn next(&mut self, c: &Changes<'_, '_>) -> bool {
        if self.end == c.n() {
            return false;
        }
        self.start = self.end + 1;
        self.end = self.start;
        while c.get(self.end) {
            self.end += 1;
        }
        true
    }

    fn previous(&mut self, c: &Changes<'_, '_>) -> bool {
        if self.start == 0 {
            return false;
        }
        self.end = self.start - 1;
        self.start = self.end;
        while c.get(self.start - 1) {
            self.start -= 1;
        }
        true
    }

    fn slide_down(&mut self, c: &mut Changes<'_, '_>) -> bool {
        if self.end < c.n() && c.line(self.start) == c.line(self.end) {
            c.set(self.start, false);
            c.set(self.end, true);
            self.start += 1;
            self.end += 1;
            while c.get(self.end) {
                self.end += 1;
            }
            true
        } else {
            false
        }
    }

    fn slide_up(&mut self, c: &mut Changes<'_, '_>) -> bool {
        if self.start > 0 && c.line(self.start - 1) == c.line(self.end - 1) {
            self.start -= 1;
            self.end -= 1;
            c.set(self.start, true);
            c.set(self.end, false);
            while c.get(self.start - 1) {
                self.start -= 1;
            }
            true
        } else {
            false
        }
    }
}

/// git's `xdl_change_compact` for side `c`, `other` being the other side.
/// The runs of both sides stay in step: run k of one side faces run k of
/// the other (an empty run where only one side changed).
fn change_compact(c: &mut Changes<'_, '_>, other: &Changes<'_, '_>) {
    const MAX_SLIDING: i64 = 100;
    let mut g = Group::first(c);
    let mut go = Group::first(other);
    loop {
        if g.end != g.start {
            let mut earliest_end;
            let mut end_matching_other;
            loop {
                let size = g.end - g.start;
                end_matching_other = -1;
                while g.slide_up(c) {
                    go.previous(other);
                }
                earliest_end = g.end;
                if go.end > go.start {
                    end_matching_other = g.end;
                }
                while g.slide_down(c) {
                    go.next(other);
                    if go.end > go.start {
                        end_matching_other = g.end;
                    }
                }
                if size == g.end - g.start {
                    break;
                }
            }
            let size = g.end - g.start;
            if g.end == earliest_end {
                // It cannot move.
            } else if end_matching_other != -1 {
                // Line it up with the last run of the other side it can
                // face.
                while go.end == go.start {
                    g.slide_up(c);
                    go.previous(other);
                }
            } else {
                // The indent heuristic: the place whose two splits read
                // best.
                let mut shift = earliest_end.max(g.end - size - 1).max(g.end - MAX_SLIDING);
                let mut best: Option<(i64, Score)> = None;
                while shift <= g.end {
                    let mut score = Score::default();
                    score.add(&measure(c, shift));
                    score.add(&measure(c, shift - size));
                    if best.as_ref().is_none_or(|(_, b)| score.cmp(b) <= 0) {
                        best = Some((shift, score));
                    }
                    shift += 1;
                }
                if let Some((best, _)) = best {
                    while g.end > best {
                        g.slide_up(c);
                        go.previous(other);
                    }
                }
            }
        }
        if !g.next(c) {
            break;
        }
        go.next(other);
    }
}

/// What lies around a split before line `split` (git's
/// `split_measurement`).
struct Split {
    end_of_file: bool,
    indent: i32,
    pre_blank: i32,
    pre_indent: i32,
    post_blank: i32,
    post_indent: i32,
}

/// A line's indent, tabs to 8; `-1`: only white space.
fn indent_of(line: &str) -> i32 {
    const MAX_INDENT: i32 = 200;
    let mut n = 0;
    for c in line.bytes() {
        match c {
            b' ' => n += 1,
            b'\t' => n += 8 - n % 8,
            b'\n' | b'\r' | 0x0b | 0x0c => {}
            _ => return n,
        }
        if n >= MAX_INDENT {
            return MAX_INDENT;
        }
    }
    -1
}

fn measure(c: &Changes<'_, '_>, split: i64) -> Split {
    const MAX_BLANKS: i32 = 20;
    let n = c.n();
    let (end_of_file, indent) = if split >= n {
        (true, -1)
    } else {
        (false, indent_of(c.line(split)))
    };
    let (mut pre_blank, mut pre_indent) = (0, -1);
    let mut i = split - 1;
    while i >= 0 {
        pre_indent = indent_of(c.line(i));
        if pre_indent != -1 {
            break;
        }
        pre_blank += 1;
        if pre_blank == MAX_BLANKS {
            pre_indent = 0;
            break;
        }
        i -= 1;
    }
    let (mut post_blank, mut post_indent) = (0, -1);
    let mut i = split + 1;
    while i < n {
        post_indent = indent_of(c.line(i));
        if post_indent != -1 {
            break;
        }
        post_blank += 1;
        if post_blank == MAX_BLANKS {
            post_indent = 0;
            break;
        }
        i += 1;
    }
    Split {
        end_of_file,
        indent,
        pre_blank,
        pre_indent,
        post_blank,
        post_indent,
    }
}

/// git's `split_score`: lower reads better.
#[derive(Default)]
struct Score {
    effective_indent: i32,
    penalty: i32,
}

impl Score {
    fn add(&mut self, m: &Split) {
        if m.pre_indent == -1 && m.pre_blank == 0 {
            self.penalty += 1; // start of file
        }
        if m.end_of_file {
            self.penalty += 21;
        }
        let post_blank = if m.indent == -1 { 1 + m.post_blank } else { 0 };
        let total_blank = m.pre_blank + post_blank;
        self.penalty += -30 * total_blank + 6 * post_blank;
        let indent = if m.indent != -1 {
            m.indent
        } else {
            m.post_indent
        };
        let any_blanks = total_blank != 0;
        self.effective_indent += indent;
        if indent == -1 || m.pre_indent == -1 || indent == m.pre_indent {
        } else if indent > m.pre_indent {
            self.penalty += if any_blanks { 10 } else { -4 };
        } else if m.post_indent != -1 && m.post_indent > indent {
            self.penalty += if any_blanks { 17 } else { 24 };
        } else {
            self.penalty += if any_blanks { 17 } else { 23 };
        }
    }

    fn cmp(&self, other: &Self) -> i32 {
        let indents = i32::from(self.effective_indent > other.effective_indent)
            - i32::from(self.effective_indent < other.effective_indent);
        60 * indents + (self.penalty - other.penalty)
    }
}

/// A hunk range as git writes it: `start,len`, the count left out when
/// it is 1, and an empty range named by the line before it.
fn range(index: usize, len: usize) -> String {
    match len {
        0 => format!("{index},0"),
        1 => format!("{}", index + 1),
        n => format!("{},{n}", index + 1),
    }
}

/// A side's text as read, or why it has none to diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    Absent,
    Blob(Blob),
    NotUtf8,
    Submodule,
}

/// The line diff of one file between two versions, built off the UI
/// loop: the diff view's rows, and the newer text, plain, for the lines
/// around its hunks. Syntax colour comes after (`ColourJob`): it takes
/// seconds for two 512 KB files, and the lines must not wait for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDiff {
    pub rows: std::sync::Arc<DiffRows>,
    /// The file at the newer version; `None` when it has no text there.
    pub text: Option<std::sync::Arc<FileText>>,
    pub kind: Kind,
    /// Why the lines stay plain: reading the text for syntax colour
    /// failed (NEX-247, review of #294). The lines are shown all the same.
    pub colour_error: Option<String>,
}

/// What a version diff compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The file at the two heads: the versions share a merge base.
    Files,
    /// After a new base (NEX-247): the PR's own change to the file at
    /// each version, as a patch of patches (`xray::interdiff`). `own`:
    /// the size of each change; `None` when the file has no text to
    /// count.
    Changes {
        own: Option<crate::xray::compare::Own>,
    },
}

/// The syntax colour of a version diff, found after its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Colours {
    /// The colour of each line row, by its index into the rows, painted
    /// onto the line as shown (`syntax::paint`); `None`: plain. Every
    /// line or none: one file never mixes two looks (NEX-155).
    pub painted: Option<Vec<(usize, crate::diff::Paint)>>,
    /// The newer text with its colours; `None`: it stays plain.
    pub text: Option<std::sync::Arc<FileText>>,
}

/// What colouring a version diff needs: its rows, and its hunks and the
/// newer text, or the texts a patch of patches comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColourJob {
    rows: std::sync::Arc<DiffRows>,
    path: String,
    what: Colour,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Colour {
    Hunks {
        patch: String,
        new: Option<String>,
    },
    /// A patch of patches (NEX-247): the file at the four commits, and
    /// for each line row its text and line there.
    Changes {
        texts: [Option<String>; 4],
        from: Vec<(usize, usize, u32)>,
    },
}

impl ColourJob {
    /// A patch of patches' job (NEX-247): `texts` the file at the older
    /// merge base, the older head, the newer merge base and the newer
    /// head; `from` each line row (by index) with its text (by place in
    /// `texts`) and its line number there.
    pub(crate) fn changes(
        rows: std::sync::Arc<DiffRows>,
        path: &str,
        texts: [Option<String>; 4],
        from: Vec<(usize, usize, u32)>,
    ) -> Self {
        Self {
            rows,
            path: path.to_owned(),
            what: Colour::Changes { texts, from },
        }
    }

    /// Colour the hunk lines and the newer text, and paint them onto the
    /// rows. Slow (syntect): never on the UI loop.
    pub fn run(self) -> Colours {
        self.run_while(&|| true)
    }

    /// Run off the async loop. Dropping this future stops syntax work
    /// between lines; a blocking task cannot otherwise be aborted.
    pub(crate) async fn run_async(self) -> Result<Colours> {
        colour_in_background(move |wanted| self.run_while(wanted)).await
    }

    /// Colour while `wanted` is true. Once false, it must stay false.
    /// Cancelled output is incomplete and must not be displayed.
    pub fn run_while(self, wanted: &dyn Fn() -> bool) -> Colours {
        if !wanted() {
            return Colours {
                painted: None,
                text: None,
            };
        }
        let (patch, new) = match self.what {
            Colour::Hunks { patch, new } => (patch, new),
            Colour::Changes { texts, from } => {
                return Colours {
                    painted: paint_changes(&self.rows, &self.path, &texts, &from, wanted),
                    text: None,
                };
            }
        };
        let hunks = crate::diff::parse_patch(&patch).unwrap_or_default();
        let painted = crate::syntax::colour_file_while(&self.path, &hunks, new.as_deref(), wanted)
            .unwrap_or_else(|_| {
                // Fixed words, as for the PR's diff: the message can quote
                // the file (NEX-212, #1030).
                tracing::warn!("no syntax colour for a file of a version diff");
                None
            })
            .and_then(|colours| paint_rows(&self.rows, &colours));
        let text = new.as_deref().filter(|_| wanted()).and_then(|new| {
            let t = FileText::new_while(&self.path, new, true, wanted);
            t.paint.is_some().then(|| std::sync::Arc::new(t))
        });
        Colours { painted, text }
    }
}

/// The gate of a held colour worker (`hold_next_colours`): told when the
/// worker runs; it waits until the other end sends or goes.
#[cfg(test)]
type Gate = (
    tokio::sync::oneshot::Sender<()>,
    std::sync::mpsc::Receiver<()>,
);

#[cfg(test)]
thread_local! {
    static HELD: std::cell::RefCell<Option<Gate>> = const { std::cell::RefCell::new(None) };
}

/// Hold the next colour worker that a task on this thread starts.
#[cfg(test)]
pub(crate) fn hold_next_colours(
    running: tokio::sync::oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
) {
    HELD.set(Some((running, release)));
}

/// Colour in a blocking worker, which asks between lines whether someone
/// still waits. The receiver belongs to the awaiting future, not to the
/// worker. Dropping that future closes it even if the blocking task has
/// started.
pub(crate) async fn colour_in_background<T: Send + 'static>(
    work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static,
) -> Result<T> {
    let (needed, interest) = tokio::sync::oneshot::channel::<()>();
    #[cfg(test)]
    let held = HELD.take();
    let result = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some((running, release)) = held {
            let _ = running.send(());
            let _ = release.recv();
        }
        work(&|| !needed.is_closed())
    })
    .await
    .map_err(|e| Error::stopped("the colour worker", &e));
    drop(interest);
    result
}

/// The colours of a patch of patches (NEX-247): each line row takes the
/// colour of its line in the text it comes from, coloured from the
/// file's first line; its first char (the patch's own mark) takes none.
/// `None` when the language is not known or a line cannot take its
/// colour: one file never mixes two looks (NEX-155).
fn paint_changes(
    rows: &DiffRows,
    path: &str,
    texts: &[Option<String>; 4],
    from: &[(usize, usize, u32)],
    wanted: &dyn Fn() -> bool,
) -> Option<Vec<(usize, crate::diff::Paint)>> {
    let mut coloured: [Option<Vec<LineColours>>; 4] = Default::default();
    let mut lines_of: [Vec<&str>; 4] = Default::default();
    for (k, text) in texts.iter().enumerate() {
        let Some(upto) = from
            .iter()
            .filter(|(_, t, _)| *t == k)
            .map(|(_, _, n)| *n as usize)
            .max()
        else {
            continue;
        };
        let lines: Vec<&str> = text
            .as_deref()?
            .split_inclusive('\n')
            .map(|l| l.strip_suffix('\n').unwrap_or(l))
            .collect();
        coloured[k] = Some(crate::syntax::colour_text_upto_while(
            path, &lines, upto, wanted,
        )?);
        lines_of[k] = lines;
    }
    let mut out = Vec::with_capacity(from.len());
    for &(at, k, n) in from {
        let Row::Line(l) = rows.rows.get(at)? else {
            return None;
        };
        let i = (n as usize).checked_sub(1)?;
        // The text read must hold the patch's line there; else its colour
        // would be another line's.
        if lines_of[k].get(i).copied() != l.raw.get(1..) {
            return None;
        }
        let runs = coloured[k].as_ref()?.get(i)?.as_ref()?;
        // Runs count chars; the mark is the first one.
        let shifted: Vec<crate::syntax::Run> = runs
            .iter()
            .map(|r| crate::syntax::Run {
                start: r.start + 1,
                end: r.end + 1,
                colour: r.colour,
            })
            .collect();
        out.push((at, crate::syntax::paint(&l.raw, &l.text, &shifted)?));
    }
    Some(out)
}

/// The colours of the hunk lines (in order) painted onto the line rows;
/// `None` when a line cannot take its colour.
fn paint_rows(
    rows: &DiffRows,
    colours: &[LineColours],
) -> Option<Vec<(usize, crate::diff::Paint)>> {
    let mut colours = colours.iter();
    let mut out = Vec::new();
    for (at, r) in rows.rows.iter().enumerate() {
        let Row::Line(l) = r else { continue };
        let runs = colours.next().and_then(Option::as_deref);
        match runs.and_then(|runs| crate::syntax::paint(&l.raw, &l.text, runs)) {
            Some(p) => out.push((at, p)),
            None if l.kind == crate::diff::LineKind::NoNewline => {}
            None => return None,
        }
    }
    Some(out)
}

/// Build the diff of compared file `f` from both sides' texts, and what
/// colours it later; `None`: nothing to colour (no lines). Slow for big
/// files: never on the UI loop. `a` and `b` are the two heads.
/// `patch`: GitHub's patch of the file (a plain push); then `old` is not
/// read.
#[allow(clippy::too_many_arguments)]
pub fn build(
    f: &CompareFile,
    a: &str,
    b: &str,
    old: &Text,
    new: &Text,
    patch: Option<FilePatch>,
    fetched_at_ms: i64,
    deadline: Duration,
) -> (VersionDiff, Option<ColourJob>) {
    let file = |patch: Option<String>, additions: u64, deletions: u64| FileDiff {
        path: f.path.clone(),
        previous_path: f.previous_path.clone(),
        status: f.status.clone(),
        additions,
        deletions,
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
    let text = |t: &Text| -> std::result::Result<String, &'static str> {
        match t {
            Text::Absent => Ok(String::new()),
            Text::Blob(Blob::Text(s)) => Ok(s.clone()),
            Text::Blob(Blob::Binary) => Err("binary file"),
            Text::Blob(Blob::TooLarge) => {
                Err("too large to diff: GitHub sends a file's text only up to about 512 KB")
            }
            Text::NotUtf8 => Err("not UTF-8 text: GitHub sends it changed, so no line diff"),
            Text::Submodule => Err("submodule: no text"),
        }
    };
    let noted = |note: &str| {
        let mut rows = DiffRows::new(diff(file(None, 0, 0)));
        for r in &mut rows.rows {
            if let Row::Note(n) = r {
                *n = note.to_owned();
            }
        }
        (
            VersionDiff {
                rows: std::sync::Arc::new(rows),
                text: None,
                kind: Kind::Files,
                colour_error: None,
            },
            None,
        )
    };
    let has_new = matches!(new, Text::Blob(Blob::Text(_)));
    let u = match patch {
        // GitHub's own patch and counts: the compare's row shows them too.
        Some(p) => Unified {
            patch: p.patch,
            additions: p.additions,
            deletions: p.deletions,
        },
        None => {
            let (old, new_text) = match (text(old), text(new)) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(why), _) | (_, Err(why)) => return noted(why),
            };
            let Some(u) = unified(&old, &new_text, deadline) else {
                return noted(&format!(
                    "too slow to diff (more than {} s)",
                    deadline.as_secs()
                ));
            };
            u
        }
    };
    if u.patch.is_empty() {
        // Two different objects with the same text: the bytes differ
        // where GitHub's text does not show it.
        let differ = f.a_blob.is_some() && f.b_blob.is_some() && f.a_blob != f.b_blob;
        return noted(if differ {
            "the files differ only in bytes GitHub does not send as text"
        } else {
            "no line differs between the two versions"
        });
    }
    let new_text = match new {
        Text::Blob(Blob::Text(t)) => t.clone(),
        _ => String::new(),
    };
    let shown = has_new.then(|| std::sync::Arc::new(FileText::new(&f.path, &new_text, false)));
    let rows = std::sync::Arc::new(DiffRows::new(diff(file(
        Some(u.patch.clone()),
        u.additions,
        u.deletions,
    ))));
    let job = ColourJob {
        rows: rows.clone(),
        path: f.path.clone(),
        what: Colour::Hunks {
            patch: u.patch,
            new: has_new.then_some(new_text),
        },
    };
    (
        VersionDiff {
            rows,
            text: shown,
            kind: Kind::Files,
            colour_error: None,
        },
        Some(job),
    )
}

/// The own changes a compare's files are read from (NEX-347): read once
/// for the whole compare, never once per file.
#[derive(Debug, Clone)]
pub enum Owns {
    /// An amend or a squash: the files are diffed from both blobs.
    None,
    /// A plain push: GitHub's compare of the two heads, with its patches
    /// and counts.
    Pushed(std::sync::Arc<OwnChange>),
    /// After a new base (NEX-247): each version's own change.
    NewBase(std::sync::Arc<OwnChange>, std::sync::Arc<OwnChange>),
}

impl Owns {
    /// The own changes `compare`'s kind reads its files from: none after
    /// an amend, GitHub's compare of the two heads after a plain push,
    /// each version's own change after a new base. Asks the host for
    /// nothing while a stored rate limit holds (#659).
    pub async fn read<P: crate::provider::Provider>(
        provider: Option<&P>,
        cache: &crate::cache::Cache,
        compare: &Compare,
        repo_db_id: u64,
        clock: crate::session::Clock,
    ) -> Result<Self> {
        if matches!(compare.how, How::Pushed | How::NewBase) {
            crate::events::not_held(cache, clock).await?;
        }
        let connected =
            || provider.ok_or_else(|| Error::Internal("not connected to the host".into()));
        let (a, b) = (compare.a.as_str(), compare.b.as_str());
        Ok(match compare.how {
            How::Rewritten => Self::None,
            How::Pushed => Self::Pushed(connected()?.own_change(repo_db_id, a, b).await?),
            How::NewBase => {
                let (Some(ma), Some(mb)) = (&compare.a_base, &compare.b_base) else {
                    return Err(Error::Internal(
                        "a compare after a new base without its merge bases".into(),
                    ));
                };
                let p = connected()?;
                Self::NewBase(
                    p.own_change(repo_db_id, ma, a).await?,
                    p.own_change(repo_db_id, mb, b).await?,
                )
            }
            How::BaseNotKnown => return Err(no_base()),
        })
    }
}

fn no_base() -> Error {
    Error::Usage(
        "base not known (a head is in the base): no line diff between these versions".into(),
    )
}

/// Why compared file `f` has no line diff, known before any read.
pub fn no_lines(compare: &Compare, f: &CompareFile) -> Option<Error> {
    if f.dir {
        return Some(Error::Usage("a whole directory: no line diff".into()));
    }
    match (compare.how, f.from_base) {
        (How::BaseNotKnown, _) => Some(no_base()),
        (How::NewBase, Some(true)) => Some(Error::Usage(
            "only the new base changed this file: the PR's own change to it is the same in both versions"
                .into(),
        )),
        // GitHub's lists could not tell whether it changed (no patches):
        // its own changes say why there are no lines.
        (How::NewBase, None) if f.lines == Lines::NotCounted => Some(Error::Usage(
            "base not checked for this path (a submodule, or a file that became a directory): no line diff"
                .into(),
        )),
        _ => None,
    }
}

/// The line diff of `path` between versions `a` (older) and `b` of PR
/// `id`, from their stored compare: one file as the whole compare's read
/// reads each (`read_file`), with its own changes read for it. A file
/// with no line diff says why with no request. Stores nothing.
pub async fn read<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    a: &str,
    b: &str,
    path: &str,
    clock: crate::session::Clock,
) -> Result<(VersionDiff, Option<ColourJob>)> {
    let compare = stored(cache, id, a, b).await?;
    let f = compare
        .files
        .iter()
        .find(|f| f.path == path)
        .ok_or_else(|| Error::NotFound {
            what: "the file in the stored compare".into(),
        })?
        .clone();
    if let Some(e) = no_lines(&compare, &f) {
        return Err(e);
    }
    let owns = Owns::read(provider, cache, &compare, id.repo_db_id, clock).await?;
    let r = read_file(
        provider,
        cache,
        id,
        &compare,
        f,
        &owns,
        &Ahead::new(),
        clock,
    )
    .await?;
    Ok((r.diff, r.colour))
}

/// The stored compare of versions `a` and `b` of PR `id`.
pub async fn stored(
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    a: &str,
    b: &str,
) -> Result<Compare> {
    if !crate::xray::compare::is_oid(a) || !crate::xray::compare::is_oid(b) || a == b {
        return Err(Error::Internal(
            "a version diff needs two object IDs".into(),
        ));
    }
    cache
        .version_compare(id.clone(), a.to_owned(), b.to_owned())
        .await?
        .ok_or_else(|| Error::NotFound {
            what: "the compare of the two versions in the cache".into(),
        })
}

/// One file of a compare, read: its diff, the job that colours it, and
/// the blob text read from the host for it (the budget's measure).
#[derive(Debug)]
pub struct FileRead {
    pub diff: VersionDiff,
    pub colour: Option<ColourJob>,
    pub bytes: u64,
}

/// Blobs read ahead for a whole compare (NEX-365), by where they are.
pub type Ahead = std::collections::HashMap<BlobAt, Fetched>;

/// The blobs `read_file` reads for compared file `f` of `compare`, by
/// its kind of compare, from `owns` (stored ones too): none when it has
/// no line diff, or its own changes say why not.
pub fn blobs_of(compare: &Compare, f: &CompareFile, owns: &Owns) -> Vec<BlobAt> {
    if no_lines(compare, f).is_some() {
        return Vec::new();
    }
    match (compare.how, owns) {
        (How::NewBase, Owns::NewBase(own_a, own_b)) => {
            crate::xray::interdiff::blobs_of(compare, f, own_a, own_b)
        }
        (How::Pushed, Owns::Pushed(_)) | (How::Rewritten, Owns::None) => {
            let (_, old, new) = patch_and_sides(compare, f, owns);
            let mut out: Vec<BlobAt> = Vec::new();
            for s in [old, new] {
                if let Side::At(at) = s
                    && !out.contains(&at)
                {
                    out.push(at);
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// GitHub's patch of `f` after a plain push, and the sides to read: the
/// older one only when there is no patch.
fn patch_and_sides(
    compare: &Compare,
    f: &CompareFile,
    owns: &Owns,
) -> (Option<FilePatch>, Side, Side) {
    let (old, new) = sides(f, compare.how, &compare.a, &compare.b);
    // A plain push: GitHub's patch and counts, as the compare's row. No
    // patch (a binary, a diff too large to show, a file past the list's
    // end): diffed from both blobs.
    let patch =
        match owns {
            Owns::Pushed(own) => own.files.iter().find(|o| o.path == f.path).and_then(|o| {
                match (&o.patch, o.lines) {
                    (
                        Some(patch),
                        Lines::Counted {
                            additions,
                            deletions,
                        },
                    ) => Some(FilePatch {
                        patch: patch.clone(),
                        additions,
                        deletions,
                    }),
                    _ => None,
                }
            }),
            _ => None,
        };
    let old = if patch.is_some() { Side::Absent } else { old };
    (patch, old, new)
}

/// The line diff of compared file `f` between the two versions of
/// `compare` (of PR `id`), by its kind of compare, from `owns`. Stored
/// blobs come from the cache, then those read `ahead`; the rest from the
/// host, in one query. Stores nothing. An error of kind `Usage` or
/// `NotFound` is this file's alone: why it has no lines. The bytes are
/// the blob text this call read from the host.
#[allow(clippy::too_many_arguments)]
pub async fn read_file<P: crate::provider::Provider>(
    provider: Option<&P>,
    cache: &crate::cache::Cache,
    id: &gic_proto::PrId,
    compare: &Compare,
    f: CompareFile,
    owns: &Owns,
    ahead: &Ahead,
    clock: crate::session::Clock,
) -> Result<FileRead> {
    let (a, b) = (compare.a.as_str(), compare.b.as_str());
    if let Some(e) = no_lines(compare, &f) {
        return Err(e);
    }
    match (compare.how, owns) {
        (How::Pushed, Owns::Pushed(_)) | (How::Rewritten, Owns::None) => {}
        // After a rebase: the PR's own change at each version (NEX-247).
        (How::NewBase, Owns::NewBase(own_a, own_b)) => {
            let (diff, colour, bytes) = crate::xray::interdiff::read(
                provider, cache, id, compare, f, own_a, own_b, ahead, clock,
            )
            .await?;
            return Ok(FileRead {
                diff,
                colour,
                bytes,
            });
        }
        _ => {
            return Err(Error::Internal(
                "the own changes are not of this compare's kind".into(),
            ));
        }
    }
    let (patch, old, new) = patch_and_sides(compare, &f, owns);
    let started = clock();
    let pr_name = || async {
        cache
            .get_pr(id.clone())
            .await?
            .map(|pr| pr.summary.pr_ref.full_name)
            .ok_or_else(|| Error::NotFound {
                what: "the PR in the cache".into(),
            })
    };
    let wanted: Vec<&BlobAt> = [&old, &new]
        .into_iter()
        .filter_map(|s| match s {
            Side::At(at) => Some(at),
            Side::Absent => None,
        })
        .collect();
    let oids: Vec<String> = wanted.iter().filter_map(|at| at.oid.clone()).collect();
    let stored = cache.get_blobs(oids).await?;
    let stored_of = |at: &BlobAt| {
        let oid = at.oid.as_ref()?;
        stored
            .iter()
            .find(|(s, _)| s == oid)
            .map(|(_, b)| b.clone())
    };
    let missing: Vec<BlobAt> = wanted
        .iter()
        .filter(|at| stored_of(at).is_none() && !ahead.contains_key(at))
        .map(|at| (*at).clone())
        .collect();
    let read: Vec<Fetched> = if missing.is_empty() {
        Vec::new()
    } else {
        let provider =
            provider.ok_or_else(|| Error::Internal("not connected to the host".into()))?;
        crate::events::not_held(cache, clock).await?;
        let read = provider.blobs_at(&pr_name().await?, &missing).await?;
        if read.len() != missing.len() {
            return Err(Error::Internal("the host answered for other blobs".into()));
        }
        read
    };
    let bytes = read.iter().map(crate::xray::compare::fetched_bytes).sum();
    let text_of = |side: &Side, which: &str| -> Result<Text> {
        let Side::At(at) = side else {
            return Ok(Text::Absent);
        };
        if let Some(b) = stored_of(at) {
            return Ok(Text::Blob(b));
        }
        let fetched = match ahead.get(at) {
            Some(f) => f,
            None => {
                let k = missing
                    .iter()
                    .position(|m| m == at)
                    .ok_or_else(|| Error::Internal("a blob was not asked for".into()))?;
                &read[k]
            }
        };
        match fetched {
            Fetched::Blob(b) => Ok(Text::Blob(b.clone())),
            Fetched::NotUtf8 { .. } => Ok(Text::NotUtf8),
            Fetched::Submodule => Ok(Text::Submodule),
            Fetched::Missing => Err(Error::NotFound {
                what: format!("the file's text at the {which} version on GitHub"),
            }),
        }
    };
    let old = text_of(&old, "older")?;
    let new = text_of(&new, "newer")?;
    let (a, b) = (a.to_owned(), b.to_owned());
    let (diff, colour) = tokio::task::spawn_blocking(move || {
        build(&f, &a, &b, &old, &new, patch, started, DIFF_DEADLINE)
    })
    .await
    .map_err(|e| Error::stopped("the diff worker", &e))?;
    Ok(FileRead {
        diff,
        colour,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::LineKind;

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn hunks_are_written_as_git_writes_them() {
        let u = unified("a\nb\nc\n", "a\nB\nc\nd\n", LONG).unwrap();
        assert_eq!(u.patch, "@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d");
        assert_eq!((u.additions, u.deletions), (2, 1));
        // An added and a removed file: an empty side is named by the
        // line before it.
        let u = unified("", "one\ntwo\n", LONG).unwrap();
        assert_eq!(u.patch, "@@ -0,0 +1,2 @@\n+one\n+two");
        let u = unified("one\n", "", LONG).unwrap();
        assert_eq!(u.patch, "@@ -1 +0,0 @@\n-one");
        // A missing last newline is a change, and git notes it.
        let u = unified("a\nb", "a\nb\n", LONG).unwrap();
        assert_eq!(
            u.patch,
            "@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b"
        );
        assert_eq!(unified("same\n", "same\n", LONG).unwrap().patch, "");
        // Changes more than six lines apart are two hunks.
        let old: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let new: String = (1..=20)
            .map(|i| match i {
                2 => "two\n".to_owned(),
                18 => "eighteen\n".to_owned(),
                i => format!("{i}\n"),
            })
            .collect();
        let u = unified(&old, &new, LONG).unwrap();
        let headers: Vec<&str> = u.patch.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(headers, ["@@ -1,5 +1,5 @@", "@@ -15,6 +15,6 @@"]);
        // Every patch parses back, with the counts it claims.
        for (old, new) in [("a\nb", "a\nb\n"), (&old[..], &new[..]), ("", "x")] {
            let u = unified(old, new, LONG).unwrap();
            let lines: Vec<_> = crate::diff::parse_patch(&u.patch)
                .unwrap()
                .into_iter()
                .flat_map(|h| h.lines)
                .collect();
            let n = |k| lines.iter().filter(|l| l.kind == k).count() as u64;
            assert_eq!(
                (n(LineKind::Added), n(LineKind::Removed)),
                (u.additions, u.deletions)
            );
        }
    }

    /// A run of changes sits where git puts it (`xdl_change_compact` and
    /// its indent heuristic): both answers below are `git diff` 2.50's.
    #[test]
    fn hunks_move_as_git_moves_them() {
        let u = unified("1\n2\na\n\nb\n3\n4\n", "1\n2\na\n\nb\na\n\nb\n3\n4\n", LONG).unwrap();
        assert_eq!(u.patch, "@@ -2,6 +2,9 @@\n 2\n a\n \n+b\n+a\n+\n b\n 3\n 4");
        let old = "def first\n  puts 1\nend\n\ndef second\n  puts 2\nend\n";
        let new = "def first\n  puts 1\nend\n\ndef middle\n  puts 1.5\nend\n\ndef second\n  puts 2\nend\n";
        let u = unified(old, new, LONG).unwrap();
        assert_eq!(
            u.patch,
            "@@ -2,6 +2,10 @@\n   puts 1\n end\n \n+def middle\n+  puts 1.5\n+end\n+\n def second\n   puts 2\n end"
        );
    }

    /// A diff that runs past its deadline gives nothing, never a cut one.
    #[test]
    fn a_slow_diff_gives_no_hunks() {
        let old: String = (0..20_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..20_000).map(|i| format!("b{i}\n")).collect();
        assert_eq!(unified(&old, &new, Duration::ZERO), None);
    }

    fn compared(how: How) -> CompareFile {
        CompareFile {
            path: "ratatui-widgets/src/block.rs".into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("499ba0b5a86918d54696fac10d334393db4480a7".into()),
            b_blob: Some("a6cc9e1ba749ef22b78da7707c33e534c470b34e".into()),
            lines: crate::xray::compare::Lines::NotCounted,
            from_base: (how == How::NewBase).then_some(false),
        }
    }

    #[test]
    fn a_push_finds_the_older_blob_by_its_path() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let mut f = compared(How::Pushed);
        f.status = FileStatus::Renamed;
        f.previous_path = Some("old/block.rs".into());
        f.a_blob = None;
        assert_eq!(
            sides(&f, How::Pushed, &a, &b),
            (
                Side::At(BlobAt {
                    oid: None,
                    commit: a.clone(),
                    path: "old/block.rs".into()
                }),
                Side::At(BlobAt {
                    oid: f.b_blob.clone(),
                    commit: b.clone(),
                    path: f.path.clone()
                })
            )
        );
        // An added file has no older side; a removed one no newer side.
        f.status = FileStatus::Added;
        assert_eq!(sides(&f, How::Pushed, &a, &b).0, Side::Absent);
        let mut removed = compared(How::Pushed);
        removed.status = FileStatus::Removed;
        removed.b_blob = None;
        assert_eq!(sides(&removed, How::Pushed, &a, &b).1, Side::Absent);
        // The tree walk names every object: none means absent.
        let mut walked = compared(How::Rewritten);
        walked.a_blob = None;
        assert_eq!(sides(&walked, How::Rewritten, &a, &b).0, Side::Absent);
    }

    fn built(
        f: &CompareFile,
        old: &Text,
        new: &Text,
        patch: Option<FilePatch>,
        deadline: Duration,
    ) -> (VersionDiff, Option<ColourJob>) {
        build(
            f,
            &"a".repeat(40),
            &"b".repeat(40),
            old,
            new,
            patch,
            1,
            deadline,
        )
    }

    /// A dropped session future closes the worker's interest signal,
    /// including after that worker has started. No wall-clock race.
    #[tokio::test]
    async fn dropping_the_colour_future_stops_running_work() {
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let (stopped, result) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(colour_in_background(move |wanted| {
            assert!(wanted());
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            stopped.send(!wanted()).unwrap();
            Colours {
                painted: None,
                text: None,
            }
        }));
        running.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        assert!(
            result.await.unwrap(),
            "the running worker sees cancellation"
        );
    }

    #[tokio::test]
    async fn an_awaited_colour_job_keeps_its_interest() {
        let result = colour_in_background(|wanted| {
            assert!(wanted());
            Colours {
                painted: Some(Vec::new()),
                text: None,
            }
        })
        .await
        .unwrap();
        assert_eq!(result.painted, Some(Vec::new()));
    }

    #[test]
    fn cancelled_version_colour_does_not_start_the_next_side_or_whole_text() {
        let old = "fn item() {}\n".repeat(100);
        let new = format!("{old}fn end() {{}}\n");
        let job = built(
            &compared(How::Rewritten),
            &text(&old),
            &text(&new),
            None,
            Duration::from_secs(3),
        )
        .1
        .unwrap();
        let complete = job.clone().run();
        assert!(complete.painted.is_some() && complete.text.is_some());
        let calls = std::cell::Cell::new(0);
        let cancelled = job.run_while(&|| {
            calls.set(calls.get() + 1);
            calls.get() < 10
        });
        assert!(cancelled.painted.is_none() && cancelled.text.is_none());
        assert!(calls.get() <= 12, "no walk over the remaining syntax lines");
    }

    fn text(s: &str) -> Text {
        Text::Blob(Blob::Text(s.into()))
    }

    /// Binary, too large, too slow, not UTF-8, submodule and equal files
    /// each say why there are no lines, and show no counts.
    #[test]
    fn files_without_lines_say_why() {
        let f = compared(How::Rewritten);
        let note_of = |f: &CompareFile, old: &Text, new: &Text, deadline| {
            let (d, job) = built(f, old, new, None, deadline);
            assert!(d.rows.diff.files[0].patch.is_none());
            assert!(job.is_none(), "nothing to colour");
            d.rows
                .rows
                .iter()
                .find_map(|r| match r {
                    Row::Note(n) => Some(n.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let note = |old: &Text, new: &Text, deadline| note_of(&f, old, new, deadline);
        assert_eq!(
            note(&text("a\n"), &Text::Blob(Blob::Binary), LONG),
            "binary file"
        );
        assert!(note(&Text::Blob(Blob::TooLarge), &text("a\n"), LONG).starts_with("too large"));
        assert!(note(&Text::NotUtf8, &text("a\n"), LONG).starts_with("not UTF-8 text"));
        assert_eq!(
            note(&text("a\n"), &Text::Submodule, LONG),
            "submodule: no text"
        );
        // Two objects with the same text: their bytes differ where GitHub's
        // text cannot show it (review of #283), never "no line differs".
        assert_eq!(
            note(&text("x\n"), &text("x\n"), LONG),
            "the files differ only in bytes GitHub does not send as text"
        );
        let mut same = f.clone();
        same.b_blob = same.a_blob.clone();
        assert_eq!(
            note_of(&same, &text("x\n"), &text("x\n"), LONG),
            "no line differs between the two versions"
        );
        let old: String = (0..20_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..20_000).map(|i| format!("b{i}\n")).collect();
        assert!(note(&text(&old), &text(&new), Duration::ZERO).starts_with("too slow"));
        // An added file: every line is new, with the newer text.
        let (d, job) = built(
            &f,
            &Text::Absent,
            &text("fn x() {}\nfn y() {}\n"),
            None,
            LONG,
        );
        assert_eq!(d.rows.diff.files[0].additions, 2);
        assert!(
            d.text.as_ref().is_some_and(|t| t.paint.is_none()),
            "plain first"
        );
        // Its colours come after, painted onto both line rows, and the
        // text.
        let c = job.unwrap().run();
        let painted = c.painted.unwrap();
        let lines: Vec<usize> = (0..d.rows.rows.len())
            .filter(|&i| matches!(d.rows.rows[i], Row::Line(_)))
            .collect();
        assert_eq!(painted.iter().map(|(at, _)| *at).collect::<Vec<_>>(), lines);
        assert!(c.text.is_some_and(|t| t.paint.is_some()));
        // A removed file has no newer text.
        let (d, _) = built(&f, &text("x\n"), &Text::Absent, None, LONG);
        assert_eq!(d.rows.diff.files[0].deletions, 1);
        assert!(d.text.is_none());
    }

    /// A plain push: GitHub's patch and counts, whatever the blobs say
    /// (the older one is not even read); the newer text colours it.
    #[test]
    fn a_github_patch_gives_the_rows_and_counts() {
        let f = compared(How::Pushed);
        let patch = FilePatch {
            patch: "@@ -1,2 +1,2 @@ fn f() {\n fn a() {}\n-fn b() {}\n+fn c() {}".into(),
            additions: 1,
            deletions: 1,
        };
        let (d, job) = built(
            &f,
            &Text::Absent,
            &text("fn a() {}\nfn c() {}\n"),
            Some(patch),
            LONG,
        );
        let file = &d.rows.diff.files[0];
        assert_eq!((file.additions, file.deletions), (1, 1));
        assert!(
            file.patch
                .as_deref()
                .is_some_and(|p| p.contains("fn f() {"))
        );
        assert!(job.unwrap().run().painted.is_some());
    }

    /// The counts a compare stores for a rewritten history
    /// (`compare::count_lines`) are the diff's: moving runs keeps them.
    #[test]
    fn the_diff_counts_what_the_compare_counts() {
        let cases = [
            ("a\nb\nc\n", "a\nB\nc\nd\n"),
            ("1\n2\na\n\nb\n3\n4\n", "1\n2\na\n\nb\na\n\nb\n3\n4\n"),
            (
                "/* c */\n/* c */\nint f() {\nint f() {\n}\nb\n}\na\n\t\treturn;",
                "int f() {\nint f() {\n}\nb\n\tfoo();\nb\na\nb\n",
            ),
            ("}\n}\n}\nx\n}\n", "}\ny\n}\n}\n"),
        ];
        for (old, new) in cases {
            let u = unified(old, new, LONG).unwrap();
            assert_eq!(
                crate::xray::compare::count_lines(old, new, LONG),
                Some((u.additions, u.deletions)),
                "{old:?} -> {new:?}"
            );
        }
    }

    /// A run that can move lines up with a change on the other side
    /// (git's `end_matching_other`): `git diff` 2.50's answer, with and
    /// without the indent heuristic.
    #[test]
    fn a_run_lines_up_with_a_change_on_the_other_side() {
        let old = "/* c */\n/* c */\nint f() {\nint f() {\n}\nb\n}\na\n\t\treturn;";
        let new = "int f() {\nint f() {\n}\nb\n\tfoo();\nb\na\nb\n";
        let u = unified(old, new, LONG).unwrap();
        assert_eq!(
            u.patch,
            "@@ -1,9 +1,8 @@\n-/* c */\n-/* c */\n int f() {\n int f() {\n }\n b\n-}\n+\tfoo();\n+b\n a\n-\t\treturn;\n\\ No newline at end of file\n+b"
        );
    }
}
