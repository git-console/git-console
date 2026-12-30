//! How long CI on the default branch usually takes (#669 item 1, doc 72
//! section 3): for a merged PR at `standing::Stage::MainCi`, when the
//! first attempt of its main CI is usually done. It answers "when do I
//! know?". A number about one repo's push runs, never about a person.
//!
//! The rule, in one place for the TUI and the records:
//! - The samples are the repo's landings on its default branch: the
//!   GitHub Actions runs of its push runs list (`workflow_runs`, event
//!   `push`) on one commit, in the `WINDOW_DAYS` before that list's last
//!   read. A check of another app or a commit status is not in the list:
//!   a repo with no Actions push run has no number (`NoActions`).
//! - Only first attempts (schema step 98: `first_started_ms`,
//!   `first_ended_ms`, `first_conclusion`). A run whose first attempt gic
//!   did not see is not known: its landing is left out
//!   (`first_not_seen`), never filled in with a later attempt's times.
//!   A re-run never moves a sample: its first attempt stays.
//! - One landing's time is #663's (`landed::CiTiming::of`) over those
//!   first attempts: from its first run's creation to the end of its last
//!   workflow. Only a `Green` landing is a sample; the others are left
//!   out by their `landed::Actions::key`.
//! - The newest `SAMPLES` green landings, by `stats::Measure` with `RULE`.
//!   Under `SAMPLES`: too few. A 90th percentile over `SPREAD_MAX` times
//!   the median: too wide to say (doc 70 part 1).
//! - "Usually done by": `MARGIN` × the 90th percentile, from the first
//!   run's creation of the waiting commit (or its landing, before a run
//!   is stored). Doc 72 measured it true for 90 to 98% of later runs in
//!   six repos.
//! - When the cache's window holds too few, the history file (ADR 0037)
//!   answers in its place, by the same rule over its own rows
//!   (`Expected::of_history`): the landings of one repo in the
//!   `HISTORY_DAYS` before now, written by the same `history_file::RULE`,
//!   with push runs of their own, in hours read whole. It answers only
//!   with `SAMPLES` green first attempts; else the cache's answer stays.

use std::collections::BTreeMap;

use crate::landed::{Actions, CiTiming, Covered, Ran, RunList};
use crate::stats::{Measure, MixedRepos, Rule, Sample};

/// Green landings the number needs, and takes: the newest 20 (doc 72).
pub const SAMPLES: u64 = 20;

/// The rule of the usual time: every value from `SAMPLES` landings.
pub const RULE: Rule = Rule {
    name: "main_ci_time",
    value_from: SAMPLES,
    spread_from: SAMPLES,
    p90_from: SAMPLES,
};

/// "Usually done by" is the 90th percentile times `MARGIN.0 / MARGIN.1`
/// (1.25, doc 72).
pub const MARGIN: (i64, i64) = (5, 4);

/// A 90th percentile over this many times the median: too wide to say
/// when CI ends (doc 72).
pub const SPREAD_MAX: i64 = 3;

/// The window, in days before the push list's last read.
pub const WINDOW_DAYS: i64 = 30;

/// Where the samples come from.
pub const SOURCE: &str = "actions_first_attempts";

/// The words for `SOURCE`.
pub const SOURCE_WORDS: &str = "Actions first attempts";

/// Where the samples come from when the history file gives them (ADR
/// 0037): the same first attempts, kept beyond the cache's window.
pub const HISTORY_SOURCE: &str = "history";

/// The words for `HISTORY_SOURCE`.
pub const HISTORY_SOURCE_WORDS: &str = "history";

/// The window the history file is read over, in days before now.
pub const HISTORY_DAYS: i64 = 90;

const DAY_MS: i64 = 86_400_000;

/// One push run of the default branch, as the cache holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRun {
    pub repo_db_id: u64,
    pub run_id: u64,
    pub workflow_id: u64,
    pub head_sha: String,
    pub created_at_ms: i64,
    /// The newest attempt gic saw, and its status.
    pub attempt: u32,
    pub status: String,
    /// Attempt 1's start, end and conclusion. `None`: not seen.
    pub first_started_ms: Option<i64>,
    pub first_ended_ms: Option<i64>,
    pub first_conclusion: Option<String>,
}

impl PushRun {
    /// gic saw its first attempt start and end.
    fn first_seen(&self) -> bool {
        self.first_started_ms.is_some()
            && self.first_ended_ms.is_some()
            && self.first_conclusion.is_some()
    }

