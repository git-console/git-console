//! Time left for a PR's checks (#669 item 4, doc 70 part 1): while a
//! check runs, when its runs usually end. It answers "wait or switch?".
//! A number about one check of one repo, never about a person.
//!
//! The rule, in one place for the TUI and the records:
//! - The samples are the check's passing runs on other heads of the repo,
//!   in the `CHECK_HISTORY_DAYS` before the PR's detail read, from
//!   `check_history` (`cache::CheckMedian`, by `stats::Measure` with
//!   `RULE`). That history holds only the PRs whose detail ngt read: the
//!   words say "PRs you opened in ngt". A failed or cancelled run ends
//!   early: not a sample. Each attempt of a job is its own check run with
//!   its own start and end, so a re-run counts with its own time; ngt
//!   never fills in a time it did not see.
//! - A check that is done has no time left. A commit status has no run
//!   to time, and a run with no start (another app gave none) has no
//!   "so far": no number.
//! - Under `RULE.p90_from` runs, or a 90th percentile over `SPREAD_MAX`
//!   times the median (doc 70: too wide to tell), no number.
//! - The time so far is as of the read that saw the check run, never a
//!   guess about now. Past the 90th percentile it says "longer than 9 of
//!   10 runs": never a negative time left.
//! - For the PR: the running check that usually ends last, only when ngt
//!   has a number for every running check, the list is whole, it is the
//!   PR's head, and no workflow waits for approval.

use crate::cache::{CheckKind, CheckMedian, CheckRecord, PrDetailView};
use crate::checks::Outcome;
use crate::stats::Rule;

/// The rule of a check's usual time (NEX-263, NEX-440): the median from
/// 3 runs (founder, 2026-11-01, for the checks view), the 90th percentile
/// from 10, as `landed::TOOK_RULE` (doc 70: none under 10).
pub const RULE: Rule = Rule {
    name: "check_time",
    value_from: crate::cache::MEDIAN_FROM as u64,
    spread_from: crate::cache::MEDIAN_FROM as u64,
    p90_from: 10,
};

/// A 90th percentile over this many times the median: too wide to say
/// when a run ends (doc 70 part 1, item 1).
pub const SPREAD_MAX: i64 = 3;

/// Where the samples come from: the check runs of PRs whose detail ngt
/// read (doc 70: "the cache holds what you opened").
pub const SOURCE: &str = "check_history";

/// The words for `SOURCE`.
pub const SOURCE_WORDS: &str = "PRs you opened in ngt";

/// What ngt can say about the time left of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// The check is done (or its state is not known): no time left.
    NotRunning,
    /// A commit status: no run to time.
    NotARun,
    /// A run with no start: no time so far.
    NoStart,
    /// The usual times were not read (a read for another view).
    NotRead,
    /// Under `RULE.p90_from` passing runs.
    TooFew,
    /// The 90th percentile is over `SPREAD_MAX` times the median.
    TooWide,
    Usual(Usual),
}

impl Left {
    /// The record's word for why there is no number; `None` for a number
    /// and for a check that does not run.
    pub fn unknown_code(&self) -> Option<&'static str> {
        match self {
            Self::NotRunning | Self::Usual(_) => None,
            Self::NotARun => Some("not_a_run"),
            Self::NoStart => Some("no_start"),
            Self::NotRead => Some("not_read"),
            Self::TooFew => Some("too_few"),
            Self::TooWide => Some("too_wide"),
        }
    }
}

/// A running check against its usual time, as of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usual {
    /// When the check started.
    pub started_at_ms: i64,
    /// How long it had run when ngt read it; never below 0.
    pub ran_ms: i64,
    /// The median and the 90th percentile of its passing runs.
    pub p50_ms: i64,
    pub p90_ms: i64,
    /// The runs they are of.
    pub runs: u32,
}

impl Usual {
    /// Until half of the runs had ended; `None` once that is past.
    pub fn half_left_ms(&self) -> Option<i64> {
        (self.ran_ms < self.p50_ms).then(|| self.p50_ms - self.ran_ms)
    }

