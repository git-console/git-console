//! What a stored check means (NEX-26). The cache keeps GitHub's status and
//! conclusion verbatim; this is the one place that reads them. A value we do
//! not know is `Unknown`, shown with its raw text, never a guess.

use crate::cache::{CheckKind, CheckRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    // Order: what a reviewer needs to see first.
    Failed,
    Running,
    Unknown,
    Cancelled,
    Passed,
    Skipped,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Running => "running",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
            Self::Passed => "passed",
            Self::Skipped => "skipped",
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
            (Some("QUEUED" | "IN_PROGRESS" | "WAITING" | "PENDING" | "REQUESTED"), _) => {
                Outcome::Running
            }
            _ => Outcome::Unknown,
        },
        CheckKind::Status => match c.conclusion.as_deref() {
            Some("SUCCESS") => Outcome::Passed,
            Some("FAILURE" | "ERROR") => Outcome::Failed,
            Some("PENDING" | "EXPECTED") => Outcome::Running,
            _ => Outcome::Unknown,
        },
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

#[cfg(test)]
mod tests {
    use super::*;

    fn run(status: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            key: "run:1".into(),
            kind: CheckKind::Run,
            name: "n".into(),
            workflow: None,
            status: Some(status.into()),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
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
        assert_eq!(outcome(&status("EXPECTED")), Outcome::Running);
        // Never a guess: a completed run without a conclusion, or a new value.
        assert_eq!(outcome(&run("COMPLETED", None)), Outcome::Unknown);
        let new = run("COMPLETED", Some("SOMETHING_NEW"));
        assert_eq!(outcome(&new), Outcome::Unknown);
        assert_eq!(raw(&new), "COMPLETED/SOMETHING_NEW");
        assert_eq!(outcome(&status("WEIRD")), Outcome::Unknown);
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
