//! A PR's diff (NEX-29): the files GitHub lists for it and their patches,
//! parsed into hunks and lines.
//!
//! GitHub's `pulls/{n}/files` gives each file's unified hunks, not the whole
//! file. It omits the patch for binary files and for very large ones; the
//! counts tell which (checked on a sandbox PR, 2026-09-25): a binary file has
//! 0 changes, a large one has many. The list stops at 3,000 files.

/// How GitHub describes a file's change, verbatim where it is new to us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Removed,
    Modified,
    Renamed,
    Copied,
    Changed,
    Unchanged,
    /// A value GitHub may add later: shown as is, never guessed.
    Other(String),
}

impl FileStatus {
    pub fn parse(s: &str) -> Self {
        match s {
            "added" => Self::Added,
            "removed" => Self::Removed,
            "modified" => Self::Modified,
            "renamed" => Self::Renamed,
            "copied" => Self::Copied,
            "changed" => Self::Changed,
            "unchanged" => Self::Unchanged,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Modified => "modified",
            Self::Renamed => "renamed",
            Self::Copied => "copied",
            Self::Changed => "changed",
            Self::Unchanged => "unchanged",
            Self::Other(s) => s,
        }
    }

    /// One letter for the file list, as git shows it.
    pub fn letter(&self) -> char {
        match self {
            Self::Added => 'A',
            Self::Removed => 'D',
            Self::Modified | Self::Changed => 'M',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::Unchanged => '=',
            Self::Other(_) => '?',
        }
    }
}

pub mod find;
pub mod generated;
pub mod moves;
pub mod order;
pub mod rows;

/// GitHub's "Viewed" mark of a file, for the viewer (NEX-156): the
/// browser's checkbox in "Files changed". gic reads it and never sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewed {
    Viewed,
    Unviewed,
    /// Marked viewed, and the file changed since (GitHub's `DISMISSED`).
    Changed,
}

impl Viewed {
    /// GitHub's `FileViewedState`. A value gic does not know is `None`:
    /// unknown, never "unviewed".
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "VIEWED" => Some(Self::Viewed),
            "UNVIEWED" => Some(Self::Unviewed),
            "DISMISSED" => Some(Self::Changed),
            _ => None,
        }
    }

    /// The value the cache stores.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewed => "viewed",
            Self::Unviewed => "unviewed",
            Self::Changed => "dismissed",
        }
    }

    pub fn from_stored(s: &str) -> Option<Self> {
        match s {
            "viewed" => Some(Self::Viewed),
            "unviewed" => Some(Self::Unviewed),
            "dismissed" => Some(Self::Changed),
            _ => None,
        }
    }
}

/// The Viewed marks of a PR's files, as one read got them (NEX-156).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewedFiles {
    /// The PR's head when they were read: GitHub's marks are for the
    /// files at this head.
    pub head_oid: String,
    /// Per path, in the host's order. A path not here is unknown.
    pub files: Vec<(String, Viewed)>,
    /// Every file the host lists was read. A cut list leaves the rest
    /// unknown.
    pub complete: bool,
    /// The age of the oldest mark here. From the host: when the read
    /// started. From the cache: a cut read of the same head keeps the
    /// marks it did not read, so this can be older than the last read
    /// (#931).
    pub fetched_at_ms: i64,
}

/// One file of a PR's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// The old path of a renamed or copied file.
    pub previous_path: Option<String>,
    pub status: FileStatus,
    pub additions: u64,
    pub deletions: u64,
    /// Unified hunks as GitHub sent them. `None`: GitHub sent none.
    pub patch: Option<String>,
    /// The file's blob at the head, as the host names it: its text gives
    /// the diff syntax colour (NEX-72). `None` for a removed file.
    pub blob_oid: Option<String>,
}

impl FileDiff {
    /// Why there is no patch, in words, when there is none.
    pub fn no_patch_reason(&self) -> Option<String> {
        if self.patch.is_some() {
            return None;
        }
        let changed = self.additions + self.deletions;
        Some(if changed == 0 {
            match self.status {
                FileStatus::Renamed | FileStatus::Copied | FileStatus::Unchanged => {
                    "no content change".to_owned()
                }
                _ => "binary file".to_owned(),
            }
        } else {
            format!("too large to show here ({changed} changed lines)")
        })
    }
}

