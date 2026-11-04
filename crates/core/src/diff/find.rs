//! `/` in the diff (NEX-296, founder decision D2, 2026-11-03): the text a
//! diff shows that holds a query. It searches the code of each line, the
//! hunk heads' sections, the file paths and the review threads' text,
//! with the list's smart case (`filter::case_matters`). The query is
//! literal: `std::sync` and `@x` are code, not filter terms.
//!
//! It walks every row, so it runs on a blocking thread, never on the UI
//! loop: 80,000 lines take a few milliseconds there.

use super::Span;
use super::rows::{DiffRows, Row};
use crate::text::clean;

/// A review thread as the diff shows it: where, and its texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// The diff row of its line; `None` when it shows under its file's
    /// header (its line is not in the diff).
    pub row: Option<usize>,
    /// Its file, by index into the diff's files.
    pub file: usize,
    /// Host text as sent: each comment's author and, unless GitHub hid
    /// the comment, its body. Cleaned here, as the diff shows it.
    pub texts: Vec<String>,
}

/// A match in a line's code: chars `start..end` of `LineRow::text` in
/// diff row `row`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub row: u32,
    pub start: u32,
    pub end: u32,
}

/// Where a query matched in a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Matches in code, by row and then start.
    pub marks: Vec<Mark>,
    /// The rows of the hunk heads whose section, lines or threads match,
    /// in order.
    pub hunks: Vec<usize>,
    /// Each file with a match (in its path, its hunks or its threads),
    /// by index, with its count of matches, in order.
    pub files: Vec<(usize, usize)>,
    /// The files with no lines to search (binary, too large), in order:
    /// that they hold no match is not known.
    pub no_lines: Vec<usize>,
    /// The threads (by index in the list searched) whose text matches.
    pub threads: Vec<usize>,
    /// Every match: in code, paths and threads.
    pub matches: usize,
}

impl Found {
    /// The matches in diff row `row`'s code, by start.
    pub fn marks_of(&self, row: usize) -> &[Mark] {
        let Ok(row) = u32::try_from(row) else {
            return &[];
        };
        let from = self.marks.partition_point(|m| m.row < row);
        let to = self.marks.partition_point(|m| m.row <= row);
        &self.marks[from..to]
    }

    /// The hunk whose head is diff row `head` has a match.
    pub fn has_hunk(&self, head: usize) -> bool {
        self.hunks.binary_search(&head).is_ok()
    }

    /// File `i`'s count of matches; `None` when it has none.
    pub fn in_file(&self, i: usize) -> Option<usize> {
        self.files
            .binary_search_by_key(&i, |(f, _)| *f)
            .ok()
            .map(|at| self.files[at].1)
    }

    /// File `i` has lines that were searched.
    pub fn has_lines(&self, i: usize) -> bool {
        self.no_lines.binary_search(&i).is_err()
    }

    /// Thread `k` (in the list searched) has a match.
    pub fn has_thread(&self, k: usize) -> bool {
        self.threads.binary_search(&k).is_ok()
    }
}

/// The text a query looks for, with the smart-case rule.
struct Needle {
    /// Lower-cased unless case matters.
    text: String,
    case: bool,
}

/// Buffers reused from line to line.
#[derive(Default)]
struct Work {
    lower: String,
    /// The char of the line that each byte of `lower` came from.
    from: Vec<u32>,
}

impl Needle {
    /// `None` for a query of only spaces: no filter.
    fn new(query: &str) -> Option<Self> {
        if query.trim().is_empty() {
            return None;
        }
        let case = crate::filter::case_matters(query);
        Some(Self {
            text: if case {
                query.to_owned()
            } else {
                query.to_lowercase()
            },
            case,
        })
    }

