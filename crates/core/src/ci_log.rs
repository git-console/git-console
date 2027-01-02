//! A job's log laid out as rows (NEX-31). Built once per read, on a
//! blocking thread, so the UI loop only swaps the rows in and a frame
//! reads only the rows it shows.
//!
//! GitHub's log lines start with a UTC time; the runner marks lines with
//! `##[group]`, `##[endgroup]`, `##[error]`, `##[warning]` and `[command]`.
//! The text is host text: colour codes are dropped and every line goes
//! through `text::shown_code`, so no escape sequence reaches a terminal.

use crate::ci::JobLog;
use crate::text::shown_code;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// A group's title (`##[group]`); each step starts one.
    Group,
    /// A line the runner or a tool marked as an error.
    Error,
    Warning,
    /// A command the step runs (`[command]`).
    Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    pub kind: Kind,
    /// The line's UTC time as the host wrote it (`2026-09-11T05:20:11.23Z`);
    /// only text of that shape is kept.
    pub time: Option<String>,
    /// The line as a terminal shows it.
    pub text: String,
}

/// A job's log and where its errors are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRows {
    pub rows: Vec<LogRow>,
    /// The rows' texts for the view's `/` (NEX-413), made here, off the
    /// UI loop.
    texts: Texts,
    /// Rows that show an error: marked ones and a few well-known markers
    /// of test and build tools.
    pub errors: Vec<usize>,
    /// How much each of `errors` says about why the job failed.
    pub weights: Vec<Weight>,
    /// Where to open: the first of the errors that say most.
    pub first_error: Option<usize>,
    /// The whole log's size, and how many of its first bytes were not
    /// read (a big log is read from its end).
    pub total: u64,
    pub skipped: u64,
}

/// How much an error row says about why the job failed, the most first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    /// A test tool's own word that a test failed. It goes before any other
    /// error text, because tests that pass print such texts too.
    Verdict,
    /// Any other error in a step that failed.
    Error,
    /// The runner's closing line: it says only that a step failed.
    ExitCode,
    /// Any error in a step that did not fail.
    Passed,
}

/// Starts of a line that say a test failed: Go and gotestsum, Jest,
/// Vitest, nextest and LLVM (`FAIL `, `FAIL:`), pytest and unittest
/// (`FAILED`), Jest in its list (`✕`), testify, Pester.
const VERDICTS: &[&str] = &[
    "--- FAIL",
    "=== FAIL",
    "FAIL:",
    "FAIL ",
    "FAILED",
    "✕ ",
    "Error Trace:",
    "[-] ",
];

/// Starts of a line that say something went wrong.
const ERRORS: &[&str] = &[
    "panic:",
    "error:",
    "error[",
    "Error:",
    "ERROR:",
    "fatal:",
    "fatal error:",
    "Fatal error:",
    "FATAL ERROR:",
    "PHP Fatal error:",
    "[ERROR] ",
    "[error] ",
    "* [ERROR] ",
    "npm error ",
    "npm ERR! ",
    "ERR_PNPM_",
    "Traceback (most recent call last)",
    "FAILURE:",
    "BUILD FAILED",
    "Build FAILED",
    "curl: (",
    "❌",
    "✖ ",
    "✗ ",
];

