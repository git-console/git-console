//! "Passed when run again" at a failing check (#669 item 3, doc 72 §3):
//! how often the same workflow on the repo's default branch failed on its
//! first attempt and then passed when it ran again on the same commit. It
//! answers "fix or run again?". A ratio of one repo's push runs, never a
//! word like "flaky", never about a person.
//!
//! The rule, in one place for the TUI and the records:
//! - Only GitHub Actions runs of the default branch's push list
//!   (`workflow_runs`, event `push`) of one repo, in the
//!   `WINDOW_DAYS` before that list's last read. A check of another app
//!   or a commit status has no attempts: no answer.
//! - Only runs whose first attempt gic saw end (schema step 98,
//!   `first_conclusion`). A run without it is not known, never "passed the
//!   first time": it is counted apart (`first_not_known`).
//! - Of the runs whose first attempt failed and that ran again on the same
//!   run (a re-run keeps the commit), the latest attempt passed or failed
//!   again. A cancelled latest attempt, or one that ended any other way,
//!   is counted apart; so is a run not run again or still running.
//! - Under `MIN_RUNS` runs that passed or failed again: too few, no line.
//! - Two workflows with the name in the window: gic cannot tell which one
//!   the check is, no line.

use crate::cache::{CheckKind, CheckRecord};
use crate::checks::Outcome;

/// The window, in days before the push list's last read (doc 72 §3).
pub const WINDOW_DAYS: i64 = 30;

/// Runs that ran again and then passed or failed again: fewer give no
/// answer (doc 72 §3: n ≥ 10).
pub const MIN_RUNS: u32 = 10;

const DAY_MS: i64 = 86_400_000;

/// One push run of the default branch, as the cache holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainRun {
    pub workflow_id: u64,
    /// The workflow's name, host text.
    pub name: String,
    /// The newest attempt gic saw.
    pub attempt: u32,
    /// The newest attempt's status and conclusion, verbatim.
    pub status: String,
    pub conclusion: Option<String>,
    /// How the first attempt ended, verbatim. `None`: not known (gic first
    /// saw a later attempt, or the first one had not ended).
    pub first_conclusion: Option<String>,
    pub created_at_ms: i64,
}

/// Which runs the answer is about: the push runs of `branch` created from
/// `from_ms` to `to_ms`, the push list's last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The default branch, host text.
    pub branch: String,
    pub from_ms: i64,
    pub to_ms: i64,
}

impl Window {
    /// `days` of history before the push list's read at `read_ms`; never
    /// before `start_ms`, where the stored list starts.
    pub fn before(branch: String, start_ms: i64, read_ms: i64) -> Self {
        Self {
            branch,
            from_ms: start_ms.max(read_ms - WINDOW_DAYS * DAY_MS),
            to_ms: read_ms,
        }
    }

    /// Its length in whole days, at least 1.
    pub fn days(&self) -> i64 {
        ((self.to_ms - self.from_ms + DAY_MS / 2) / DAY_MS).max(1)
    }
}

/// The counts of one workflow's runs in a window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// The first attempt failed, and the latest one passed.
    pub passed: u32,
    /// The first attempt failed, and the latest one failed too.
    pub failed_again: u32,
    /// The first attempt failed, and the latest one was cancelled.
    pub cancelled: u32,
    /// The first attempt failed, and the latest one ended neither way
    /// (`skipped`, `neutral`, …).
    pub other_end: u32,
    /// The first attempt failed, and it did not run again (yet).
    pub not_run_again: u32,
    /// The first attempt failed, and the latest one is still running.
    pub running: u32,
    /// gic does not know how the first attempt ended.
    pub first_not_known: u32,
}

impl Tally {
    /// The runs the ratio is of: they ran again and passed or failed.
    pub fn run_again(&self) -> u32 {
        self.passed + self.failed_again
    }
}

/// What a repo's push runs say about one workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunAgain {
    /// gic never read the repo's push runs list whole: no answer.
    NotRead,
    /// Two workflows of the name ran in the window.
    TwoWorkflows,
    /// Under `MIN_RUNS` runs ran again and ended.
    TooFew {
        window: Window,
        tally: Tally,
    },
    Known {
        window: Window,
        tally: Tally,
    },
}

/// How much of the sentence fits (doc 70: at 80 columns the source goes
/// first, then the window; the count stays).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Whole,
    NoSource,
    CountOnly,
}