    /// Its first attempt still runs, as far as gic saw.
    fn first_running(&self) -> bool {
        !self.first_seen() && self.attempt == 1 && self.status != "completed"
    }
}

/// A run's first attempt, as #663's rule reads a run.
struct First<'a>(&'a PushRun);

impl Ran for First<'_> {
    fn workflow_id(&self) -> u64 {
        self.0.workflow_id
    }
    fn order(&self) -> (i64, u64, u32) {
        (self.0.created_at_ms, self.0.run_id, 1)
    }
    fn queue(&self) -> bool {
        false
    }
    fn status(&self) -> &str {
        "completed"
    }
    fn conclusion(&self) -> Option<&str> {
        self.0.first_conclusion.as_deref()
    }
    fn started_at_ms(&self) -> Option<i64> {
        self.0.first_started_ms
    }
    fn updated_at_ms(&self) -> Option<i64> {
        self.0.first_ended_ms
    }
}

/// What the first attempts of one landing's push runs say (#663's rule
/// over attempt 1): the one rule for the usual time and for the history
/// file's rows (ADR 0037).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstAttempts {
    /// A first attempt still runs, as far as gic saw.
    Running,
    /// gic did not see a first attempt start and end: not known, never
    /// a later attempt's times.
    NotSeen,
    /// Every first attempt ended: #663's timing over them, as the host
    /// keeps the runs (`CiTiming::kept`).
    Ran(CiTiming),
}

impl FirstAttempts {
    /// Over the push runs on one commit (at least one), read by a push
    /// list that covers `push`. A push run starts after its push: the
    /// first one stands for the landing.
    pub fn of(
        runs: &[&PushRun],
        push: RunList,
        retention: crate::ci::Retention,
        now_ms: i64,
    ) -> Self {
        if runs.iter().any(|r| r.first_running()) {
            return Self::Running;
        }
        if !runs.iter().all(|r| r.first_seen()) {
            return Self::NotSeen;
        }
        let Some(at) = runs.iter().map(|r| r.created_at_ms).min() else {
            return Self::NotSeen;
        };
        let firsts: Vec<First<'_>> = runs.iter().map(|r| First(r)).collect();
        let refs: Vec<&First<'_>> = firsts.iter().collect();
        let covered = Covered::at(at, push, RunList::default());
        Self::Ran(CiTiming::of::<First<'_>>(&refs, &[], at, covered).kept(at, retention, now_ms))
    }
}

/// The repo's push runs list, as `landed_sync` holds it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PushList {
    /// Where it starts. `None`: never read.
    pub start_ms: Option<i64>,
    /// When it last answered. `None`: never.
    pub read_ms: Option<i64>,
    /// How long the host keeps the repo's runs.
    pub retention: crate::ci::Retention,
}

impl PushList {
    /// Runs created from this time count.
    pub fn from_ms(&self) -> Option<i64> {
        Some(self.start_ms?.max(self.read_ms? - WINDOW_DAYS * DAY_MS))
    }
}

/// The waiting commit: the one main CI runs on (a push's newest commit),
/// and when it landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub ci_oid: String,
    pub landed_at_ms: i64,
}

/// What gic can say about how long main CI usually takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// The repo's push runs list was never read whole.
    NotRead,
    /// The list was read and holds no Actions push run in the window: the
    /// repo's CI is other apps' checks, or none.
    NoActions,
    /// Under `SAMPLES` green first attempts.
    TooFew(Few),
    /// The 90th percentile is over `SPREAD_MAX` times the median.
    TooWide(Measure),
    Usual(Usual),
}