/// A PR's files for one pair of commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDiff {
    pub head_oid: String,
    pub base_oid: String,
    /// The branch the PR targeted at this fetch.
    pub base_ref: Option<String>,
    pub files: Vec<FileDiff>,
    /// Files the PR changes, as GitHub counts them.
    pub files_total: u64,
    /// When the fetch started.
    pub fetched_at_ms: i64,
    /// The fetch asked for `blob_oid`. A diff stored before NEX-72 did
    /// not: its files have none, which is not "no blob".
    pub blob_oids_known: bool,
}

impl PrDiff {
    /// GitHub lists at most 3,000 files; `false` when the list is shorter
    /// than the PR.
    pub fn complete(&self) -> bool {
        self.files.len() as u64 >= self.files_total
    }
}

/// A blob as the host gave it, for syntax colour (NEX-72). Its content
/// never changes, so it is stored by its oid for as long as a stored diff
/// names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blob {
    Text(String),
    Binary,
    /// Larger than the host sends as text.
    TooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`: a note about the line before.
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// Line number in the old file (context and removed lines).
    pub old: Option<u32>,
    /// Line number in the new file (context and added lines).
    pub new: Option<u32>,
    /// The text without the leading marker.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// The `@@ -a,b +c,d @@ context` line.
    pub header: String,
    pub lines: Vec<DiffLine>,
}

/// Parse unified hunks. Strict about the parts that carry line numbers: a
/// hunk header that does not parse, or a hunk whose line counts do not add
/// up, is an error, never a guess.
pub fn parse_patch(patch: &str) -> Result<Vec<Hunk>, String> {
    let mut hunks: Vec<Hunk> = Vec::new();
    // Lines still expected in the current hunk: (old, new).
    let mut left = (0u32, 0u32);
    let mut at = (0u32, 0u32);
    for raw in patch.split('\n') {
        if raw.starts_with("@@") {
            if left != (0, 0) {
                return Err(format!("hunk ends early before `{raw}`"));
            }
            let (old, new) = hunk_range(raw).ok_or_else(|| format!("bad hunk header `{raw}`"))?;
            left = (old.1, new.1);
            at = (old.0, new.0);
            hunks.push(Hunk {
                header: raw.to_owned(),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            if raw.is_empty() {
                continue;
            }
            return Err("text before the first hunk".into());
        };
        let (kind, text) = match raw.as_bytes().first() {
            Some(b'+') => (LineKind::Added, &raw[1..]),
            Some(b'-') => (LineKind::Removed, &raw[1..]),
            Some(b' ') => (LineKind::Context, &raw[1..]),
            Some(b'\\') => (LineKind::NoNewline, raw),
            // GitHub ends the last hunk without a newline; an empty tail
            // after it is not a line.
            None if left == (0, 0) => continue,
            // Some tools drop the space of an empty context line.
            None => (LineKind::Context, ""),
            Some(_) => return Err(format!("bad diff line `{raw}`")),
        };
        let (old, new) = match kind {
            LineKind::Context => (Some(at.0), Some(at.1)),
            LineKind::Removed => (Some(at.0), None),
            LineKind::Added => (None, Some(at.1)),
            LineKind::NoNewline => (None, None),
        };
        let take = |n: &mut u32| {
            n.checked_sub(1)
                .ok_or_else(|| "hunk has more lines than its header says".to_owned())
        };
        if old.is_some() {
            left.0 = take(&mut left.0)?;
            at.0 += 1;
        }
        if new.is_some() {
            left.1 = take(&mut left.1)?;
            at.1 += 1;
        }
        hunk.lines.push(DiffLine {
            kind,
            old,
            new,
            text: text.to_owned(),
        });
    }
    if left != (0, 0) {
        return Err("the last hunk ends early".into());
    }
    Ok(hunks)
}

/// Lines longer than this, in chars, show no word-level changes: the
/// comparison would cost more than it tells (doc 18).
pub const WORD_DIFF_MAX: usize = 400;

/// What the word-level comparisons of one diff may cost, as the sum of
/// removed tokens times added tokens: about 1 s. The patch is host text:
/// 2,500 pairs of 400 unlike signs took 10 s. Pairs past it show no
/// changed words. 20,000 changed lines of code cost about a quarter.
pub const WORD_DIFF_BUDGET: usize = 40_000_000;

/// A removed and an added line of a hunk that pair, by index into its
/// lines, with their changed words (`word_changes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub removed: usize,
    pub added: usize,
    pub old: Changed,
    pub new: Changed,
}

