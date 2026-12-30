//! `gic watch pr <PR> --until <state>` (NEX-81): read a PR every
//! interval and print one line when what an agent waits for changes;
//! stop when it comes, when the PR closes or merges, or at the timeout.
//! Built for Claude Code's Monitor tool: every line is an event, so there
//! is no heartbeat, and every end is printed.
//!
//! Founder decisions (2026-09-30): the states `checks`, `failure`,
//! `ready`, `merged` and `review`; 30 s between reads, 25 minutes at most
//! (under the Monitor tool's 30); exit 0 when the state came, 9 when the
//! PR closed or merged first, 10 at the timeout.

use std::future::Future;
use std::time::Duration;

use serde_json::Value;

use crate::cache::PrView;
use crate::checks::Outcome as Check;
use crate::{Error, ErrorCode, Result};

pub const DEFAULT_INTERVAL_SECS: u64 = 30;
/// Faster reads cost rate limit and tell nothing new: GitHub's own
/// checks page refreshes every 10 s.
pub const MIN_INTERVAL_SECS: u64 = 10;
pub const DEFAULT_TIMEOUT_SECS: u64 = 25 * 60;
/// Network or host failures in a row the watch rides out.
pub const TRANSIENT_FAILURES: u32 = 3;
/// Failed check names in a state line, at most.
const FAILED_NAMES: usize = 10;

/// What to wait for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Until {
    /// Every check of the head finished.
    Checks,
    /// A check failed.
    Failure,
    /// `pr status` says ready to merge.
    Ready,
    /// The PR merged.
    Merged,
    /// A new review or review comment came.
    Review,
}

impl Until {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checks => "checks",
            Self::Failure => "failure",
            Self::Ready => "ready",
            Self::Merged => "merged",
            Self::Review => "review",
        }
    }
}

/// How a watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Reached,
    PrClosed,
    PrMerged,
    Timeout,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reached => "reached",
            Self::PrClosed => "pr_closed",
            Self::PrMerged => "pr_merged",
            Self::Timeout => "timeout",
        }
    }

    /// 0 when the state came; 9 when the PR ended first; 10 at the timeout.
    pub fn exit_status(self) -> u8 {
        match self {
            Self::Reached => 0,
            Self::PrClosed | Self::PrMerged => ErrorCode::WatchEnded.exit_status(),
            Self::Timeout => ErrorCode::WatchTimeout.exit_status(),
        }
    }
}

/// What a watch compares from one read to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// `open`, `closed` or `merged`.
    pub pr_state: &'static str,
    pub head: Option<String>,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub cancelled: usize,
    /// Check runs in progress (`IN_PROGRESS`), and only them (#881).
    pub running: usize,
    /// Check runs that wait to start: `QUEUED`, `WAITING`, `REQUESTED`
    /// or `PENDING` (#881).
    pub queued: usize,
    /// Checks with no run status that have not finished: a commit status
    /// that is pending or expected (#881).
    pub pending: usize,
    /// Every check that has not finished (`Outcome::not_finished`):
    /// `running + queued + pending`. `--until checks` waits on it.
    pub not_finished: usize,
    /// A state GitHub gave that gic does not know.
    pub unknown: usize,
    /// Every check of the head was read.
    pub checks_complete: bool,
    /// Workflows that wait for a maintainer's approval on the head: their
    /// checks did not start (NEX-89). `None`: not known for this head.
    pub waiting: Option<u64>,
    /// Whether a required check of the head never reported, and whether
    /// one runs (`merge::required_open`). `None`: gic cannot tell.
    pub required_open: Option<(bool, bool)>,
    /// The failed checks' names, sorted, at most 10.
    pub failed_checks: Vec<String>,
    /// The `pr status` verdict.
    pub verdict: &'static str,
    /// The newest review's time and the newest sent comment's ID: a new
    /// review or comment raises one of them.
    pub newest_review_ms: Option<i64>,
    pub newest_comment: Option<u64>,
}

