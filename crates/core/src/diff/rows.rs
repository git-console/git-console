//! A diff laid out as rows (NEX-109): every file in one scroll, a header
//! per file, then its note or its hunks and lines. Built once per diff, on
//! a blocking thread when the session reads the diff, so the UI loop only
//! swaps the rows in and a frame reads only the rows it shows.
//!
//! NEX-156 adds two ways to show the rows (generated files open or
//! folded) and the file tree. Both grow with the diff, so they are built
//! here too.

use std::collections::BTreeMap;

use super::generated::generated;
use super::moves::{self, Moves};
use super::order::{Order, arrange, arrange_by};
use super::{Changed, DiffLine, FileDiff, LineKind, PrDiff, WORD_DIFF_BUDGET, pairs, parse_patch};
use crate::text::{hidden_chars, shown_code};

/// One row of the scroll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// The diff has this many generated files (NEX-156): the first row,
    /// when there are any.
    Generated(usize),
    /// A file's header; the index into the diff's files.
    File(usize),
    /// A generated file's lines are folded (NEX-156). Only the folded
    /// layout shows it.
    Folded,
    /// Why a file shows no lines. Our text or the parser's; clean it to
    /// show it.
    Note(String),
    /// A hunk's `@@` line, as the host sent it: clean it to show it.
    Hunk(String),
    Line(LineRow),
}

/// One line of a hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRow {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// The text as a terminal shows it (`text::shown_code`).
    pub text: String,
    /// Char ranges of `text` that changed against its paired line
    /// (NEX-47); empty when the line has no partner.
    pub changed: Changed,
    /// The line as the host sent it: syntax colour is found on it.
    pub raw: String,
    /// Hidden characters in `raw` (NEX-242, `text::hidden_chars`): text a
    /// person cannot see, bidi controls, odd spaces.
    pub hidden_chars: usize,
    /// A line of a patch of patches (NEX-247): what the line is inside its
    /// patch. `kind` then says what happened to it between the two
    /// patches, and `text` starts with the patch's own mark. `None`: a
    /// line of a file's diff.
    pub inner: Option<Inner>,
    /// A changed line whose paired line differs from it only in
    /// whitespace (NEX-258, git's `-w` rule): the k-th removed line of a
    /// run against the k-th added line after it.
    pub space_only: bool,
    /// The move its block is in (NEX-300), by index into `Moves::list`:
    /// the same text, removed in one place and added in another.
    pub moved: Option<usize>,
}

/// What a line of a patch of patches is inside its patch (NEX-247), as
/// `git range-diff` shows it in its inner column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inner {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`.
    NoNewline,
    /// Where a hunk of the patch starts.
    Hunk,
}

/// The rows one way of showing the diff draws, in order (NEX-156).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    /// Indices into `DiffRows::rows`.
    pub rows: Vec<usize>,
    /// The place in `rows` of each file's header, by file index.
    pub files: Vec<usize>,
    /// The places in `rows` of the hunk headers, in order.
    pub hunks: Vec<usize>,
}

/// One row of the file tree (NEX-156): folders first, then files, each
/// by name. In another order than path (NEX-258) the tree is a flat list
/// of the files in that order, each by its whole path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    /// How many folders it is in.
    pub depth: usize,
    pub node: TreeNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeNode {
    /// A folder. A chain of folders that hold only one folder each shows
    /// as one row (`src/core`), as GitHub's tree does.
    Folder {
        name: String,
        additions: u64,
        deletions: u64,
        /// Files in it, at any depth.
        files: usize,
        /// The tree row after its last file.
        end: usize,
    },
    /// A file, by its index into the diff's files, and its name in its
    /// folder.
    File { index: usize, name: String },
    /// The generated files (NEX-258, founder 2026-11-02): one group after
    /// the others, each of its files under it by its whole path.
    Generated {
        files: usize,
        additions: u64,
        deletions: u64,
    },
}