impl LogRows {
    pub fn new(log: &JobLog) -> Self {
        let text = String::from_utf8_lossy(&log.bytes);
        let mut body: &str = &text;
        if log.start == 0 {
            body = body.strip_prefix('\u{feff}').unwrap_or(body);
        } else {
            // A read from the middle starts inside a line: drop that part.
            body = body.split_once('\n').map_or("", |(_, rest)| rest);
        }
        let mut rows = Vec::new();
        let mut errors = Vec::new();
        let mut weights = Vec::new();
        // Each step starts with a group that shows what it runs.
        let mut shows_run = false;
        // The errors before the current step, and whether it failed.
        let mut step = 0;
        let mut failed = false;
        for line in body.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let (time, rest) = split_time(line);
            let (kind, rest) = if let Some(r) = rest.strip_prefix("##[group]") {
                shows_run = r.starts_with("Run ");
                if shows_run {
                    end_step(&mut weights[step..], failed);
                    step = weights.len();
                    failed = false;
                }
                (Kind::Group, r)
            } else if rest.starts_with("##[endgroup]") {
                // The script of the step is not its output.
                if shows_run {
                    errors.truncate(step);
                    weights.truncate(step);
                    shows_run = false;
                }
                continue;
            } else if let Some(r) = rest.strip_prefix("##[error]") {
                (Kind::Error, r)
            } else if let Some(r) = rest.strip_prefix("##[warning]") {
                (Kind::Warning, r)
            } else if let Some(r) = rest.strip_prefix("[command]") {
                (Kind::Command, r)
            } else {
                (Kind::Plain, rest)
            };
            let text = shown_code(&strip_escapes(rest));
            let weight = match kind {
                Kind::Error if text.starts_with(EXIT_CODE) => Some(Weight::ExitCode),
                Kind::Error => Some(Weight::Error),
                Kind::Plain => says_failed(&text),
                _ => None,
            };
            failed |= kind == Kind::Error;
            if let Some(w) = weight {
                errors.push(rows.len());
                weights.push(w);
            }
            rows.push(LogRow {
                kind,
                time: time.map(str::to_owned),
                text,
            });
        }
        // A log ends with a newline: no empty last row.
        if rows
            .last()
            .is_some_and(|r| r.text.is_empty() && r.time.is_none())
        {
            rows.pop();
            // An `##[error]` with no text can be that row.
            if errors.pop_if(|e| *e == rows.len()).is_some() {
                weights.pop();
            }
        }
        end_step(&mut weights[step.min(errors.len())..], failed);
        // With no failed step (GitHub stopped the job, or the read does not
        // hold the step), the first error is all there is.
        let first_error = (errors.iter().zip(&weights))
            .min_by_key(|&(_, w)| *w)
            .map(|(&e, _)| e);
        let texts = Texts::new(&rows);
        Self {
            rows,
            texts,
            errors,
            weights,
            first_error,
            total: log.total,
            skipped: log.start,
        }
    }
}

/// An error in a step that did not fail did not fail the job.
fn end_step(weights: &mut [Weight], failed: bool) {
    if !failed {
        weights.fill(Weight::Passed);
    }
}

/// Every row's text after the one before, each with a `\n` after it,
/// as shown and in lower case: `/` searches the whole log once per key.
/// A search per row set up its searcher once per row: with a 50-char
/// text, 30,000 rows took 8 ms. Lower case is made one char at a time,
/// as `diff::find` marks matches: a final `Σ` is `σ` in both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Texts {
    shown: String,
    lower: String,
    /// Where each row starts in `shown`, and in `lower`: lower case can
    /// change a char's length.
    shown_at: Vec<usize>,
    lower_at: Vec<usize>,
}

impl Texts {
    fn new(rows: &[LogRow]) -> Self {
        let len = rows.iter().map(|r| r.text.len() + 1).sum();
        let mut t = Self {
            shown: String::with_capacity(len),
            lower: String::with_capacity(len),
            shown_at: Vec::with_capacity(rows.len()),
            lower_at: Vec::with_capacity(rows.len()),
        };
        for r in rows {
            t.shown_at.push(t.shown.len());
            t.shown.push_str(&r.text);
            t.shown.push('\n');
            t.lower_at.push(t.lower.len());
            if r.text.is_ascii() {
                let from = t.lower.len();
                t.lower.push_str(&r.text);
                t.lower[from..].make_ascii_lowercase();
            } else {
                for c in r.text.chars() {
                    t.lower.extend(c.to_lowercase());
                }
            }
            t.lower.push('\n');
        }
        t
    }
}