/// The removed and added lines of a hunk that pair for word-level
/// changes. `texts`: each line's text as shown, in the order of `lines`.
///
/// A run of removed lines right before a run of added lines of the same
/// length pairs line by line, as git's diff-highlight does (NEX-47). Runs
/// of other lengths pair by likeness, as delta does (NEX-155): each removed
/// line, in order, takes the first later added line that is at least half
/// the same. That search compares at most as many line pairs as the block
/// has lines, so a big block costs no more than one comparison per line.
/// Lines that are not alike enough do not pair. `left`: what is left of
/// the diff's `WORD_DIFF_BUDGET`.
pub fn pairs<S: AsRef<str>>(lines: &[DiffLine], texts: &[S], left: &mut usize) -> Vec<Pair> {
    let mut pair = |removed: usize, added: usize| {
        let (old, new) = word_changes(texts[removed].as_ref(), texts[added].as_ref(), left)?;
        Some(Pair {
            removed,
            added,
            old,
            new,
        })
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != LineKind::Removed {
            i += 1;
            continue;
        }
        let removed = i;
        while i < lines.len() && lines[i].kind == LineKind::Removed {
            i += 1;
        }
        let added = i;
        while i < lines.len() && lines[i].kind == LineKind::Added {
            i += 1;
        }
        if i - added == added - removed {
            out.extend((0..added - removed).filter_map(|k| pair(removed + k, added + k)));
            continue;
        }
        // Comparisons left in this block, and the first added line free.
        let mut tries = i - removed;
        let mut next = added;
        for r in removed..added {
            let end = i.min(next + tries);
            match (next..end).find_map(|a| pair(r, a)) {
                Some(p) => {
                    tries -= p.added + 1 - next;
                    next = p.added + 1;
                    out.push(p);
                }
                None => tries -= end - next,
            }
            if tries == 0 {
                break;
            }
        }
    }
    out
}

/// Code split into tokens: a run of letters, digits and `_` is one token;
/// any other char is a token of its own.
fn tokens(s: &str) -> Vec<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_word = false;
    for (i, c) in s.char_indices() {
        if in_word && word(c) {
            continue;
        }
        if i > start {
            out.push(&s[start..i]);
        }
        start = i;
        in_word = word(c);
        if !in_word {
            out.push(&s[i..i + c.len_utf8()]);
            start = i + c.len_utf8();
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Char ranges of a line: the parts that changed.
pub type Changed = Vec<std::ops::Range<usize>>;

/// The changed tokens of two paired lines, as char ranges of each (NEX-47).
/// `None` when a line is longer than `WORD_DIFF_MAX`, or when less than
/// half of the tokens are the same: then the whole line is the change.
/// Spaces do not count as the same (NEX-155): indented lines share many,
/// and a comment would pair with the code below it. The comparison is
/// taken from `left` (`WORD_DIFF_BUDGET`); `None` also when it is spent.
pub fn word_changes(old: &str, new: &str, left: &mut usize) -> Option<(Changed, Changed)> {
    use similar::{Algorithm, DiffOp, capture_diff_slices};
    if old.chars().count() > WORD_DIFF_MAX || new.chars().count() > WORD_DIFF_MAX {
        return None;
    }
    let (a, b) = (tokens(old), tokens(new));
    let solid = |t: &[&str]| t.iter().filter(|s| !s.trim().is_empty()).count();
    // A cheap bound first: no more tokens can be the same than both lines
    // hold. It turns most unlike pairs away before the diff, which costs
    // more on unlike lines (NEX-155: pairing tries several lines).
    fn sorted<'a>(t: &[&'a str]) -> Vec<&'a str> {
        let mut s: Vec<&str> = t.iter().copied().filter(|s| !s.trim().is_empty()).collect();
        s.sort_unstable();
        s
    }
    let (sa, sb) = (sorted(&a), sorted(&b));
    let (mut i, mut j, mut common) = (0, 0, 0);
    while i < sa.len() && j < sb.len() {
        match sa[i].cmp(sb[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
        }
    }
    if 4 * common < sa.len() + sb.len() {
        return None;
    }
    let Some(rest) = left.checked_sub(a.len() * b.len()) else {
        *left = 0;
        return None;
    };
    *left = rest;
    let ops = capture_diff_slices(Algorithm::Myers, &a, &b);
    let same: usize = ops
        .iter()
        .map(|op| match *op {
            DiffOp::Equal { old_index, len, .. } => solid(&a[old_index..old_index + len]),
            _ => 0,
        })
        .sum();
    // The share of tokens that are the same, 2 × same / all, under one half.
    if 4 * same < solid(&a) + solid(&b) {
        return None;
    }
    // Char offset of each token start, and of the end.
    let offsets = |t: &[&str]| -> Vec<usize> {
        let mut at = vec![0];
        for tok in t {
            at.push(at.last().copied().unwrap_or(0) + tok.chars().count());
        }
        at
    };
    let (oa, ob) = (offsets(&a), offsets(&b));
    let push = |ranges: &mut Changed, r: std::ops::Range<usize>| {
        if r.is_empty() {
            return;
        }
        match ranges.last_mut() {
            Some(last) if last.end == r.start => last.end = r.end,
            _ => ranges.push(r),
        }
    };
    let (mut ca, mut cb) = (Changed::new(), Changed::new());
    for op in &ops {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index, old_len, ..
            } => push(&mut ca, oa[old_index]..oa[old_index + old_len]),
            DiffOp::Insert {
                new_index, new_len, ..
            } => push(&mut cb, ob[new_index]..ob[new_index + new_len]),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                push(&mut ca, oa[old_index]..oa[old_index + old_len]);
                push(&mut cb, ob[new_index]..ob[new_index + new_len]);
            }
        }
    }
    Some((ca, cb))
}

