//! Moved code in a diff (NEX-300): blocks of removed lines that come back
//! as added lines in another place, in any file of the diff.
//!
//! The anchor rule of the spike on NEX-300 (49 public PRs, 258 labelled
//! moves): 92% of its marks are true, against 79% for git's
//! `--color-moved=blocks`. A line whose text is not repeated says where
//! its block came from; text that occurs more often says nothing. Linear
//! in the diff's size.

use std::collections::HashMap;

use super::rows::Row;
use super::{FileDiff, LineKind};

/// Above this many changed lines no move is looked for: GitHub's own
/// `.diff` stops there.
pub const MAX_CHANGED: usize = 20_000;
/// A block holds at least this many letters and digits.
const MIN_ALPHANUMERIC: usize = 20;

/// One side of a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// The index into the diff's files.
    pub file: usize,
    /// The index into `DiffRows::rows` of its first line.
    pub row: usize,
    /// Its first and last line number, on its side of the diff.
    pub first: u32,
    pub last: u32,
}

/// A block of lines that moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    /// Where it was: removed lines.
    pub old: Side,
    /// Where it is now: added lines.
    pub new: Side,
    /// How many columns its indent grew, as the screen shows it.
    pub indent: i64,
    /// Lines that changed inside it. They are not marked as moved.
    pub changed: usize,
}

/// How far the diff was searched for moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Checked {
    /// Every changed line, except those of generated files.
    #[default]
    All,
    /// Some lines are not here: a file has no patch, or the file list is
    /// cut. A move can be missing.
    Partial,
    /// Nothing: more than `MAX_CHANGED` changed lines.
    TooLarge,
    /// Nothing: a patch of patches has no moves.
    No,
}

/// The moves of a diff.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Moves {
    /// In the order of the new places. `LineRow::moved` indexes it.
    pub list: Vec<Move>,
    pub checked: Checked,
}

/// A changed line.
struct Changed<'a> {
    row: usize,
    added: bool,
    file: usize,
    /// The row of its hunk's head.
    hunk: usize,
    /// Its run of lines of one kind, and the stretch of changed lines
    /// that run is in.
    run: usize,
    stretch: usize,
    number: u32,
    /// It was edited in place: its hunk pairs it with a line that it
    /// replaced, or that replaced it. Such a line is never in a move,
    /// which would hide the edit.
    edited: bool,
    /// Its spaces and tabs, and the text after them.
    indent: &'a str,
    text: &'a str,
}

impl Changed<'_> {
    /// The text a line is found by.
    fn key(&self) -> &str {
        self.text.trim_end_matches(space)
    }

    /// The same text. Space at the end counts, as it is an edit; the
    /// indent is compared over the block (`indent_of`).
    fn same(&self, other: &Self) -> bool {
        if self.text.contains('\u{fffd}') {
            // GitHub's text for bytes that are not UTF-8: other bytes
            // read the same.
            false
        } else if self.text.is_empty() || other.text.is_empty() {
            self.text == other.text && self.indent == other.indent
        } else {
            self.text == other.text
        }
    }
}

impl Changed<'_> {
    /// The same text, and no edit in place on either side.
    fn stays(&self, other: &Self) -> bool {
        !self.edited && !other.edited && self.same(other)
    }
}

/// git's whitespace: ASCII only. Another space is an edit (NEX-242).
fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

/// The lines `len` long from `old` and `new`, by index into the changed
/// lines.
#[derive(Clone, Copy)]
struct Block {
    old: usize,
    new: usize,
    len: usize,
    indent: i64,
}

