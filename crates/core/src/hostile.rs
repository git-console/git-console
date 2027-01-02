//! Property tests of the parsers of host text (threat model T6): no text
//! makes one panic. A case is a list of pieces the parser knows, mixed
//! with characters that are hard to cut or to measure. A debug build
//! also stops at an arithmetic overflow, so a line number past `u32` is
//! a failure here.

use std::time::Duration;

use proptest::prelude::*;
use proptest::sample::select;

use crate::test_scale::cases;

/// Text that breaks a cut by bytes, a width or a count.
const HARD: &[&str] = &[
    "é",
    "日",
    "\u{301}",
    "👩‍💻",
    "\u{200b}",
    "\u{202e}",
    "\u{feff}",
    "\u{1b}[31m",
    "\u{1b}]8;;",
    "\u{0}",
    "\t",
    "\n",
    "\r\n",
    "\r",
    " ",
    "\u{a0}",
    "\u{2028}",
    "İ",
    "\"",
    "'",
    "\\",
    "|",
    "-",
    "+",
    "@@",
    "#",
    "/",
    ":",
    "0",
    "9",
    "4294967295",
    "18446744073709551616",
    "<",
    ">",
    "*",
    "`",
];

const PATCH: &[&str] = &[
    "@@ -1,2 +1,3 @@ fn a\n",
    "@@ -1 +1 @@\n",
    "@@ -0,0 +1,4294967295 @@\n",
    "@@ -4294967295 +4294967295 @@\n",
    "@@ -4294967295,2 +4294967294,3 @@\n",
    "\n+",
    "\n-",
    "\n ",
    "+let a = b(c);\n",
    "-let a = b(d);\n",
    " x\n",
    "\\ No newline at end of file",
];

const MARKDOWN: &[&str] = &[
    "```\n",
    "~~~",
    "<details>",
    "</details>",
    "<summary>",
    "</summary>",
    "<!--",
    "-->",
    "> ",
    "- ",
    "1. ",
    "    ",
    "|a|b|\n|-|-|\n",
    "[a](b)",
    "![a](b)",
    "[^1]",
    "[^1]: x\n",
    "&#0;",
    "**",
    "\n\n",
    "- [x] ",
    "# ",
];

const LOG: &[&str] = &[
    "##[group]",
    "##[endgroup]",
    "##[error]",
    "2024-01-01T00:00:00.0000000Z ",
    "\n",
    "\u{1b}[",
    "\u{1b}[38;5;1m",
    "::error file=a,line=1::x",
];

const TYPED: &[&str] = &[
    "repo:",
    "author:",
    "is:",
    "-is:",
    "size:",
    "age:",
    "since:",
    "..",
    ">=",
    "7d",
    "label:",
    "in:",
    "pr ",
    "view ",
    "landed ",
    "search ",
    "--json ",
    "--since ",
    "a/b#1",
    "@me",
    "https://github.com/a/b/pull/1",
    "#discussion_r1",
];

const OWNERS: &[&str] = &[
    "*", "**", "/", "a", "docs/", ".js", "\\", "!", "[", " @a", " @a/b", "\n", " # x",
];

/// Up to `most` pieces of `known` and of `HARD`, as one text.
fn text(known: &'static [&'static str], most: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(prop_oneof![2 => select(known), 1 => select(HARD)], 0..most)
        .prop_map(|pieces| pieces.concat())
}

fn a_diff(patch: String) -> crate::diff::PrDiff {
    crate::diff::PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files_total: 1,
        files: vec![crate::diff::FileDiff {
            path: "a/b.rs".into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some(patch),
            blob_oid: None,
        }],
        fetched_at_ms: 0,
        blob_oids_known: true,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(2048)))]

    #[test]
    fn no_patch_panics(a in text(PATCH, 20), b in text(PATCH, 20)) {
        if let (Ok(a), Ok(b)) = (crate::diff::parse_patch(&a), crate::diff::parse_patch(&b)) {
            let d = crate::xray::interdiff::interdiff(&a, &b, Duration::from_secs(5));
            if let Some(d) = d {
                crate::xray::interdiff::rows_of(&d);
            }
        }
        crate::threads::hunk_hidden_chars(&a);
        let rows = crate::diff::rows::DiffRows::new(a_diff(a));
        crate::diff::find::search(&rows, &[], &b);
    }

    /// The two counts of one change are the same number on every screen.
    #[test]
    fn a_line_diff_counts_its_own_rows(a in text(&["a\n", "b\n", "}\n", "    a\n"], 30),
                                       b in text(&["a\n", "b\n", "}\n", "    a\n"], 30)) {
        let limit = Duration::from_secs(5);
        let h = crate::xray::version_diff::hunks(&a, &b, limit).expect("in time");
        prop_assert_eq!(
            Some((h.additions, h.deletions)),
            crate::xray::compare::count_lines(&a, &b, limit)
        );
    }

    #[test]
    fn no_comment_panics(a in text(MARKDOWN, 30)) {
        crate::markdown::Doc::parse(&a);
        crate::markdown::hidden_code(&a);
        crate::threads::strip_hidden(&a);
        crate::text::clean(&a);
        let (shown, from) = crate::text::clean_code_from(&a);
        prop_assert_eq!(shown.chars().count(), from.len());
    }

    #[test]
    fn no_ci_log_panics(a in text(LOG, 30), find in text(LOG, 3), cut in 0..8_usize) {
        // A log that starts later can start inside a character.
        let bytes = a.as_bytes().get(cut..).unwrap_or_default().to_vec();
        let total = a.len().max(cut) as u64;
        let log = crate::ci::JobLog { total, start: total - bytes.len() as u64, bytes };
        crate::ci_log::LogRows::new(&log).rows_with(&find);
    }

    #[test]
    fn no_owners_file_panics(file in text(OWNERS, 20), path in text(OWNERS, 8)) {
        let file = crate::xray::codeowners::File::parse(&file);
        file.rule_for(&path);
        let _ = file.below(&path, &mut crate::xray::codeowners::Steps(1_000_000));
    }

    #[test]
    fn no_typed_line_panics(a in text(TYPED, 12), b in text(TYPED, 12)) {
        let _ = crate::filter::Query::<crate::cache::PrSummary>::parse(&a);
        if crate::filter::writable(&b) {
            let word = crate::filter::facet_word("label", &b);
            crate::filter::toggle_word(&crate::filter::toggle_word(&a, &word), &word);
        }
        let _ = crate::search::Query::parse(&a, 1_700_000_000_000);
        crate::search::snippet(&b, &a, &crate::search::terms(&a));
        let _ = crate::grammar::parse_bar(&a);
        let _ = crate::grammar::PrTarget::parse(&a);
    }
}
