//! Main health over Landed's window (NEX-316): per check, its red
//! streaks along the stored first-parent chain, how long each stayed
//! red, re-runs that passed, and the landing that fixed it.
//!
//! The rule (founder, 2026-11-12; `docs/specs/design.md`):
//! - Per workflow (or other check) along `main_chain`, with the newest
//!   run of each commit. A streak opens at the first failure after a
//!   pass and closes at the next pass. A pass on a re-run of the same
//!   commit also closes it (`how: retry`; this replaced the NEX-335
//!   note's rule).
//! - A commit with no run of that workflow, or only a cancelled run, is
//!   skipped: it settles nothing and is never green.
//! - A streak that crosses commits the stored runs do not reach is not
//!   known: no time is shown for the part ngt cannot see.
//! - A streak open at the window's start is "red before the window".
//! - A red that is no longer current ends no streak, and is never green
//!   (#905, #907, review of the #905/#907 plan): a newer rollup that does
//!   not name the check (`NotCurrent::NotNamed`), or an Actions workflow
//!   with no run for `STALE_AFTER_MS` while newer landings were read
//!   (`NotCurrent::Stale`). Where it stands now is not known.
//!
//! Only stored data: `workflow_runs`, the stored rollups and the chain.
//! No host read.

use super::PrLink;

/// What one commit of the chain says of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Its newest run passed. `retry`: an earlier attempt of the same run
    /// failed (NEX-335): a re-run of the same code passed.
    Green {
        retry: bool,
    },
    Red,
    /// A check outside Actions on a commit whose rollup passed (#905): it
    /// passed there or did not run. Before a streak it is a pass, as
    /// NEX-356 decided; inside one it ends nothing and makes the red not
    /// current (`NotCurrent::NotNamed`).
    RollupPass,
    /// No result: it settles nothing, never ends a streak and is never
    /// green.
    Skipped(Skip),
    /// The stored runs or rollups do not reach this commit.
    NotKnown,
}

/// Why a commit is no result for a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// No run of the workflow on it: a `paths` filter, or a commit inside
    /// a push (GitHub runs push workflows on its tip only).
    NoRun,
    /// Its newest run was cancelled.
    Cancelled,
    /// It runs or waits, or ended in a way ngt does not know.
    NotSettled,
    /// A check outside Actions that a failed rollup does not name: it
    /// passed or did not run, which is not known.
    NotNamed,
}

/// A landing on the chain, as a streak names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    pub oid: String,
    pub pr: PrLink,
    pub landed_at_ms: i64,
}

/// How a red streak ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// A newer commit passed.
    Commit,
    /// A re-run of a commit passed after its first attempt failed.
    Retry,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Retry => "retry",
        }
    }
}

/// Why an open streak's red is no longer current (#905, #907).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCurrent {
    /// An Actions workflow whose newest result is red and landed more
    /// than `STALE_AFTER_MS` ago, with a newer landing read: it stopped
    /// running on push (#907).
    Stale,
    /// A check outside Actions that a newer read rollup does not name: it
    /// passed there or did not run (#905).
    NotNamed,
}

/// One red streak of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Streak {
    /// The first red landing seen.
    pub from: Point,
    /// A pass comes before `from`, with no commit the stored results do
    /// not reach between: the check turned red at `from`. Else it may
    /// have turned red earlier.
    pub start_known: bool,
    /// The landing whose result passed again, and how.
    pub to: Option<(Point, How)>,
    /// A commit the stored results do not reach follows the last red one,
    /// then a result: where it ended is not known.
    pub cut: bool,
    /// When its newest red landing landed.
    pub last_red_ms: i64,
    /// Its red landings.
    pub red: u32,
    /// Landings inside it that settled nothing, oldest first.
    pub skipped: Vec<(Point, Skip)>,
    /// Open, and its red is no longer current: where it stands now is not
    /// known (#905, #907).
    pub not_current: Option<NotCurrent>,
}

impl Streak {
    /// Red at the newest result, and that red is current: it did not end.
    pub fn still_red(&self) -> bool {
        self.to.is_none() && !self.cut && self.not_current.is_none()
    }

    /// When it turned red: `None` when not known.
    pub fn red_since_ms(&self) -> Option<i64> {
        self.start_known.then_some(self.from.landed_at_ms)
    }

    /// When it passed again: `None` while red or when not known.
    pub fn green_at_ms(&self) -> Option<i64> {
        self.to.as_ref().map(|(p, _)| p.landed_at_ms)
    }