impl Expected {
    /// The record's word for why there is no number; `None` for a number.
    pub fn unknown_code(&self) -> Option<&'static str> {
        match self {
            Self::Usual(_) => None,
            Self::NotRead => Some("not_read"),
            Self::NoActions => Some("no_actions"),
            Self::TooFew(f) if f.history_not_read => Some("history_not_read"),
            Self::TooFew(_) => Some("too_few"),
            Self::TooWide(_) => Some("too_wide"),
        }
    }

    /// The rule over a repo's push runs, in any order: those created from
    /// `list.from_ms()` count. `waiting`: the commit that waits, to say when
    /// its CI is usually done. `now_ms`: what the host can have deleted
    /// (`CiTiming::kept`). Runs of two repos are refused.
    pub fn of(
        runs: &[PushRun],
        list: PushList,
        waiting: Option<&Waiting>,
        now_ms: i64,
    ) -> Result<Self, MixedRepos> {
        if let Some(first) = runs.first()
            && let Some(other) = runs.iter().find(|r| r.repo_db_id != first.repo_db_id)
        {
            return Err(MixedRepos {
                first: first.repo_db_id,
                other: other.repo_db_id,
            });
        }
        let (Some(from_ms), Some(read_ms)) = (list.from_ms(), list.read_ms) else {
            return Ok(Self::NotRead);
        };
        // The landings in the window, by commit, newest first.
        let mut landings: BTreeMap<&str, Vec<&PushRun>> = BTreeMap::new();
        for r in runs
            .iter()
            .filter(|r| r.created_at_ms >= from_ms && r.created_at_ms <= read_ms)
        {
            landings.entry(&r.head_sha).or_default().push(r);
        }
        if landings.is_empty() {
            return Ok(Self::NoActions);
        }
        let start = |runs: &[&PushRun]| runs.iter().map(|r| r.created_at_ms).min();
        let mut landings: Vec<(i64, Vec<&PushRun>)> = landings
            .into_values()
            .filter_map(|runs| Some((start(&runs)?, runs)))
            .collect();
        landings.sort_by_key(|(at, runs)| (std::cmp::Reverse(*at), runs[0].head_sha.clone()));
        let push = RunList {
            start_ms: list.start_ms,
            read_ms: list.read_ms,
        };
        let mut samples = Vec::new();
        let mut oldest_ms = read_ms;
        let mut first_not_seen = 0;
        let mut left_out: BTreeMap<&'static str, u64> = BTreeMap::new();
        for (at, runs) in &landings {
            if samples.len() as u64 >= SAMPLES {
                break;
            }
            let timing = match FirstAttempts::of(runs, push, list.retention, now_ms) {
                FirstAttempts::Running => {
                    *left_out.entry(Actions::Running.key()).or_default() += 1;
                    continue;
                }
                FirstAttempts::NotSeen => {
                    first_not_seen += 1;
                    continue;
                }
                FirstAttempts::Ran(timing) => timing,
            };
            match (timing.actions, timing.took_ms) {
                (Actions::Green, Some(ms)) => {
                    samples.push(Sample {
                        repo_db_id: runs[0].repo_db_id,
                        value: ms,
                    });
                    oldest_ms = *at;
                }
                (why, _) => *left_out.entry(why.key()).or_default() += 1,
            }
        }
        let m = Measure::of(RULE, SOURCE, samples)?
            .with_unknown(first_not_seen)
            .with_excluded(left_out)
            .in_window(
                crate::stats::Window {
                    from_ms,
                    to_ms: read_ms,
                },
                list.start_ms,
            );
        let repo_db_id = runs.first().map_or(0, |r| r.repo_db_id);
        let starts_ms = waiting.map(|w| starts(runs, w));
        Ok(Self::judge(m, repo_db_id, oldest_ms, starts_ms))
    }

    /// The rule over the history file's rows of one repo (ADR 0037), as
    /// `of` over the cache's runs: the newest `SAMPLES` green first
    /// attempts; the newer landings left out by their reason, or not
    /// known. `starts_ms`: when the waiting commit's CI starts
    /// (`Few::starts_ms`).
    pub fn of_history(kept: &Kept, starts_ms: Option<i64>) -> Self {
        let mut samples = Vec::new();
        let mut oldest_ms = kept.window.to_ms;
        let mut first_not_seen = 0;
        let mut left_out: BTreeMap<&'static str, u64> = BTreeMap::new();
        for l in &kept.landings {
            if samples.len() as u64 >= SAMPLES {
                break;
            }
            match (l.first, l.took_ms) {
                ("green", Some(ms)) => {
                    samples.push(ms);
                    oldest_ms = l.landed_at_ms;
                }
                ("not_seen", _) => first_not_seen += 1,
                (why, _) => *left_out.entry(why).or_default() += 1,
            }
        }
        let m = Measure::of_repo(RULE, HISTORY_SOURCE, kept.repo_db_id, samples)
            .with_unknown(first_not_seen)
            .with_excluded(left_out)
            .in_window(kept.window, kept.covered_from_ms);
        Self::judge(m, kept.repo_db_id, oldest_ms, starts_ms)
    }

    /// What measure `m` of repo `repo_db_id` says: too few, too wide, or
    /// when CI is usually done, counted from `starts_ms`.
    fn judge(m: Measure, repo_db_id: u64, oldest_ms: i64, starts_ms: Option<i64>) -> Self {
        let (Some(p50_ms), Some(p90_ms)) = (m.value, m.p90) else {
            return Self::TooFew(Few {
                measure: m,
                repo_db_id,
                starts_ms,
                history_not_read: false,
            });
        };
        if p90_ms > p50_ms.saturating_mul(SPREAD_MAX) {
            return Self::TooWide(m);
        }
        let within_ms = (p90_ms.saturating_mul(MARGIN.0) + MARGIN.1 - 1) / MARGIN.1;
        Self::Usual(Usual {
            within_ms,
            p50_ms,
            p90_ms,
            oldest_ms,
            done_by_ms: starts_ms.map(|s| s.saturating_add(within_ms)),
            measure: m,
        })
    }
}