impl State {
    /// The state of a PR as stored. The checks are the newest of each kind
    /// on its head, as GitHub's merge box counts them.
    pub fn of(pr: &PrView) -> Self {
        let d = pr.detail.as_ref();
        let checks: Vec<_> = d.map_or_else(Vec::new, |d| {
            crate::checks::newest(&d.checks, d.events_known).0
        });
        let count = |o: Check| {
            checks
                .iter()
                .filter(|c| crate::checks::outcome(c) == o)
                .count()
        };
        let mut failed_checks: Vec<String> = checks
            .iter()
            .filter(|c| crate::checks::outcome(c) == Check::Failed)
            .map(|c| crate::text::clean(&c.name))
            .collect();
        failed_checks.sort();
        failed_checks.dedup();
        failed_checks.truncate(FAILED_NAMES);
        let (verdict, _) = crate::merge::of(&pr.summary, d);
        Self {
            pr_state: pr.summary.state.as_str(),
            head: d.and_then(|d| d.head_sha.clone()),
            total: checks.len(),
            passed: count(Check::Passed) + count(Check::Skipped),
            failed: count(Check::Failed),
            cancelled: count(Check::Cancelled),
            // Only a run's own status says it runs or waits (#876, #881).
            running: count(Check::Running),
            queued: count(Check::Waiting),
            pending: count(Check::Pending),
            // `--until checks` waits for a queued or pending check too.
            not_finished: checks
                .iter()
                .filter(|c| crate::checks::outcome(c).not_finished())
                .count(),
            unknown: count(Check::Unknown),
            checks_complete: d.is_some_and(|d| d.checks.len() as u64 >= d.checks_total),
            waiting: pr.summary.details.as_ref().and_then(|r| r.waiting),
            required_open: crate::merge::required_open(&pr.summary, d)
                .map(|(missing, pending)| (!missing.is_empty(), !pending.is_empty())),
            failed_checks,
            verdict: crate::agent::verdict_code(pr.summary.state, &verdict),
            newest_review_ms: d
                .and_then(|d| d.reviews.iter().filter_map(|r| r.submitted_at_ms).max()),
            newest_comment: d.and_then(|d| {
                d.threads
                    .iter()
                    .flat_map(|t| &t.comments)
                    .filter(|c| c.state.as_deref() != Some("PENDING"))
                    .map(|c| c.db_id)
                    .max()
            }),
        }
    }

    /// Why `--until checks` has not come (#692), as fixed codes in a
    /// fixed order: what has not finished, and what gic cannot tell.
    /// Empty: every check of the head finished. The checks GitHub lists
    /// can all be finished while more are to come: workflows that wait
    /// for a maintainer's approval have no check yet, and a required
    /// check may not have reported. What gic cannot tell is a reason
    /// too: it never says "finished" on a guess.
    pub fn not_done(&self) -> Vec<&'static str> {
        let mut why = Vec::new();
        // No check yet is no "finished": right after a push GitHub lists
        // none for a while (cli/cli #7401).
        if self.total == 0 {
            why.push("no_checks");
        }
        // Any check that has not finished, not only one that runs
        // (#881): a queued check still ends as it ends.
        if self.not_finished > 0 {
            why.push("running");
        }
        if self.unknown > 0 {
            why.push("check_state_not_known");
        }
        if !self.checks_complete {
            why.push("checks_not_all_read");
        }
        match self.waiting {
            Some(0) => {}
            Some(_) => why.push("workflows_waiting_approval"),
            None => why.push("workflows_waiting_not_known"),
        }
        match self.required_open {
            Some((missing, pending)) => {
                if missing {
                    why.push("required_checks_missing");
                }
                if pending {
                    why.push("required_checks_pending");
                }
            }
            None => why.push("required_checks_not_known"),
        }
        why
    }
}

/// A `not_done` code in words, for a line people read.
pub fn not_done_words(code: &str) -> &str {
    match code {
        "no_checks" => "no checks yet",
        "running" => "checks have not finished",
        "check_state_not_known" => "a check's state is not known",
        "checks_not_all_read" => "not every check was read",
        "workflows_waiting_approval" => "workflows wait for approval",
        "workflows_waiting_not_known" => "workflows that wait for approval not known",
        "required_checks_missing" => "a required check has not reported",
        "required_checks_pending" => "a required check runs",
        "required_checks_not_known" => "required checks not known",
        other => other,
    }
}

