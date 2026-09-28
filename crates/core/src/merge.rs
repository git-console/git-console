//! Why a PR waits (NEX-79). GitHub gives a merge state (`mergeStateStatus`)
//! but never the rule that blocks: BLOCKED is all it says. ngt keeps what
//! GitHub said verbatim (`MergeFacts`) and explains a blocked state from
//! what else it reads: draft, conflicts, the base branch's required checks
//! and approvals, waiting workflows, the review decision and unresolved
//! threads. The state itself always comes from GitHub; what nothing
//! explains is "unexplained", and UNKNOWN is never "ready".

use serde::{Deserialize, Serialize};

use crate::cache::CheckRecord;
use crate::checks::{Outcome, newest, outcome};
use ngt_proto::ReviewDecision;

/// GitHub computes a merge state lazily (NEX-79): 11 of 25 PRs said
/// UNKNOWN on the first read and had a value 8 s later. A PR whose state
/// is UNKNOWN is read again after `RETRY`, at most `RETRIES` times in a
/// row: by the open PR view and by `ngt pr status --sync`.
pub const RETRY: std::time::Duration = std::time::Duration::from_secs(5);
pub const RETRIES: u32 = 3;

/// What one PR detail answer said about merging, verbatim.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeFacts {
    /// `mergeStateStatus`: CLEAN, BLOCKED, BEHIND, DIRTY, UNSTABLE,
    /// HAS_HOOKS or UNKNOWN (GitHub computes it lazily).
    pub state: Option<String>,
    /// `mergeable`: MERGEABLE, CONFLICTING or UNKNOWN.
    pub mergeable: Option<String>,
    /// The PR's entry in the merge queue, if it is in one.
    pub queue: Option<QueueEntry>,
    /// The base branch's rules; `None` when GitHub gave no base branch.
    pub rules: Option<BaseRules>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    /// 1 is next.
    pub position: u32,
    /// `QUEUED`, `AWAITING_CHECKS`, `MERGEABLE`, `UNMERGEABLE` or `LOCKED`.
    pub state: String,
    /// GitHub's estimate, in seconds.
    pub eta_secs: Option<u64>,
}

/// What the base branch requires: its branch protection and its
/// rulesets together. Both can be read without write access.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseRules {
    /// Check and status names that must pass.
    pub required_checks: Vec<String>,
    /// Approving reviews required; `None`: no such rule.
    pub required_approvals: Option<u32>,
    /// Conversations must be resolved before merging.
    pub threads_must_resolve: bool,
    /// False when the answer listed only some of the rulesets: then a
    /// required check can be missing from `required_checks`.
    pub complete: bool,
}

/// Can the PR merge, as GitHub says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// CLEAN, HAS_HOOKS or UNSTABLE (only checks that are not required
    /// fail).
    Ready,
    /// BLOCKED, BEHIND or DIRTY; the blockers say why.
    Blocked,
    InQueue(QueueEntry),
    /// GitHub has not computed it yet, or said something ngt does not
    /// know.
    Unknown,
    /// Not asked (a detail stored before NEX-79), or not fetched yet.
    NotRead,
}

/// Why a blocked PR waits, as fixed codes (additive only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    Draft,
    Conflicts,
    BehindBase,
    /// Required checks whose newest run failed or was cancelled.
    RequiredChecksFailing(Vec<String>),
    /// Required checks that have not reported on this head (GitHub:
    /// "Expected — Waiting for status to be reported").
    RequiredChecksMissing(Vec<String>),
    /// Workflows that wait for a maintainer's approval.
    WorkflowsWaiting(u64),
    RequiredChecksPending(Vec<String>),
    ChangesRequested,
    /// With the number of approvals the rules require, when known.
    ReviewRequired(Option<u32>),
    /// Unresolved threads, where the rules require resolving them.
    ThreadsUnresolved(u64),
    /// GitHub says blocked, and nothing ngt reads says why.
    Unexplained,
}

impl Blocker {
    /// The stable code, for agents and `:next` (NEX-64).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Conflicts => "conflicts",
            Self::BehindBase => "behind_base",
            Self::RequiredChecksFailing(_) => "required_checks_failing",
            Self::RequiredChecksMissing(_) => "required_checks_missing",
            Self::WorkflowsWaiting(_) => "workflows_waiting_approval",
            Self::RequiredChecksPending(_) => "required_checks_pending",
            Self::ChangesRequested => "changes_requested",
            Self::ReviewRequired(_) => "review_required",
            Self::ThreadsUnresolved(_) => "threads_unresolved",
            Self::Unexplained => "unexplained",
        }
    }
}

