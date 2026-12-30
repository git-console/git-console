//! What a stored check means (NEX-26). The cache keeps GitHub's status and
//! conclusion verbatim; this is the one place that reads them. A value we do
//! not know is `Unknown`, shown with its raw text, never a guess.

use crate::cache::{CheckKind, CheckRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    // Order: what a reviewer needs to see first.
    Failed,
    /// A check run whose own status is `IN_PROGRESS` (#876).
    Running,
    /// A check run whose own status says it waits to start: `QUEUED`,
    /// `WAITING`, `REQUESTED` or `PENDING` (#876).
    Waiting,
    /// Not finished, and no run status says whether it runs or waits
    /// (#876): a commit status that is `PENDING` or `EXPECTED`.
    Pending,
    Unknown,
    Cancelled,
    Passed,
    Skipped,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            // One set of CI words in every view (founder, 2026-11-02).
            Self::Failed => "failing",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Pending => "pending",
            Self::Unknown => "not known",
            Self::Cancelled => "cancelled",
            Self::Passed => "passing",
            Self::Skipped => "skipped",
        }
    }

    /// The word in records (NEX-403): the TUI's word, `not known` as
    /// `unknown`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            o => o.word(),
        }
    }

    /// Whether a reviewer needs to look at a check of this outcome.
    /// GitHub's rollup can count a cancelled check as failing (NEX-303).
    pub fn needs_look(self) -> bool {
        self.not_finished() || matches!(self, Self::Failed | Self::Unknown | Self::Cancelled)
    }

    /// The check has not finished: it runs, waits, or one of the two
    /// (#876).
    pub fn not_finished(self) -> bool {
        matches!(self, Self::Running | Self::Waiting | Self::Pending)
    }
}

/// What a head's stored checks say of CI that GitHub's rollup calls
/// pending (#876), from each check run's own status. GitHub's `PENDING`
/// rollup holds checks that run and checks that wait, so only a run's
/// status tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// A check run is `IN_PROGRESS`.
    Running,
    /// No check run is in progress, and each check that has not finished
    /// is a run that waits to start. Every check of the head was read.
    Waiting,
}

impl Runs {
    /// From the outcomes of a head's checks. `complete`: every check of
    /// the head was read. `None`: they do not say. No check has a run
    /// status that says why CI has not finished, or one may run: a
    /// commit status that is pending, a state gic does not know, or a
    /// check not read. Never `Waiting` on a guess. `cache/read.rs`
    /// holds the same rule in SQL (`runs_of_head!`); a test compares
    /// them.
    pub fn of(outcomes: impl IntoIterator<Item = Outcome>, complete: bool) -> Option<Self> {
        let (mut waits, mut other) = (false, !complete);
        for o in outcomes {
            match o {
                Outcome::Running => return Some(Self::Running),
                Outcome::Waiting => waits = true,
                Outcome::Pending | Outcome::Unknown => other = true,
                Outcome::Failed | Outcome::Cancelled | Outcome::Passed | Outcome::Skipped => {}
            }
        }
        (waits && !other).then_some(Self::Waiting)
    }

    /// The word of `ci:` (#671).
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
        }
    }
}

pub fn outcome(c: &CheckRecord) -> Outcome {
    match c.kind {
        CheckKind::Run => match (c.status.as_deref(), c.conclusion.as_deref()) {
            (Some("COMPLETED"), Some("SUCCESS")) => Outcome::Passed,
            (
                Some("COMPLETED"),
                Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED"),
            ) => Outcome::Failed,
            (Some("COMPLETED"), Some("CANCELLED")) => Outcome::Cancelled,
            (Some("COMPLETED"), Some("SKIPPED" | "NEUTRAL" | "STALE")) => Outcome::Skipped,
            (Some("IN_PROGRESS"), _) => Outcome::Running,
            (Some("QUEUED" | "WAITING" | "PENDING" | "REQUESTED"), _) => Outcome::Waiting,
            _ => Outcome::Unknown,
        },
        // A commit status has no run status: not finished is all gic
        // knows (#876).
        CheckKind::Status => match c.conclusion.as_deref() {
            Some("SUCCESS") => Outcome::Passed,
            Some("FAILURE" | "ERROR") => Outcome::Failed,
            Some("PENDING" | "EXPECTED") => Outcome::Pending,
            _ => Outcome::Unknown,
        },
    }
}

/// When a check took its outcome (NEX-441): a run's end; a commit status
/// is done when it is made. `None`: not done, or GitHub gave no time.
pub fn ended_ms(c: &CheckRecord) -> Option<i64> {
    if outcome(c).not_finished() {
        return None;
    }
    match c.kind {
        CheckKind::Run => c.completed_at_ms,
        CheckKind::Status => c.started_at_ms,
    }
}