#[cfg(test)]
thread_local! {
    /// The matches `rows_with` visited: a test bounds them by the rows.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl LogRows {
    /// The rows whose text holds `query`, in order (NEX-413): one literal
    /// text with smart case, the rule of every `/` (`filter::case_matters`,
    /// as `filter::Query` reads a literal line). A text of spaces only is
    /// no filter: it keeps every row.
    pub fn rows_with(&self, query: &str) -> Vec<usize> {
        if query.trim().is_empty() {
            return (0..self.rows.len()).collect();
        }
        // A row holds no newline: such a text would only match across rows.
        if query.contains('\n') {
            return Vec::new();
        }
        let (hay, at, needle) = if crate::filter::case_matters(query) {
            (&self.texts.shown, &self.texts.shown_at, query.to_owned())
        } else {
            (
                &self.texts.lower,
                &self.texts.lower_at,
                query.to_lowercase(),
            )
        };
        let mut out = Vec::new();
        let mut row = 0;
        let mut from = 0;
        // One search per row with a match: after a match, the search goes
        // on at the next row, so a long row of matches is one step.
        while let Some(found) = hay[from..].find(needle.as_str()) {
            #[cfg(test)]
            STEPS.with(|s| s.set(s.get() + 1));
            let b = from + found;
            // Matches come in order: walk the rows with them.
            while at.get(row + 1).is_some_and(|&next| next <= b) {
                row += 1;
            }
            out.push(row);
            match at.get(row + 1) {
                Some(&next) => from = next,
                None => break,
            }
        }
        out
    }

    /// The runner's closing error, which says only that a step failed
    /// ("Process completed with exit code 1."). Its cause is the output
    /// above it.
    pub fn only_exit_code(&self, row: usize) -> bool {
        self.rows
            .get(row)
            .is_some_and(|r| r.kind == Kind::Error && r.text.starts_with(EXIT_CODE))
    }
}

/// How the runner's closing error starts.
const EXIT_CODE: &str = "Process completed with exit code";

/// What a line of tool output says about a failure. It reads the forms
/// that common compilers and test tools print, measured on failed jobs of
/// 79 public repositories (2027-01-02).
fn says_failed(text: &str) -> Option<Weight> {
    let t = text.trim();
    // Go's line for a package, and Deno's count, come after the cause.
    let summary = t.starts_with("FAIL    ") || t.starts_with("FAILED |");
    if summary {
        return Some(Weight::Error);
    }
    if VERDICTS.iter().any(|m| t.starts_with(m)) || test_failed(text, t) {
        return Some(Weight::Verdict);
    }
    (ERRORS.iter().any(|m| t.starts_with(m)) || went_wrong(t)).then_some(Weight::Error)
}

/// Test verdicts that are no fixed start of a line.
fn test_failed(line: &str, t: &str) -> bool {
    // pytest: the lines of a failure.
    if line.starts_with("E   ") {
        return true;
    }
    // TAP (`node --test`); a test that may fail says why after `#`.
    if t.starts_with("not ok ") {
        return !t.contains("# TODO") && !t.contains("# SKIP");
    }
    // Jest: `● suite › test`. `● Console` is no failure.
    if t.starts_with("● ") {
        return t.contains(" › ") || t.ends_with("failed to run");
    }
    // Playwright's list and Swift Testing. esbuild prints `✘ [ERROR]`.
    if let Some(r) = t.strip_prefix("✘ ") {
        let r = r.trim_start();
        return r.starts_with("Test ") || numbered(r).is_some();
    }
    // PHPUnit: `There was 1 failure:`.
    if t.starts_with("There was ") || t.starts_with("There were ") {
        return t.ends_with(':') && (t.contains(" failure") || t.contains(" error"));
    }
    match numbered(t) {
        // Mocha: `2 failing`.
        Some((' ', "failing")) => return true,
        // ExUnit, and Playwright at the end.
        Some((')', rest)) => {
            return rest.starts_with(" test ") || (rest.starts_with(" [") && rest.contains(" › "));
        }
        _ => {}
    }
    // Gradle: `SomeTest > works() FAILED`.
    (t.ends_with(" FAILED") && t.contains(" > ") && !t.starts_with("> "))
        // Maven's Surefire.
        || t.contains(" <<< FAILURE!")
        || t.contains(" <<< ERROR!")
        // xUnit and the .NET test runner, Dart.
        || t.ends_with(" [FAIL]")
        || t.ends_with(" [E]")
        || (t.starts_with("Failed ") && t.ends_with("s]"))
        // RSpec, minitest and test-unit.
        || t == "Failures:"
        || t == "Failure:"
        || t.starts_with("Failure: test")
}