    /// Until 9 of 10 runs had ended; `None` once that is past.
    pub fn p90_left_ms(&self) -> Option<i64> {
        (self.ran_ms < self.p90_ms).then(|| self.p90_ms - self.ran_ms)
    }

    /// It runs longer than 9 of 10 runs did.
    pub fn longer(&self) -> bool {
        self.p90_left_ms().is_none()
    }

    /// When 9 of 10 runs had ended, from its start.
    fn p90_end_ms(&self) -> i64 {
        self.started_at_ms.saturating_add(self.p90_ms)
    }

    /// `4m so far · half end by 7m, 9 of 10 by 10m (23 runs, 30 days, PRs
    /// you opened in ngt)`. Times "by" round up to the minute, so they
    /// stay true; a time so far is cut.
    pub fn words(&self, fit: Fit) -> String {
        let mut text = format!("{} so far · ", cut(self.ran_ms));
        if self.half_left_ms().is_some() {
            text.push_str(&format!(
                "half end by {}, 9 of 10 by {}",
                up(self.p50_ms),
                up(self.p90_ms)
            ));
        } else if self.p90_left_ms().is_some() {
            text.push_str(&format!("9 of 10 end by {}", up(self.p90_ms)));
        } else {
            text.push_str(&format!("longer than 9 of 10 runs ({})", up(self.p90_ms)));
        }
        let runs = format!(
            "{} {}",
            self.runs,
            if self.runs == 1 { "run" } else { "runs" }
        );
        let days = crate::cache::CHECK_HISTORY_DAYS;
        match fit {
            Fit::Whole => text.push_str(&format!(" ({runs}, {days} days, {SOURCE_WORDS})")),
            Fit::NoSource => text.push_str(&format!(" ({runs}, {days} days)")),
            Fit::CountOnly => text.push_str(&format!(" ({runs})")),
        }
        text
    }
}

/// How much of the sentence fits (doc 70: at 80 columns the source goes
/// first, then the window; the count stays).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Whole,
    NoSource,
    CountOnly,
}

/// A time so far, cut: `40s`, `9m`, `1h 5m`.
fn cut(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3_600 => format!("{}m", s / 60),
        s => format!("{}h {}m", s / 3_600, (s % 3_600) / 60),
    }
}

/// A time "by", up to the next whole unit: `40s`, `7m`, `1h 6m`.
fn up(ms: i64) -> String {
    let s = (ms.max(0) + 999) / 1_000;
    match s {
        s if s < 60 => format!("{s}s"),
        s => cut((s + 59) / 60 * 60_000),
    }
}

/// The rule for one check of `outcome` `o`. `median`: the check's entry
/// of `PrDetailView::check_medians`; `None` when the medians were not
/// read. `read_ms`: when ngt saw the check (`checks_at_ms`).
pub fn of(o: Outcome, c: &CheckRecord, median: Option<Option<&CheckMedian>>, read_ms: i64) -> Left {
    if o != Outcome::Running {
        return Left::NotRunning;
    }
    if c.kind != CheckKind::Run {
        return Left::NotARun;
    }
    let Some(started_at_ms) = c.started_at_ms else {
        return Left::NoStart;
    };
    let Some(median) = median else {
        return Left::NotRead;
    };
    let Some((m, p90_ms)) = median.and_then(|m| Some((m, m.p90_ms?))) else {
        return Left::TooFew;
    };
    if p90_ms > m.ms.saturating_mul(SPREAD_MAX) {
        return Left::TooWide;
    }
    Left::Usual(Usual {
        started_at_ms,
        ran_ms: (read_ms - started_at_ms).max(0),
        p50_ms: m.ms,
        p90_ms,
        runs: m.runs,
    })
}

/// `c`'s entry of `d.check_medians`, by its key: `None` when the detail
/// read none (`check_medians` is then empty), `Some(None)` when it has no
/// median.
pub fn median_of<'a>(d: &'a PrDetailView, c: &CheckRecord) -> Option<Option<&'a CheckMedian>> {
    if d.check_medians.len() != d.checks.len() {
        return None;
    }
    let at = d.checks.iter().position(|x| x.key == c.key)?;
    Some(d.check_medians[at].as_ref())
}