    /// Its first red landing is before the window's start: it was red
    /// when the window began.
    pub fn before(&self, since_ms: i64) -> bool {
        self.from.landed_at_ms < since_ms
    }

    /// The last time it is known to be red: its end, now while it is
    /// still red, or its newest red landing when its end is not known.
    fn end_ms(&self, now_ms: i64) -> i64 {
        match (&self.to, self.cut || self.not_current.is_some()) {
            (Some((p, _)), _) => p.landed_at_ms,
            (None, false) => now_ms.max(self.last_red_ms),
            (None, true) => self.last_red_ms,
        }
    }

    /// It reaches into the window `since_ms`..`now_ms`.
    pub fn in_window(&self, since_ms: i64, now_ms: i64) -> bool {
        self.end_ms(now_ms) >= since_ms && self.from.landed_at_ms <= now_ms
    }

    /// The part of the window `since_ms`..`now_ms` it was red: from its
    /// first red landing (or the window's start) to the landing that
    /// passed again (or now). `None` when not known: its start is not
    /// known inside the window, or its end is not known.
    pub fn red_ms(&self, since_ms: i64, now_ms: i64) -> Option<i64> {
        let (start, end) = self.red_span(since_ms, now_ms)?;
        Some((end - start).max(0))
    }

    fn red_span(&self, since_ms: i64, now_ms: i64) -> Option<(i64, i64)> {
        if self.cut || self.not_current.is_some() {
            return None;
        }
        let start = if self.before(since_ms) {
            since_ms
        } else {
            self.red_since_ms()?
        };
        Some((start, self.end_ms(now_ms).max(start)))
    }
}

/// Where a check stands at its newest result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now {
    Green,
    Red,
    NotKnown,
}

/// What the walk over one check's marks found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// Oldest first.
    pub streaks: Vec<Streak>,
    pub now: Now,
    /// Where `now` began, when known: the landing that last ended a
    /// streak (green), or the first red landing of the open one.
    pub since: Option<Point>,
}

/// The streaks of one check over its marks, oldest commit first.
/// `stale_before_ms`: an Actions workflow's red that landed before it is
/// stale when a newer landing was read (#907); `None`: another check.
pub fn walk(marks: &[(&Point, Mark)], stale_before_ms: Option<i64>) -> Walk {
    let mut streaks: Vec<Streak> = Vec::new();
    let mut open: Option<Streak> = None;
    // Since the open streak's newest red: a newer read rollup did not
    // name it (#905); since its newest run, a newer landing was read with
    // no run of it (#907), and when that run landed.
    let mut not_named = false;
    let mut read_after = false;
    let mut last_run_ms = i64::MIN;
    // The last result was a pass.
    let mut last_green = false;
    // A commit not reached since the last result: the next result cuts
    // an open streak there. At the newest end it only waits.
    let mut gap = false;
    let mut now = Now::NotKnown;
    let mut since: Option<Point> = None;
    for (point, mark) in marks {
        match mark {
            Mark::Red => {
                if gap && let Some(mut s) = open.take() {
                    s.cut = true;
                    streaks.push(s);
                }
                (not_named, read_after) = (false, false);
                last_run_ms = point.landed_at_ms;
                match &mut open {
                    Some(s) => {
                        s.red += 1;
                        s.last_red_ms = s.last_red_ms.max(point.landed_at_ms);
                    }
                    None => {
                        let start_known = last_green && !gap;
                        open = Some(Streak {
                            from: Point::clone(point),
                            start_known,
                            to: None,
                            cut: false,
                            last_red_ms: point.landed_at_ms,
                            red: 1,
                            skipped: Vec::new(),
                            not_current: None,
                        });
                        since = start_known.then(|| Point::clone(point));
                    }
                }
                gap = false;
                last_green = false;
                now = Now::Red;
            }
            Mark::Green { retry } => {
                match open.take() {
                    Some(mut s) if gap => {
                        s.cut = true;
                        streaks.push(s);
                        since = None;
                    }
                    Some(mut s) => {
                        let how = if *retry { How::Retry } else { How::Commit };
                        s.to = Some((Point::clone(point), how));
                        streaks.push(s);
                        since = Some(Point::clone(point));
                    }
                    // Green again after commits not reached: since when
                    // is not known.
                    None if gap => since = None,
                    None => {}
                }
                gap = false;
                last_green = true;
                now = Now::Green;
            }
            // NEX-356: a pass before a streak; #905: inside one, the
            // check passed or did not run.
            Mark::RollupPass if open.is_none() => {
                if gap {
                    since = None;
                }
                gap = false;
                last_green = true;
                now = Now::Green;
            }
            Mark::NotKnown => gap = true,
            Mark::RollupPass | Mark::Skipped(_) => {
                let why = match mark {
                    Mark::Skipped(why) => *why,
                    _ => Skip::NotNamed,
                };
                if let Some(s) = &mut open {
                    if !gap {
                        s.skipped.push((Point::clone(point), why));
                    }
                    match why {
                        Skip::NotNamed => not_named = true,
                        Skip::NoRun => read_after = true,
                        // A run that runs or was cancelled: it still
                        // runs on push.
                        Skip::Cancelled | Skip::NotSettled => {
                            (read_after, last_run_ms) = (false, point.landed_at_ms);
                        }
                    }
                }
            }
        }
    }
    if let Some(mut s) = open {
        let stale = stale_before_ms.is_some_and(|before| last_run_ms < before) && read_after;
        s.not_current = match () {
            _ if not_named => Some(NotCurrent::NotNamed),
            _ if stale => Some(NotCurrent::Stale),
            _ => None,
        };
        if s.not_current.is_some() {
            now = Now::NotKnown;
            since = None;
        }
        streaks.push(s);
    }
    Walk {
        streaks,
        now,
        since,
    }
}