/// Errors that are no fixed start of a line.
fn went_wrong(t: &str) -> bool {
    // A Rust panic: `thread 'name' (12921) panicked at src/x.rs:1:2:`;
    // the thread ID comes with newer Rust.
    (t.starts_with("thread '") && t.contains(" panicked at "))
        || (t.starts_with("make") && t.contains(": *** ["))
        || (t.starts_with("> Task ") && t.ends_with(" FAILED"))
        // `TypeError: …`, `java.lang.AssertionError: …`.
        || (t.split_once(": ")).is_some_and(|(name, _)| {
            name.ends_with("Error")
                && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
        })
        || at_a_place(t)
}

/// A compiler's error at a place: `a.c:3:7: error: …`, `a.ts(2,28): error
/// TS2306: …`, `CSC : error CS9057: …`, and ESLint's `60:1  error  …`.
fn at_a_place(t: &str) -> bool {
    for (at, _) in t.match_indices(": ") {
        let rest = &t[at + 2..];
        let rest = rest.strip_prefix("fatal ").unwrap_or(rest);
        let Some(rest) = rest.strip_prefix("error") else {
            continue;
        };
        let placed =
            (t[..at].ends_with(|c: char| c.is_ascii_digit() || c == ')')) || t[..at].ends_with(' ');
        let code = rest.strip_prefix(' ').and_then(|r| r.split_once(':'));
        return placed
            && (rest.starts_with(':')
                || code.is_some_and(|(c, _)| {
                    c.ends_with(|c: char| c.is_ascii_digit())
                        && c.bytes().all(|b| b.is_ascii_alphanumeric())
                }));
    }
    let Some((':', rest)) = numbered(t) else {
        return false;
    };
    numbered(rest).is_some_and(|(sep, rest)| sep == ' ' && rest.trim_start().starts_with("error "))
}

/// `12) text` → `)` and ` text`: a number, the char after it, the rest.
fn numbered(t: &str) -> Option<(char, &str)> {
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == t.len() {
        return None;
    }
    let mut chars = rest.chars();
    Some((chars.next()?, chars.as_str()))
}

/// `2026-09-11T05:20:11.2338191Z text` → the time and the text. Only a
/// prefix of that shape counts as a time.
fn split_time(line: &str) -> (Option<&str>, &str) {
    let Some((head, rest)) = line.split_once(' ') else {
        return (None, line);
    };
    let b = head.as_bytes();
    let shaped = b.len() >= 20
        && b.len() <= 30
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && head.ends_with('Z')
        && b.iter().all(|c| c.is_ascii_digit() || b"-T:.Z".contains(c));
    if shaped {
        (Some(head), rest)
    } else {
        (None, line)
    }
}