/// Whether the watch ends at `now`, given the first state it saw. A PR
/// that closes or merges ends every watch.
pub fn ends(until: Until, first: &State, now: &State) -> Option<Outcome> {
    match (until, now.pr_state) {
        (Until::Merged, "merged") => return Some(Outcome::Reached),
        (_, "merged") => return Some(Outcome::PrMerged),
        (_, "closed") => return Some(Outcome::PrClosed),
        _ => {}
    }
    let reached = match until {
        // Only when gic can say that nothing is left to run (#692).
        Until::Checks => now.not_done().is_empty(),
        Until::Failure => now.failed > 0,
        Until::Ready => now.verdict == "ready",
        Until::Merged => false,
        Until::Review => {
            now.newest_review_ms > first.newest_review_ms
                || now.newest_comment > first.newest_comment
        }
    };
    reached.then_some(Outcome::Reached)
}

/// A failure a watch rides out: the next read may work.
fn transient(e: &Error) -> bool {
    matches!(e.code(), ErrorCode::Network | ErrorCode::Host)
}

/// The watch's settings.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub until: Until,
    pub interval_ms: u64,
    pub timeout_ms: u64,
}

/// Read the PR every interval; `emit` the `meta` record, a `state` record
/// each time the state changes, and the `end` record. `emit` may wait for
/// a slow reader, but not past the timeout. A rate limit stops
/// the watch with its error (no `end`: the stream was cut); a network or
/// host failure is ridden out, up to `TRANSIENT_FAILURES` in a row.
///
/// A refused token may have changed since connect (`gh auth refresh`, a
/// token that expires, #665): `reconnect` resolves it again, as the first
/// connect did, and the read runs again at once. Once per row of
/// refusals: a second refusal, a connect that fails or a token of another
/// account stops the watch with the refusal's error.
pub async fn run<P, C, F>(
    connected: crate::session::Connected<P>,
    mut reconnect: C,
    target: &crate::grammar::PrTarget,
    plan: Plan,
    clock: crate::session::Clock,
    mut emit: impl AsyncFnMut(Value),
) -> Result<Outcome>
where
    P: crate::provider::Provider,
    C: FnMut() -> F,
    F: Future<Output = Result<crate::session::Connected<P>>>,
{
    let crate::session::Connected {
        mut provider,
        mut cache,
        label: account,
    } = connected;
    let (full_name, number) = crate::agent::name_and_number(&cache, target).await?;
    let start = clock();
    let mut first: Option<State> = None;
    let mut last: Option<State> = None;
    // The repo's label, read with the first state (NEX-230).
    let mut trust = crate::records::Trust::host_text(crate::records::Confidentiality::Unknown);
    let mut polls = 0u64;
    let mut failures = 0u32;
    // The token was read again since the last good read.
    let mut token_reread = false;
    let left = || {
        let spent = u64::try_from(clock() - start).unwrap_or(0);
        Duration::from_millis(plan.timeout_ms.saturating_sub(spent))
    };
    let outcome = loop {
        match crate::agent::read_pr(&provider, &cache, &full_name, number, clock).await {
            Ok(pr) => {
                failures = 0;
                token_reread = false;
                polls += 1;
                let state = State::of(&pr);
                if first.is_none() {
                    let vis = cache.visibility().await?;
                    trust = crate::records::Trust::host_text(vis.of_id(pr.summary.id.repo_db_id));
                    let meta = emit(crate::agent::watch_meta(&account, &pr, plan, clock(), &vis));
                    if tokio::time::timeout(left(), meta).await.is_err() {
                        break Outcome::Timeout;
                    }
                    first = Some(state.clone());
                }
                if last.as_ref() != Some(&state) {
                    let said = emit(crate::agent::watch_state(&state, clock(), trust));
                    if tokio::time::timeout(left(), said).await.is_err() {
                        break Outcome::Timeout;
                    }
                }
                let end = ends(plan.until, first.as_ref().expect("set above"), &state);
                last = Some(state);
                if let Some(o) = end {
                    break o;
                }
            }
            Err(e) if transient(&e) && failures + 1 < TRANSIENT_FAILURES => {
                failures += 1;
                tracing::warn!(
                    code = e.code().as_str(),
                    failures,
                    "watch: a read failed, trying again: {}",
                    e.log_text()
                );
            }
            Err(e) if crate::session::token_refused(&e) && !token_reread => {
                token_reread = true;
                tracing::info!("watch: the token was refused; reading it again");
                // The timeout covers this connect too, as the first one.
                let again = tokio::time::timeout(left(), reconnect()).await;
                match again {
                    Ok(Ok(c)) if c.same_account(&cache) => {
                        // The connect's own handle: it may have rebuilt
                        // the cache for other token scopes.
                        (provider, cache) = (c.provider, c.cache);
                        continue;
                    }
                    Ok(Ok(_)) => {
                        tracing::warn!("watch: the token is another account's now");
                        return Err(e);
                    }
                    Ok(Err(failed)) => {
                        tracing::warn!(
                            code = failed.code().as_str(),
                            "watch: cannot connect again: {}",
                            failed.log_text()
                        );
                        return Err(e);
                    }
                    Err(_) => break Outcome::Timeout,
                }
            }
            Err(e) => return Err(e),
        }
        let elapsed = u64::try_from(clock() - start).unwrap_or(0);
        if elapsed + plan.interval_ms > plan.timeout_ms {
            break Outcome::Timeout;
        }
        tokio::time::sleep(Duration::from_millis(plan.interval_ms)).await;
    };
    let elapsed = u64::try_from(clock() - start).unwrap_or(0);
    let end = emit(crate::agent::watch_end(plan.until, outcome, polls, elapsed));
    let _ = tokio::time::timeout(crate::session::mine::LAST_RECORD, end).await;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            pr_state: "open",
            head: Some("a".repeat(40)),
            total: 3,
            passed: 1,
            failed: 0,
            cancelled: 0,
            running: 2,
            queued: 0,
            pending: 0,
            not_finished: 2,
            unknown: 0,
            checks_complete: true,
            waiting: Some(0),
            required_open: Some((false, false)),
            failed_checks: vec![],
            verdict: "blocked",
            newest_review_ms: Some(5),
            newest_comment: Some(7),
        }
    }

    /// Each state ends when it comes, and not before; a closed or merged
    /// PR ends every watch, but `merged` itself counts as reached.
    #[test]
    fn each_state_ends_when_it_comes() {
        let first = state();
        let mut now = state();
        for until in [
            Until::Checks,
            Until::Failure,
            Until::Ready,
            Until::Merged,
            Until::Review,
        ] {
            assert_eq!(ends(until, &first, &now), None, "{until:?}");
        }
        now.running = 0;
        now.not_finished = 0;
        now.passed = 3;
        assert_eq!(ends(Until::Checks, &first, &now), Some(Outcome::Reached));
        assert_eq!(
            ends(Until::Failure, &first, &now),
            None,
            "all passed is no failure"
        );
        now.failed = 1;
        assert_eq!(ends(Until::Failure, &first, &now), Some(Outcome::Reached));
        now.verdict = "ready";
        assert_eq!(ends(Until::Ready, &first, &now), Some(Outcome::Reached));
        let mut replied = state();
        replied.newest_comment = Some(8);
        assert_eq!(
            ends(Until::Review, &first, &replied),
            Some(Outcome::Reached)
        );
        let mut reviewed = state();
        reviewed.newest_review_ms = Some(6);
        assert_eq!(
            ends(Until::Review, &first, &reviewed),
            Some(Outcome::Reached)
        );
        // A PR with no checks yet has not finished them (cli/cli #7401).
        let mut fresh = state();
        fresh.total = 0;
        fresh.running = 0;
        fresh.not_finished = 0;
        assert_eq!(ends(Until::Checks, &first, &fresh), None);
        assert_eq!(fresh.not_done(), ["no_checks"]);

        let mut merged = state();
        merged.pr_state = "merged";
        assert_eq!(ends(Until::Merged, &first, &merged), Some(Outcome::Reached));
        assert_eq!(
            ends(Until::Checks, &first, &merged),
            Some(Outcome::PrMerged)
        );
        let mut closed = state();
        closed.pr_state = "closed";
        assert_eq!(
            ends(Until::Merged, &first, &closed),
            Some(Outcome::PrClosed)
        );
        assert_eq!(
            [
                Outcome::Reached,
                Outcome::PrClosed,
                Outcome::PrMerged,
                Outcome::Timeout
            ]
            .map(Outcome::exit_status),
            [0, 9, 9, 10]
        );
    }

    /// #692: the checks GitHub lists have all finished, but more are to
    /// come, or gic cannot tell. `checks` has not come then, and the
    /// state says why. home-assistant/core#191641 read 2 of 2 passed
    /// while 4 workflows waited for approval and 3 required checks had
    /// not reported.
    #[test]
    fn checks_come_only_when_nothing_is_left_to_run() {
        let listed_done = || State {
            running: 0,
            not_finished: 0,
            passed: 3,
            ..state()
        };
        let first = state();
        assert_eq!(listed_done().not_done(), [""; 0]);
        assert_eq!(
            ends(Until::Checks, &first, &listed_done()),
            Some(Outcome::Reached)
        );
        // A code, and a change to a finished state that gives it alone.
        type Case = (&'static str, fn(&mut State));
        let cases: [Case; 8] = [
            ("workflows_waiting_approval", |s| s.waiting = Some(4)),
            ("workflows_waiting_not_known", |s| s.waiting = None),
            ("required_checks_missing", |s| {
                s.required_open = Some((true, false));
            }),
            ("required_checks_pending", |s| {
                s.required_open = Some((false, true));
            }),
            ("required_checks_not_known", |s| s.required_open = None),
            ("checks_not_all_read", |s| s.checks_complete = false),
            ("check_state_not_known", |s| {
                s.passed = 2;
                s.unknown = 1;
            }),
            ("running", |s| {
                s.passed = 2;
                s.running = 1;
                s.not_finished = 1;
            }),
        ];
        for (code, change) in cases {
            let mut now = listed_done();
            change(&mut now);
            assert_eq!(now.not_done(), [code]);
            assert_eq!(ends(Until::Checks, &first, &now), None, "{code}");
            assert_ne!(not_done_words(code), code, "words for {code}");
            // The other states do not wait for the checks.
            now.failed = 1;
            assert_eq!(
                ends(Until::Failure, &first, &now),
                Some(Outcome::Reached),
                "{code}"
            );
        }
        // Every reason at once, in the fixed order.
        let all = State {
            total: 0,
            running: 1,
            not_finished: 1,
            unknown: 1,
            checks_complete: false,
            waiting: None,
            required_open: Some((true, true)),
            ..state()
        };
        assert_eq!(
            all.not_done(),
            [
                "no_checks",
                "running",
                "check_state_not_known",
                "checks_not_all_read",
                "workflows_waiting_not_known",
                "required_checks_missing",
                "required_checks_pending"
            ]
        );
    }

    /// #881: `running` counts only check runs in progress. With only
    /// queued checks left, `--until checks` still waits: it asks
    /// `not_finished`, not `running`.
    #[test]
    fn checks_wait_while_only_queued_checks_are_left() {
        let first = state();
        let queued = State {
            passed: 1,
            running: 0,
            queued: 2,
            not_finished: 2,
            ..state()
        };
        assert_eq!(queued.not_done(), ["running"]);
        assert_eq!(ends(Until::Checks, &first, &queued), None);
        // A pending commit status alone holds it too.
        let pending = State {
            passed: 2,
            running: 0,
            pending: 1,
            not_finished: 1,
            ..state()
        };
        assert_eq!(pending.not_done(), ["running"]);
        assert_eq!(ends(Until::Checks, &first, &pending), None);
    }
}