    /// The char ranges of `text` that hold the needle, in order and not
    /// overlapping, into `out`.
    fn find(&self, text: &str, w: &mut Work, out: &mut Vec<(u32, u32)>) {
        out.clear();
        let len = self.text.len();
        let to_u32 = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        if text.is_ascii() {
            // One byte per char: a byte offset is the char's.
            let hay = if self.case {
                text
            } else {
                w.lower.clear();
                w.lower.push_str(text);
                w.lower.make_ascii_lowercase();
                w.lower.as_str()
            };
            out.extend(
                hay.match_indices(self.text.as_str())
                    .map(|(b, _)| (to_u32(b), to_u32(b + len))),
            );
            return;
        }
        // Any other text: each byte of the text searched maps to its char,
        // so a mark covers the chars on screen, also when lower case
        // changes a char's length.
        w.lower.clear();
        w.from.clear();
        for (i, c) in text.chars().enumerate() {
            if self.case {
                w.lower.push(c);
            } else {
                w.lower.extend(c.to_lowercase());
            }
            w.from.resize(w.lower.len(), to_u32(i));
        }
        for (b, _) in w.lower.match_indices(self.text.as_str()) {
            out.push((w.from[b], w.from[b + len - 1] + 1));
        }
    }

    /// How many times `text` holds the needle.
    fn count(&self, text: &str, w: &mut Work, at: &mut Vec<(u32, u32)>) -> usize {
        self.find(text, w, at);
        at.len()
    }
}

/// The chars of `text` that hold `query`, by the rule of `search`: a view
/// marks short text it draws (a path, a piece of a thread) with it.
pub fn marks_in(query: &str, text: &str) -> Vec<(u32, u32)> {
    let mut at = Vec::new();
    if let Some(needle) = Needle::new(query) {
        needle.find(text, &mut Work::default(), &mut at);
    }
    at
}