/// Find the moves and set `LineRow::moved` on their lines. `rows` is the
/// whole diff; `files` and `generated` by file index, `listed` says that
/// `files` is the diff's whole list.
pub(super) fn mark(
    rows: &mut [Row],
    files: &[FileDiff],
    generated: &[bool],
    listed: bool,
) -> Moves {
    let mut partial = !listed;
    let mut patches = false;
    let lines = changed(rows, files, generated, &mut partial, &mut patches);
    let checked = if patches {
        Checked::No
    } else if lines.len() > MAX_CHANGED {
        Checked::TooLarge
    } else if partial {
        Checked::Partial
    } else {
        Checked::All
    };
    let (list, marked) = match checked {
        Checked::All | Checked::Partial => join(&lines, &blocks(&lines)),
        Checked::TooLarge | Checked::No => Default::default(),
    };
    for row in rows.iter_mut() {
        // Rows of a diff built before have its marks (`compare_diff`).
        if let Row::Line(l) = row {
            l.moved = None;
        }
    }
    for (row, k) in marked {
        if let Row::Line(l) = &mut rows[row] {
            l.moved = Some(k);
        }
    }
    Moves { list, checked }
}

/// The changed lines that can move, in order. `partial`: a file's lines
/// are not here. `patches`: the diff holds a patch of patches.
fn changed<'a>(
    rows: &'a [Row],
    files: &[FileDiff],
    generated: &[bool],
    partial: &mut bool,
    patches: &mut bool,
) -> Vec<Changed<'a>> {
    let mut out: Vec<Changed<'a>> = Vec::new();
    let (mut file, mut hunk, mut run, mut stretch) = (0, 0, 0, 0);
    let mut before: Option<LineKind> = None;
    for (r, row) in rows.iter().enumerate() {
        match row {
            Row::File(i) => {
                file = *i;
                before = None;
            }
            Row::Hunk(_) => {
                hunk = r;
                before = None;
            }
            Row::Note(note) => {
                // A binary file and a plain rename have no lines at all.
                let none = files.get(file).is_some_and(|f| {
                    f.additions + f.deletions == 0
                        && f.no_patch_reason().as_deref() == Some(note.as_str())
                });
                *partial |= !none && !generated.get(file).copied().unwrap_or(false);
            }
            Row::Line(l) => {
                *patches |= l.inner.is_some();
                let number = match l.kind {
                    LineKind::Added => l.new,
                    LineKind::Removed => l.old,
                    // "No newline" is no line: it ends no stretch.
                    LineKind::NoNewline => continue,
                    LineKind::Context => {
                        before = None;
                        continue;
                    }
                };
                if before.is_none() {
                    stretch += 1;
                }
                if before != Some(l.kind) {
                    run += 1;
                }
                before = Some(l.kind);
                if generated.get(file).copied().unwrap_or(false) {
                    continue;
                }
                let Some(number) = number else { continue };
                // No other space: a form feed is no indent (Python).
                let text = l.raw.trim_start_matches([' ', '\t']);
                out.push(Changed {
                    row: r,
                    added: l.kind == LineKind::Added,
                    file,
                    hunk,
                    run,
                    stretch,
                    number,
                    edited: !l.changed.is_empty() || l.space_only,
                    indent: &l.raw[..l.raw.len() - text.len()],
                    text,
                });
            }
            Row::Generated(_) | Row::Folded => {}
        }
    }
    out
}

/// The blocks that moved, in the order of their new places.
fn blocks(lines: &[Changed<'_>]) -> Vec<Block> {
    // How often each text is removed and added, and where last.
    #[derive(Default)]
    struct Count {
        removed: usize,
        added: usize,
        at: usize,
    }
    let mut counts: HashMap<&str, Count> = HashMap::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        let c = counts.entry(l.key()).or_default();
        if l.added {
            c.added += 1;
        } else {
            c.removed += 1;
            c.at = i;
        }
    }
    // A line is in one block at most.
    let mut taken = vec![false; lines.len()];
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.added) {
        if taken[i] || !l.text.contains(char::is_alphanumeric) {
            continue;
        }
        let Some(c) = counts.get(l.key()) else {
            continue;
        };
        if (c.removed, c.added) != (1, 1) {
            continue;
        }
        let fits = |taken: &[bool], o: usize, n: usize| {
            lines[o].run == lines[c.at].run
                && lines[n].run == l.run
                && !taken[o]
                && !taken[n]
                && lines[o].stays(&lines[n])
        };
        if !fits(&taken, c.at, i) {
            continue;
        }
        let (mut old, mut new, mut len) = (c.at, i, 1);
        while old > 0 && new > 0 && fits(&taken, old - 1, new - 1) {
            (old, new, len) = (old - 1, new - 1, len + 1);
        }
        while old + len < lines.len()
            && new + len < lines.len()
            && fits(&taken, old + len, new + len)
        {
            len += 1;
        }
        taken[old..old + len].fill(true);
        taken[new..new + len].fill(true);
        if let Some(indent) = moved(&lines[old..old + len], &lines[new..new + len]) {
            out.push(Block {
                old,
                new,
                len,
                indent,
            });
        }
    }
    out
}