/// `@@ -a[,b] +c[,d] @@ …` into ((a, b), (c, d)); a missing count is 1.
/// The lines of both sides of a file, as far as the hunks reach (NEX-72).
/// Lines outside the hunks are the same on both sides, so the old side is
/// the new text with the hunks undone: no second file to read, and no
/// merge base to find. Checks every context and added line against `new`:
/// a text that does not match the diff is an error, never used.
///
/// `new` is the file's text at the head. A file whose hunk has an empty
/// side (added or removed whole) needs none: the hunk is the whole file.
pub fn sides<'a>(hunks: &'a [Hunk], new: Option<&'a str>) -> Result<Sides<'a>, String> {
    if let Some(h) = whole(hunks) {
        let side = |kind: LineKind| {
            h.lines
                .iter()
                .filter(|l| l.kind == kind || l.kind == LineKind::Context)
                .map(|l| l.text.as_str())
                .collect()
        };
        return Ok(Sides {
            old: side(LineKind::Removed),
            new: side(LineKind::Added),
        });
    }
    let text = new.ok_or("the file's text is needed")?;
    // `split` keeps a `\r`, as the patch lines do; a final newline ends
    // the last line and starts none.
    let mut new: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        new.pop();
    }
    let mut old: Vec<&str> = Vec::new();
    let mut at = 0usize;
    // Errors name hunks by number: the log gets them, and host text (a
    // hunk header holds code) must never reach the log (ADR 0008).
    for (n, h) in hunks.iter().enumerate() {
        let misfit = || format!("hunk {} does not fit the file", n + 1);
        let ((old_start, old_len), (new_start, new_len)) =
            hunk_range(&h.header).ok_or_else(misfit)?;
        // The index of the hunk's first line on a side. A side with no
        // lines in the hunk names the line before it.
        let first = |start: u32, len: u32| {
            if len == 0 {
                Some(start as usize)
            } else {
                start.checked_sub(1).map(|s| s as usize)
            }
        };
        let start = first(new_start, new_len)
            .filter(|s| *s >= at && *s <= new.len())
            .ok_or_else(misfit)?;
        old.extend_from_slice(&new[at..start]);
        at = start;
        if Some(old.len()) != first(old_start, old_len) {
            return Err(misfit());
        }
        for l in &h.lines {
            match l.kind {
                LineKind::Context | LineKind::Added => {
                    if new.get(at) != Some(&l.text.as_str()) {
                        return Err(format!("line {} differs from the diff", at + 1));
                    }
                    if l.kind == LineKind::Context {
                        old.push(&l.text);
                    }
                    at += 1;
                }
                LineKind::Removed => old.push(&l.text),
                LineKind::NoNewline => {}
            }
        }
    }
    old.extend_from_slice(&new[at..]);
    Ok(Sides { old, new })
}

/// The hunk that is a whole file: one hunk with an empty side (`-0,0`
/// or `+0,0`), as for an added or removed file.
fn whole(hunks: &[Hunk]) -> Option<&Hunk> {
    match hunks {
        [h] => hunk_range(&h.header)
            .filter(|(old, new)| *old == (0, 0) || *new == (0, 0))
            .map(|_| h),
        _ => None,
    }
}