/// Drop terminal control sequences: CSI (`ESC [ … final`, colours) and
/// OSC (`ESC ] … BEL` or `ESC \`, titles and links). A lone ESC goes too.
fn strip_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                // Parameters, then one final byte from `@` to `~`.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, start: u64) -> LogRows {
        LogRows::new(&JobLog {
            bytes: text.as_bytes().to_vec(),
            total: start + text.len() as u64,
            start,
        })
    }

    /// The shape GitHub sends (checked on cli/cli, 2026-09-29): a BOM, a
    /// time on each line, groups per step, CRLF from Windows runners.
    #[test]
    fn a_log_is_read_as_github_writes_it() {
        let log = rows(
            "\u{feff}2026-09-11T05:20:11.2338191Z ##[group]Run go test ./...\r\n\
             2026-09-11T05:20:11.2338800Z [command]/usr/bin/go test ./...\r\n\
             2026-09-11T05:20:12.0000000Z ok  \tpkg/a\t0.2s\r\n\
             2026-09-11T05:20:12.1000000Z ##[endgroup]\r\n",
            0,
        );
        let kinds: Vec<Kind> = log.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [Kind::Group, Kind::Command, Kind::Plain]);
        assert_eq!(log.rows[0].text, "Run go test ./...");
        assert_eq!(
            log.rows[0].time.as_deref(),
            Some("2026-09-11T05:20:11.2338191Z")
        );
        assert_eq!(
            log.rows[2].text, "ok      pkg/a    0.2s",
            "tabs as 4 spaces, no CR"
        );
        assert!(log.errors.is_empty() && log.first_error.is_none());
    }

    /// NEX-413: `/` finds the rows that hold a text, with smart case,
    /// in the text as shown (colour codes gone), and never across rows.
    #[test]
    fn rows_with_a_text_follow_the_slash_rule() {
        let log = rows(
            "Run Tests\nÜBER Straße\n\u{1b}[31mRED\u{1b}[0m tests\nno match\n",
            0,
        );
        assert_eq!(log.rows_with("tests"), [0, 2], "any case");
        assert_eq!(log.rows_with("Tests"), [0], "smart case");
        assert_eq!(log.rows_with("über"), [1], "lower case past ASCII");
        assert_eq!(log.rows_with("ÜBER S"), [1]);
        assert_eq!(log.rows_with("red tests"), [2], "no colour code");
        assert_eq!(log.rows_with("31m"), Vec::<usize>::new());
        assert_eq!(log.rows_with("tests\nü"), Vec::<usize>::new());
        assert_eq!(log.rows_with("s\nü"), Vec::<usize>::new());
        assert_eq!(log.rows_with("e"), [0, 1, 2], "each row once");
        assert_eq!(log.rows_with(" "), [0, 1, 2, 3], "no filter");
        // The end of one row and the start of the next are not one text.
        assert_eq!(log.rows_with("testsü"), Vec::<usize>::new());
    }

    /// One lower-case rule with the marks (`diff::find`): one char at a
    /// time, so a final Σ is σ in both, and the row the filter keeps has
    /// its match marked.
    #[test]
    fn rows_lower_case_as_the_marks_do() {
        let log = rows("ΟΔΟΣ\nother\n", 0);
        assert!(!crate::diff::find::marks_in("οδοσ", "ΟΔΟΣ").is_empty());
        assert_eq!(log.rows_with("οδοσ"), [0]);
    }

    /// Work per key is bounded by the rows, not the matches: a 4 MiB
    /// line of one letter is one row and one step, not four million.
    #[test]
    fn one_row_with_many_matches_is_one_step() {
        let log = rows(&format!("{}\nx\n", "x".repeat(100_000)), 0);
        STEPS.with(|s| s.set(0));
        assert_eq!(log.rows_with("x"), [0, 1]);
        assert!(
            STEPS.with(std::cell::Cell::get) <= 2,
            "{}",
            STEPS.with(std::cell::Cell::get)
        );
    }

    /// The runner's own error line is often only "exit code 1"; the log
    /// opens at the tool's first failure, which comes before it.
    #[test]
    fn the_first_error_is_the_one_that_says_why() {
        let log = rows(
            "t\n--- FAIL: TestRefresh (0.00s)\npanic: boom\n##[error]Process completed with exit code 1.\n",
            0,
        );
        assert_eq!(log.errors, [1, 2, 3]);
        assert_eq!(log.first_error, Some(1));
        let only = rows("x\n##[error]Process completed with exit code 2.\n", 0);
        assert_eq!(
            only.first_error,
            Some(1),
            "the generic line when it is all there is"
        );
    }

    /// Lines of real failed jobs in public repositories (2027-01-02), and
    /// lines that look like them in jobs where they failed nothing.
    #[test]
    fn the_forms_of_common_tools_are_read() {
        use Weight::{Error, Verdict};
        for (line, want) in [
            (
                " FAIL   runtime-runes (1/4)  packages/svelte/tests/runtime-runes/test.ts > hydrate",
                Some(Verdict),
            ),
            (
                "FAIL Turbopack test/development/next-check/next-check-requests.test.ts (11.266 s)",
                Some(Verdict),
            ),
            ("  ● Console", None),
            ("  ● Suite › renders the page", Some(Verdict)),
            (
                "        FAIL [   5.468s] (5097/9354) fs::integration test_realfs_watch",
                Some(Verdict),
            ),
            (
                "E       AssertionError: assert ('idle' == 'unavailable'",
                Some(Verdict),
            ),
            (
                "EventListenerTest[jvm] > [1] Client[jvm] > requestBodyFail()[jvm] FAILED",
                Some(Verdict),
            ),
            ("> Task :okhttp:allTests FAILED", Some(Error)),
            (
                "[xUnit.net 00:00:01.48]     Jellyfin.Networking.Tests.GetBindInterface_Success [FAIL]",
                Some(Verdict),
            ),
            (
                "Passed!  - Failed:     0, Passed:    44, Skipped:     0, Total:    44",
                None,
            ),
            ("There was 1 failure:", Some(Verdict)),
            (
                "  1) test remotes computes union of all combinations (Module.Types.ExprTest)",
                Some(Verdict),
            ),
            ("  1 failing", Some(Verdict)),
            ("  0 failures", None),
            (
                "not ok 6 signed-off-by: Commit must have a trailer",
                Some(Verdict),
            ),
            ("not ok 7 flaky # TODO fix it", None),
            (
                "    Error Trace:\t/src/dockerfile_cache_test.go:930",
                Some(Verdict),
            ),
            ("FAIL\thelm.sh/helm/v4/cmd/helm [build failed]", Some(Error)),
            ("FAILED | 0 passed | 1 failed (1 step) (396ms)", Some(Error)),
            (
                "[ERROR] Tests run: 3, Failures: 1, Time elapsed: 2 s <<< FAILURE! -- in io.A",
                Some(Verdict),
            ),
            (
                "  ✘  1 [chromium] › a.spec.ts:3:1 › opens (2.1s)",
                Some(Verdict),
            ),
            ("✘ [ERROR] Could not resolve \"x\"", None),
            (
                "langchain_core/utils/uuid.py:54: error: Unexpected keyword argument",
                Some(Error),
            ),
            (
                "/src/list_column_data.cpp:421:32: error: performing an implicit widening",
                Some(Error),
            ),
            (
                "typecheck: app/routes.ts(2,28): error TS2306: File 'a.ts' is not a module.",
                Some(Error),
            ),
            (
                "CSC : error CS9057: Analyzer assembly 'A.dll' cannot be used",
                Some(Error),
            ),
            (
                "  60:1  error  Expected indentation of 8 spaces but found 14",
                Some(Error),
            ),
            ("TypeError: a.isValid is not a function", Some(Error)),
            ("npm error code E404", Some(Error)),
            (
                "make[1]: *** [uncommon.mk:969: yes-test-all] Error 1",
                Some(Error),
            ),
            ("  digest-mismatch: error", None),
            ("Suppression of error: see the note", None),
            ("note: an error: is only a word here", None),
        ] {
            let log = rows(
                &format!("{line}\n##[error]Process completed with exit code 1.\n"),
                0,
            );
            let got = (log.errors[0] == 0).then(|| log.weights[0]);
            assert_eq!(got, want, "{line}");
        }
    }

    /// Git tries a ref that is not there in a step that passes; the script
    /// of the failed step names an error; a test prints an error and
    /// passes. None of them is the cause.
    #[test]
    fn a_log_opens_at_the_failed_step_and_its_failed_test() {
        let log = rows(
            "##[group]Run git fetch\n##[endgroup]\nfatal: couldn't find remote ref\n\
             ##[group]Run npm test\nerror: in the script\n##[endgroup]\n\
             Error: printed by a test that passes\nFAIL test/a.test.ts\n\
             ##[error]Process completed with exit code 1.\n\
             ##[group]Run upload\n##[endgroup]\nerror: nothing to upload\n",
            0,
        );
        assert_eq!(log.errors, [1, 4, 5, 6, 8]);
        use Weight::{Error, ExitCode, Passed, Verdict};
        assert_eq!(log.weights, [Passed, Error, Verdict, ExitCode, Passed]);
        assert_eq!(log.first_error, Some(5));
        // No step says that it failed: the first error is all we know.
        let none = rows("##[group]Run a\n##[endgroup]\nfatal: a\nFAIL b\n", 0);
        assert_eq!(none.first_error, Some(1));
    }

    /// An `##[error]` with no text as the last line leaves no row behind.
    #[test]
    fn an_empty_last_error_is_no_error() {
        let log = rows("FAIL a\n##[error]", 0);
        assert_eq!((log.rows.len(), &log.errors[..]), (1, &[0][..]));
        assert_eq!(log.weights.len(), 1);
    }

    /// Colours and titles are dropped; no escape byte survives.
    #[test]
    fn escape_sequences_never_reach_the_terminal() {
        let log = rows(
            "\u{1b}[36;1mgo test\u{1b}[0m \u{1b}]0;title\u{7}done \u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\\n",
            0,
        );
        assert_eq!(log.rows[0].text, "go test done link");
        assert!(log.rows.iter().all(|r| !r.text.contains('\u{1b}')));
    }

    /// A log read from its end starts inside a line: that part goes, and
    /// the view can say how much was not read.
    #[test]
    fn a_tail_drops_its_cut_first_line() {
        let log = rows("ine\nwhole line\n", 1000);
        assert_eq!(log.rows.len(), 1);
        assert_eq!(log.rows[0].text, "whole line");
        assert_eq!((log.skipped, log.total), (1000, 1015));
    }

    fn fixture(bytes: &[u8]) -> LogRows {
        LogRows::new(&JobLog {
            bytes: bytes.to_vec(),
            total: bytes.len() as u64,
            start: 0,
        })
    }

    /// Real logs, cut short (fixtures from cli/cli and ratatui/ratatui,
    /// 2026-09-30). Each opens where it says why the job failed.
    #[test]
    fn real_logs_open_where_they_say_why() {
        // gofmt-style diff, then only the runner's exit code: the cause
        // is the output above it.
        let lint = fixture(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/job_log_cli_14035_lint.log"
        )));
        let first = lint.first_error.unwrap();
        assert_eq!(lint.errors, [first]);
        assert!(lint.only_exit_code(first));
        assert!(
            lint.rows[first - 1]
                .text
                .contains("scopes = append(scopes, scope)")
        );
        assert_eq!(lint.rows[1].text, "Run go mod tidy -diff");
        assert_eq!(lint.rows[2].text, "go mod tidy -diff", "colours dropped");

        // cargo test: the first panic says why, before cargo's summary.
        let test = fixture(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/job_log_ratatui_cargo_test.log"
        )));
        let first = test.first_error.unwrap();
        assert!(
            test.rows[first].text.starts_with(
                "thread 'table::tests::column_widths::percentage_constraint' (12921) panicked at"
            ),
            "{:?}",
            test.rows[first]
        );
        assert_eq!(
            test.rows[first + 1].text,
            "assertion `left == right` failed"
        );
        assert!(!test.only_exit_code(first));
        let said: Vec<&str> = test
            .errors
            .iter()
            .map(|&e| test.rows[e].text.as_str())
            .collect();
        assert_eq!(said.len(), 4, "{said:?}");
        assert!(said[1].starts_with("thread 'table::tests::column_widths::ratio_constraint'"));
        assert!(said[2].starts_with("error: test failed"));
        assert!(test.only_exit_code(test.errors[3]));

        // rustdoc: coloured `error:` lines count once their colours go.
        let doc = fixture(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/job_log_ratatui_rustdoc.log"
        )));
        let first = doc.first_error.unwrap();
        assert!(
            doc.rows[first]
                .text
                .starts_with("error: public documentation for `backend_mut`"),
            "{:?}",
            doc.rows[first]
        );
        for log in [&lint, &test, &doc] {
            assert!(log.rows.iter().all(|r| !r.text.contains('\u{1b}')));
        }
    }

    /// A line that only looks like it has a time keeps its text.
    #[test]
    fn only_a_real_time_counts() {
        let log = rows("2026-09-11 not a time\nabcd-ef-ghTij:kl:mnZ x\n", 0);
        assert!(log.rows.iter().all(|r| r.time.is_none()));
        assert_eq!(log.rows[0].text, "2026-09-11 not a time");
    }
}