/// The rule for one check of a detail.
pub fn of_check(d: &PrDetailView, o: Outcome, c: &CheckRecord) -> Left {
    of(o, c, median_of(d, c), d.checks_at_ms)
}

/// What ngt can say about when a PR's checks end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Last<'a> {
    /// The running check that usually ends last: the one past its 90th
    /// percentile that started first, else the one whose 90th percentile
    /// ends last.
    Known(&'a CheckRecord, Usual),
    /// No number, and why: `waiting_for_approval`, `older_head`,
    /// `list_cut`, or a running check's `Left::unknown_code`.
    Unknown(&'static str),
}

/// The PR's running checks against their usual times. `newest`: the
/// newest run of each check (`checks::worst_first`); `head`: the PR's
/// head now; `waiting`: its workflows that wait for approval. `None`: no
/// check runs, so nothing waits.
pub fn last<'a>(
    d: &PrDetailView,
    newest: &[(Outcome, &'a CheckRecord)],
    head: Option<&str>,
    waiting: Option<u64>,
) -> Option<Last<'a>> {
    // Every check that has not finished: one that waits ends later than
    // its start, which is not there yet (#876).
    let mut running: Vec<(Outcome, &CheckRecord)> = newest
        .iter()
        .filter(|(o, _)| o.not_finished())
        .copied()
        .collect();
    // By name, as when all three were one outcome: the first check ngt
    // has no number for says why, and the split must not change it.
    running.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    if running.is_empty() {
        return None;
    }
    // Checks that are not there yet end later than any that runs.
    if waiting.is_some_and(|w| w > 0) {
        return Some(Last::Unknown("waiting_for_approval"));
    }
    if head.is_some_and(|h| d.head_sha.as_deref() != Some(h)) {
        return Some(Last::Unknown("older_head"));
    }
    if (d.checks.len() as u64) < d.checks_total {
        return Some(Last::Unknown("list_cut"));
    }
    let mut usual = Vec::with_capacity(running.len());
    for (o, c) in running {
        let left = match o {
            // A run that waits has not started, whatever time it holds.
            Outcome::Waiting => Left::NoStart,
            // A commit status that is pending: `NotARun`.
            _ => of_check(d, Outcome::Running, c),
        };
        match left {
            Left::Usual(u) => usual.push((c, u)),
            other => return Some(Last::Unknown(other.unknown_code().unwrap_or("not_read"))),
        }
    }
    let longer = usual
        .iter()
        .filter(|(_, u)| u.longer())
        .min_by_key(|(_, u)| u.started_at_ms);
    let pick = longer.or_else(|| usual.iter().max_by_key(|(_, u)| u.p90_end_ms()))?;
    Some(Last::Known(pick.0, pick.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    const READ: i64 = 1_800_000_000_000;

    fn check(key: &str, status: &str, started: Option<i64>) -> CheckRecord {
        CheckRecord {
            key: key.into(),
            kind: CheckKind::Run,
            name: key.into(),
            workflow: Some("CI".into()),
            event: Some("pull_request".into()),
            status: Some(status.into()),
            conclusion: (status == "COMPLETED").then(|| "SUCCESS".into()),
            started_at_ms: started,
            completed_at_ms: (status == "COMPLETED").then_some(READ),
            url: None,
            attempt: Some(1),
            description: None,
            app_id: None,
            is_required: None,
        }
    }

    fn median(p50: i64, p90: Option<i64>, runs: u32) -> CheckMedian {
        CheckMedian {
            ms: p50,
            p90_ms: p90,
            runs,
        }
    }

    fn running(o: &CheckRecord, m: Option<Option<&CheckMedian>>) -> Left {
        of(Outcome::Running, o, m, READ)
    }

    /// #669: a running check with 23 passing runs, at each stage: before
    /// half end, between, and past 9 of 10. Never a negative time left.
    #[test]
    fn a_running_check_says_when_its_runs_end() {
        let m = median(6 * MIN + 10_000, Some(9 * MIN), 23);
        let at = |ran: i64| match running(
            &check("e2e", "IN_PROGRESS", Some(READ - ran)),
            Some(Some(&m)),
        ) {
            Left::Usual(u) => u,
            other => panic!("{other:?}"),
        };
        let early = at(4 * MIN + 30_000);
        assert_eq!(early.half_left_ms(), Some(MIN + 40_000));
        assert_eq!(
            early.words(Fit::Whole),
            "4m so far · half end by 7m, 9 of 10 by 9m (23 runs, 30 days, PRs you opened in ngt)"
        );
        assert_eq!(
            early.words(Fit::NoSource),
            "4m so far · half end by 7m, 9 of 10 by 9m (23 runs, 30 days)"
        );
        assert_eq!(
            early.words(Fit::CountOnly),
            "4m so far · half end by 7m, 9 of 10 by 9m (23 runs)"
        );
        let between = at(7 * MIN);
        assert_eq!(
            (between.half_left_ms(), between.p90_left_ms()),
            (None, Some(2 * MIN))
        );
        assert_eq!(
            between.words(Fit::CountOnly),
            "7m so far · 9 of 10 end by 9m (23 runs)"
        );
        let longer = at(14 * MIN);
        assert!(longer.longer());
        assert_eq!((longer.half_left_ms(), longer.p90_left_ms()), (None, None));
        assert_eq!(
            longer.words(Fit::CountOnly),
            "14m so far · longer than 9 of 10 runs (9m) (23 runs)"
        );
        // A start after the read (clock skew): 0 so far, never below.
        assert_eq!(at(-MIN).ran_ms, 0);
    }

    /// #669: no number where ngt does not know one: a check that is done,
    /// a commit status, another app's run with no times, medians not read,
    /// too few runs, a spread too wide.
    #[test]
    fn no_number_without_one() {
        let m = median(6 * MIN, Some(9 * MIN), 23);
        let done = check("build", "COMPLETED", Some(READ - MIN));
        assert_eq!(
            of(Outcome::Passed, &done, Some(Some(&m)), READ),
            Left::NotRunning
        );
        let mut status = check("ci/jenkins", "IN_PROGRESS", Some(READ - MIN));
        status.kind = CheckKind::Status;
        assert_eq!(running(&status, Some(Some(&m))), Left::NotARun);
        let mut app = check("vercel", "IN_PROGRESS", None);
        (app.workflow, app.app_id) = (None, Some(8_329));
        assert_eq!(running(&app, Some(Some(&m))), Left::NoStart);
        let run = check("e2e", "IN_PROGRESS", Some(READ - MIN));
        assert_eq!(running(&run, None), Left::NotRead);
        assert_eq!(running(&run, Some(None)), Left::TooFew);
        // A median from 3 runs is no time left: that needs 10.
        assert_eq!(
            running(&run, Some(Some(&median(6 * MIN, None, 9)))),
            Left::TooFew
        );
        assert_eq!(
            running(&run, Some(Some(&median(MIN, Some(3 * MIN + 1), 40)))),
            Left::TooWide
        );
        assert!(matches!(
            running(&run, Some(Some(&median(MIN, Some(3 * MIN), 40)))),
            Left::Usual(_)
        ));
    }

    fn detail(checks: Vec<CheckRecord>, medians: Vec<Option<CheckMedian>>) -> PrDetailView {
        PrDetailView {
            fetched_at_ms: READ,
            pr_updated_at_ms: None,
            checks_at_ms: READ,
            head_sha: Some("a".repeat(40)),
            base_oid: None,
            ci_state: None,
            checks_total: checks.len() as u64,
            checks,
            check_medians: medians,
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![],
            opinions: None,
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            stack_layers: None,
            conversation: None,
            life: None,
            asks: None,
            pending_review: None,
        }
    }

    /// #669: the PR waits for the running check that usually ends last;
    /// one past its 90th percentile comes first. A check that is done
    /// does not count. With one running check ngt has no number for, or
    /// any doubt about the list, there is no number for the PR.
    #[test]
    fn a_pr_waits_for_the_check_that_usually_ends_last() {
        let lint = check("lint", "IN_PROGRESS", Some(READ - MIN));
        let e2e = check("e2e", "IN_PROGRESS", Some(READ - 2 * MIN));
        let build = check("build", "COMPLETED", Some(READ - 30 * MIN));
        let checks = vec![lint, e2e, build];
        let usual = vec![
            Some(median(2 * MIN, Some(3 * MIN), 20)),
            Some(median(10 * MIN, Some(12 * MIN), 20)),
            Some(median(60 * MIN, Some(90 * MIN), 20)),
        ];
        let d = detail(checks.clone(), usual.clone());
        let newest = crate::checks::worst_first(&d.checks, true).0;
        let head = "a".repeat(40);
        let name = |l: Option<Last<'_>>| match l {
            Some(Last::Known(c, _)) => c.name.clone(),
            other => format!("{other:?}"),
        };
        assert_eq!(name(last(&d, &newest, Some(&head), Some(0))), "e2e");
        // lint runs past its 90th percentile: it is what the PR waits on.
        let mut late = d.clone();
        late.checks[0].started_at_ms = Some(READ - 5 * MIN);
        let newest_late = crate::checks::worst_first(&late.checks, true).0;
        assert_eq!(name(last(&late, &newest_late, Some(&head), None)), "lint");
        assert_eq!(
            last(&d, &newest, Some(&"b".repeat(40)), None),
            Some(Last::Unknown("older_head"))
        );
        assert_eq!(
            last(&d, &newest, Some(&head), Some(1)),
            Some(Last::Unknown("waiting_for_approval"))
        );
        let mut cut = d.clone();
        cut.checks_total = 4;
        assert_eq!(
            last(&cut, &newest, Some(&head), None),
            Some(Last::Unknown("list_cut"))
        );
        let mut few = d.clone();
        few.check_medians[0] = None;
        assert_eq!(
            last(&few, &newest, Some(&head), None),
            Some(Last::Unknown("too_few"))
        );
        // A missing read: the medians of a read for another view.
        let mut unread = d.clone();
        unread.check_medians.clear();
        assert_eq!(
            last(&unread, &newest, Some(&head), None),
            Some(Last::Unknown("not_read"))
        );
        // Nothing runs: nothing waits.
        let done = detail(vec![checks[2].clone()], vec![usual[2]]);
        let newest_done = crate::checks::worst_first(&done.checks, true).0;
        assert_eq!(last(&done, &newest_done, Some(&head), None), None);
    }

    /// #876: a queued run waits; it does not run. It gets no "so far",
    /// also when GitHub gave it a start time. Beside a running check, the
    /// PR's end is not known: the queued run has not started.
    #[test]
    fn a_queued_run_gets_no_time_so_far() {
        let m = median(6 * MIN, Some(9 * MIN), 23);
        let queued = check("e2e", "QUEUED", Some(READ - 4 * MIN));
        let o = crate::checks::outcome(&queued);
        assert_eq!(o, Outcome::Waiting);
        assert_eq!(of(o, &queued, Some(Some(&m)), READ), Left::NotRunning);
        let lint = check("lint", "IN_PROGRESS", Some(READ - MIN));
        let d = detail(vec![lint, queued], vec![Some(m), Some(m)]);
        let newest = crate::checks::worst_first(&d.checks, true).0;
        let head = "a".repeat(40);
        assert_eq!(
            last(&d, &newest, Some(&head), Some(0)),
            Some(Last::Unknown("no_start"))
        );
        // A queued run alone: still not known, never "nothing runs".
        let alone = detail(vec![d.checks[1].clone()], vec![Some(m)]);
        let newest_alone = crate::checks::worst_first(&alone.checks, true).0;
        assert_eq!(
            last(&alone, &newest_alone, Some(&head), Some(0)),
            Some(Last::Unknown("no_start"))
        );
    }
}