/// A diff and its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRows {
    pub diff: PrDiff,
    pub rows: Vec<Row>,
    /// The row of each file's header, by file index.
    pub file_rows: Vec<usize>,
    /// Digits of the largest line number, at least 1.
    pub number_width: usize,
    /// Per file: a tool writes it (`generated::generated`, NEX-156).
    pub generated: Vec<bool>,
    /// Per file: the hidden characters in its hunks' lines
    /// (`LineRow::hidden_chars`, NEX-242).
    pub hidden_chars: Vec<usize>,
    /// Every file with its lines.
    pub open: Layout,
    /// Generated files folded to their header and one line.
    pub folded: Layout,
    pub tree: Vec<TreeRow>,
    /// The order of the files (NEX-258).
    pub order: Order,
    /// Each hunk's seen-mark hash (NEX-258, `seen::hunk_hash`), by the
    /// row of its header, in row order; a generated file's hunks have
    /// none. Hashed here, off the UI loop: a 4 MiB line took 9 ms to hash
    /// on it (NEX-275).
    pub hunk_hashes: Vec<(usize, u64)>,
    /// The rows of the hunk heads whose every change only touches
    /// whitespace (NEX-258), in row order: `W` folds them.
    pub space_hunks: Vec<usize>,
    /// The code that moved (NEX-300).
    pub moves: Moves,
}

/// Which layouts show a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum In {
    Both,
    Open,
    Folded,
}

impl DiffRows {
    /// Parse every patch, clean every line and find the changed words.
    /// Slow for a big diff (about 20 ms for 20,000 lines): never on the UI
    /// loop.
    pub fn new(diff: PrDiff) -> Self {
        Self::ordered(diff, Order::Path)
    }

    /// As `new`, with the files of `diff` (in the host's order) put into
    /// `order` first (NEX-258). Every index into the files is then the
    /// file's place on screen.
    pub fn ordered(mut diff: PrDiff, order: Order) -> Self {
        arrange(&mut diff.files, order);
        let mut words = WORD_DIFF_BUDGET;
        let files = diff
            .files
            .iter()
            .map(|f| {
                let mut rows = Vec::new();
                push_file(&mut rows, f, &mut words);
                rows
            })
            .collect();
        let mut rows = Self::with_rows(diff, files);
        if order != Order::Path {
            rows.tree = flat(&rows.diff.files, &rows.generated);
            rows.order = order;
        }
        rows.hunk_hashes = hunk_hashes(&rows);
        rows
    }

    /// As `with_rows`, with the files and their rows put into `order`
    /// (NEX-299: the change since my review). No seen marks: these rows
    /// are not the PR's.
    pub fn ordered_rows(mut diff: PrDiff, files: Vec<Vec<Row>>, order: Order) -> Self {
        let mut paired: Vec<(FileDiff, Vec<Row>)> = std::mem::take(&mut diff.files)
            .into_iter()
            .zip(files)
            .collect();
        arrange_by(&mut paired, order, |(f, _)| f);
        let (files, rows): (Vec<FileDiff>, Vec<Vec<Row>>) = paired.into_iter().unzip();
        diff.files = files;
        let mut out = Self::with_rows(diff, rows);
        if order != Order::Path {
            out.tree = flat(&out.diff.files, &out.generated);
            out.order = order;
        }
        out
    }

    /// The seen-mark hash of the hunk whose header is row `row`.
    pub fn hunk_hash(&self, row: usize) -> Option<u64> {
        let at = self
            .hunk_hashes
            .binary_search_by_key(&row, |(r, _)| *r)
            .ok()?;
        Some(self.hunk_hashes[at].1)
    }

