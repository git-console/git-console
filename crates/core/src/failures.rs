//! Why a PR's CI failed, for agents (NEX-81, `gic ci failures`): the
//! failed checks of the PR's head, their file annotations, and from each
//! failed job's log the lines around its errors, then its tail, inside a
//! byte budget.
//!
//! Founder decisions (2026-09-30): 32 KB in total by default, errors
//! first; only annotations on a file and line (the runner's own ones say
//! "Process completed with exit code 1." on `.github`).

use crate::Result;
use crate::agent::Failed;
use crate::cache::CheckRecord;
use crate::ci::JobLog;
use crate::ci_log::{LogRows, Weight};

/// The default budget for the text of all records.
pub const DEFAULT_MAX_BYTES: usize = 32 * 1024;
/// Less leaves no room for one error window.
pub const MIN_MAX_BYTES: usize = 1024;
/// Failed jobs whose logs are read, at most: one REST read each.
pub const MAX_JOBS: usize = 10;
/// Lines kept before and after an error line: rustc's and cargo's
/// messages run 10 to 20 lines below their first.
const BEFORE: usize = 2;
const AFTER: usize = 16;
/// Lines above the runner's closing "exit code" line: the failing
/// step's last output, where a tool without error markers says why.
const EXIT_BEFORE: usize = 20;
/// Lines of the failing step's end: a test tool's summary.
const TAIL: usize = 15;

/// A check run's annotation, as the host gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    /// `failure`, `warning` or `notice`.
    pub level: String,
    pub title: String,
    pub message: String,
}

impl Annotation {
    /// On a file and line, and a failure or warning (founder decision).
    /// The runner puts its own notes on `.github`; line 0 is no line.
    pub fn about_code(&self) -> bool {
        matches!(self.level.as_str(), "failure" | "warning")
            && self.start_line > 0
            && !self.path.is_empty()
            && self.path != ".github"
            && !self.path.starts_with(".github/")
    }
}

/// The failed checks among the newest check of each kind (the ones
/// GitHub's merge box counts).
pub fn failed(checks: &[CheckRecord], events_known: bool) -> Vec<&CheckRecord> {
    crate::checks::newest(checks, events_known)
        .0
        .into_iter()
        .filter(|c| crate::checks::outcome(c) == crate::checks::Outcome::Failed)
        .collect()
}

/// A check run's database ID; `None` for a commit status.
pub fn check_run_id(check: &CheckRecord) -> Option<u64> {
    check.key.strip_prefix("run:")?.parse().ok()
}

/// A GitHub Actions job's ID: its check run's database ID. Checks of
/// other apps (no workflow) and commit statuses have no job log.
pub fn job_id(check: &CheckRecord) -> Option<u64> {
    check.workflow.as_ref()?;
    check_run_id(check)
}

/// What was read for one failed check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRead {
    pub check: CheckRecord,
    pub job_id: Option<u64>,
    /// `None`: not asked (no job).
    pub annotations: Option<std::result::Result<Vec<Annotation>, Failed>>,
    /// `None`: no log (not a job), or not read (over `MAX_JOBS`).
    pub log: Option<std::result::Result<JobLog, Failed>>,
    /// Over `MAX_JOBS`: listed, not read.
    pub skipped: bool,
}

/// Some consecutive lines of a log, numbered from 1 within what was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub from_line: usize,
    pub to_line: usize,
    pub text: String,
}

/// What a job's log gives inside its share of the budget.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Excerpt {
    pub windows: Vec<Window>,
    pub tail: Option<Window>,
    /// A window or the tail did not fit, or was cut.
    pub truncated: bool,
    pub bytes: usize,
    pub lines_total: usize,
}