impl RunAgain {
    /// The rule: `runs` are push runs of one repo; only those of
    /// `workflow` in `window` count.
    pub fn of(runs: &[MainRun], workflow: &str, window: Window) -> Self {
        let mut tally = Tally::default();
        let mut id = None;
        for r in runs.iter().filter(|r| {
            r.name == workflow
                && r.created_at_ms >= window.from_ms
                && r.created_at_ms <= window.to_ms
        }) {
            match id {
                None => id = Some(r.workflow_id),
                Some(id) if id != r.workflow_id => return Self::TwoWorkflows,
                Some(_) => {}
            }
            match r.first_conclusion.as_deref() {
                None => tally.first_not_known += 1,
                Some(first) if !failed(first) => {}
                Some(_) if r.attempt < 2 => tally.not_run_again += 1,
                Some(_) if r.status != "completed" => tally.running += 1,
                Some(_) => match r.conclusion.as_deref() {
                    Some("success") => tally.passed += 1,
                    Some(c) if failed(c) => tally.failed_again += 1,
                    Some("cancelled") => tally.cancelled += 1,
                    _ => tally.other_end += 1,
                },
            }
        }
        if tally.run_again() < MIN_RUNS {
            Self::TooFew { window, tally }
        } else {
            Self::Known { window, tally }
        }
    }

    /// The sentence, without the workflow's name: `on main: failed, then
    /// passed on the same commit 46 of 65 (30 days, Actions run
    /// attempts)`. `None`: no line (not known, or too few runs).
    pub fn words(&self, fit: Fit) -> Option<String> {
        let Self::Known { window, tally } = self else {
            return None;
        };
        let mut text = format!(
            "on {}: failed, then passed on the same commit {} of {}",
            crate::text::clean(&window.branch),
            tally.passed,
            tally.run_again()
        );
        let days = window.days();
        let days = format!("{days} {}", if days == 1 { "day" } else { "days" });
        match fit {
            Fit::Whole => {
                text.push_str(&format!(" ({days}, Actions run attempts"));
                if tally.cancelled > 0 {
                    text.push_str(&format!("; {} cancelled not counted", tally.cancelled));
                }
                text.push(')');
            }
            Fit::NoSource => text.push_str(&format!(" ({days})")),
            Fit::CountOnly => {}
        }
        Some(text)
    }
}

/// The rule of `ci_of` for a failed run, on GitHub's REST words.
fn failed(conclusion: &str) -> bool {
    matches!(conclusion, "failure" | "timed_out" | "startup_failure")
}

/// What a check says about running again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForCheck<'a> {
    /// It did not fail: nothing to say.
    NotFailing,
    /// A check of another app, or a commit status: no attempts.
    NotActions,
    /// The detail read holds no answer for its workflow.
    NotRead,
    Answer(&'a RunAgain),
}

/// The answer for check `c` of outcome `o`, from what a detail read found
/// (`PrDetailView::run_again`): by its workflow's name.
pub fn for_check<'a>(o: Outcome, c: &CheckRecord, found: &'a [(String, RunAgain)]) -> ForCheck<'a> {
    if o != Outcome::Failed {
        return ForCheck::NotFailing;
    }
    let Some(workflow) = c.workflow.as_deref().filter(|_| c.kind == CheckKind::Run) else {
        return ForCheck::NotActions;
    };
    found
        .iter()
        .find(|(w, _)| w == workflow)
        .map_or(ForCheck::NotRead, |(_, a)| ForCheck::Answer(a))
}