    /// The diff with each file's rows given (`files`, by file index): what
    /// comes under its header. A patch of patches (NEX-247) builds its own.
    pub fn with_rows(diff: PrDiff, files: Vec<Vec<Row>>) -> Self {
        let generated: Vec<bool> = diff.files.iter().map(|f| generated(&f.path)).collect();
        let mut rows = Vec::new();
        let mut shown = Vec::new();
        let count = generated.iter().filter(|g| **g).count();
        if count > 0 {
            rows.push(Row::Generated(count));
            shown.push(In::Both);
        }
        let mut file_rows = Vec::with_capacity(diff.files.len());
        let mut hidden_chars = Vec::with_capacity(diff.files.len());
        let mut files = files.into_iter();
        for (i, is_generated) in generated.iter().enumerate() {
            file_rows.push(rows.len());
            rows.push(Row::File(i));
            shown.push(In::Both);
            let content = if *is_generated {
                rows.push(Row::Folded);
                shown.push(In::Folded);
                In::Open
            } else {
                In::Both
            };
            let first = rows.len();
            rows.extend(files.next().unwrap_or_default());
            hidden_chars.push(
                rows[first..]
                    .iter()
                    .map(|r| match r {
                        Row::Line(l) => l.hidden_chars,
                        _ => 0,
                    })
                    .sum(),
            );
            shown.resize(rows.len(), content);
        }
        let number_width = rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => l.old.max(l.new).map(|n| n.to_string().len()),
                _ => None,
            })
            .max()
            .unwrap_or(1);
        let layout = |skip: In| {
            let mut l = Layout::default();
            for (at, (row, how)) in rows.iter().zip(&shown).enumerate() {
                if *how == skip {
                    continue;
                }
                match row {
                    Row::File(_) => l.files.push(l.rows.len()),
                    Row::Hunk(_) => l.hunks.push(l.rows.len()),
                    _ => {}
                }
                l.rows.push(at);
            }
            l
        };
        let open = layout(In::Folded);
        let folded = layout(In::Open);
        let tree = tree(&diff.files, &generated);
        let space_hunks = space_hunks(&rows);
        let moves = moves::mark(&mut rows, &diff.files, &generated, diff.complete());
        Self {
            diff,
            rows,
            file_rows,
            number_width,
            generated,
            hidden_chars,
            open,
            folded,
            tree,
            order: Order::Path,
            hunk_hashes: Vec::new(),
            space_hunks,
            moves,
        }
    }

    pub fn files(&self) -> &[FileDiff] {
        &self.diff.files
    }
}

/// Each hunk's hash over its file's path and its lines (`seen::hunk_hash`),
/// by the row of its header. A generated file is folded and not
/// reviewed: no marks, so no hash.
fn hunk_hashes(d: &DiffRows) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    for (i, f) in d.diff.files.iter().enumerate() {
        if d.generated.get(i).copied().unwrap_or(false) {
            continue;
        }
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let mut r = start;
        while r < end {
            if !matches!(d.rows[r], Row::Hunk(_)) {
                r += 1;
                continue;
            }
            let next = (r + 1..end)
                .find(|k| matches!(d.rows[*k], Row::Hunk(_)))
                .unwrap_or(end);
            let lines = d.rows[r + 1..next].iter().filter_map(|row| match row {
                Row::Line(l) => Some((sign(l.kind), l.raw.as_str())),
                _ => None,
            });
            out.push((r, crate::seen::hunk_hash(&f.path, lines)));
            r = next;
        }
    }
    out
}

/// A line's mark in a patch, for its hash.
fn sign(k: LineKind) -> char {
    match k {
        LineKind::Added => '+',
        LineKind::Removed => '-',
        LineKind::Context => ' ',
        LineKind::NoNewline => '\\',
    }
}

/// The rows of one file: its note, or its hunks and lines. `words`: what
/// is left of the diff's `WORD_DIFF_BUDGET`.
fn push_file(rows: &mut Vec<Row>, f: &FileDiff, words: &mut usize) {
    if let Some(reason) = f.no_patch_reason() {
        rows.push(Row::Note(reason));
        return;
    }
    let patch = f.patch.as_deref().unwrap_or_default();
    match parse_patch(patch) {
        Err(e) => rows.push(Row::Note(format!("cannot show this patch: {e}"))),
        Ok(hunks) => {
            for h in hunks {
                rows.push(Row::Hunk(h.header));
                let space = space_only(&h.lines);
                // Word-level changes of paired lines, on the text as shown
                // (NEX-47, NEX-155).
                let shown: Vec<String> = h.lines.iter().map(|l| shown_code(&l.text)).collect();
                let mut changed: Vec<Changed> = vec![Vec::new(); h.lines.len()];
                for p in pairs(&h.lines, &shown, words) {
                    changed[p.removed] = p.old;
                    changed[p.added] = p.new;
                }
                for (((l, text), changed), space_only) in
                    h.lines.into_iter().zip(shown).zip(changed).zip(space)
                {
                    // A byte-order mark starts a file's first line.
                    let first = l.old == Some(1) || l.new == Some(1);
                    rows.push(Row::Line(LineRow {
                        hidden_chars: hidden_chars(&l.text, first),
                        kind: l.kind,
                        old: l.old,
                        new: l.new,
                        text,
                        changed,
                        raw: l.text,
                        inner: None,
                        space_only,
                        moved: None,
                    }));
                }
            }
        }
    }
}