/// Under `SAMPLES` green first attempts: what the count rests on, and
/// what the history file needs to answer in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Few {
    pub measure: Measure,
    /// The repo measured.
    pub repo_db_id: u64,
    /// When the waiting commit's CI starts: its first run in the cache,
    /// else its landing. `None`: no commit waits.
    pub starts_ms: Option<i64>,
    /// The history file was asked, and could not be read (a lock, a
    /// broken file, a newer gic's or another account's file): a number it
    /// holds is not known (ADR 0037).
    pub history_not_read: bool,
}

/// One landing the history file kept (ADR 0037): what attempt 1 of its
/// own push runs says (`history_file::First`'s key) and, when green or
/// failed, its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptLanding {
    pub landed_at_ms: i64,
    pub first: &'static str,
    pub took_ms: Option<i64>,
}

/// What the history file holds of one repo for the usual time: its
/// landings in `window` with push runs of their own, in the newest span
/// of hours read whole, newest first, up to the first row of another
/// rule than this build's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub repo_db_id: u64,
    pub landings: Vec<KeptLanding>,
    /// The window read: its end is the newest span's last hour read, or
    /// now when no hour was read.
    pub window: crate::stats::Window,
    /// The start of the newest span of hours read whole, in the window.
    /// `None`: no hour was read.
    pub covered_from_ms: Option<i64>,
}

/// When `waiting`'s CI starts, as the samples count: its first run in
/// `runs`; before one is stored, its landing.
fn starts(runs: &[PushRun], waiting: &Waiting) -> i64 {
    let first_run = runs
        .iter()
        .filter(|r| r.head_sha == waiting.ci_oid)
        .map(|r| r.created_at_ms)
        .min();
    first_run.map_or(waiting.landed_at_ms, |f| f.max(waiting.landed_at_ms))
}

/// When `waiting`'s CI is usually done: `within_ms` after it starts.
fn done_by(runs: &[PushRun], within_ms: i64, waiting: &Waiting) -> i64 {
    starts(runs, waiting).saturating_add(within_ms)
}

impl Expected {
    /// The same answer for another commit that waits: `runs` are the ones
    /// `of` measured. The Following tab measures a repo once for all its
    /// rows (#669) and gives each row its own `done_by_ms` this way.
    pub fn waiting(&self, runs: &[PushRun], waiting: Option<&Waiting>) -> Self {
        match self {
            Self::Usual(u) => Self::Usual(Usual {
                done_by_ms: waiting.map(|w| done_by(runs, u.within_ms, w)),
                ..u.clone()
            }),
            Self::TooFew(f) => Self::TooFew(Few {
                starts_ms: waiting.map(|w| starts(runs, w)),
                ..f.clone()
            }),
            other => other.clone(),
        }
    }
}

/// How long main CI's first attempt usually takes on a repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usual {
    /// `MARGIN` × `p90_ms`: "usually done by" this long after its first
    /// run starts.
    pub within_ms: i64,
    /// The median and the 90th percentile of the samples.
    pub p50_ms: i64,
    pub p90_ms: i64,
    /// When the oldest sample's first run was created.
    pub oldest_ms: i64,
    /// When the waiting commit's CI is usually done. `None`: no commit
    /// waits.
    pub done_by_ms: Option<i64>,
    /// What the number rests on: the count, the landings left out and
    /// not known, the window and the source.
    pub measure: Measure,
}