/// The raw values, for an `Unknown` outcome: "COMPLETED/SOMETHING_NEW".
pub fn raw(c: &CheckRecord) -> String {
    match (c.status.as_deref(), c.conclusion.as_deref()) {
        (Some(s), Some(k)) => format!("{s}/{k}"),
        (Some(s), None) => s.to_owned(),
        (None, Some(k)) => k.to_owned(),
        (None, None) => "no state".to_owned(),
    }
}

/// What makes two runs the same check (NEX-89): its kind, name,
/// workflow, event and app. A re-run or a new push gives a new run of the
/// same check; the run's key changes, this does not. Two apps can report
/// a check of one name: they are two checks (NEX-396). Within one read,
/// no app (a private app) and an app are two apps; a detail stored
/// before gic read apps has none for any check.
pub type Same<'a> = (
    CheckKind,
    &'a str,
    Option<&'a str>,
    Option<&'a str>,
    Option<u64>,
);

pub fn same(c: &CheckRecord) -> Same<'_> {
    (
        c.kind,
        c.name.as_str(),
        c.workflow.as_deref(),
        c.event.as_deref(),
        c.app_id,
    )
}

/// The newest check of each kind, and how many older ones it replaced
/// (NEX-89). A workflow started again for the same commit (by a label,
/// a re-run or `concurrency`) leaves its older runs in the host's list;
/// GitHub's merge box, and `gh pr checks`, count only the newest. A run
/// is the same check when its name, workflow and event match; the higher
/// run ID is the newer one. A status is the same when its context
/// matches; the later one wins. `events`: the runs carry their event
/// (stored checks from before NEX-89 do not); without it, nothing is
/// dropped.
pub fn newest(checks: &[CheckRecord], events: bool) -> (Vec<&CheckRecord>, usize) {
    use std::collections::HashMap;
    if !events {
        return (checks.iter().collect(), 0);
    }
    let mut best: HashMap<Same<'_>, &CheckRecord> = HashMap::new();
    for c in checks {
        let key = same(c);
        match best.get(&key) {
            Some(old) if order(old) >= order(c) => {}
            _ => {
                best.insert(key, c);
            }
        }
    }
    let kept: Vec<&CheckRecord> = checks
        .iter()
        .filter(|c| best.get(&same(c)).is_some_and(|b| std::ptr::eq(*b, *c)))
        .collect();
    let replaced = checks.len() - kept.len();
    (kept, replaced)
}

/// The newest run of each check, worst first, then by name; and how many
/// replaced runs were left out. The order the checks view, the CI board
/// and `gic ci` show (NEX-403).
pub fn worst_first(checks: &[CheckRecord], events: bool) -> (Vec<(Outcome, &CheckRecord)>, usize) {
    let (newest, replaced) = newest(checks, events);
    let mut out: Vec<(Outcome, &CheckRecord)> =
        newest.into_iter().map(|c| (outcome(c), c)).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    (out, replaced)
}