/// Per line of a hunk: a changed line whose paired line differs only in
/// whitespace (NEX-258, git's `-w`). In each run of removed lines and the
/// added lines after it, the k-th removed pairs with the k-th added.
fn space_only(lines: &[DiffLine]) -> Vec<bool> {
    // git's whitespace: ASCII only (`XDL_ISSPACE`). A no-break or other
    // odd space is a change: it is what the hidden-character marks
    // catch (NEX-242; review of #369).
    let space = |c: &char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c');
    let same = |a: &str, b: &str| {
        a.chars()
            .filter(|c| !space(c))
            .eq(b.chars().filter(|c| !space(c)))
    };
    let mut out = vec![false; lines.len()];
    let mut at = 0;
    while at < lines.len() {
        if lines[at].kind != LineKind::Removed && lines[at].kind != LineKind::Added {
            at += 1;
            continue;
        }
        let removed: Vec<usize> = (at..lines.len())
            .take_while(|i| lines[*i].kind == LineKind::Removed)
            .collect();
        let from = at + removed.len();
        let added: Vec<usize> = (from..lines.len())
            .take_while(|i| lines[*i].kind == LineKind::Added)
            .collect();
        for (r, a) in removed.iter().zip(&added) {
            if same(&lines[*r].text, &lines[*a].text) {
                out[*r] = true;
                out[*a] = true;
            }
        }
        at = from + added.len();
    }
    out
}

/// The rows of the hunk heads whose every changed line differs from its
/// pair only in whitespace (NEX-258), in row order.
fn space_hunks(rows: &[Row]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut head: Option<(usize, bool, bool)> = None;
    let close = |head: &mut Option<(usize, bool, bool)>, out: &mut Vec<usize>| {
        if let Some((r, any, all)) = head.take()
            && any
            && all
        {
            out.push(r);
        }
    };
    for (r, row) in rows.iter().enumerate() {
        match row {
            Row::Hunk(_) => {
                close(&mut head, &mut out);
                head = Some((r, false, true));
            }
            Row::Line(l) if matches!(l.kind, LineKind::Added | LineKind::Removed) => {
                if let Some((_, any, all)) = head.as_mut() {
                    *any = true;
                    *all &= l.space_only;
                }
            }
            Row::Line(_) => {}
            _ => close(&mut head, &mut out),
        }
    }
    close(&mut head, &mut out);
    out
}

/// A folder of the tree while it is built.
#[derive(Default)]
struct Dir<'a> {
    dirs: BTreeMap<&'a str, Dir<'a>>,
    files: Vec<(&'a str, usize)>,
}

/// The most folders of a path that get a level of their own. `put` and
/// the drop of a `Dir` go one call deeper per level: 50,000 levels ended
/// gic with a full stack (#1027). git's own paths stay under 4,096 bytes.
const MAX_LEVELS: usize = 256;