/// `sides` needs the file's text at the head for these hunks.
pub fn needs_text(hunks: &[Hunk]) -> bool {
    whole(hunks).is_none()
}

/// Both sides of a file, line by line, without line ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sides<'a> {
    pub old: Vec<&'a str>,
    pub new: Vec<&'a str>,
}

/// What a hunk's `@@` line says (NEX-206): where its lines start on each
/// side and how many there are, and the text after the second `@@`
/// (GitHub's section, often the function around the hunk; host text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    pub section: String,
}

impl Span {
    /// The `@@` line read; `None` when it does not parse.
    pub fn of(header: &str) -> Option<Self> {
        let ((old_start, old_len), (new_start, new_len)) = hunk_range(header)?;
        let section = header
            .strip_prefix("@@ ")
            .and_then(|s| s.split_once(" @@"))
            .map_or("", |(_, rest)| rest.trim())
            .to_owned();
        Some(Self {
            old_start,
            old_len,
            new_start,
            new_len,
            section,
        })
    }

    /// The last line of the hunk on the new side. With no new lines the
    /// hunk sits after line `new_start`, so that line is the last before it.
    pub fn new_end(&self) -> u32 {
        end(self.new_start, self.new_len)
    }

    /// The same on the old side.
    pub fn old_end(&self) -> u32 {
        end(self.old_start, self.old_len)
    }

    /// The first line of the hunk on the new side; with no new lines, the
    /// line after the place it sits.
    pub fn new_first(&self) -> u32 {
        if self.new_len == 0 {
            self.new_start + 1
        } else {
            self.new_start
        }
    }
}

/// The last line of a range that starts at `start` and has `len` lines;
/// an empty range sits after `start`.
fn end(start: u32, len: u32) -> u32 {
    if len == 0 { start } else { start + len - 1 }
}

/// Syntax colour of one shown line: `(start, end, colour)` over its chars.
pub type Paint = Vec<(usize, usize, crate::syntax::Colour)>;

/// A file's text at the head, for the lines around its hunks (NEX-206):
/// each line as a terminal shows it, and the syntax colour of every line
/// when the whole file takes colour (one look per file, NEX-155); `None`
/// stays plain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileText {
    pub lines: Vec<String>,
    pub paint: Option<Vec<Paint>>,
    /// Per line: its hidden characters (NEX-242, `text::hidden_chars`).
    pub hidden_chars: Vec<usize>,
}

impl FileText {
    /// Split, clean and colour `text`: never on the UI loop (a file can
    /// have thousands of lines). `colour`: the screen shows syntax colour.
    pub fn new(path: &str, text: &str, colour: bool) -> Self {
        Self::new_while(path, text, colour, &|| true)
    }