/// One check of one repo's default branch, over the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub repo: String,
    /// The workflow's name, or the check's or status's name.
    pub name: String,
    /// An Actions workflow (`push` or `merge_group`): its re-runs are
    /// known. Other checks come from GitHub's stored rollups.
    pub actions: bool,
    pub now: Now,
    pub since: Option<Point>,
    /// Its streaks that reach into the window, newest first.
    pub streaks: Vec<Streak>,
    /// Landings in the window that passed on a re-run. `None` outside
    /// Actions: ngt reads re-runs of Actions only.
    pub retries: Option<u32>,
    /// Every landing in the window up to its newest result has a result
    /// ngt can read: else a streak may be missing, and its counts are
    /// "at least".
    pub complete: bool,
}

impl Check {
    /// How long it was red in the window, over its streaks, and whether
    /// every part is known.
    pub fn red_ms(&self, since_ms: i64, now_ms: i64) -> (i64, bool) {
        let mut all = true;
        let mut sum = 0;
        for s in &self.streaks {
            match s.red_ms(since_ms, now_ms) {
                Some(ms) => sum += ms,
                None => all = false,
            }
        }
        (sum, all)
    }

    /// The newest landing in the window that fixed it: a newer commit
    /// that passed, never a re-run.
    pub fn last_fix(&self) -> Option<&Point> {
        self.streaks.iter().find_map(|s| match &s.to {
            Some((p, How::Commit)) => Some(p),
            _ => None,
        })
    }
}

/// Every check in the window (NEX-316): red now first, then the most
/// streaks, then the longest red, then by repo and name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    pub checks: Vec<Check>,
}

impl Health {
    /// Each streak in the window, as `(repo, check, streak)`.
    pub fn streaks(&self) -> impl Iterator<Item = (&Check, &Streak)> {
        self.checks
            .iter()
            .flat_map(|c| c.streaks.iter().map(move |s| (c, s)))
    }

    /// How long the default branches were red in the window: per repo,
    /// the time at least one check was red, summed over the repos.
    /// `None` when a streak's time in the window is not known, or a
    /// check has a landing the stored results do not reach: a streak may
    /// hide there.
    pub fn red_ms(&self, since_ms: i64, now_ms: i64) -> Option<i64> {
        if self.checks.iter().any(|c| !c.complete) {
            return None;
        }
        let mut by_repo: std::collections::BTreeMap<&str, Vec<(i64, i64)>> = Default::default();
        for (c, s) in self.streaks() {
            by_repo
                .entry(c.repo.as_str())
                .or_default()
                .push(s.red_span(since_ms, now_ms)?);
        }
        let mut total = 0;
        for spans in by_repo.values_mut() {
            spans.sort_unstable();
            let mut at: Option<(i64, i64)> = None;
            for &(a, b) in spans.iter() {
                at = match at {
                    Some((s, e)) if a <= e => Some((s, e.max(b))),
                    Some((s, e)) => {
                        total += e - s;
                        Some((a, b))
                    }
                    None => Some((a, b)),
                };
            }
            if let Some((s, e)) = at {
                total += e - s;
            }
        }
        Some(total)
    }