impl Usual {
    /// The days the samples span, to the window's end: at least 1.
    pub fn days(&self) -> i64 {
        let to = self.measure.window.map_or(self.oldest_ms, |w| w.to_ms);
        ((to - self.oldest_ms + DAY_MS / 2) / DAY_MS).max(1)
    }

    /// `usually done by 14m (20 landings, 6 days, Actions first
    /// attempts)`. The time rounds up to the minute, so it stays true.
    pub fn words(&self, fit: Fit) -> String {
        format!("usually done by {} {}", up(self.within_ms), self.basis(fit))
    }

    /// What the number rests on, as much as `fit` holds: `(20 landings,
    /// 6 days, Actions first attempts)`. The PR view says it after a
    /// clock time (`done_by_ms`).
    pub fn basis(&self, fit: Fit) -> String {
        let n = self.measure.n;
        let landings = format!("{n} {}", if n == 1 { "landing" } else { "landings" });
        let days = self.days();
        let days = format!("{days} {}", if days == 1 { "day" } else { "days" });
        let source = if self.measure.source == HISTORY_SOURCE {
            HISTORY_SOURCE_WORDS
        } else {
            SOURCE_WORDS
        };
        match fit {
            Fit::Whole => format!("({landings}, {days}, {source})"),
            Fit::NoSource => format!("({landings}, {days})"),
            Fit::CountOnly => format!("({landings})"),
        }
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

/// A time "by", up to the next whole minute: `40s`, `14m`, `1h 6m`.
fn up(ms: i64) -> String {
    let s = (ms.max(0) + 999) / 1_000;
    if s < 60 {
        return format!("{s}s");
    }
    let m = (s + 59) / 60;
    match m {
        m if m < 60 => format!("{m}m"),
        m => format!("{}h {}m", m / 60, m % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    const DAY: i64 = 86_400_000;
    const READ: i64 = 1_800_000_000_000;

    /// A push run of repo 1: its first attempt was created at `at`, ran
    /// `took` and ended as `end`.
    fn run(id: u64, sha: u64, at: i64, took: i64, end: &str) -> PushRun {
        PushRun {
            repo_db_id: 1,
            run_id: id,
            workflow_id: 1,
            head_sha: format!("{sha:040x}"),
            created_at_ms: at,
            attempt: 1,
            status: "completed".into(),
            first_started_ms: Some(at + 5_000),
            first_ended_ms: Some(at + took),
            first_conclusion: Some(end.into()),
        }
    }

    /// `n` green landings an hour apart before the read, the newest first,
    /// each with two workflows: the slower one decides its time.
    fn green(n: u64, took: impl Fn(u64) -> i64) -> Vec<PushRun> {
        (0..n)
            .flat_map(|i| {
                let at = READ - DAY - i as i64 * 3_600_000;
                let mut lint = run(1_000 + i, i, at, MIN, "success");
                lint.workflow_id = 2;
                [run(i, i, at, took(i), "success"), lint]
            })
            .collect()
    }

    fn list() -> PushList {
        PushList {
            start_ms: Some(READ - 40 * DAY),
            read_ms: Some(READ),
            retention: crate::ci::Retention { days: Some(90) },
        }
    }

    fn of(runs: &[PushRun]) -> Expected {
        Expected::of(runs, list(), None, READ).unwrap()
    }

    /// #669: 20 green first attempts give "usually done by" 1.25 times
    /// their 90th percentile, from the waiting commit's first run, with
    /// the count, the window and the source. A landing's time spans its
    /// workflows, as #663's. Only the newest 20 count.
    #[test]
    fn twenty_green_landings_say_when_main_ci_is_usually_done() {
        // 10m to 19m 30s, the newest the slowest; 5 older ones of an hour.
        let mut runs = green(20, |i| (19 * MIN + 30_000) - i as i64 * 30_000);
        runs.extend(green(25, |_| 60 * MIN).into_iter().skip(40));
        let waiting = Waiting {
            ci_oid: "f".repeat(40),
            landed_at_ms: READ - 3 * MIN,
        };
        let mut wait_run = run(500, 0, READ - 2 * MIN, 0, "success");
        (wait_run.head_sha, wait_run.status) = ("f".repeat(40), "in_progress".into());
        (wait_run.first_ended_ms, wait_run.first_conclusion) = (None, None);
        runs.push(wait_run);
        let u = match Expected::of(&runs, list(), Some(&waiting), READ).unwrap() {
            Expected::Usual(u) => u,
            other => panic!("{other:?}"),
        };
        // Nearest rank of 20: the 10th and the 18th value.
        assert_eq!((u.p50_ms, u.p90_ms), (14 * MIN + 30_000, 18 * MIN + 30_000));
        assert_eq!(u.within_ms, (18 * MIN + 30_000) * 5 / 4);
        assert_eq!(u.done_by_ms, Some(READ - 2 * MIN + u.within_ms));
        assert_eq!(u.measure.n, 20);
        assert_eq!(u.measure.excluded, BTreeMap::from([("running", 1)]));
        assert_eq!(
            (u.measure.source, u.measure.rule.name),
            (SOURCE, "main_ci_time")
        );
        assert_eq!(
            u.words(Fit::Whole),
            "usually done by 24m (20 landings, 2 days, Actions first attempts)"
        );
        assert_eq!(
            u.words(Fit::NoSource),
            "usually done by 24m (20 landings, 2 days)"
        );
        assert_eq!(u.words(Fit::CountOnly), "usually done by 24m (20 landings)");
        // Before its first run is stored: from its landing.
        let before = Expected::of(&runs[..runs.len() - 1], list(), Some(&waiting), READ);
        let Ok(Expected::Usual(before)) = before else {
            panic!("{before:?}")
        };
        assert_eq!(before.done_by_ms, Some(READ - 3 * MIN + u.within_ms));
    }

    /// #669: a repo measured once gives each commit that waits its own
    /// time, as a measure for that commit gives it: from its first run,
    /// else from its landing. An answer with no number stays as it is.
    #[test]
    fn one_measure_serves_each_commit_that_waits() {
        let mut runs = green(20, |_| 10 * MIN);
        runs.push(run(500, 0, READ - 2 * MIN, 0, "success"));
        runs.last_mut().unwrap().head_sha = "f".repeat(40);
        let once = of(&runs);
        for (oid, landed) in [("f", READ - 3 * MIN), ("e", READ - 4 * MIN)] {
            let w = Waiting {
                ci_oid: oid.repeat(40),
                landed_at_ms: landed,
            };
            let alone = Expected::of(&runs, list(), Some(&w), READ).unwrap();
            assert_eq!(once.waiting(&runs, Some(&w)), alone, "{oid}");
        }
        let Expected::Usual(u) = once.waiting(&runs, None) else {
            panic!("usual")
        };
        assert_eq!(u.done_by_ms, None);
        let few = of(&runs[..10]);
        assert!(matches!(few, Expected::TooFew(_)), "{few:?}");
        assert_eq!(few.waiting(&runs, None), few);
    }

    /// #669: 19 green first attempts are too few; a failed, cancelled or
    /// skipped landing is left out by its reason, never a sample.
    #[test]
    fn too_few_green_landings_give_no_number() {
        let mut runs = green(19, |_| 10 * MIN);
        let at = READ - 2 * DAY;
        runs.push(run(800, 800, at, 3 * MIN, "failure"));
        runs.push(run(801, 801, at - 1, 2 * MIN, "cancelled"));
        runs.push(run(802, 802, at - 2, 0, "skipped"));
        let few = of(&runs);
        let Expected::TooFew(Few { measure: m, .. }) = &few else {
            panic!("{few:?}")
        };
        assert_eq!((m.n, m.value, m.p90), (19, None, None));
        assert_eq!(
            m.excluded,
            BTreeMap::from([("cancelled", 1), ("failed", 1), ("skipped", 1)])
        );
        assert_eq!(few.unknown_code(), Some("too_few"));
        runs.extend(green(20, |_| 10 * MIN).into_iter().skip(38));
        assert!(matches!(of(&runs), Expected::Usual(_)), "{:?}", of(&runs));
    }

    /// #669: a run whose first attempt gic did not see (first seen at
    /// attempt 2, or with no first-attempt times) leaves its landing out,
    /// as not known: never a re-run's time in its place. A re-run whose
    /// first attempt gic saw keeps that first attempt's time.
    #[test]
    fn a_rerun_is_its_first_attempt_or_not_known() {
        let mut runs = green(20, |_| 10 * MIN);
        // Two landings first seen at attempt 2: their re-run times are short.
        for r in runs
            .iter_mut()
            .filter(|r| r.head_sha <= format!("{:040x}", 1))
        {
            r.attempt = 2;
            (r.first_started_ms, r.first_ended_ms, r.first_conclusion) = (None, None, None);
        }
        let Expected::TooFew(Few { measure: m, .. }) = of(&runs) else {
            panic!("{:?}", of(&runs))
        };
        assert_eq!((m.n, m.unknown), (18, 2));
        // Re-runs of attempt 1 that gic saw: attempt 1's own times count.
        let mut seen = green(20, |_| 10 * MIN);
        for r in &mut seen {
            (r.attempt, r.status) = (3, "in_progress".into());
        }
        let Expected::Usual(u) = of(&seen) else {
            panic!("{:?}", of(&seen))
        };
        assert_eq!((u.p50_ms, u.measure.unknown), (10 * MIN, 0));
        // A first attempt that failed and passed when run again is no
        // green first attempt.
        seen[0].first_conclusion = Some("failure".into());
        let Expected::TooFew(Few { measure: m, .. }) = of(&seen) else {
            panic!("{:?}", of(&seen))
        };
        assert_eq!(m.excluded, BTreeMap::from([("failed", 1)]));
    }

    /// #669: other apps' checks are not in the push runs list: a repo whose
    /// list holds no Actions run has no number. A list never read is not
    /// read, never "no runs".
    #[test]
    fn no_actions_runs_or_no_read_give_no_number() {
        assert_eq!(of(&[]), Expected::NoActions);
        assert_eq!(Expected::NoActions.unknown_code(), Some("no_actions"));
        // Runs older than the window are not the repo's CI now.
        let old: Vec<_> = (green(20, |_| MIN).into_iter())
            .map(|mut r| {
                r.created_at_ms -= 40 * DAY;
                r
            })
            .collect();
        assert_eq!(of(&old), Expected::NoActions);
        let runs = green(20, |_| 10 * MIN);
        let unread = PushList {
            read_ms: None,
            ..list()
        };
        assert_eq!(
            Expected::of(&runs, unread, None, READ),
            Ok(Expected::NotRead)
        );
        assert_eq!(
            Expected::of(&runs, PushList::default(), None, READ),
            Ok(Expected::NotRead)
        );
        assert_eq!(Expected::NotRead.unknown_code(), Some("not_read"));
    }

    /// #669: one repo per number: runs of two repos are refused.
    #[test]
    fn runs_of_two_repos_are_refused() {
        let mut runs = green(20, |_| 10 * MIN);
        runs[3].repo_db_id = 2;
        assert_eq!(
            Expected::of(&runs, list(), None, READ),
            Err(MixedRepos { first: 1, other: 2 })
        );
    }

    /// #669: a 90th percentile over 3 times the median says nothing about
    /// when CI ends: no number. At 3 times it holds.
    #[test]
    fn too_wide_a_spread_gives_no_number() {
        let wide = green(20, |i| if i < 3 { 31 * MIN } else { 10 * MIN });
        let Expected::TooWide(m) = of(&wide) else {
            panic!("{:?}", of(&wide))
        };
        assert_eq!((m.value, m.p90), (Some(10 * MIN), Some(31 * MIN)));
        assert_eq!(Expected::TooWide(m).unknown_code(), Some("too_wide"));
        let edge = green(20, |i| if i < 3 { 30 * MIN } else { 10 * MIN });
        assert!(matches!(of(&edge), Expected::Usual(_)), "{:?}", of(&edge));
    }

    /// #669: a landing whose runs the host can have deleted, or that the
    /// list was not read long enough after, is left out by #663's rule.
    #[test]
    fn landings_663_cannot_time_are_left_out() {
        let mut runs = green(20, |_| 10 * MIN);
        // Landed a minute before the read: another run can still appear.
        runs.push(run(900, 900, READ - MIN, 30_000, "success"));
        let short = PushList {
            retention: crate::ci::Retention { days: Some(1) },
            ..list()
        };
        let Expected::TooFew(Few { measure: m, .. }) =
            Expected::of(&runs, short, None, READ).unwrap()
        else {
            panic!()
        };
        assert_eq!(m.excluded.get("not_settled"), Some(&1));
        assert!(m.excluded.get("expired").is_some_and(|n| *n > 0), "{m:?}");
    }

    #[test]
    fn times_round_up_to_the_minute() {
        assert_eq!(up(40_000), "40s");
        assert_eq!(up(13 * MIN + 1), "14m");
        assert_eq!(up(65 * MIN + 1), "1h 6m");
    }
}