/// Which of two same checks is newer: runs by ID (IDs grow with each new
/// run), statuses by time, then by key.
fn order(c: &CheckRecord) -> (u64, i64, &str) {
    let run_id = c
        .key
        .strip_prefix("run:")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    (run_id, c.started_at_ms.unwrap_or(i64::MIN), c.key.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(status: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            app_id: None,
            is_required: None,
            key: "run:1".into(),
            kind: CheckKind::Run,
            name: "n".into(),
            workflow: None,
            event: None,
            status: Some(status.into()),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        }
    }

    fn status(state: &str) -> CheckRecord {
        CheckRecord {
            kind: CheckKind::Status,
            status: None,
            conclusion: Some(state.into()),
            ..run("x", None)
        }
    }

    #[test]
    fn known_values_map_and_new_ones_stay_unknown() {
        assert_eq!(outcome(&run("COMPLETED", Some("SUCCESS"))), Outcome::Passed);
        assert_eq!(
            outcome(&run("COMPLETED", Some("TIMED_OUT"))),
            Outcome::Failed
        );
        assert_eq!(outcome(&run("IN_PROGRESS", None)), Outcome::Running);
        assert_eq!(
            outcome(&run("COMPLETED", Some("SKIPPED"))),
            Outcome::Skipped
        );
        assert_eq!(
            outcome(&run("COMPLETED", Some("CANCELLED"))),
            Outcome::Cancelled
        );
        assert_eq!(outcome(&status("ERROR")), Outcome::Failed);
        assert_eq!(outcome(&status("EXPECTED")), Outcome::Pending);
        // Never a guess: a completed run without a conclusion, or a new value.
        assert_eq!(outcome(&run("COMPLETED", None)), Outcome::Unknown);
        let new = run("COMPLETED", Some("SOMETHING_NEW"));
        assert_eq!(outcome(&new), Outcome::Unknown);
        assert_eq!(raw(&new), "COMPLETED/SOMETHING_NEW");
        assert_eq!(outcome(&status("WEIRD")), Outcome::Unknown);
    }

    /// A run of `name` in workflow `CI` on `event`, with run ID `id`.
    fn job(id: u64, name: &str, event: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            key: format!("run:{id}"),
            name: name.into(),
            workflow: Some("CI".into()),
            event: Some(event.into()),
            ..run(
                if conclusion.is_some() {
                    "COMPLETED"
                } else {
                    "IN_PROGRESS"
                },
                conclusion,
            )
        }
    }

    #[test]
    fn only_the_newest_run_of_a_check_counts() {
        let checks = [
            job(9, "test", "pull_request", Some("SUCCESS")),
            job(3, "test", "pull_request", Some("CANCELLED")),
            // Another event is another check.
            job(4, "test", "push", Some("SKIPPED")),
            // Run IDs decide, not the order of the list.
            job(12, "lint", "pull_request", Some("FAILURE")),
            job(11, "lint", "pull_request", Some("SUCCESS")),
        ];
        let (kept, replaced) = newest(&checks, true);
        let keys: Vec<&str> = kept.iter().map(|c| c.key.as_str()).collect();
        assert_eq!((keys, replaced), (vec!["run:9", "run:4", "run:12"], 2));
        // Checks stored before events were read are all kept.
        assert_eq!(newest(&checks, false), (checks.iter().collect(), 0));
    }

    /// NEX-396: CodSpeed and Socket Security both report `build`, which
    /// has no workflow and no event. Socket's newer pass does not hide
    /// CodSpeed's failure; CodSpeed's re-run replaces its older run.
    /// Checks stored before gic read apps have none: one check, as before.
    #[test]
    fn two_apps_checks_of_one_name_are_two_checks() {
        let app = |id: u64, app: Option<u64>, conclusion: &str| CheckRecord {
            key: format!("run:{id}"),
            name: "build".into(),
            app_id: app,
            ..run("COMPLETED", Some(conclusion))
        };
        let checks = [
            app(1, Some(257_293), "SUCCESS"),
            app(2, Some(257_293), "FAILURE"),
            app(3, Some(156_372), "SUCCESS"),
        ];
        let (kept, replaced) = newest(&checks, true);
        let keys: Vec<&str> = kept.iter().map(|c| c.key.as_str()).collect();
        assert_eq!((keys, replaced), (vec!["run:2", "run:3"], 1));
        let old = [app(1, None, "FAILURE"), app(2, None, "SUCCESS")];
        let (kept, replaced) = newest(&old, true);
        assert_eq!((kept[0].key.as_str(), replaced), ("run:2", 1));
    }

    /// #876: only a check run's own status says whether a check runs or
    /// waits. A commit status that is pending has none: it is pending.
    #[test]
    fn a_runs_own_status_says_whether_it_runs_or_waits() {
        assert_eq!(outcome(&run("IN_PROGRESS", None)), Outcome::Running);
        for s in ["QUEUED", "WAITING", "REQUESTED", "PENDING"] {
            assert_eq!(outcome(&run(s, None)), Outcome::Waiting, "{s}");
        }
        for s in ["PENDING", "EXPECTED"] {
            assert_eq!(outcome(&status(s)), Outcome::Pending, "{s}");
        }
        for o in [Outcome::Running, Outcome::Waiting, Outcome::Pending] {
            assert!(o.not_finished() && o.needs_look(), "{o:?}");
        }
        assert_eq!(ended_ms(&run("QUEUED", None)), None);
    }

    /// #876: a head's checks say "running" when a run is in progress, and
    /// "waiting" only when each check that has not finished is a run that
    /// waits and every check was read. Else they do not say: a pending
    /// commit status, a state gic does not know, or a cut list can be a
    /// check that runs.
    #[test]
    fn a_heads_checks_run_or_wait_only_by_their_runs_status() {
        use Outcome::{Cancelled, Failed, Passed, Pending, Running, Skipped, Unknown, Waiting};
        let of = |o: &[Outcome], complete| Runs::of(o.iter().copied(), complete);
        assert_eq!(of(&[Passed, Running, Waiting], true), Some(Runs::Running));
        assert_eq!(of(&[Pending, Running], false), Some(Runs::Running));
        assert_eq!(of(&[Passed, Waiting, Waiting], true), Some(Runs::Waiting));
        assert_eq!(
            of(&[Failed, Cancelled, Skipped, Waiting], true),
            Some(Runs::Waiting)
        );
        assert_eq!(of(&[Waiting, Pending], true), None, "a status can run");
        assert_eq!(of(&[Waiting, Unknown], true), None, "not known");
        assert_eq!(of(&[Waiting], false), None, "a check not read");
        assert_eq!(of(&[Pending], true), None);
        assert_eq!(of(&[Passed], true), None, "nothing has not finished");
        assert_eq!(of(&[], true), None);
    }

    #[test]
    fn failures_sort_first() {
        let mut v = [
            Outcome::Passed,
            Outcome::Skipped,
            Outcome::Failed,
            Outcome::Running,
        ];
        v.sort();
        assert_eq!(v[0], Outcome::Failed);
    }
}