impl Blocker {
    /// What the blocker says to a person: the TUI's Merge line and the
    /// CLI's text. Check names are host text, cleaned; at most two.
    pub fn words(&self) -> String {
        let count =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let named = |one: &str, many: &str, names: &[String]| {
            let mut shown: Vec<String> = names
                .iter()
                .take(2)
                .map(|x| crate::text::clean(x))
                .collect();
            if names.len() > 2 {
                shown.push(format!("+{} more", names.len() - 2));
            }
            format!(
                "{} ({})",
                count(names.len() as u64, one, many),
                shown.join(", ")
            )
        };
        match self {
            Self::Draft => "draft".into(),
            Self::Conflicts => "conflicts with the base branch".into(),
            Self::BehindBase => "behind the base branch".into(),
            Self::RequiredChecksFailing(v) => {
                named("required check failing", "required checks failing", v)
            }
            Self::RequiredChecksMissing(v) => named(
                "required check not reported yet",
                "required checks not reported yet",
                v,
            ),
            Self::WorkflowsWaiting(n) => count(
                *n,
                "workflow waits for approval",
                "workflows wait for approval",
            ),
            Self::RequiredChecksPending(v) => {
                named("required check running", "required checks running", v)
            }
            Self::ChangesRequested => "changes requested".into(),
            Self::ReviewRequired(Some(k)) => {
                format!(
                    "review required ({})",
                    count(u64::from(*k), "approval", "approvals")
                )
            }
            Self::ReviewRequired(None) => "review required".into(),
            Self::ThreadsUnresolved(n) => count(*n, "unresolved thread", "unresolved threads"),
            Self::Unexplained => "reason unknown".into(),
        }
    }
}

/// The verdict in words, with the blockers of a blocked PR: the TUI's
/// Merge line and the CLI's text say the same.
pub fn words(verdict: &Verdict, blockers: &[Blocker]) -> String {
    match verdict {
        Verdict::Ready => "ready to merge".into(),
        Verdict::Blocked => {
            let why: Vec<String> = blockers.iter().map(Blocker::words).collect();
            format!("blocked: {}", why.join(", "))
        }
        Verdict::InQueue(q) => {
            let eta = q.eta_secs.map_or(String::new(), |s| {
                let min = s.div_ceil(60);
                if min < 120 {
                    format!(", about {min} min")
                } else {
                    format!(", about {} h", min.div_ceil(60))
                }
            });
            let state = crate::text::clean(&q.state.to_lowercase().replace('_', " "));
            format!("in merge queue: {}, {state}{eta}", ordinal(q.position))
        }
        Verdict::Unknown => "unknown: GitHub is still computing it".into(),
        Verdict::NotRead => "unknown: not read for this head yet".into(),
    }
}

/// "1st", "2nd", "3rd", "11th"…
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// What ngt knows about the PR besides the merge facts. Each part is
/// `None` when ngt does not know it for the current head.
#[derive(Debug, Clone, Default)]
pub struct Context<'a> {
    pub is_draft: bool,
    /// The head's checks, all pages, and whether they carry their event.
    pub checks: Option<(&'a [CheckRecord], bool)>,
    /// Workflows that wait for approval on this head.
    pub waiting: Option<u64>,
    /// The review decision; inner `None`: no review required.
    pub review: Option<Option<ReviewDecision>>,
    /// Unresolved threads, and whether every thread was read.
    pub unresolved: Option<(u64, bool)>,
}

/// The verdict and, for a blocked PR, the blockers in the order to act on
/// them.
pub fn waits(facts: Option<&MergeFacts>, cx: &Context<'_>) -> (Verdict, Vec<Blocker>) {
    let Some(f) = facts else {
        return (Verdict::NotRead, Vec::new());
    };
    // A queued PR's state stays UNKNOWN (servo#48465): the queue wins.
    if let Some(q) = &f.queue {
        return (Verdict::InQueue(q.clone()), Vec::new());
    }
    match f.state.as_deref() {
        Some("CLEAN" | "HAS_HOOKS" | "UNSTABLE") => (Verdict::Ready, Vec::new()),
        Some(s @ ("BLOCKED" | "BEHIND" | "DIRTY")) => {
            let mut b = blockers(f, cx);
            if s == "BEHIND" {
                b.insert(0, Blocker::BehindBase);
            }
            if s == "DIRTY" && !b.contains(&Blocker::Conflicts) {
                b.insert(0, Blocker::Conflicts);
            }
            if b.is_empty() {
                b.push(Blocker::Unexplained);
            }
            (Verdict::Blocked, b)
        }
        _ => (Verdict::Unknown, Vec::new()),
    }
}