    /// Stop optional syntax work when the caller no longer needs it.
    pub(crate) fn new_while(
        path: &str,
        text: &str,
        colour: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Self {
        let body = text.strip_suffix('\n').unwrap_or(text);
        let raw: Vec<&str> = if text.is_empty() {
            Vec::new()
        } else {
            body.split('\n').collect()
        };
        let lines: Vec<String> = raw.iter().map(|l| crate::text::shown_code(l)).collect();
        let hidden_chars = (0..raw.len())
            .map(|i| crate::text::hidden_chars(raw[i], i == 0))
            .collect();
        let paint = colour
            .then(|| crate::syntax::colour_text_upto_while(path, &raw, raw.len(), wanted))
            .flatten()
            .and_then(|colours| {
                raw.iter()
                    .zip(&lines)
                    .zip(colours)
                    .map(|((raw, shown), runs)| crate::syntax::paint(raw, shown, &runs?))
                    .collect()
            });
        Self {
            lines,
            paint,
            hidden_chars,
        }
    }
}

fn hunk_range(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let inner = line.strip_prefix("@@ ")?;
    let (ranges, _) = inner.split_once(" @@")?;
    let (old, new) = ranges.split_once(' ')?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, len): (u32, u32) = match s.split_once(',') {
            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
            None => (s.parse().ok()?, 1),
        };
        // Its lines, and the line after the place of an empty range, have
        // a number: the numbers are host text.
        start.checked_add(len.max(1))?;
        Some((start, len))
    };
    Some((
        range(old.strip_prefix('-')?)?,
        range(new.strip_prefix('+')?)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-206: a hunk's `@@` line gives where its lines start and end on
    /// each side, and GitHub's section text. A side with no lines sits
    /// after its start line.
    #[test]
    fn a_hunk_header_gives_its_span() {
        // The numbers are host text: none that the lines count past.
        for header in ["@@ -4294967295 +1 @@", "@@ -1 +4294967290,6 @@"] {
            assert_eq!(Span::of(header), None, "{header}");
            assert!(parse_patch(&format!("{header}\n-a\n+b")).is_err());
        }
        let last = Span::of("@@ -4294967294 +4294967294,0 @@").unwrap();
        assert_eq!((last.old_end(), last.new_first()), (u32::MAX - 1, u32::MAX));
        let s = Span::of("@@ -47,8 +47,11 @@ fn render(area: Rect) {").unwrap();
        assert_eq!(
            (s.old_start, s.old_len, s.new_start, s.new_len),
            (47, 8, 47, 11)
        );
        assert_eq!((s.old_end(), s.new_end()), (54, 57));
        assert_eq!(s.section, "fn render(area: Rect) {");
        let removed = Span::of("@@ -5,3 +4,0 @@").unwrap();
        assert_eq!((removed.new_end(), removed.new_first()), (4, 5));
        assert_eq!(removed.section, "");
        assert_eq!(Span::of("@@ -1 +1 @@").unwrap().new_end(), 1);
        assert_eq!(Span::of("not a header"), None);
    }

    /// NEX-206: a file's text splits into lines without a last empty one,
    /// each cleaned for the screen next to the host's text; colour only
    /// for a language gic knows.
    #[test]
    fn a_file_text_splits_cleans_and_colours() {
        let t = FileText::new("a.rs", "fn a() {\n\tlet x = 1;\n}\n", true);
        assert_eq!(t.lines, ["fn a() {", "    let x = 1;", "}"]);
        assert_eq!(t.hidden_chars, [0, 0, 0]);
        // NEX-242: a byte-order mark counts only off the first line's start.
        let hid = FileText::new("a.rs", "\u{FEFF}a\u{FE01}\u{202E}\n\u{FEFF}b\n", false);
        assert_eq!(
            (hid.lines, hid.hidden_chars),
            (vec![" a ".into(), " b".into()], vec![2, 1])
        );
        let paint = t.paint.expect("Rust takes colour");
        assert_eq!(paint.len(), 3);
        // `let` after the tab's four spaces: the colour is on the shown chars.
        assert!(
            paint[1].iter().any(|(a, b, _)| *a == 4 && *b == 7),
            "{:?}",
            paint[1]
        );
        assert_eq!(
            FileText::new("a.rs", "x", false).paint,
            None,
            "no colour asked"
        );
        assert_eq!(FileText::new("notes.unknownext", "x\ny", true).paint, None);
        assert_eq!(FileText::new("a.rs", "no end", true).lines.len(), 1);
        assert!(FileText::new("a.rs", "", true).lines.is_empty());
        assert_eq!(FileText::new("a.rs", "\n", true).lines, [""]);
    }

    fn kinds(h: &Hunk) -> Vec<(LineKind, Option<u32>, Option<u32>)> {
        h.lines.iter().map(|l| (l.kind, l.old, l.new)).collect()
    }

    /// The patch of a renamed file from the sandbox PR (2026-09-25).
    #[test]
    fn a_real_patch_parses_with_line_numbers() {
        let patch = "@@ -1,2 +1,4 @@\n # ngt-sandbox\n Throwaway repo for gic write tests (NEX-37)\n+\n+A new line in the renamed file.";
        let hunks = parse_patch(patch).unwrap();
        assert_eq!(hunks.len(), 1);
        use LineKind::*;
        assert_eq!(
            kinds(&hunks[0]),
            [
                (Context, Some(1), Some(1)),
                (Context, Some(2), Some(2)),
                (Added, None, Some(3)),
                (Added, None, Some(4)),
            ]
        );
        assert_eq!(hunks[0].lines[3].text, "A new line in the renamed file.");
    }

    #[test]
    fn several_hunks_removals_and_no_newline_notes() {
        let patch = "@@ -3,3 +3,2 @@ fn a()\n x\n-y\n z\n\\ No newline at end of file\n@@ -40 +39,2 @@\n-old\n+new\n+more";
        let hunks = parse_patch(patch).unwrap();
        use LineKind::*;
        assert_eq!(
            kinds(&hunks[0]),
            [
                (Context, Some(3), Some(3)),
                (Removed, Some(4), None),
                (Context, Some(5), Some(4)),
                (NoNewline, None, None),
            ]
        );
        assert_eq!(
            kinds(&hunks[1]),
            [
                (Removed, Some(40), None),
                (Added, None, Some(39)),
                (Added, None, Some(40))
            ]
        );
    }

    #[test]
    fn broken_patches_are_errors() {
        for bad in [
            "@@ -1,2 +1,2 @@\n a",
            "@@ -1 +1 @@\n a\n b",
            "@@ nonsense @@\n a",
            "junk\n@@ -1 +1 @@\n a",
            "@@ -1 +1 @@\n?what",
        ] {
            assert!(parse_patch(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_missing_patch_says_why() {
        let file = |status: &str, adds, dels| FileDiff {
            path: "x".into(),
            previous_path: None,
            status: FileStatus::parse(status),
            additions: adds,
            deletions: dels,
            patch: None,
            blob_oid: None,
        };
        assert_eq!(
            file("added", 0, 0).no_patch_reason().unwrap(),
            "binary file"
        );
        assert_eq!(
            file("modified", 40_000, 40_000).no_patch_reason().unwrap(),
            "too large to show here (80000 changed lines)"
        );
        assert_eq!(
            file("renamed", 0, 0).no_patch_reason().unwrap(),
            "no content change"
        );
        assert_eq!(FileStatus::parse("mystery").letter(), '?');
    }

    /// NEX-72: the old side is the new text with the hunks undone. A
    /// text that does not match the diff is refused, never used.
    #[test]
    fn the_old_side_is_the_new_text_with_the_hunks_undone() {
        let old = "a\nb\nc\nd\ne\nf\ng\n";
        let new = "a\nB\nc\nd\ne\nf\nG\nh\n";
        let patch = "@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -6,2 +6,3 @@\n f\n-g\n+G\n+h";
        let hunks = parse_patch(patch).unwrap();
        let got = sides(&hunks, Some(new)).unwrap();
        assert_eq!(got.old, old.lines().collect::<Vec<_>>());
        assert_eq!(got.new, new.lines().collect::<Vec<_>>());
        // A pure insertion names the line before it.
        let hunks = parse_patch("@@ -2,0 +3,1 @@\n+x").unwrap();
        let got = sides(&hunks, Some("a\nb\nx\nc")).unwrap();
        assert_eq!(got.old, ["a", "b", "c"]);
        // Without a final newline, and with a CR kept on both sides.
        let hunks = parse_patch("@@ -1 +1 @@\n-a\r\n+b\r").unwrap();
        assert_eq!(sides(&hunks, Some("b\r")).unwrap().old, ["a\r"]);
        // A text that does not match: a changed line, or too short.
        let hunks = parse_patch(patch).unwrap();
        assert!(sides(&hunks, Some("a\nX\nc\nd\ne\nf\nG\nh\n")).is_err());
        assert!(sides(&hunks, Some("a\nB\nc\n")).is_err());
        assert!(sides(&hunks, None).is_err());
        // A hunk that starts at line 0 with lines is refused.
        let bad = [Hunk {
            header: "@@ -0,1 +0,1 @@".into(),
            lines: vec![],
        }];
        assert!(sides(&bad, Some("a")).is_err());
    }

    /// An added or removed file needs no text: its hunk is the file.
    #[test]
    fn a_whole_file_hunk_is_its_own_text() {
        let hunks = parse_patch("@@ -0,0 +1,2 @@\n+a\n+b").unwrap();
        let got = sides(&hunks, None).unwrap();
        assert_eq!((got.old.len(), got.new), (0, vec!["a", "b"]));
        let hunks = parse_patch("@@ -1,2 +0,0 @@\n-a\n-b").unwrap();
        assert_eq!(sides(&hunks, None).unwrap().old, ["a", "b"]);
        // An insertion into a modified file is not a whole file.
        let hunks = parse_patch("@@ -5,0 +6,1 @@\n+x").unwrap();
        assert!(sides(&hunks, None).is_err());
    }

    /// The (removed, added) index pairs of a hunk's first hunk.
    fn paired(patch: &str) -> Vec<(usize, usize)> {
        let hunks = parse_patch(patch).unwrap();
        let texts: Vec<&str> = hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        pairs(&hunks[0].lines, &texts, &mut WORD_DIFF_BUDGET.clone())
            .into_iter()
            .map(|p| (p.removed, p.added))
            .collect()
    }

    /// NEX-47: runs of removed and added lines of the same length pair
    /// line by line, when the lines are alike enough.
    #[test]
    fn removed_and_added_runs_pair_line_by_line() {
        let patch = "@@ -1,4 +1,4 @@\n a\n-let b = 1;\n-let c = 2;\n+let b = 10;\n+something else entirely\n d";
        // b pairs with b; c is too unlike its partner.
        assert_eq!(paired(patch), [(1, 3)]);
    }

    /// NEX-155: runs of other lengths pair by likeness, in order: a
    /// comment added before a changed line pairs with nothing.
    #[test]
    fn unequal_runs_pair_by_likeness() {
        // Indented as shown (a tab is four spaces): the shared indent must
        // not pair the comment.
        let patch = "@@ -1,4 +1,5 @@\n func f() {\n-    if width < 80 {\n-        return fmt.Sprintf(\"narrow: %d\", width)\n+    // Narrow terminals use one column.\n+    if width < 100 {\n+        return fmt.Sprintf(\"narrow: %d columns\", width)\n }";
        assert_eq!(paired(patch), [(1, 4), (2, 5)]);
        let hunks = parse_patch(patch).unwrap();
        let texts: Vec<&str> = hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        let p = &pairs(&hunks[0].lines, &texts, &mut WORD_DIFF_BUDGET.clone())[0];
        assert_eq!((p.old.len(), p.old[0].clone()), (1, 15..17));
        assert_eq!((p.new.len(), p.new[0].clone()), (1, 15..18));
        // One removed line against two added ones.
        let patch =
            "@@ -1,1 +1,2 @@\n-let _guard = lock.lock();\n+let guard = lock.lock();\n+drop(guard);";
        assert_eq!(paired(patch), [(0, 1)]);
    }

    /// NEX-155: the search for a partner is bounded: a block compares at
    /// most as many line pairs as it has lines. A removed line that matches
    /// nothing uses up the tries; the next one finds no partner it would
    /// have found with more.
    #[test]
    fn the_partner_search_is_bounded() {
        let mut patch =
            String::from("@@ -1,2 +1,40 @@\n-unlike anything below\n-let x = compute(1);");
        for i in 0..39 {
            patch.push_str(&format!("\n+other_{i}()"));
        }
        patch.push_str("\n+let x = compute(2);");
        assert_eq!(paired(&patch), []);
        // With the far line near, it pairs.
        let near = "@@ -1,2 +1,3 @@\n-unlike anything below\n-let x = compute(1);\n+other()\n+let x = compute(2);\n+more()";
        assert_eq!(paired(near), [(1, 3)]);
    }

    fn word_changes(old: &str, new: &str) -> Option<(Changed, Changed)> {
        super::word_changes(old, new, &mut WORD_DIFF_BUDGET.clone())
    }

    /// The patch is host text: its word-level comparisons share a budget,
    /// and pairs past it only lose their marks.
    #[test]
    fn word_changes_stop_at_the_diffs_budget() {
        let patch = format!(
            "@@ -1,3 +1,3 @@{}{}",
            "\n-a = 1".repeat(3),
            "\n+a = 2".repeat(3)
        );
        let lines = &parse_patch(&patch).unwrap()[0].lines;
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        // Five tokens a line, with the spaces.
        let mut left = 60;
        assert_eq!(pairs(lines, &texts, &mut left).len(), 2);
        assert_eq!(left, 0);
    }

    /// Only the changed tokens are marked; code splits into identifiers
    /// and single signs. Too different, or too long, marks nothing.
    #[test]
    fn word_changes_mark_the_changed_tokens() {
        let (a, b) =
            word_changes("let value = compute(x, 1);", "let value = compute(y, 10);").unwrap();
        assert_eq!(a, [20..21, 23..24]);
        assert_eq!(b, [20..21, 23..25]);
        // An inserted argument: nothing removed, the insertion marked.
        let (a, b) = word_changes("call(a)", "call(a, b)").unwrap();
        assert!(a.is_empty());
        assert_eq!((b.len(), b[0].clone()), (1, 6..9));
        // Chars, not bytes: a wide char before the change.
        let (_, b) = word_changes("日本 x", "日本 y").unwrap();
        assert_eq!((b.len(), b[0].clone()), (1, 3..4));
        assert_eq!(
            word_changes("completely different", "nothing alike here at all"),
            None
        );
        let long = "x ".repeat(WORD_DIFF_MAX);
        assert_eq!(word_changes(&long, &format!("{long}y")), None);
        // NEX-155: shared indent and spaces do not make lines alike.
        assert_eq!(
            word_changes(
                "    if width < 80 {",
                "    // Narrow terminals use one column."
            ),
            None
        );
    }
}