    /// From each check's marks: keep the checks the window shows, with
    /// their streaks in it, in the view's order. `ran_in_window`: the
    /// check has a result in the window (a run, or a red rollup).
    pub fn of(mut checks: Vec<(Check, Vec<(&Point, Mark)>)>, since_ms: i64, now_ms: i64) -> Self {
        let mut out = Vec::new();
        for (mut check, marks) in checks.drain(..) {
            let in_window = |p: &Point| p.landed_at_ms >= since_ms;
            let ran = marks.iter().any(|(p, m)| {
                in_window(p)
                    && match m {
                        Mark::Red => true,
                        // A rollup's pass passes every check, also one
                        // that did not run: only a run says it ran.
                        Mark::Green { .. } | Mark::Skipped(Skip::Cancelled | Skip::NotSettled) => {
                            check.actions
                        }
                        Mark::RollupPass
                        | Mark::Skipped(Skip::NoRun | Skip::NotNamed)
                        | Mark::NotKnown => false,
                    }
            });
            let stale_before = check.actions.then_some(now_ms - super::STALE_AFTER_MS);
            let w = walk(&marks, stale_before);
            let mut streaks: Vec<Streak> = w
                .streaks
                .into_iter()
                .filter(|s| s.in_window(since_ms, now_ms))
                .collect();
            if !ran && streaks.is_empty() {
                continue;
            }
            streaks.reverse();
            check.retries = check.actions.then(|| {
                marks
                    .iter()
                    .filter(|(p, m)| in_window(p) && *m == Mark::Green { retry: true })
                    .count() as u32
            });
            // A landing not reached before a newer result hides one; at
            // the newest end it only waits, as a running one.
            let last = marks
                .iter()
                .rposition(|(_, m)| matches!(m, Mark::Red | Mark::Green { .. } | Mark::RollupPass));
            check.complete = !marks.iter().enumerate().any(|(i, (p, m))| {
                in_window(p) && *m == Mark::NotKnown && last.is_some_and(|l| i < l)
            });
            check.now = w.now;
            check.since = w.since;
            check.streaks = streaks;
            out.push(check);
        }
        let key = |c: &Check| {
            let (ms, _) = c.red_ms(since_ms, now_ms);
            (
                c.now != Now::Red,
                std::cmp::Reverse(c.streaks.len()),
                std::cmp::Reverse(ms),
            )
        };
        out.sort_by(|a, b| {
            key(a)
                .cmp(&key(b))
                .then_with(|| a.repo.cmp(&b.repo))
                .then_with(|| a.name.cmp(&b.name))
        });
        Self { checks: out }
    }
}

/// A run's mark, by the rule of `ci_of` (newest run of the workflow on
/// the commit): failed, passed (after a failed attempt: on a re-run),
/// cancelled, or not settled. `skipped` jobs only: no run.
pub fn run_mark(status: &str, conclusion: Option<&str>, failed_attempt: bool) -> Mark {
    match (status, conclusion) {
        (_, Some("failure" | "timed_out" | "startup_failure")) => Mark::Red,
        (s, _) if s != "completed" => Mark::Skipped(Skip::NotSettled),
        (_, Some("success" | "neutral")) => Mark::Green {
            retry: failed_attempt,
        },
        (_, Some("cancelled")) => Mark::Skipped(Skip::Cancelled),
        (_, Some("skipped")) => Mark::Skipped(Skip::NoRun),
        _ => Mark::Skipped(Skip::NotSettled),
    }
}