/// The lines around each error, in log order, then the tail, while they
/// fit in `budget` bytes. The errors that say most about the cause take
/// the budget first. The runner's closing "exit code" line says only that
/// a step failed; its cause is the output above it, so its window reaches
/// up. The log ends with the runner's cleanup after the failing step: the
/// tail stops at the last "exit code" line.
pub fn excerpt(rows: &LogRows, budget: usize) -> Excerpt {
    let n = rows.rows.len();
    let mut out = Excerpt {
        lines_total: n,
        ..Excerpt::default()
    };
    if n == 0 {
        return out;
    }
    // The failing step ends at the last "exit code" line; the runner's
    // cleanup after it is never printed.
    let end = rows
        .errors
        .iter()
        .rev()
        .find(|&&e| rows.only_exit_code(e))
        .map_or(n, |&e| e + 1);
    // Spans around each error, joined where they touch, each with the
    // weight of its best error.
    let mut spans: Vec<(usize, usize, Weight)> = Vec::new();
    for (&e, &w) in rows
        .errors
        .iter()
        .zip(&rows.weights)
        .filter(|&(&e, _)| e < end)
    {
        let span = if rows.only_exit_code(e) {
            (e.saturating_sub(EXIT_BEFORE), e)
        } else {
            (e.saturating_sub(BEFORE), (e + AFTER).min(end - 1))
        };
        match spans.last_mut() {
            Some(last) if span.0 <= last.1 + 1 => {
                last.1 = last.1.max(span.1);
                last.2 = last.2.min(w);
            }
            _ => spans.push((span.0, span.1, w)),
        }
    }
    // The errors that say most take the budget first.
    spans.sort_by_key(|s| s.2);
    let text = |from: usize, to: usize| {
        rows.rows[from..=to]
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut left = budget;
    for (from, to, _) in spans {
        if left == 0 {
            out.truncated = true;
            break;
        }
        let mut t = text(from, to);
        if t.len() > left {
            t = cut(&t, left);
            out.truncated = true;
        }
        left -= t.len();
        out.bytes += t.len();
        out.windows.push(Window {
            from_line: from + 1,
            to_line: to + 1,
            text: t,
        });
        if out.truncated {
            break;
        }
    }
    out.windows.sort_by_key(|w| w.from_line);
    if out.truncated {
        return out;
    }
    let after = out.windows.last().map_or(0, |w| w.to_line);
    let from = end.saturating_sub(TAIL).max(after);
    if from < end {
        let t = text(from, end - 1);
        if t.len() <= left {
            out.bytes += t.len();
            out.tail = Some(Window {
                from_line: from + 1,
                to_line: end,
                text: t,
            });
        } else {
            out.truncated = true;
        }
    }
    out
}

/// At most `max` bytes, cut at a character boundary.
fn cut(text: &str, max: usize) -> String {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// One failed check as printed: its kept annotations and its excerpt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOut {
    pub read: JobRead,
    pub annotations: Vec<Annotation>,
    pub excerpt: Option<Excerpt>,
    /// The log's size and the bytes before what was read.
    pub log_total: Option<u64>,
    pub log_skipped: Option<u64>,
    /// The job on the base tip and the PR's push range (NEX-386); `None`:
    /// not read (the PR had no failed job to read them for).
    pub origin: Option<(crate::origin::Base, crate::origin::Range)>,
}

/// Share `max_bytes` out: kept annotations first, then each job's log in
/// turn, each taking an equal part of what is left (a job that needs less
/// leaves the rest to the next).
pub fn build(reads: Vec<JobRead>, max_bytes: usize) -> (Vec<JobOut>, usize, bool) {
    let mut left = max_bytes;
    let mut truncated = false;
    let mut outs: Vec<JobOut> = reads
        .into_iter()
        .map(|read| {
            let mut kept = Vec::new();
            if let Some(Ok(all)) = &read.annotations {
                for a in all.iter().filter(|a| a.about_code()) {
                    let size = a.path.len() + a.title.len() + a.message.len();
                    if size > left {
                        truncated = true;
                        continue;
                    }
                    left -= size;
                    kept.push(a.clone());
                }
            }
            JobOut {
                read,
                annotations: kept,
                excerpt: None,
                log_total: None,
                log_skipped: None,
                origin: None,
            }
        })
        .collect();
    let with_logs = outs
        .iter()
        .filter(|o| matches!(o.read.log, Some(Ok(_))))
        .count();
    let mut logs_left = with_logs;
    for out in &mut outs {
        let Some(Ok(log)) = &out.read.log else {
            continue;
        };
        let rows = LogRows::new(log);
        let share = left / logs_left.max(1);
        let e = excerpt(&rows, share);
        left -= e.bytes;
        logs_left -= 1;
        truncated |= e.truncated;
        out.log_total = Some(rows.total);
        out.log_skipped = Some(rows.skipped);
        out.excerpt = Some(e);
    }
    truncated |= outs.iter().any(|o| o.read.skipped);
    (outs, max_bytes - left, truncated)
}

/// `--max-bytes`: at least `MIN_MAX_BYTES`.
pub fn check_budget(max_bytes: usize) -> Result<()> {
    if max_bytes < MIN_MAX_BYTES {
        return Err(crate::Error::Usage(format!(
            "--max-bytes must be at least {MIN_MAX_BYTES}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(bytes: &[u8]) -> JobLog {
        JobLog {
            bytes: bytes.to_vec(),
            total: bytes.len() as u64,
            start: 0,
        }
    }

    /// Composed on purpose (NEX-81): about 60 failed public Rust jobs
    /// held no rustc error, as CI fails mostly on tests and lints. This is
    /// a real 180 KB rust-lang/rust-clippy job log (job 103641727839, cut
    /// before its failing test) with real rustc output of a broken crate
    /// in its failing step, and the runner's own closing lines.
    const COMPOSED: &[u8] = include_bytes!("../tests/fixtures/job_log_composed_rustc.log");

    /// Done when (NEX-81): a large Rust CI log stays inside the budget and
    /// keeps the compiler error, with its source line and the fix hint.
    #[test]
    fn a_large_rust_log_keeps_its_compiler_error_inside_the_budget() {
        assert!(COMPOSED.len() > 150_000, "a large log");
        let rows = LogRows::new(&log(COMPOSED));
        let e = excerpt(&rows, DEFAULT_MAX_BYTES);
        assert!(e.bytes <= DEFAULT_MAX_BYTES);
        let text: String = e.windows.iter().map(|w| w.text.as_str()).collect();
        assert!(text.contains("error[E0308]: mismatched types"), "{text}");
        assert!(text.contains("src/lib.rs:9:9"), "{text}");
        assert!(text.contains("self.items.get(&id)"), "the source line");
        assert_eq!(text.matches("error[E0308]").count(), 3, "every error");
        // cargo's summary and the runner's exit code join the last window;
        // the runner's cleanup after it is never printed.
        assert!(text.contains("could not compile `sync-queue`"), "{text}");
        assert!(text.contains("Process completed with exit code 101."));
        let all: String = e
            .windows
            .iter()
            .chain(&e.tail)
            .map(|w| w.text.as_str())
            .collect();
        assert!(!all.contains("Cleaning up orphan processes"), "{all}");
        assert!(!e.truncated);
        assert_eq!(e.lines_total, rows.rows.len());
    }

    /// A small budget keeps the first error, cut, and says so.
    #[test]
    fn a_small_budget_keeps_the_first_error_and_says_it_cut() {
        let rows = LogRows::new(&log(COMPOSED));
        let e = excerpt(&rows, 300);
        assert!(e.bytes <= 300);
        assert!(e.truncated);
        assert_eq!(e.windows.len(), 1);
        assert!(e.windows[0].text.contains("error[E0308]"));
        assert!(e.tail.is_none());
    }

    /// Real logs (NEX-31 fixtures) keep what says why.
    #[test]
    fn real_logs_keep_what_says_why() {
        for (bytes, why) in [
            (
                &include_bytes!("../tests/fixtures/job_log_ratatui_cargo_test.log")[..],
                "panicked at",
            ),
            (
                // Only the exit code marks it: the diff above it says why.
                &include_bytes!("../tests/fixtures/job_log_cli_14035_lint.log")[..],
                "scopes = append(scopes, scope)",
            ),
        ] {
            let e = excerpt(&LogRows::new(&log(bytes)), DEFAULT_MAX_BYTES);
            let all: String = e
                .windows
                .iter()
                .chain(&e.tail)
                .map(|w| w.text.as_str())
                .collect();
            assert!(all.contains(why), "{why}: {all}");
        }
    }

    /// A log whose only error is the runner's exit code gives the lines
    /// A test that passes prints error texts too, often a lot of them. The
    /// failed test's own lines get the budget, and stay in log order.
    #[test]
    fn a_failed_test_takes_the_budget_before_other_error_texts() {
        let noise = "Error: expected by this test, which passed\n".repeat(200);
        let text = format!(
            "##[group]Run pnpm test\n##[endgroup]\n{noise}{} FAIL  test/a.test.ts > adds\nAssertionError: expected 1 to be 2\n{}##[error]Process completed with exit code 1.\n",
            "ok\n".repeat(40),
            "done\n".repeat(40),
        );
        let e = excerpt(&LogRows::new(&log(text.as_bytes())), 1500);
        assert!(e.truncated);
        assert!(e.bytes <= 1500);
        let all: Vec<&str> = e.windows.iter().map(|w| w.text.as_str()).collect();
        assert!(
            all.iter().any(|w| w.contains("expected 1 to be 2")),
            "{all:?}"
        );
        assert!(e.windows.is_sorted_by_key(|w| w.from_line));
    }

    /// above it; the cleanup after it is left out.
    #[test]
    fn only_the_exit_code_gives_the_lines_above_it() {
        let text = "2026-09-12T23:56:21.1Z step output\n\
                    2026-09-12T23:56:21.2Z ##[error]Process completed with exit code 1.\n\
                    2026-09-12T23:56:21.3Z Post job cleanup.\n";
        let e = excerpt(&LogRows::new(&log(text.as_bytes())), 1024);
        assert_eq!(e.windows.len(), 1);
        assert!(e.windows[0].text.contains("step output"));
        assert!(e.tail.is_none(), "nothing after the window, before the end");
        assert!(!e.windows[0].text.contains("Post job cleanup"));
        // An error just before the exit code: its window stops there too
        // (servo's clippy job, live).
        let text = "2026-09-12T23:56:21.1Z error: deref which would be done by auto-deref\n\
                    2026-09-12T23:56:21.2Z ##[error]Process completed with exit code 101.\n\
                    2026-09-12T23:56:21.3Z Post job cleanup.\n\
                    2026-09-12T23:56:21.4Z git version 2.34.1\n";
        let e = excerpt(&LogRows::new(&log(text.as_bytes())), 1024);
        let all: String = e
            .windows
            .iter()
            .chain(&e.tail)
            .map(|w| w.text.as_str())
            .collect();
        assert!(all.contains("auto-deref"));
        assert!(
            !all.contains("Post job cleanup") && !all.contains("git version"),
            "{all}"
        );
    }

    /// Founder decision: only failures and warnings on a file and line.
    /// The runner's own notes sit on `.github` (servo, pytest, live data).
    #[test]
    fn only_annotations_on_code_are_kept() {
        let a = |path: &str, line, level: &str| Annotation {
            path: path.into(),
            start_line: line,
            end_line: line,
            level: level.into(),
            title: String::new(),
            message: "m".into(),
        };
        assert!(
            a(
                "components/script/dom/document/animation_manager.rs",
                214,
                "failure"
            )
            .about_code()
        );
        assert!(a("src/a.ts", 8, "warning").about_code());
        assert!(!a(".github", 33, "failure").about_code(), "exit code 101");
        assert!(!a(".github", 1, "notice").about_code());
        assert!(!a("src/a.rs", 3, "notice").about_code());
        assert!(
            !a("tests/wpt/config.ini", 0, "failure").about_code(),
            "line 0"
        );
        assert!(!a("", 3, "failure").about_code());
    }

    /// The budget is shared: annotations first, then each log an equal
    /// part of what is left; a job over the limit is listed as skipped.
    #[test]
    fn jobs_share_the_budget_and_a_skipped_job_truncates() {
        let check = |n: u64| CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{n}"),
            kind: crate::cache::CheckKind::Run,
            name: format!("job {n}"),
            workflow: Some("CI".into()),
            event: Some("pull_request".into()),
            status: Some("COMPLETED".into()),
            conclusion: Some("FAILURE".into()),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        };
        let read = |n: u64, skipped: bool| JobRead {
            check: check(n),
            job_id: Some(n),
            annotations: (!skipped).then(|| Ok(vec![])),
            log: (!skipped).then(|| Ok(log(COMPOSED))),
            skipped,
        };
        let (outs, bytes, truncated) = build(vec![read(1, false), read(2, false)], 2048);
        assert!(bytes <= 2048);
        for o in &outs {
            let e = o.excerpt.as_ref().unwrap();
            assert!(
                e.windows[0].text.contains("error[E0308]"),
                "each job gets its part"
            );
            assert!(e.bytes <= 1024, "an equal part each");
        }
        assert!(truncated, "2 KB cannot hold both logs");
        let (_, _, truncated) = build(vec![read(1, false), read(11, true)], 65_536);
        assert!(truncated, "a job not read is left out");
    }
}