/// The workflows of `checks` that fail, each once, in order: the ones a
/// detail read asks about.
pub fn failing_workflows(checks: &[(Outcome, &CheckRecord)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (o, c) in checks {
        if *o != Outcome::Failed || c.kind != CheckKind::Run {
            continue;
        }
        if let Some(w) = &c.workflow
            && !out.contains(w)
        {
            out.push(w.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn window() -> Window {
        Window::before("main".into(), 0, NOW)
    }

    /// A run of workflow 7, `CI`, a day ago.
    fn run(first: Option<&str>, attempt: u32, status: &str, latest: Option<&str>) -> MainRun {
        MainRun {
            workflow_id: 7,
            name: "CI".into(),
            attempt,
            status: status.into(),
            conclusion: latest.map(str::to_owned),
            first_conclusion: first.map(str::to_owned),
            created_at_ms: NOW - DAY_MS,
        }
    }

    fn passed_again(n: usize) -> Vec<MainRun> {
        vec![run(Some("failure"), 2, "completed", Some("success")); n]
    }

    #[test]
    fn re_runs_give_the_ratio_with_the_rest_apart() {
        let mut runs = passed_again(46);
        runs.extend(vec![
            run(Some("timed_out"), 3, "completed", Some("failure"));
            19
        ]);
        runs.push(run(Some("failure"), 2, "completed", Some("cancelled")));
        runs.push(run(Some("failure"), 2, "completed", Some("skipped")));
        runs.push(run(Some("failure"), 1, "completed", Some("failure")));
        runs.push(run(Some("failure"), 2, "in_progress", None));
        // Passed the first time, or cancelled then: not about running again.
        runs.push(run(Some("success"), 1, "completed", Some("success")));
        runs.push(run(Some("cancelled"), 2, "completed", Some("success")));
        let a = RunAgain::of(&runs, "CI", window());
        let RunAgain::Known { tally, .. } = &a else {
            panic!("{a:?}");
        };
        assert_eq!(
            *tally,
            Tally {
                passed: 46,
                failed_again: 19,
                cancelled: 1,
                other_end: 1,
                not_run_again: 1,
                running: 1,
                first_not_known: 0,
            }
        );
        assert_eq!(
            a.words(Fit::Whole).unwrap(),
            "on main: failed, then passed on the same commit 46 of 65 \
             (30 days, Actions run attempts; 1 cancelled not counted)"
        );
        assert_eq!(
            a.words(Fit::NoSource).unwrap(),
            "on main: failed, then passed on the same commit 46 of 65 (30 days)"
        );
        assert_eq!(
            a.words(Fit::CountOnly).unwrap(),
            "on main: failed, then passed on the same commit 46 of 65"
        );
    }

    #[test]
    fn a_run_without_its_first_attempt_is_not_known_never_passed() {
        // Seen first at attempt 2: its first attempt is not known. Ten such
        // runs that passed must not make an answer.
        let mut runs = vec![run(None, 2, "completed", Some("success")); 10];
        runs.extend(passed_again(9));
        let a = RunAgain::of(&runs, "CI", window());
        let RunAgain::TooFew { tally, .. } = &a else {
            panic!("{a:?}");
        };
        assert_eq!((tally.passed, tally.first_not_known), (9, 10));
        assert_eq!(a.words(Fit::Whole), None);
    }

    #[test]
    fn too_few_runs_give_no_line() {
        let a = RunAgain::of(&passed_again(9), "CI", window());
        assert!(matches!(a, RunAgain::TooFew { .. }), "{a:?}");
        assert_eq!(a.words(Fit::CountOnly), None);
        let a = RunAgain::of(&passed_again(10), "CI", window());
        assert!(a.words(Fit::Whole).is_some(), "{a:?}");
    }

    #[test]
    fn only_the_workflow_in_the_window_counts() {
        let mut runs = passed_again(9);
        let mut other = run(Some("failure"), 2, "completed", Some("success"));
        other.name = "Docs".into();
        other.workflow_id = 8;
        runs.push(other);
        let mut old = run(Some("failure"), 2, "completed", Some("success"));
        old.created_at_ms = NOW - 31 * DAY_MS;
        runs.push(old);
        assert!(matches!(
            RunAgain::of(&runs, "CI", window()),
            RunAgain::TooFew {
                tally: Tally { passed: 9, .. },
                ..
            }
        ));
    }

    #[test]
    fn two_workflows_of_one_name_give_no_answer() {
        let mut runs = passed_again(20);
        runs[3].workflow_id = 9;
        assert_eq!(RunAgain::of(&runs, "CI", window()), RunAgain::TwoWorkflows);
    }

    #[test]
    fn the_window_starts_where_the_list_starts() {
        let w = Window::before("trunk".into(), NOW - 12 * DAY_MS, NOW);
        assert_eq!(w.days(), 12);
        let a = RunAgain::of(&passed_again(10), "CI", w);
        assert_eq!(
            a.words(Fit::Whole).unwrap(),
            "on trunk: failed, then passed on the same commit 10 of 10 (12 days, Actions run attempts)"
        );
        assert_eq!(Window::before("main".into(), 0, NOW).days(), 30);
    }

    fn check(kind: CheckKind, workflow: Option<&str>) -> CheckRecord {
        CheckRecord {
            key: "run:1".into(),
            kind,
            name: "test".into(),
            workflow: workflow.map(str::to_owned),
            event: Some("pull_request".into()),
            status: Some("COMPLETED".into()),
            conclusion: Some("FAILURE".into()),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: Some(1),
            description: None,
            app_id: None,
            is_required: None,
        }
    }

    #[test]
    fn a_check_of_another_app_has_no_attempts() {
        let found = vec![("CI".to_owned(), RunAgain::NotRead)];
        let app = check(CheckKind::Run, None);
        assert_eq!(
            for_check(Outcome::Failed, &app, &found),
            ForCheck::NotActions
        );
        let status = check(CheckKind::Status, None);
        assert_eq!(
            for_check(Outcome::Failed, &status, &found),
            ForCheck::NotActions
        );
        let actions = check(CheckKind::Run, Some("CI"));
        assert_eq!(
            for_check(Outcome::Passed, &actions, &found),
            ForCheck::NotFailing
        );
        assert_eq!(
            for_check(Outcome::Failed, &actions, &found),
            ForCheck::Answer(&RunAgain::NotRead)
        );
        assert_eq!(for_check(Outcome::Failed, &actions, &[]), ForCheck::NotRead);
        assert_eq!(
            failing_workflows(&[
                (Outcome::Failed, &app),
                (Outcome::Failed, &actions),
                (Outcome::Failed, &actions),
                (Outcome::Passed, &check(CheckKind::Run, Some("Docs"))),
            ]),
            vec!["CI".to_owned()]
        );
    }
}