/// A check outside Actions on one commit, from its stored rollup
/// (NEX-356): a pass is `RollupPass` (#905: it passed or did not run); a
/// failure fails the checks it names, and one it names only as cancelled
/// is no result (#900). A settled rollup whose passed checks clear it is
/// green (#905): it ran there and passed. `failed`: the names read,
/// `None` when not read yet; `cancelled`: the names only cancelled;
/// `named`: its passed checks clear the check's red before it
/// (`FailedGroup::passed_in`), or name its group before any red.
pub fn rollup_mark(
    rollup: super::Rollup,
    failed: Option<&[String]>,
    cancelled: &[String],
    named: bool,
    name: &str,
) -> Mark {
    use super::Rollup;
    match rollup {
        Rollup::Success if named => Mark::Green { retry: false },
        Rollup::Success => Mark::RollupPass,
        Rollup::Failure => match failed {
            Some(names) if names.iter().any(|n| n == name) => Mark::Red,
            Some(_) if cancelled.iter().any(|n| n == name) => Mark::Skipped(Skip::Cancelled),
            Some(_) if named => Mark::Green { retry: false },
            Some(_) => Mark::Skipped(Skip::NotNamed),
            None => Mark::NotKnown,
        },
        Rollup::Pending => Mark::Skipped(Skip::NotSettled),
        Rollup::NoChecks => Mark::Skipped(Skip::NoRun),
        Rollup::NotRead | Rollup::Other => Mark::NotKnown,
    }
}

