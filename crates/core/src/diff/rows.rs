//! A diff laid out as rows (NEX-109): every file in one scroll, a header
//! per file, then its note or its hunks and lines. Built once per diff, on
//! a blocking thread when the session reads the diff, so the UI loop only
//! swaps the rows in and a frame reads only the rows it shows.

use super::{Changed, FileDiff, LineKind, PrDiff, pairs, parse_patch, word_changes};
use crate::text::shown_code;

/// One row of the scroll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A file's header; the index into the diff's files.
    File(usize),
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
}

impl DiffRows {
    /// Parse every patch, clean every line and find the changed words.
    /// Slow for a big diff (about 20 ms for 20,000 lines): never on the UI
    /// loop.
    pub fn new(diff: PrDiff) -> Self {
        let mut rows = Vec::new();
        let mut file_rows = Vec::with_capacity(diff.files.len());
        for (i, f) in diff.files.iter().enumerate() {
            file_rows.push(rows.len());
            rows.push(Row::File(i));
            push_file(&mut rows, f);
        }
        let number_width = rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => l.old.max(l.new).map(|n| n.to_string().len()),
                _ => None,
            })
            .max()
            .unwrap_or(1);
        Self {
            diff,
            rows,
            file_rows,
            number_width,
        }
    }

    pub fn files(&self) -> &[FileDiff] {
        &self.diff.files
    }
}

/// The rows of one file: its note, or its hunks and lines.
fn push_file(rows: &mut Vec<Row>, f: &FileDiff) {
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
                // Word-level changes of paired lines, on the text as shown
                // (NEX-47).
                let shown: Vec<String> = h.lines.iter().map(|l| shown_code(&l.text)).collect();
                let mut changed: Vec<Changed> = vec![Vec::new(); h.lines.len()];
                for (r, a) in pairs(&h.lines) {
                    if let Some((old, new)) = word_changes(&shown[r], &shown[a]) {
                        changed[r] = old;
                        changed[a] = new;
                    }
                }
                for ((l, text), changed) in h.lines.into_iter().zip(shown).zip(changed) {
                    rows.push(Row::Line(LineRow {
                        kind: l.kind,
                        old: l.old,
                        new: l.new,
                        text,
                        changed,
                        raw: l.text,
                    }));
                }
            }
        }
    }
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
                Row::File(i) => format!("file {i}"),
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
    }
}