/// The old lines are a move to the new ones: by how much the indent grew.
fn moved(old: &[Changed<'_>], new: &[Changed<'_>]) -> Option<i64> {
    let indent = indent_of(old, new)?;
    // A change in place: the removed lines are next to the added ones.
    let in_place = old[0].stretch == new[0].stretch;
    // An `if` around it went: whitespace, which `W` hides.
    let indented_here = indent != 0 && old[0].hunk == new[0].hunk;
    let size: usize = new
        .iter()
        .map(|l| l.text.chars().filter(|c| c.is_alphanumeric()).count())
        .sum();
    let imports = new
        .iter()
        .filter(|l| !l.text.is_empty())
        .all(|l| import(l.text));
    (!in_place && !indented_here && size >= MIN_ALPHANUMERIC && !imports).then_some(indent)
}

/// The columns each line's indent grew; `None` when it is not one value,
/// or when the indent is made of other characters.
fn indent_of(old: &[Changed<'_>], new: &[Changed<'_>]) -> Option<i64> {
    let mut one: Option<(bool, &str)> = None;
    for (o, n) in old.iter().zip(new).filter(|(o, _)| !o.text.is_empty()) {
        let by = match (
            n.indent.strip_suffix(o.indent),
            o.indent.strip_suffix(n.indent),
        ) {
            (Some(more), _) => (true, more),
            (None, Some(less)) => (false, less),
            (None, None) => return None,
        };
        if *one.get_or_insert(by) != by {
            return None;
        }
    }
    let (more, by) = one?;
    // As the screen shows it (`text::clean_code`).
    let columns = by
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum::<i64>();
    Some(if more { columns } else { -columns })
}