fn blockers(f: &MergeFacts, cx: &Context<'_>) -> Vec<Blocker> {
    let mut out = Vec::new();
    if cx.is_draft {
        out.push(Blocker::Draft);
    }
    if f.mergeable.as_deref() == Some("CONFLICTING") {
        out.push(Blocker::Conflicts);
    }
    let rules = f.rules.as_ref();
    if let (Some(r), Some((checks, events))) = (rules, cx.checks) {
        let (failing, missing, pending) = required(r, checks, events);
        if !failing.is_empty() {
            out.push(Blocker::RequiredChecksFailing(failing));
        }
        if !missing.is_empty() {
            out.push(Blocker::RequiredChecksMissing(missing));
        }
        if let Some(n) = cx.waiting.filter(|n| *n > 0) {
            out.push(Blocker::WorkflowsWaiting(n));
        }
        if !pending.is_empty() {
            out.push(Blocker::RequiredChecksPending(pending));
        }
    } else if let Some(n) = cx.waiting.filter(|n| *n > 0) {
        out.push(Blocker::WorkflowsWaiting(n));
    }
    match cx.review {
        Some(Some(ReviewDecision::ChangesRequested)) => out.push(Blocker::ChangesRequested),
        Some(Some(ReviewDecision::ReviewRequired)) => {
            out.push(Blocker::ReviewRequired(
                rules.and_then(|r| r.required_approvals),
            ));
        }
        _ => {}
    }
    if rules.is_some_and(|r| r.threads_must_resolve)
        && let Some((n, _)) = cx.unresolved.filter(|(n, _)| *n > 0)
    {
        out.push(Blocker::ThreadsUnresolved(n));
    }
    out
}

/// The required checks that failed, never reported, or still run, by the
/// newest run of each check (NEX-89). A check and a status with the same
/// name must both pass (GitHub docs). Skipped and neutral pass.
fn required(
    r: &BaseRules,
    checks: &[CheckRecord],
    events: bool,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (kept, _) = newest(checks, events);
    let (mut failing, mut missing, mut pending) = (Vec::new(), Vec::new(), Vec::new());
    for name in &r.required_checks {
        let outcomes: Vec<Outcome> = kept
            .iter()
            .filter(|c| c.name == *name)
            .map(|c| outcome(c))
            .collect();
        if outcomes.is_empty() {
            // Only a complete rule set and check list can say "never
            // reported".
            if r.complete {
                missing.push(name.clone());
            }
        } else if outcomes
            .iter()
            .any(|o| matches!(o, Outcome::Failed | Outcome::Cancelled))
        {
            failing.push(name.clone());
        } else if outcomes.contains(&Outcome::Running) {
            pending.push(name.clone());
        }
    }
    (failing, missing, pending)
}