/// Where `query` matches in `d` and in `threads` (the diff's threads,
/// placed). An empty query matches nothing: there is no filter.
pub fn search(d: &DiffRows, threads: &[Thread], query: &str) -> Found {
    let mut found = Found::default();
    let Some(needle) = Needle::new(query) else {
        return found;
    };
    let mut w = Work::default();
    let mut at = Vec::new();
    let mut per_file = vec![0usize; d.files().len()];
    let mut lines = vec![false; d.files().len()];
    let mut heads = Vec::new();
    let (mut file, mut head) = (None, None);
    for (r, row) in d.rows.iter().enumerate() {
        match row {
            Row::File(i) => {
                file = Some(*i);
                head = None;
            }
            Row::Hunk(h) => {
                head = Some(r);
                heads.push(r);
                // The head shows its section, or all of it when it does
                // not parse.
                let shown = Span::of(h).map_or_else(|| clean(h), |s| clean(&s.section));
                let n = needle.count(&shown, &mut w, &mut at);
                if n > 0 {
                    found.matches += n;
                    if let Some(c) = file.and_then(|i| per_file.get_mut(i)) {
                        *c += n;
                    }
                    found.hunks.push(r);
                }
            }
            Row::Line(l) => {
                if let Some(seen) = file.and_then(|i| lines.get_mut(i)) {
                    *seen = true;
                }
                needle.find(&l.text, &mut w, &mut at);
                if at.is_empty() {
                    continue;
                }
                found.matches += at.len();
                if let Some(n) = file.and_then(|i| per_file.get_mut(i)) {
                    *n += at.len();
                }
                if let Some(h) = head
                    && found.hunks.last() != Some(&h)
                {
                    found.hunks.push(h);
                }
                let row = u32::try_from(r).unwrap_or(u32::MAX);
                found
                    .marks
                    .extend(at.iter().map(|&(start, end)| Mark { row, start, end }));
            }
            Row::Generated(_) | Row::Folded | Row::Note(_) => {}
        }
    }
    // The paths, as the file's header shows them: a rename names both.
    for (i, f) in d.files().iter().enumerate() {
        let mut n = needle.count(&clean(&f.path), &mut w, &mut at);
        if let Some(old) = f.previous_path.as_ref().filter(|o| **o != f.path) {
            n += needle.count(&clean(old), &mut w, &mut at);
        }
        per_file[i] += n;
        found.matches += n;
    }
    // Thread text, line by line as the diff shows it: a match never spans
    // two lines.
    for (k, th) in threads.iter().enumerate() {
        let n: usize = th
            .texts
            .iter()
            .flat_map(|t| t.lines())
            .map(|l| needle.count(&clean(l), &mut w, &mut at))
            .sum();
        if n == 0 {
            continue;
        }
        found.threads.push(k);
        found.matches += n;
        if let Some(c) = per_file.get_mut(th.file) {
            *c += n;
        }
        // A thread on a line makes its hunk match: the hunk of its file
        // whose head is the last one above the line.
        let start = d.file_rows.get(th.file).copied().unwrap_or(usize::MAX);
        let head = th.row.and_then(|r| {
            let j = heads.partition_point(|&h| h < r).checked_sub(1)?;
            (heads[j] > start).then_some(heads[j])
        });
        found.hunks.extend(head);
    }
    found.hunks.sort_unstable();
    found.hunks.dedup();
    found.no_lines = (0..lines.len()).filter(|&i| !lines[i]).collect();
    found.files = per_file
        .into_iter()
        .enumerate()
        .filter(|(_, n)| *n > 0)
        .collect();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{FileDiff, FileStatus, PrDiff};

    fn file(path: &str, patch: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some(patch.into()),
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

    /// Two files; the first has two hunks, the guard in the second.
    fn sample() -> DiffRows {
        rows(vec![
            file(
                "src/session.rs",
                "@@ -1,2 +1,2 @@\n fn a() {}\n-let x = 1;\n+let x = 2;\n@@ -10,2 +10,2 @@ impl Session {\n-let _guard = lock();\n+let guard = lock();\n drop(guard);",
            ),
            file(
                "src/lock.rs",
                "@@ -1,1 +1,1 @@\n-struct Lock;\n+struct Lock {}",
            ),
        ])
    }

    fn row_of(d: &DiffRows, text: &str) -> usize {
        d.rows
            .iter()
            .position(|r| matches!(r, Row::Line(l) if l.text == text))
            .unwrap_or_else(|| panic!("no line {text}"))
    }

    /// Code: every match of every line, as chars of the line's text, and
    /// the hunk and the file they are in.
    #[test]
    fn finds_code_in_its_hunk_and_file() {
        let d = sample();
        let found = search(&d, &[], "guard");
        assert_eq!(found.matches, 3);
        let second = d.file_rows[0]
            + d.rows[d.file_rows[0]..]
                .iter()
                .enumerate()
                .filter(|(_, r)| matches!(r, Row::Hunk(_)))
                .nth(1)
                .map(|(k, _)| k)
                .unwrap();
        assert_eq!(found.hunks, vec![second]);
        assert_eq!(found.files, vec![(0, 3)]);
        let r = row_of(&d, "let _guard = lock();");
        assert_eq!(
            found.marks_of(r),
            &[Mark {
                row: r as u32,
                start: 5,
                end: 10
            }]
        );
        assert!(found.has_hunk(second));
        assert_eq!(found.in_file(1), None);
    }

    /// The list's smart case: lower case ignores case, an upper-case
    /// letter makes case matter.
    #[test]
    fn smart_case() {
        let d = sample();
        assert_eq!(
            search(&d, &[], "lock").matches,
            4 + 1,
            "lock() and Lock, and lock.rs"
        );
        assert_eq!(search(&d, &[], "Lock").matches, 2);
        assert_eq!(search(&d, &[], "LOCK").matches, 0);
    }

    /// A path matches as its header shows it; a rename's old path too.
    /// Its file has a match, and no hunk has.
    #[test]
    fn finds_paths() {
        let mut d = sample();
        d.diff.files[1].previous_path = Some("src/mutex.rs".into());
        let found = search(&d, &[], "mutex");
        assert_eq!(found.matches, 1);
        assert_eq!(found.files, vec![(1, 1)]);
        assert!(found.hunks.is_empty());
        assert!(found.marks.is_empty());
    }

    /// Thread text: a match makes its thread, its line's hunk and its file
    /// match; a thread under its file's header makes only the file match.
    /// Lines are searched one by one, cleaned.
    #[test]
    fn finds_thread_text() {
        let d = sample();
        let r = row_of(&d, "let x = 2;");
        let threads = vec![
            Thread {
                row: Some(r),
                file: 0,
                texts: vec!["lena".into(), "Hold the mutex\nbriefly".into()],
            },
            Thread {
                row: None,
                file: 1,
                texts: vec!["max".into(), "a mutex\u{1b}[2J here".into()],
            },
            Thread {
                row: None,
                file: 1,
                texts: vec!["mutex briefly".into()],
            },
        ];
        let found = search(&d, &threads, "mutex");
        assert_eq!(found.threads, vec![0, 1, 2]);
        assert_eq!(found.matches, 3);
        assert_eq!(found.hunks, vec![d.file_rows[0] + 1]);
        assert_eq!(found.files, vec![(0, 1), (1, 2)]);
        // "mutex\nbriefly" spans two lines: no match.
        assert_eq!(search(&d, &threads, "mutex briefly").threads, vec![2]);
    }

    /// No match anywhere: nothing found. A query of spaces is no query.
    #[test]
    fn no_match() {
        let d = sample();
        assert_eq!(search(&d, &[], "nowhere").matches, 0);
        assert!(search(&d, &[], "nowhere").files.is_empty());
        assert_eq!(search(&d, &[], "   "), Found::default());
    }

    /// A hunk head's section is shown text: its hunk and file match. A
    /// head that does not parse is searched as it shows.
    #[test]
    fn finds_hunk_sections() {
        let d = sample();
        let second = d
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Hunk(_)))
            .nth(1)
            .map(|(k, _)| k)
            .unwrap();
        let found = search(&d, &[], "impl session");
        assert_eq!(found.matches, 1);
        assert_eq!(found.hunks, vec![second]);
        assert_eq!(found.files, vec![(0, 1)]);
        assert!(found.marks.is_empty());
        let mut d = sample();
        d.rows[second] = Row::Hunk("not a head".into());
        assert_eq!(search(&d, &[], "a head").hunks, vec![second]);
    }

    /// A file with no lines (binary, too large) is not a file without a
    /// match: nothing in it was read. Its path still is.
    #[test]
    fn a_file_with_no_lines_is_named() {
        let mut big = file("big.json", "");
        big.patch = None;
        let d = rows(vec![big, file("a.rs", "@@ -1 +1 @@\n-a\n+b")]);
        let found = search(&d, &[], "nowhere");
        assert_eq!(found.no_lines, vec![0]);
        assert!(!found.has_lines(0) && found.has_lines(1));
        assert_eq!(search(&d, &[], "big").files, vec![(0, 1)]);
    }

    /// A view's marks follow the same rule as the count, also where lower
    /// case is not ASCII.
    #[test]
    fn marks_in_text_follow_the_search() {
        assert_eq!(marks_in("ärger", "kein ÄRGER"), vec![(5, 10)]);
        assert_eq!(marks_in("Lock", "lock Lock"), vec![(5, 9)]);
        assert!(marks_in("  ", "a  b").is_empty());
    }

    /// Marks count chars, not bytes, in a line that is not ASCII, also
    /// when lower case changes a char's length (`İ` is two chars lower).
    #[test]
    fn marks_count_chars() {
        let d = rows(vec![file("a.rs", "@@ -1,1 +1,1 @@\n-é guard\n+İx Guard")]);
        let found = search(&d, &[], "guard");
        let starts: Vec<(u32, u32)> = found.marks.iter().map(|m| (m.start, m.end)).collect();
        assert_eq!(starts, vec![(2, 7), (3, 8)]);
        let found = search(&d, &[], "x");
        assert_eq!(
            found
                .marks
                .iter()
                .map(|m| (m.start, m.end))
                .collect::<Vec<_>>(),
            vec![(1, 2)]
        );
        let found = search(&d, &[], "é");
        assert_eq!(found.marks[0].start, 0);
        assert_eq!(found.marks[0].end, 1);
    }
}