/// A line that only names other code: such lines say little about a move.
fn import(text: &str) -> bool {
    let word = |w: &str| {
        text.strip_prefix(w)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let use_after_pub = || {
        let rest = text.strip_prefix("pub")?;
        let rest = match rest.strip_prefix('(') {
            Some(scope) => scope.split_once(')')?.1,
            None => rest,
        };
        rest.trim_start().strip_prefix("use ")
    };
    // A line of Go's import block: a path in quotes, with a name or not.
    let quoted = || {
        let text = text.trim_end();
        let path = text.split_once(' ').map_or(text, |(name, path)| {
            let name = name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
            if name { path } else { text }
        });
        path.strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .is_some_and(|p| !p.is_empty() && !p.contains(['"', ' ']))
    };
    word("import")
        || quoted()
        || word("use")
        || word("using")
        || word("from")
        || word("#include")
        || use_after_pub().is_some()
}

/// The moves of `blocks`, and for each of their rows the move's index.
/// Blocks of the same two runs, in order and with the same indent, are
/// one move when only a few changed lines are between them.
fn join(lines: &[Changed<'_>], blocks: &[Block]) -> (Vec<Move>, Vec<(usize, usize)>) {
    let mut blocks = blocks.to_vec();
    blocks.sort_unstable_by_key(|b| b.new);
    let mut taken = vec![false; lines.len()];
    for b in &blocks {
        taken[b.old..b.old + b.len].fill(true);
    }
    let mut list: Vec<Move> = Vec::new();
    let mut marked = Vec::new();
    let mut last: Option<Block> = None;
    // Line `o` of the gap is line `n`, at the block's indent.
    let here = |o: usize, n: usize, indent: i64| {
        lines[o].same(&lines[n])
            && (lines[o].text.is_empty() || indent_of(&lines[o..=o], &lines[n..=n]) == Some(indent))
    };
    for b in &blocks {
        // Lines changed between it and the block before.
        let gap = last.and_then(|l| {
            let (old, new) = (b.old.checked_sub(l.old + l.len)?, b.new - (l.new + l.len));
            let near = lines[l.old].run == lines[b.old].run
                && lines[l.new].run == lines[b.new].run
                && l.indent == b.indent
                && old.max(new) <= l.len.min(b.len);
            (near && !taken[b.old - old..b.old].contains(&true)).then_some((old, new))
        });
        let side = |at: usize| Side {
            file: lines[at].file,
            row: lines[at].row,
            first: lines[at].number,
            last: lines[at + b.len - 1].number,
        };
        let k = list.len().wrapping_sub(1);
        match (gap, list.last_mut()) {
            (Some((old, new)), Some(m)) => {
                m.old.last = side(b.old).last;
                m.new.last = side(b.new).last;
                m.changed += if old == new {
                    // The same number of lines: each is the same one, as a
                    // repeated `}` is, or changed.
                    let mut changed = 0;
                    for (o, n) in (b.old - old..b.old).zip(b.new - new..b.new) {
                        if !here(o, n, b.indent) {
                            changed += 1;
                        } else if lines[o].stays(&lines[n]) {
                            marked.extend([(lines[o].row, k), (lines[n].row, k)]);
                        }
                    }
                    changed
                } else {
                    old.max(new)
                };
            }
            _ => list.push(Move {
                old: side(b.old),
                new: side(b.new),
                indent: b.indent,
                changed: 0,
            }),
        }
        let k = list.len() - 1;
        for at in (b.old..b.old + b.len).chain(b.new..b.new + b.len) {
            marked.push((lines[at].row, k));
        }
        last = Some(*b);
    }
    (list, marked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::rows::DiffRows;
    use crate::diff::{FileStatus, PrDiff};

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

    fn rows_of(files: Vec<FileDiff>, total: u64) -> DiffRows {
        DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files,
            files_total: total,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })
    }

    /// Each patch's `@@ -1 +1 @@` heads name where a hunk starts; its
    /// lengths are counted here.
    fn rows(files: &[(&str, &str)]) -> DiffRows {
        let n = files.len() as u64;
        let files = files
            .iter()
            .map(|(p, t)| file(p, Some(&counted(t))))
            .collect();
        let d = rows_of(files, n);
        assert!(!d.rows.iter().any(|r| matches!(r, Row::Note(_))));
        d
    }

    fn counted(patch: &str) -> String {
        let mut out = Vec::new();
        for hunk in patch.split("@@ -").filter(|h| !h.is_empty()) {
            let (head, body) = hunk.split_once(" @@\n").unwrap();
            let (old, new) = head.split_once(" +").unwrap();
            let body = body.trim_end_matches('\n');
            let count = |skip: char| body.lines().filter(|l| !l.starts_with(skip)).count();
            out.push(format!(
                "@@ -{old},{} +{new},{} @@\n{body}",
                count('+'),
                count('-')
            ));
        }
        out.join("\n")
    }

    /// The moved lines, as `-3` and `+12`, by move.
    fn marked(d: &DiffRows) -> Vec<Vec<String>> {
        let mut out = vec![Vec::new(); d.moves.list.len()];
        for r in &d.rows {
            if let Row::Line(l) = r
                && let Some(k) = l.moved
            {
                out[k].push(match l.kind {
                    LineKind::Added => format!("+{}", l.new.unwrap()),
                    _ => format!("-{}", l.old.unwrap()),
                });
            }
        }
        out
    }

    /// A method removed in one file and added in another, two columns
    /// deeper, with a line changed in it.
    const FROM: &str = "@@ -10 +10 @@\n a\n-fn release(&mut self) {\n-    self.held = false;\n-    log(\"old words\");\n-    self.notify_waiters();\n-    self.count -= 1;\n-}\n b";
    const TO: &str = "@@ -3 +3 @@\n c\n+  fn release(&mut self) {\n+      self.held = false;\n+      log(\"new words\");\n+      self.notify_waiters();\n+      self.count -= 1;\n+  }\n d";

    /// NEX-300: a move to another file, with a new indent. The line
    /// changed inside it stays a change: a move never hides an edit.
    #[test]
    fn a_block_moves_to_another_file_and_keeps_its_edit() {
        let d = rows(&[("src/a.rs", FROM), ("src/b.rs", TO)]);
        let [m] = d.moves.list[..] else {
            panic!("{:?}", d.moves)
        };
        assert_eq!((m.old.file, m.old.first, m.old.last), (0, 11, 16));
        assert_eq!((m.new.file, m.new.first, m.new.last), (1, 4, 9));
        assert_eq!((m.indent, m.changed), (2, 1));
        assert_eq!(
            marked(&d),
            [[
                "-11", "-12", "-14", "-15", "-16", "+4", "+5", "+7", "+8", "+9"
            ]]
        );
        assert_eq!(d.moves.checked, Checked::All);
        for (side, n) in [(m.old, Some(11)), (m.new, Some(4))] {
            let Row::Line(l) = &d.rows[side.row] else {
                panic!("{side:?}")
            };
            assert_eq!(l.old.or(l.new), n, "its first line's row");
        }
    }

    /// The same text at the same place of another hunk, with no indent.
    #[test]
    fn a_block_moves_in_its_file() {
        let d = rows(&[(
            "a.rs",
            "@@ -1 +1 @@\n x\n-let total = first + second;\n-total.checked_add(third)\n y\n@@ -20 +18 @@\n p\n+let total = first + second;\n+total.checked_add(third)\n q",
        )]);
        let [m] = d.moves.list[..] else {
            panic!("{:?}", d.moves)
        };
        assert_eq!((m.old.first, m.old.last), (2, 3));
        assert_eq!((m.new.first, m.new.last), (19, 20));
        assert_eq!((m.indent, m.changed), (0, 0));
    }

    /// Review of #648: a value edited in place stays an edit, also when the
    /// new value was removed in another file. The old line is right there.
    #[test]
    fn a_line_edited_in_place_is_never_a_move() {
        let d = rows(&[
            (
                "docs/example.yml",
                "@@ -1 +1 @@\n a\n-access_policy: allow_everyone_by_default\n b",
            ),
            (
                "prod.yml",
                "@@ -1 +1 @@\n a\n-access_policy: deny_everyone_by_default\n+access_policy: allow_everyone_by_default\n b",
            ),
        ]);
        assert_eq!(d.moves.list, []);
        // Two values that change places.
        let (one, two) = ("1".repeat(20), "2".repeat(20));
        let swap = |from: &str, to: &str| {
            format!("@@ -1 +1 @@\n-Subproject commit a{from}\n+Subproject commit a{to}")
        };
        let d = rows(&[
            ("vendor/a", &swap(&one, &two)),
            ("vendor/b", &swap(&two, &one)),
        ]);
        assert_eq!(d.moves.list, []);
        // A block around such a line moves, and the line stays an edit. It
        // is the same text, so it is no line changed in the block.
        let d = rows(&[
            (
                "docs/example.yml",
                "@@ -1 +1 @@\n a\n-first_key_of_the_whole_block: 1\n-access_policy: allow_everyone_by_default\n-last_key_of_the_whole_block: 3\n b",
            ),
            (
                "prod.yml",
                "@@ -1 +1 @@\n a\n-unlike\n-access_policy: deny_everyone_by_default\n+first_key_of_the_whole_block: 1\n+access_policy: allow_everyone_by_default\n+last_key_of_the_whole_block: 3\n b",
            ),
        ]);
        assert_eq!(marked(&d), [["-2", "-4", "+2", "+4"]]);
        assert_eq!(d.moves.list[0].changed, 0);
    }

    /// Review of #648: a repeated line between two changed ones is no
    /// anchor and next to none. It is the same line all the same.
    #[test]
    fn only_changed_lines_count_as_changed() {
        let block = |sign: char, v: [&str; 2]| {
            let body: String = [
                "first_line_of_the_block();",
                "second_line_of_the_block();",
                "third_line_of_the_block();",
                v[0],
                "{",
                v[1],
                "fourth_line_of_the_block();",
                "fifth_line_of_the_block();",
                "sixth_line_of_the_block();",
            ]
            .map(|l| format!("\n{sign}{l}"))
            .concat();
            format!("@@ -1 +1 @@\n a{body}\n b")
        };
        let d = rows(&[
            ("a.go", &block('-', ["old_one()", "old_two()"])),
            ("b.go", &block('+', ["new_1()", "new_2()"])),
            ("c.go", "@@ -1 +1 @@\n a\n-{\n b\n+{\n c"),
        ]);
        assert_eq!(d.moves.list.len(), 1);
        assert_eq!(d.moves.list[0].changed, 2);
        assert_eq!(
            marked(&d)[0],
            [
                "-2", "-3", "-4", "-6", "-8", "-9", "-10", "+2", "+3", "+4", "+6", "+8", "+9",
                "+10"
            ]
        );
    }

    /// Review of #648: text that may hide other bytes is no move, and only
    /// spaces and tabs are an indent.
    #[test]
    fn unknown_bytes_and_other_spaces_do_not_move() {
        let d = rows(&[
            (
                "a",
                "@@ -1 +1 @@\n a\n-password_field_label = caf\u{fffd}\n b",
            ),
            (
                "b",
                "@@ -1 +1 @@\n a\n+password_field_label = caf\u{fffd}\n b",
            ),
        ]);
        assert_eq!(d.moves.list, []);
        let d = rows(&[
            ("a.py", "@@ -1 +1 @@\n a\n-grant_access_to(the_user)\n b"),
            (
                "b.py",
                "@@ -1 +1 @@\n a\n+    \u{c}    grant_access_to(the_user)\n b",
            ),
        ]);
        assert_eq!(d.moves.list, []);
    }

    /// Review of #648: the lines of Go's import block are imports.
    #[test]
    fn go_imports_do_not_move() {
        for line in [
            "\"github.com/cli/cli/v2/pkg/set\"",
            "cmdutil \"github.com/cli/cli/v2/pkg/cmdutil\"",
        ] {
            assert!(import(line), "{line}");
        }
        assert!(!import("\"two words here\""));
        assert!(!import("name(\"github.com/cli/cli\")"));
    }

    /// Text that occurs twice says nothing about where it came from.
    #[test]
    fn repeated_text_is_not_paired() {
        let line = "let context = new_test_context(t);";
        let removed = format!("@@ -1 +1 @@\n a\n-{line}\n b");
        let added = format!("@@ -1 +1 @@\n a\n+{line}\n b");
        // One source and one place: a move.
        let d = rows(&[("a.rs", &removed), ("b.rs", &added)]);
        assert_eq!(d.moves.list.len(), 1);
        // Two sources, or two copies: not known which.
        let d = rows(&[("a.rs", &removed), ("b.rs", &added), ("c.rs", &removed)]);
        assert_eq!(d.moves.list, []);
        let d = rows(&[("a.rs", &removed), ("b.rs", &added), ("c.rs", &added)]);
        assert_eq!(d.moves.list, []);
        assert_eq!(marked(&d), [[""; 0]; 0]);
        // A repeated line joins the block of a line that is not.
        let d = rows(&[
            (
                "a.rs",
                "@@ -1 +1 @@\n a\n-let only_here = compute_total();\n-}\n b\n@@ -9 +7 @@\n-}\n c",
            ),
            (
                "b.rs",
                "@@ -1 +1 @@\n a\n+let only_here = compute_total();\n+}\n b",
            ),
        ]);
        assert_eq!(marked(&d), [["-2", "-3", "+2", "+3"]]);
    }

    /// A block ends where its run of lines does, on either side: two
    /// blocks that come together are two moves.
    #[test]
    fn a_block_stays_in_its_run() {
        let (a, b) = (
            "let first = compute_total_one();",
            "let second = compute_total_two();",
        );
        let apart = |sign: char| {
            let kept = if sign == '-' {
                "@@ -1 +1 @@"
            } else {
                "@@ -5 +5 @@"
            };
            format!("{kept}\n x\n{sign}{a}\n y\n{sign}{b}\n z")
        };
        let together = |sign: char| format!("@@ -1 +1 @@\n x\n{sign}{a}\n{sign}{b}\n y");
        for (old, new) in [(apart('-'), together('+')), (together('-'), apart('+'))] {
            let d = rows(&[("a.rs", &old), ("b.rs", &new)]);
            assert_eq!(d.moves.list.len(), 2, "{:?}", d.moves);
            assert!(d.moves.list.iter().all(|m| m.old.first == m.old.last));
        }
    }

    /// Code re-indented in place, or in its hunk, is whitespace: `W`
    /// hides it. Lines reordered in one change are a change.
    #[test]
    fn code_indented_in_place_is_not_moved() {
        let body = "compute_the_total_of(everything);";
        let d = rows(&[(
            "a.rs",
            &format!("@@ -1 +1 @@\n-if ready {{\n-    {body}\n-}}\n+{body}\n x"),
        )]);
        assert_eq!(d.moves.list, []);
        let d = rows(&[(
            "a.rs",
            &format!("@@ -1 +1 @@\n-    {body}\n x\n+{body}\n y"),
        )]);
        assert_eq!(d.moves.list, [], "in its hunk, with a new indent");
        let d = rows(&[("a.rs", &format!("@@ -1 +1 @@\n-{body}\n x\n+{body}\n y"))]);
        assert_eq!(d.moves.list.len(), 1, "in its hunk, as it was");
        let d = rows(&[(
            "a.rs",
            "@@ -1 +1 @@\n-let first_total = compute();\n-let second_total = compute();\n+let second_total = compute();\n+let first_total = compute();",
        )]);
        assert_eq!(d.moves.list, [], "reordered in one change");
    }

    /// One indent for the whole block, of the same characters; the space
    /// at a line's end is text.
    #[test]
    fn a_whitespace_edit_is_not_hidden() {
        let one = |old: &str, new: &str| {
            rows(&[
                ("a.rs", &format!("@@ -1 +1 @@\n x\n{old}")),
                ("b.rs", &format!("@@ -1 +1 @@\n x\n{new}")),
            ])
            .moves
            .list
        };
        let (a, b) = ("let total = compute_total();", "total.checked_add(third)");
        let tabs = one(&format!("-\t{a}\n-\t{b}"), &format!("+\t\t{a}\n+\t\t{b}"));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].indent, 4, "as the screen shows a tab");
        let out = one(&format!("-    {a}\n-    {b}"), &format!("+{a}\n+{b}"));
        assert_eq!(out[0].indent, -4);
        assert_eq!(
            one(&format!("-{a}\n-{b}"), &format!("+  {a}\n+    {b}")),
            [],
            "two indents"
        );
        assert_eq!(
            one(&format!("-    {a}\n-    {b}"), &format!("+\t{a}\n+\t{b}")),
            [],
            "tabs for spaces"
        );
        assert_eq!(one(&format!("-{a}"), &format!("+{a} ")), []);
        assert_eq!(one(&format!("-{a}"), &format!("+\u{a0}{a}")), []);
    }

    /// Few letters, or only imports, say little.
    #[test]
    fn short_blocks_and_imports_are_not_moves() {
        let one = |text: &str| {
            let lines =
                |sign: char| -> String { text.lines().map(|l| format!("\n{sign}{l}")).collect() };
            rows(&[
                ("a.rs", &format!("@@ -1 +1 @@\n x{}", lines('-'))),
                ("b.rs", &format!("@@ -1 +1 @@\n x{}", lines('+'))),
            ])
            .moves
            .list
            .len()
        };
        assert_eq!(one("abcdefghij_0123456789"), 1, "20 letters and digits");
        assert_eq!(one("abcdefghij_012345678"), 0, "19");
        assert_eq!(one("use std::collections::HashMap;"), 0);
        assert_eq!(one("pub(crate) use std::collections::HashMap;"), 0);
        assert_eq!(one("import { readFileSync } from 'node:fs';"), 0);
        assert_eq!(one("#include <sys/resource_limits.h>"), 0);
        assert_eq!(one("user_total = compute_the_total();"), 1);
        assert_eq!(one("use std::collections::HashMap;\n\nstruct Holder {"), 1);
    }

    /// Generated files take no part: neither as a source nor in the
    /// counts.
    #[test]
    fn generated_files_take_no_part() {
        let line = "let total = compute_the_total();";
        let removed = format!("@@ -1 +1 @@\n a\n-{line}");
        let added = format!("@@ -1 +1 @@\n a\n+{line}");
        let d = rows(&[("a.rs", &removed), ("Cargo.lock", &added)]);
        assert_eq!(d.moves.list, []);
        let d = rows(&[("a.rs", &removed), ("Cargo.lock", &added), ("b.rs", &added)]);
        assert_eq!(d.moves.list.len(), 1);
    }

    /// Above the cap nothing is marked, and the diff says so. A missing
    /// patch or a cut file list makes the moves partial.
    #[test]
    fn what_was_not_checked_is_said() {
        let many = |n: usize| {
            let lines: String = (0..n).map(|i| format!("\n-line number {i}")).collect();
            rows(&[
                ("a.rs", &format!("@@ -1 +0 @@{lines}")),
                ("b.rs", "@@ -1 +1 @@\n x\n+let total = compute_the_total();"),
                ("c.rs", "@@ -1 +1 @@\n x\n-let total = compute_the_total();"),
            ])
            .moves
        };
        let at = many(MAX_CHANGED - 2);
        assert_eq!((at.list.len(), at.checked), (1, Checked::All));
        let over = many(MAX_CHANGED - 1);
        assert_eq!((over.list.len(), over.checked), (0, Checked::TooLarge));

        let whole = || {
            vec![
                file("a.rs", Some(&counted(FROM))),
                file("b.rs", Some(&counted(TO))),
            ]
        };
        let checked = |extra: FileDiff, total| {
            let mut files = whole();
            files.push(extra);
            rows_of(files, total).moves
        };
        let mut binary = file("a.png", None);
        (binary.additions, binary.deletions) = (0, 0);
        assert_eq!(checked(binary.clone(), 3).checked, Checked::All);
        assert_eq!(checked(binary, 4).checked, Checked::Partial, "a cut list");
        let m = checked(file("big.rs", None), 3);
        assert_eq!((m.list.len(), m.checked), (1, Checked::Partial));
        assert_eq!(
            checked(file("odd.rs", Some("@@ what")), 3).checked,
            Checked::Partial
        );
        let lock = checked(file("Cargo.lock", None), 3);
        assert_eq!(lock.checked, Checked::All, "generated");
    }

    /// Rows of a diff built before carry its marks: they go.
    #[test]
    fn rows_built_again_take_only_their_own_marks() {
        let d = rows(&[("a.rs", FROM), ("b.rs", TO)]);
        let alone = d.rows[d.file_rows[1] + 1..].to_vec();
        assert!(
            alone
                .iter()
                .any(|r| matches!(r, Row::Line(l) if l.moved.is_some()))
        );
        let mut diff = d.diff.clone();
        diff.files.remove(0);
        diff.files_total = 1;
        let again = DiffRows::with_rows(diff, vec![alone]);
        assert_eq!(again.moves.list, []);
        assert!(marked(&again).is_empty());
        assert!(
            again
                .rows
                .iter()
                .all(|r| !matches!(r, Row::Line(l) if l.moved.is_some()))
        );
    }
}
