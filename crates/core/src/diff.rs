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
}

impl PrDiff {
    /// GitHub lists at most 3,000 files; `false` when the list is shorter
    /// than the PR.
    pub fn complete(&self) -> bool {
        self.files.len() as u64 >= self.files_total
    }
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

/// `@@ -a[,b] +c[,d] @@ …` into ((a, b), (c, d)); a missing count is 1.
fn hunk_range(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let inner = line.strip_prefix("@@ ")?;
    let (ranges, _) = inner.split_once(" @@")?;
    let (old, new) = ranges.split_once(' ')?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, len) = match s.split_once(',') {
            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
            None => (s.parse().ok()?, 1),
        };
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

    fn kinds(h: &Hunk) -> Vec<(LineKind, Option<u32>, Option<u32>)> {
        h.lines.iter().map(|l| (l.kind, l.old, l.new)).collect()
    }

    /// The patch of a renamed file from the sandbox PR (2026-09-25).
    #[test]
    fn a_real_patch_parses_with_line_numbers() {
        let patch = "@@ -1,2 +1,4 @@\n # ngt-sandbox\n Throwaway repo for ngt write tests (NEX-37)\n+\n+A new line in the renamed file.";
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
}