/// The file tree of `files` (NEX-156); the generated ones in their group
/// at the end (NEX-258).
fn tree(files: &[FileDiff], generated: &[bool]) -> Vec<TreeRow> {
    let mut root = Dir::default();
    for (i, f) in files.iter().enumerate() {
        if generated.get(i).copied().unwrap_or(false) {
            continue;
        }
        let (folders, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
        let mut dir = &mut root;
        // The last part holds what is deeper, as one folder's name.
        for part in folders.splitn(MAX_LEVELS, '/').filter(|p| !p.is_empty()) {
            dir = dir.dirs.entry(part).or_default();
        }
        dir.files.push((name, i));
    }
    let mut out = Vec::with_capacity(files.len() + 1);
    put(&root, 0, files, &mut out);
    group_generated(files, generated, &mut out);
    out
}

/// The files in their order, each by its whole path (NEX-258); the
/// generated ones in their group at the end.
fn flat(files: &[FileDiff], generated: &[bool]) -> Vec<TreeRow> {
    let mut out: Vec<TreeRow> = files
        .iter()
        .enumerate()
        .filter(|(i, _)| !generated.get(*i).copied().unwrap_or(false))
        .map(|(index, f)| TreeRow {
            depth: 0,
            node: TreeNode::File {
                index,
                name: f.path.clone(),
            },
        })
        .collect();
    group_generated(files, generated, &mut out);
    out
}

/// The generated files' group, and each of them by its whole path, at
/// the end of `out`. No generated file: no group.
fn group_generated(files: &[FileDiff], generated: &[bool], out: &mut Vec<TreeRow>) {
    let ours: Vec<usize> = (0..files.len())
        .filter(|i| generated.get(*i).copied().unwrap_or(false))
        .collect();
    if ours.is_empty() {
        return;
    }
    out.push(TreeRow {
        depth: 0,
        node: TreeNode::Generated {
            files: ours.len(),
            additions: ours.iter().map(|i| files[*i].additions).sum(),
            deletions: ours.iter().map(|i| files[*i].deletions).sum(),
        },
    });
    out.extend(ours.into_iter().map(|index| TreeRow {
        depth: 1,
        node: TreeNode::File {
            index,
            name: files[index].path.clone(),
        },
    }));
}

/// Put the rows of `dir` at `depth` into `out`. Returns its added and
/// removed lines and its file count.
fn put(
    dir: &Dir<'_>,
    depth: usize,
    files: &[FileDiff],
    out: &mut Vec<TreeRow>,
) -> (u64, u64, usize) {
    let mut sum = (0, 0, 0);
    for (name, first) in &dir.dirs {
        let mut name = (*name).to_owned();
        let mut sub = first;
        while sub.files.is_empty()
            && sub.dirs.len() == 1
            && let Some((next, inner)) = sub.dirs.iter().next()
        {
            name.push('/');
            name.push_str(next);
            sub = inner;
        }
        let at = out.len();
        out.push(TreeRow {
            depth,
            node: TreeNode::Folder {
                name,
                additions: 0,
                deletions: 0,
                files: 0,
                end: 0,
            },
        });
        let (a, d, n) = put(sub, depth + 1, files, out);
        let after = out.len();
        if let TreeNode::Folder {
            additions,
            deletions,
            files,
            end,
            ..
        } = &mut out[at].node
        {
            (*additions, *deletions, *files, *end) = (a, d, n, after);
        }
        sum = (sum.0 + a, sum.1 + d, sum.2 + n);
    }
    let mut own = dir.files.clone();
    own.sort_unstable();
    for (name, index) in own {
        let f = &files[index];
        sum = (sum.0 + f.additions, sum.1 + f.deletions, sum.2 + 1);
        out.push(TreeRow {
            depth,
            node: TreeNode::File {
                index,
                name: name.to_owned(),
            },
        });
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::FileStatus;

    fn file(path: &str, patch: Option<&str>) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: patch.map(Into::into),
            blob_oid: None,
        }
    }

    fn rows(files: Vec<FileDiff>) -> DiffRows {
        DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files_total: files.len() as u64,
            files,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })
    }

    /// Headers, notes, hunks and lines in order; each file's header row;
    /// the widest line number; the text as a terminal shows it.
    #[test]
    fn a_diff_becomes_rows() {
        let d = rows(vec![
            file("a.rs", Some("@@ -9,2 +9,2 @@\n x\n-\ty\n+\ty 👋🏽")),
            file("big.rs", None),
            file("c.rs", Some("@@ -1 +1 @@\n-m\n+n\n@@ -120 +120 @@\n-p\n+q")),
        ]);
        assert_eq!(d.file_rows, [0, 5, 7]);
        assert_eq!(d.number_width, 3);
        let kinds: Vec<String> = d
            .rows
            .iter()
            .map(|r| match r {
                Row::Generated(n) => format!("generated {n}"),
                Row::File(i) => format!("file {i}"),
                Row::Folded => "folded".into(),
                Row::Note(n) => format!("note {n}"),
                Row::Hunk(h) => format!("hunk {h}"),
                Row::Line(l) => format!("{:?} {:?}", l.kind, l.text),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "file 0",
                "hunk @@ -9,2 +9,2 @@",
                "Context \"x\"",
                "Removed \"    y\"",
                "Added \"    y 👋\"",
                "file 1",
                "note too large to show here (2 changed lines)",
                "file 2",
                "hunk @@ -1 +1 @@",
                "Removed \"m\"",
                "Added \"n\"",
                "hunk @@ -120 +120 @@",
                "Removed \"p\"",
                "Added \"q\"",
            ]
        );
        let Row::Line(added) = &d.rows[4] else {
            panic!("{:?}", d.rows[4])
        };
        assert_eq!(added.raw, "\ty 👋🏽", "raw text kept for syntax colour");
        let changed: Vec<(usize, usize)> = added.changed.iter().map(|r| (r.start, r.end)).collect();
        assert_eq!(changed, [(5, 7)], "the added word, on the shown text");
        // Without generated files both layouts show every row.
        assert_eq!(d.open, d.folded);
        assert_eq!(d.open.rows, (0..d.rows.len()).collect::<Vec<_>>());
        assert_eq!(d.open.files, [0, 5, 7]);
        assert_eq!(d.open.hunks, [1, 8, 11]);
    }

    /// NEX-242: each line counts its hidden characters (a
    /// variation-selector run, a bidi override); each file sums its
    /// lines, chars not lines. An emoji sequence and the byte-order mark
    /// at the start of line 1 do not count (review of #276).
    #[test]
    fn lines_and_files_count_hidden_characters() {
        let d = rows(vec![
            file(
                "a.rs",
                Some("@@ -1,2 +1,3 @@\n-x\n+x\u{FE01}\u{FE02}\n \u{202E}y\n+\tz"),
            ),
            file("b.rs", Some("@@ -1 +1 @@\n-m\n+n")),
            file(
                "c.rs",
                Some("@@ -0,0 +1,2 @@\n+\u{FEFF}fn a() {}\n+// 👩\u{200D}💻 \u{FEFF}"),
            ),
        ]);
        let lines: Vec<(String, usize)> = d
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => Some((l.text.clone(), l.hidden_chars)),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("x".into(), 0),
                ("x".into(), 2),
                (" y".into(), 1),
                ("    z".into(), 0),
                ("m".into(), 0),
                ("n".into(), 0),
                (" fn a() {}".into(), 0),
                ("// 👩 💻  ".into(), 1),
            ]
        );
        assert_eq!(d.hidden_chars, [3, 0, 1]);
    }

    /// NEX-156: generated files are counted at the top and folded to their
    /// header and one line; open, they show every line. Nothing is
    /// dropped: both layouts have every file.
    #[test]
    fn generated_files_fold_and_are_counted() {
        let d = rows(vec![
            file("Cargo.lock", Some("@@ -1 +1 @@\n-a\n+b")),
            file("src/a.rs", Some("@@ -1 +1 @@\n-m\n+n")),
            file("web/package-lock.json", None),
        ]);
        assert_eq!(d.generated, [true, false, true]);
        assert_eq!(d.rows[0], Row::Generated(2));
        let shown = |l: &Layout| -> Vec<String> {
            l.rows
                .iter()
                .map(|&r| match &d.rows[r] {
                    Row::Generated(n) => format!("{n} generated"),
                    Row::File(i) => d.files()[*i].path.clone(),
                    Row::Folded => "folded".into(),
                    Row::Note(_) => "note".into(),
                    Row::Hunk(_) => "hunk".into(),
                    Row::Line(l) => l.text.clone(),
                })
                .collect()
        };
        assert_eq!(
            shown(&d.folded),
            [
                "2 generated",
                "Cargo.lock",
                "folded",
                "src/a.rs",
                "hunk",
                "m",
                "n",
                "web/package-lock.json",
                "folded",
            ]
        );
        assert_eq!(
            shown(&d.open),
            [
                "2 generated",
                "Cargo.lock",
                "hunk",
                "a",
                "b",
                "src/a.rs",
                "hunk",
                "m",
                "n",
                "web/package-lock.json",
                "note",
            ]
        );
        assert_eq!(d.folded.files, [1, 3, 7]);
        assert_eq!(d.folded.hunks, [4]);
        assert_eq!(d.open.files, [1, 5, 9]);
        assert_eq!(d.open.hunks, [2, 6]);
    }

    /// NEX-258: in another order the files come in that order, and every
    /// index (header rows, layouts, the tree) follows it; the tree is flat.
    #[test]
    fn an_order_arranges_the_rows_and_flattens_the_tree() {
        let mut big = file("src/big.rs", Some("@@ -1 +1 @@\n-a\n+b"));
        big.additions = 30;
        let d = DiffRows::ordered(
            PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files_total: 2,
                files: vec![file("README.md", Some("@@ -1 +1 @@\n-m\n+n")), big],
                fetched_at_ms: 0,
                blob_oids_known: true,
            },
            Order::Largest,
        );
        assert_eq!(d.order, Order::Largest);
        let paths: Vec<&str> = d.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["src/big.rs", "README.md"]);
        assert_eq!(d.rows[d.file_rows[0]], Row::File(0));
        let Row::Line(first) = &d.rows[d.file_rows[0] + 2] else {
            panic!("{:?}", d.rows)
        };
        assert_eq!(first.text, "a", "the big file's lines come first");
        let tree: Vec<String> = d
            .tree
            .iter()
            .map(|t| match &t.node {
                TreeNode::File { index, name } => format!("{} {name} #{index}", t.depth),
                TreeNode::Folder { name, .. } => format!("folder {name}"),
                TreeNode::Generated { files, .. } => format!("generated {files}"),
            })
            .collect();
        assert_eq!(tree, ["0 src/big.rs #0", "0 README.md #1"]);
        assert_eq!(rows(d.diff.files.clone()).order, Order::Path);
    }

    /// NEX-258 (founder 2026-11-02): generated files leave their folders
    /// for one group at the end of the tree, with their counts; a folder
    /// left with no file goes. In another order too.
    #[test]
    fn generated_files_group_at_the_end_of_the_tree() {
        let lock = |p: &str, n| {
            let mut f = file(p, None);
            f.additions = n;
            f.deletions = 1;
            f
        };
        let files = vec![
            file("src/a.rs", Some("@@ -1 +1 @@\n-a\n+b")),
            lock("web/package-lock.json", 900),
            lock("Cargo.lock", 4),
        ];
        let show = |d: &DiffRows| -> Vec<String> {
            d.tree
                .iter()
                .map(|t| match &t.node {
                    TreeNode::File { index, name } => format!("{} {name} #{index}", t.depth),
                    TreeNode::Folder { name, .. } => format!("folder {name}"),
                    TreeNode::Generated {
                        files,
                        additions,
                        deletions,
                    } => format!("generated {files} +{additions} -{deletions}"),
                })
                .collect()
        };
        let d = rows(files.clone());
        assert_eq!(
            show(&d),
            [
                "folder src",
                "1 a.rs #0",
                "generated 2 +904 -2",
                "1 web/package-lock.json #1",
                "1 Cargo.lock #2",
            ]
        );
        let d = DiffRows::ordered(
            PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files_total: 3,
                files,
                fetched_at_ms: 0,
                blob_oids_known: true,
            },
            Order::Largest,
        );
        assert_eq!(show(&d)[0], "0 src/a.rs #0");
        assert_eq!(show(&d)[1], "generated 2 +904 -2");
    }

    /// NEX-258 (founder 2026-11-02): a changed line whose pair differs
    /// only in whitespace is marked, by git's `-w` rule (the k-th removed
    /// line of a run against the k-th added one); a hunk whose every
    /// change is such a line is listed. An added blank line is a change.
    #[test]
    fn whitespace_only_lines_and_hunks_are_marked() {
        let d = rows(vec![file(
            "a.rs",
            Some(concat!(
                "@@ -1,3 +1,3 @@\n",
                " fn a() {\n",
                "-  x();\n",
                "+    x();\n",
                " }\n",
                "@@ -10,2 +10,3 @@\n",
                "-let y = 1;\n",
                "+let  y  =  1;\n",
                "+let z = 2;\n",
                " end\n",
                "@@ -20,1 +21,2 @@\n",
                " a\n",
                "+\n",
                "@@ -30,1 +32,1 @@\n",
                "-say(\"a b\");\n",
                "+say(\"a\u{a0}b\");\n",
            )),
        )]);
        let marks: Vec<(String, bool)> = d
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) if l.kind != LineKind::Context => {
                    Some((l.text.trim().to_owned(), l.space_only))
                }
                _ => None,
            })
            .collect();
        let m = |t: &str, b| (t.to_owned(), b);
        assert_eq!(
            marks,
            [
                m("x();", true),
                m("x();", true),
                m("let y = 1;", true),
                m("let  y  =  1;", true),
                m("let z = 2;", false),
                m("", false),
                // A no-break space is a change, never whitespace (git's
                // `-w` takes ASCII only).
                m("say(\"a b\");", false),
                m("say(\"a b\");", false),
            ]
        );
        let heads: Vec<usize> = d
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Hunk(_)))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(d.space_hunks, [heads[0]], "only the first hunk");
    }

    /// NEX-275: each hunk's seen hash is made with the rows, over its
    /// file's path and its lines' marks and raw text, as the view made it
    /// before (stored marks stay valid); a generated file has none.
    #[test]
    fn hunks_are_hashed_with_the_rows() {
        let d = rows(vec![
            file("a.rs", Some("@@ -1 +1 @@\n-x\n+y\n@@ -9 +9 @@\n z")),
            file("Cargo.lock", Some("@@ -1 +1 @@\n-a\n+b")),
        ]);
        let want = |lines: &[(char, &str)]| crate::seen::hunk_hash("a.rs", lines.iter().copied());
        assert_eq!(
            d.hunk_hashes,
            [
                (2, want(&[('-', "x"), ('+', "y")])),
                (5, want(&[(' ', "z")]))
            ]
        );
        assert_eq!(d.hunk_hash(2), Some(want(&[('-', "x"), ('+', "y")])));
        assert_eq!(d.hunk_hash(3), None, "not a hunk's row");
    }

    /// NEX-299: rows built per file move with their file into the order
    /// asked, and the tree follows it.
    #[test]
    fn given_rows_move_with_their_file() {
        let mut big = file("big.rs", None);
        big.additions = 40;
        let diff = PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![file("a.rs", None), big],
            files_total: 2,
            fetched_at_ms: 0,
            blob_oids_known: true,
        };
        let note = |n: &str| vec![Row::Note(n.into())];
        let d = DiffRows::ordered_rows(diff, vec![note("of a"), note("of big")], Order::Largest);
        assert_eq!(d.files()[0].path, "big.rs");
        assert_eq!(d.rows[d.file_rows[0] + 1], Row::Note("of big".into()));
        assert_eq!(d.rows[d.file_rows[1] + 1], Row::Note("of a".into()));
        assert_eq!(d.order, Order::Largest);
        assert!(
            matches!(&d.tree[0].node, TreeNode::File { name, .. } if name == "big.rs"),
            "{:?}",
            d.tree
        );
    }

    /// NEX-156: the tree lists folders first, then files, each by name;
    /// a folder that holds only one folder joins it; each folder counts
    /// its lines and files at any depth.
    #[test]
    fn the_tree_puts_folders_first_with_their_counts() {
        let mut files = vec![
            file("README.md", None),
            file("src/b.rs", None),
            file("src/core/a.rs", None),
            file("src/a.rs", None),
            file("docs/specs/x/y.md", None),
            file("Cargo.lock", None),
        ];
        for (i, f) in files.iter_mut().enumerate() {
            f.additions = 10 * i as u64;
            f.deletions = i as u64;
        }
        let d = rows(files);
        let tree: Vec<String> = d
            .tree
            .iter()
            .map(|t| {
                let pad = "  ".repeat(t.depth);
                match &t.node {
                    TreeNode::Folder {
                        name,
                        additions,
                        deletions,
                        files,
                        end,
                    } => format!("{pad}{name}/ +{additions} -{deletions} {files} files, to {end}"),
                    TreeNode::File { index, name } => format!("{pad}{name} #{index}"),
                    TreeNode::Generated { files, .. } => format!("{pad}generated {files}"),
                }
            })
            .collect();
        assert_eq!(
            tree,
            [
                "docs/specs/x/ +40 -4 1 files, to 2",
                "  y.md #4",
                "src/ +60 -6 3 files, to 7",
                "  core/ +20 -2 1 files, to 5",
                "    a.rs #2",
                "  a.rs #3",
                "  b.rs #1",
                "README.md #0",
                // NEX-258: a lock file is in the generated group.
                "generated 1",
                "  Cargo.lock #5",
            ]
        );
    }

    /// #1027: 50,000 levels ended gic with a full stack.
    #[test]
    fn a_path_with_thousands_of_folders_makes_a_tree() {
        let deep = format!("{}z.rs", "a/".repeat(60_000));
        let files = vec![file(&deep, None), file("a/b.rs", None)];
        let rows = tree(&files, &[]);
        let names: Vec<(usize, &str)> = rows
            .iter()
            .map(|r| match &r.node {
                TreeNode::Folder { name, .. } | TreeNode::File { name, .. } => {
                    (r.depth, name.as_str())
                }
                _ => panic!("no other row"),
            })
            .collect();
        // `a` holds both; the rest of the deep path is one row, whole.
        let rest = ["a"; 59_999].join("/");
        assert_eq!(
            names,
            [(0, "a"), (1, rest.as_str()), (2, "z.rs"), (1, "b.rs")]
        );
    }
}