/// An Actions workflow on a commit with no stored run: skipped when the
/// runs list reaches back to its landing (`complete`). Else not known,
/// unless its stored rollup names the workflow as failed (NEX-356), or
/// only as cancelled (#900).
pub fn no_run_mark(
    complete: bool,
    failed: Option<&[String]>,
    cancelled: &[String],
    name: &str,
) -> Mark {
    if complete {
        Mark::Skipped(Skip::NoRun)
    } else if failed.is_some_and(|names| names.iter().any(|n| n == name)) {
        Mark::Red
    } else if failed.is_some() && cancelled.iter().any(|n| n == name) {
        Mark::Skipped(Skip::Cancelled)
    } else {
        Mark::NotKnown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    fn p(n: i64) -> Point {
        Point {
            oid: format!("{n:040x}"),
            pr: PrLink::Pr(n as u64),
            landed_at_ms: n * H,
        }
    }

    /// Each landing's point: the marks borrow them, as the cache read's.
    fn points() -> &'static [Point] {
        static POINTS: std::sync::OnceLock<Vec<Point>> = std::sync::OnceLock::new();
        POINTS.get_or_init(|| (0..16).map(p).collect())
    }

    fn marks(list: &[(i64, Mark)]) -> Vec<(&'static Point, Mark)> {
        list.iter()
            .map(|(n, m)| (&points()[*n as usize], *m))
            .collect()
    }

    const G: Mark = Mark::Green { retry: false };
    const R: Mark = Mark::Red;

    fn check(name: &str, actions: bool) -> Check {
        Check {
            repo: "o/r".into(),
            name: name.into(),
            actions,
            now: Now::NotKnown,
            since: None,
            streaks: Vec::new(),
            retries: None,
            complete: true,
        }
    }

    /// A workflow filtered by path runs on some commits only: the
    /// commits without a run settle nothing, so they neither end nor
    /// extend the streak, and are listed as skipped.
    #[test]
    fn a_workflow_filtered_by_path_skips_commits_without_a_run() {
        let no = Mark::Skipped(Skip::NoRun);
        let w = walk(
            &marks(&[(1, G), (2, R), (3, no), (4, no), (5, R), (6, G)]),
            None,
        );
        assert_eq!(w.streaks.len(), 1);
        let s = &w.streaks[0];
        assert_eq!(s.from, p(2));
        assert!(s.start_known);
        assert_eq!(s.to, Some((p(6), How::Commit)));
        assert_eq!(s.red, 2);
        assert_eq!(
            s.skipped,
            vec![(p(3), Skip::NoRun), (p(4), Skip::NoRun)],
            "the commits without a run are skipped, never green"
        );
        assert_eq!(s.red_ms(0, 10 * H), Some(4 * H));
        assert_eq!(w.now, Now::Green);
        assert_eq!(w.since, Some(p(6)));
    }

    /// A cancelled run inside a streak settles nothing: the streak goes
    /// on to the next pass.
    #[test]
    fn a_cancelled_run_inside_a_streak_ends_nothing() {
        let w = walk(
            &marks(&[
                (1, G),
                (2, R),
                (3, Mark::Skipped(Skip::Cancelled)),
                (4, R),
                (5, G),
            ]),
            None,
        );
        assert_eq!(w.streaks.len(), 1);
        assert_eq!(w.streaks[0].to, Some((p(5), How::Commit)));
        assert_eq!(w.streaks[0].skipped, vec![(p(3), Skip::Cancelled)]);
        assert_eq!(w.streaks[0].red, 2);
    }

    /// A pass on a re-run ends the streak, as `retry` (founder,
    /// 2026-11-12): uv's CI is two streaks, not one.
    #[test]
    fn a_rerun_to_green_ends_the_streak() {
        let w = walk(
            &marks(&[
                (1, G),
                (2, R),
                (3, Mark::Green { retry: true }),
                (4, R),
                (5, G),
            ]),
            None,
        );
        assert_eq!(w.streaks.len(), 2, "{:?}", w.streaks);
        assert_eq!(w.streaks[0].to, Some((p(3), How::Retry)));
        assert_eq!(w.streaks[0].red_ms(0, 10 * H), Some(H));
        assert!(w.streaks[1].start_known);
        assert_eq!(w.streaks[1].to, Some((p(5), How::Commit)));
        let mut c = check("CI", true);
        c.streaks = w.streaks.into_iter().rev().collect();
        assert_eq!(c.last_fix(), Some(&p(5)), "a re-run is no fix");
    }

    /// A streak that crosses commits the stored runs do not reach is not
    /// known: its start, or its end, and so its time.
    #[test]
    fn a_cut_runs_list_makes_the_streak_not_known() {
        // The oldest commits are not reached: where it turned red is not
        // known.
        let w = walk(&marks(&[(1, Mark::NotKnown), (2, R), (3, G)]), None);
        assert!(!w.streaks[0].start_known);
        assert_eq!(w.streaks[0].red_since_ms(), None);
        assert_eq!(w.streaks[0].red_ms(0, 10 * H), None, "never a time");
        // Inside a streak: it may have passed there.
        let w = walk(
            &marks(&[(1, G), (2, R), (3, Mark::NotKnown), (4, R), (5, G)]),
            None,
        );
        assert_eq!(w.streaks.len(), 2);
        assert!(w.streaks[0].cut);
        assert_eq!(w.streaks[0].red_ms(0, 10 * H), None);
        assert!(!w.streaks[1].start_known);
        assert_eq!(w.streaks[1].red_ms(0, 10 * H), None);
        let mut c = check("CI", true);
        c.streaks = w.streaks.clone();
        assert_eq!(c.red_ms(0, 10 * H), (0, false));
        // At the newest end it only waits: still red at the newest result.
        let w = walk(&marks(&[(1, G), (2, R), (3, Mark::NotKnown)]), None);
        assert!(w.streaks[0].still_red());
        assert_eq!(w.now, Now::Red);
    }

    /// A streak open at the window's start was red before the window:
    /// its time in the window counts from the window's start.
    #[test]
    fn a_streak_across_the_windows_start_counts_from_it() {
        let w = walk(&marks(&[(1, G), (2, R), (5, G), (7, R)]), None);
        let since = 4 * H;
        let now = 9 * H;
        let first = &w.streaks[0];
        assert!(first.before(since));
        assert_eq!(first.red_since_ms(), Some(2 * H), "the true start stays");
        assert_eq!(first.red_ms(since, now), Some(H));
        let open = &w.streaks[1];
        assert!(open.still_red());
        assert_eq!(open.red_ms(since, now), Some(2 * H));
        // A streak whose start is not known still has a time from the
        // window's start when it began before it.
        let w = walk(&marks(&[(1, Mark::NotKnown), (2, R), (5, G)]), None);
        assert_eq!(w.streaks[0].red_ms(since, now), Some(H));
        // One that ended before the window is not in it.
        let w = walk(&marks(&[(1, G), (2, R), (3, G), (6, R), (8, G)]), None);
        let in_window: Vec<_> = w
            .streaks
            .iter()
            .filter(|s| s.in_window(since, now))
            .collect();
        assert_eq!(in_window.len(), 1);
        assert_eq!(in_window[0].from, p(6));
    }

    /// Two repos: the branches' red time is per repo, then summed;
    /// overlapping checks of one repo count once.
    #[test]
    fn red_time_unites_checks_per_repo_and_sums_repos() {
        let mut a = check("CI", true);
        a.streaks = walk(&marks(&[(1, G), (2, R), (5, G)]), None).streaks;
        let mut b = check("Lint", true);
        b.streaks = walk(&marks(&[(1, G), (3, R), (6, G)]), None).streaks;
        let mut c = check("CI", true);
        c.repo = "o/s".into();
        c.streaks = walk(&marks(&[(1, G), (7, R), (9, G)]), None).streaks;
        let h = Health {
            checks: vec![a, b, c],
        };
        // o/r: 2..6 (4h, not 3h + 3h); o/s: 7..9.
        assert_eq!(h.red_ms(0, 10 * H), Some(6 * H));
        // A check with a landing not reached may hide a streak.
        let mut h = h;
        h.checks[2].complete = false;
        assert_eq!(h.red_ms(0, 10 * H), None);
    }

    /// The rows: a check outside Actions shows only with a red result or
    /// a streak in the window (a rollup's pass names no check), and has
    /// no retry count; an Actions workflow shows with any run.
    #[test]
    fn the_rows_keep_checks_that_ran_in_the_window() {
        let since = 4 * H;
        let now = 10 * H;
        let quiet = (check("CodSpeed", false), marks(&[(5, G), (6, G)]));
        let red = (check("buildkite", false), marks(&[(1, G), (2, R), (6, G)]));
        let ci = (
            check("CI", true),
            marks(&[(5, G), (6, Mark::Green { retry: true })]),
        );
        let old = (check("Old", true), marks(&[(1, G), (2, R), (3, G)]));
        let h = Health::of(vec![quiet, red, ci, old], since, now);
        let names: Vec<_> = h.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["buildkite", "CI"]);
        assert_eq!(h.checks[0].retries, None);
        assert_eq!(h.checks[0].red_ms(since, now), (2 * H, true));
        assert_eq!(h.checks[1].retries, Some(1));
        assert_eq!(h.checks[1].now, Now::Green);
        assert!(h.checks.iter().all(|c| c.complete));
        // A landing not reached in the window before a newer result: a
        // streak may hide there. At the newest end it only waits.
        let gap = (
            check("CI", true),
            marks(&[(5, G), (6, Mark::NotKnown), (7, G), (8, Mark::NotKnown)]),
        );
        let h = Health::of(vec![gap], since, now);
        assert!(!h.checks[0].complete);
        let waits = (check("CI", true), marks(&[(5, G), (8, Mark::NotKnown)]));
        assert!(Health::of(vec![waits], since, now).checks[0].complete);
    }

    #[test]
    fn rollup_and_run_marks_follow_the_ci_rules() {
        use super::super::Rollup;
        let names = vec!["buildkite/bun".to_owned()];
        assert_eq!(
            rollup_mark(Rollup::Failure, Some(&names), &[], false, "buildkite/bun"),
            Mark::Red
        );
        assert_eq!(
            rollup_mark(Rollup::Failure, Some(&names), &[], false, "CodSpeed"),
            Mark::Skipped(Skip::NotNamed)
        );
        assert_eq!(
            rollup_mark(Rollup::Failure, None, &[], false, "x"),
            Mark::NotKnown
        );
        // #905: a pass does not say the check ran; its passed checks do.
        assert_eq!(
            rollup_mark(Rollup::Success, None, &[], false, "x"),
            Mark::RollupPass
        );
        assert_eq!(
            rollup_mark(Rollup::Success, None, &[], true, "CodSpeed"),
            Mark::Green { retry: false }
        );
        assert_eq!(
            rollup_mark(Rollup::Failure, Some(&names), &[], true, "CodSpeed"),
            Mark::Green { retry: false }
        );
        // #900: named only as cancelled, it is no result: `cancelled`,
        // never "not named".
        let cancelled = vec!["CodSpeed".to_owned()];
        assert_eq!(
            rollup_mark(Rollup::Failure, Some(&names), &cancelled, false, "CodSpeed"),
            Mark::Skipped(Skip::Cancelled)
        );
        assert_eq!(
            no_run_mark(false, Some(&[]), &cancelled, "CodSpeed"),
            Mark::Skipped(Skip::Cancelled)
        );
        assert_eq!(
            rollup_mark(Rollup::NotRead, None, &[], false, "x"),
            Mark::NotKnown
        );
        assert_eq!(
            run_mark("completed", Some("success"), true),
            Mark::Green { retry: true }
        );
        assert_eq!(
            run_mark("in_progress", None, false),
            Mark::Skipped(Skip::NotSettled)
        );
        assert_eq!(
            no_run_mark(true, None, &[], "CI"),
            Mark::Skipped(Skip::NoRun)
        );
        assert_eq!(no_run_mark(false, None, &[], "CI"), Mark::NotKnown);
        let ci = vec!["CI".to_owned()];
        assert_eq!(no_run_mark(false, Some(&ci), &[], "CI"), Mark::Red);
    }
}