/// The verdict and blockers of a stored PR. Merge facts, checks and
/// threads count only while the detail snapshot is for the row's head: a
/// push makes them old, and then the verdict is `NotRead` until the next
/// detail fetch.
pub fn of(
    pr: &crate::cache::PrSummary,
    detail: Option<&crate::cache::PrDetailView>,
) -> (Verdict, Vec<Blocker>) {
    let row = pr.details.as_ref();
    let head = row.and_then(|r| r.head_sha.as_deref());
    let d = detail.filter(|d| d.head_sha.is_some() && d.head_sha.as_deref() == head);
    let cx = Context {
        is_draft: pr.is_draft,
        // All pages, or the checks cannot say what never reported.
        checks: d
            .filter(|d| d.checks.len() as u64 == d.checks_total)
            .map(|d| (d.checks.as_slice(), d.events_known)),
        waiting: row.and_then(|r| r.waiting),
        review: row.and_then(|r| r.review()),
        unresolved: d.map(|d| {
            let open = d.threads.iter().filter(|t| !t.is_resolved).count() as u64;
            (open, d.threads.len() as u64 == d.threads_total)
        }),
    };
    waits(d.and_then(|d| d.merge.as_ref()), &cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CheckKind;

    fn run(id: u64, name: &str, status: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            key: format!("run:{id}"),
            kind: CheckKind::Run,
            name: name.into(),
            workflow: Some("CI".into()),
            event: Some("pull_request".into()),
            status: Some(status.into()),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
        }
    }

    fn facts(state: &str, required: &[&str]) -> MergeFacts {
        MergeFacts {
            state: Some(state.into()),
            mergeable: Some("MERGEABLE".into()),
            queue: None,
            rules: Some(BaseRules {
                required_checks: required.iter().map(|s| (*s).to_owned()).collect(),
                required_approvals: Some(2),
                threads_must_resolve: true,
                complete: true,
            }),
        }
    }

    fn codes(b: &[Blocker]) -> Vec<&'static str> {
        b.iter().map(Blocker::code).collect()
    }

    #[test]
    fn a_blocked_pr_says_why_in_the_order_to_act() {
        let checks = [
            run(1, "build", "COMPLETED", Some("FAILURE")),
            run(2, "lint", "IN_PROGRESS", None),
            run(3, "docs", "COMPLETED", Some("SKIPPED")),
        ];
        let cx = Context {
            is_draft: true,
            checks: Some((&checks, true)),
            waiting: Some(3),
            review: Some(Some(ReviewDecision::ReviewRequired)),
            unresolved: Some((2, true)),
        };
        let (v, b) = waits(
            Some(&facts("BLOCKED", &["build", "lint", "docs", "dco"])),
            &cx,
        );
        assert_eq!(v, Verdict::Blocked);
        assert_eq!(
            codes(&b),
            [
                "draft",
                "required_checks_failing",
                "required_checks_missing",
                "workflows_waiting_approval",
                "required_checks_pending",
                "review_required",
                "threads_unresolved"
            ]
        );
        assert_eq!(b[1], Blocker::RequiredChecksFailing(vec!["build".into()]));
        assert_eq!(b[2], Blocker::RequiredChecksMissing(vec!["dco".into()]));
        assert_eq!(b[5], Blocker::ReviewRequired(Some(2)));
    }

    /// Only the newest run of a required check counts (NEX-89).
    #[test]
    fn a_failure_a_newer_run_replaced_does_not_block() {
        let checks = [
            run(1, "build", "COMPLETED", Some("CANCELLED")),
            run(2, "build", "COMPLETED", Some("SUCCESS")),
        ];
        let cx = Context {
            checks: Some((&checks, true)),
            ..Context::default()
        };
        let (_, b) = waits(Some(&facts("BLOCKED", &["build"])), &cx);
        assert_eq!(codes(&b), ["unexplained"]);
    }

    #[test]
    fn the_state_comes_from_github() {
        let cx = Context::default();
        let ready = |s: &str| waits(Some(&facts(s, &[])), &cx).0;
        assert_eq!(ready("CLEAN"), Verdict::Ready);
        assert_eq!(ready("UNSTABLE"), Verdict::Ready);
        assert_eq!(ready("HAS_HOOKS"), Verdict::Ready);
        assert_eq!(ready("UNKNOWN"), Verdict::Unknown);
        assert_eq!(ready("SOMETHING_NEW"), Verdict::Unknown);
        assert_eq!(waits(None, &cx), (Verdict::NotRead, vec![]));
        // BLOCKED with nothing ngt can see: unexplained, never ready.
        assert_eq!(
            waits(Some(&facts("BLOCKED", &[])), &cx),
            (Verdict::Blocked, vec![Blocker::Unexplained])
        );
        let (_, b) = waits(Some(&facts("BEHIND", &[])), &cx);
        assert_eq!(codes(&b), ["behind_base"]);
        let mut dirty = facts("DIRTY", &[]);
        dirty.mergeable = Some("CONFLICTING".into());
        assert_eq!(codes(&waits(Some(&dirty), &cx).1), ["conflicts"]);
    }

    /// A queued PR's state stays UNKNOWN: the queue says where it is.
    #[test]
    fn a_queued_pr_is_in_the_queue_not_unknown() {
        let mut f = facts("UNKNOWN", &[]);
        f.queue = Some(QueueEntry {
            position: 1,
            state: "AWAITING_CHECKS".into(),
            eta_secs: Some(2536),
        });
        assert!(matches!(
            waits(Some(&f), &Context::default()).0,
            Verdict::InQueue(QueueEntry { position: 1, .. })
        ));
    }

    /// What ngt does not know for this head claims nothing.
    #[test]
    fn unknown_parts_claim_nothing() {
        let mut partial = facts("BLOCKED", &["build"]);
        partial.rules.as_mut().unwrap().complete = false;
        let none: [CheckRecord; 0] = [];
        let cx = Context {
            checks: Some((&none, true)),
            unresolved: Some((0, false)),
            ..Context::default()
        };
        // Rules listed in part: a check not seen is not "missing".
        assert_eq!(codes(&waits(Some(&partial), &cx).1), ["unexplained"]);
        // No checks for this head: no check blocker at all.
        let cx = Context::default();
        assert_eq!(
            codes(&waits(Some(&facts("BLOCKED", &["build"])), &cx).1),
            ["unexplained"]
        );
        // Threads block only when the rules say so.
        let mut loose = facts("BLOCKED", &[]);
        loose.rules.as_mut().unwrap().threads_must_resolve = false;
        let cx = Context {
            unresolved: Some((4, true)),
            ..Context::default()
        };
        assert_eq!(codes(&waits(Some(&loose), &cx).1), ["unexplained"]);
    }
}
