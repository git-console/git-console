//! Re-run the failed jobs of a workflow run (NEX-31, ADR 0024): the same
//! three steps as a review write (ADR 0019). Prepare reads the run, a
//! refusal that needs no question ends there, the user confirms what the
//! host will do, and the request is sent once. After it, the run is read
//! again: its attempt tells whether the re-run started.

use gic_proto::{AccountId, PrId, PrRef};

use crate::provider::Provider;

/// A workflow run as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInfo {
    pub id: u64,
    /// The workflow's name, host text: clean it to show it.
    pub name: String,
    /// How many times it ran; a re-run adds one.
    pub attempt: u32,
    /// `queued`, `in_progress`, `completed`, … verbatim.
    pub status: String,
    /// `success`, `failure`, `cancelled`, … when completed, verbatim.
    pub conclusion: Option<String>,
    pub head_sha: String,
}

/// What a job list of a run's attempt is worth (NEX-304).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobList {
    /// All its jobs, for good: the cache holds them.
    Final,
    /// The run still runs, as the cache holds it.
    Running,
    /// The cache holds another attempt of the run.
    OtherAttempt,
    /// The run ended, but after the list was asked for, or before one of
    /// the jobs: more can have failed.
    NotFinal,
}

/// A job of a run's attempt, as the host reports it (NEX-290). Failed jobs
/// are stored in this shape (NEX-304): keep the field names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobInfo {
    /// Its check run's database ID: `job_log` reads its log by it.
    pub id: u64,
    /// Host text: clean it to show it.
    pub name: String,
    /// `queued`, `in_progress`, `completed`, … verbatim.
    pub status: String,
    /// `success`, `failure`, `cancelled`, … when completed, verbatim.
    pub conclusion: Option<String>,
    pub started_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
}

impl JobInfo {
    /// The job failed, by the rule a run fails by (`landed::ci_of`). A
    /// cancelled job did not fail: its log does not say why a run is red.
    pub fn failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure")
        )
    }

    /// How long it ran. `None` when the host gave no times, or they are
    /// out of order.
    pub fn took_ms(&self) -> Option<i64> {
        self.completed_at_ms?
            .checked_sub(self.started_at_ms?)
            .filter(|ms| *ms >= 0)
    }

    /// The job as a check of `workflow`, in the shape the job log reads:
    /// the check view's key, and status and conclusion as GraphQL says
    /// them, which `checks::outcome` knows.
    pub fn check(&self, workflow: &str, event: &str) -> crate::cache::CheckRecord {
        crate::cache::CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{}", self.id),
            kind: crate::cache::CheckKind::Run,
            name: self.name.clone(),
            workflow: Some(workflow.to_owned()),
            event: Some(event.to_owned()),
            status: Some(self.status.to_uppercase()),
            conclusion: self.conclusion.as_deref().map(str::to_uppercase),
            started_at_ms: self.started_at_ms,
            completed_at_ms: self.completed_at_ms,
            url: None,
            attempt: None,
            description: None,
        }
    }
}

/// One re-run, ready to send after the user confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerunPlan {
    pub pr: PrId,
    pub pr_ref: PrRef,
    pub run: RunInfo,
    /// The names of the latest attempt's jobs that did not pass.
    pub failed: Vec<String>,
    /// The PR's head as the cache holds it, to say when the run is for an
    /// older commit.
    pub pr_head: Option<String>,
}

/// The plan ID of re-running these runs of a PR's head as `account`
/// (NEX-45): each run, its attempt and its failed jobs, so a new attempt, another failed
/// run or another set of failed jobs is another plan (NEX-127).
pub fn plan_id(account: &AccountId, pr: &PrId, head: &str, plans: &[RerunPlan]) -> String {
    let mut runs: Vec<String> = plans
        .iter()
        .map(|p| {
            let mut jobs = p.failed.clone();
            jobs.sort();
            format!("{}:{}:{}", p.run.id, p.run.attempt, jobs.join("\u{1f}"))
        })
        .collect();
    runs.sort();
    let pr = pr.to_string();
    let account = crate::plan::account(account);
    let mut parts = vec![account.as_str(), "ci rerun", pr.as_str(), head];
    parts.extend(runs.iter().map(String::as_str));
    crate::plan::id(head, &parts)
}

/// What happened after the request was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RerunOutcome {
    /// The run's attempt went up: the re-run started.
    Started { attempt: u32 },
    /// GitHub accepted it (201), but the run did not show the new attempt
    /// yet: GitHub shows it a moment later (seen live, NEX-31).
    Accepted,
    /// The answer was lost: the re-run may have started. Never sent again
    /// by itself.
    Unknown(String),
    /// The host refused it; nothing changed.
    Failed(String),
    /// Not sent: an earlier re-run got an answer that every next request
    /// gets too (a rate limit, a refused token). Nothing changed (NEX-127).
    NotSent(String),
}

impl RerunOutcome {
    /// The outcome's name, for records and the log: no host text.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Started { .. } => "started",
            Self::Accepted => "accepted",
            Self::Unknown(_) => "unknown",
            Self::Failed(_) => "failed",
            Self::NotSent(_) => "not_sent",
        }
    }
}

/// Conclusions of a job that did not pass: what "re-run failed jobs"
/// runs again.
pub fn did_not_pass(conclusion: Option<&str>) -> bool {
    matches!(
        conclusion,
        Some("failure" | "cancelled" | "timed_out" | "startup_failure")
    )
}

/// Why a re-run cannot go ahead, before anything is asked. `None`: it can.
pub fn refusal(plan: &RerunPlan) -> Option<String> {
    if plan.run.status != "completed" {
        return Some("the run has not ended yet; re-run it when it has".into());
    }
    if plan.failed.is_empty() {
        return Some("no job of this run failed".into());
    }
    None
}

/// The lines of the confirmation: the action, the run and its attempt, the
/// jobs, and the commit when it is not the PR's head.
pub fn describe(plan: &RerunPlan) -> Vec<String> {
    let short = |oid: &str| oid.chars().take(12).collect::<String>();
    let clean = crate::text::clean;
    let mut lines = vec![
        format!(
            "Re-run the failed jobs of {} on {}",
            clean(&plan.run.name),
            plan.pr_ref
        ),
        format!(
            "run {}, attempt {} then {}, commit {}",
            plan.run.id,
            plan.run.attempt,
            plan.run.attempt + 1,
            short(&plan.run.head_sha)
        ),
    ];
    const SHOWN: usize = 5;
    let mut jobs: Vec<String> = plan.failed.iter().take(SHOWN).map(|j| clean(j)).collect();
    if plan.failed.len() > SHOWN {
        jobs.push(format!("and {} more", plan.failed.len() - SHOWN));
    }
    lines.push(format!("jobs: {}", jobs.join(", ")));
    // What GitHub's endpoint does; gic does not read the workflow graph.
    lines.push("GitHub also re-runs the jobs that depend on them.".into());
    if let Some(head) = &plan.pr_head
        && *head != plan.run.head_sha
    {
        lines.push(format!(
            "This run is for commit {}; the PR's head is {} now.",
            short(&plan.run.head_sha),
            short(head)
        ));
    }
    lines
}

/// The outcome of an accepted re-run, from the attempt before and the run
/// read after it.
pub fn outcome(before: u32, after: &crate::Result<RunInfo>) -> RerunOutcome {
    match after {
        Ok(run) if run.attempt > before => RerunOutcome::Started {
            attempt: run.attempt,
        },
        _ => RerunOutcome::Accepted,
    }
}

/// Send one prepared re-run, once (ADR 0024), and read the run until its
/// new attempt shows: GitHub shows it a moment after its 201 (seen live),
/// so up to three reads, a second apart.
/// `true`: the host refused the token.
pub async fn send<P: Provider>(provider: &P, plan: &RerunPlan) -> (RerunOutcome, bool) {
    let (outcome, stop) = send_one(provider, plan).await;
    let refused = stop.as_ref().is_some_and(crate::session::token_refused);
    (outcome, refused)
}

/// Send every plan, one after another (`gic ci rerun --confirm`). After a
/// rate limit or a refused token the rest is not sent: every next request
/// would fail too, and GitHub asks clients to stop (NEX-127). Also returns
/// that failure's code: it is the command's exit status (NEX-230).
pub async fn send_all<P: Provider>(
    provider: &P,
    plans: Vec<RerunPlan>,
) -> (Vec<(RerunPlan, RerunOutcome)>, Option<crate::ErrorCode>) {
    let mut out = Vec::with_capacity(plans.len());
    let mut stopped: Option<(String, crate::ErrorCode)> = None;
    for plan in plans {
        let outcome = match &stopped {
            Some((why, _)) => RerunOutcome::NotSent(why.clone()),
            None => {
                let (o, stop) = send_one(provider, &plan).await;
                if let Some(e) = stop {
                    stopped = Some((format!("not sent after an earlier re-run: {e}"), e.code()));
                }
                o
            }
        };
        // The kind only: a failure's text is the host's (ADR 0008).
        tracing::info!(run = plan.run.id, outcome = outcome.kind(), "re-run");
        out.push((plan, outcome));
    }
    (out, stopped.map(|(_, code)| code))
}

/// What is known of a plan's re-runs as one send (#1021): `None` when
/// GitHub took none of them, so the plan can go again.
pub fn known<'a>(
    outcomes: impl IntoIterator<Item = &'a RerunOutcome>,
) -> Option<crate::sent_plans::Known> {
    use crate::sent_plans::Known;
    let mut known = None;
    for outcome in outcomes {
        match outcome {
            RerunOutcome::Unknown(_) => return Some(Known::Unknown),
            RerunOutcome::Started { .. } | RerunOutcome::Accepted => known = Some(Known::Sent),
            RerunOutcome::Failed(_) | RerunOutcome::NotSent(_) => {}
        }
    }
    known
}

/// `send`, and the error when every next request would fail too.
async fn send_one<P: Provider>(
    provider: &P,
    plan: &RerunPlan,
) -> (RerunOutcome, Option<crate::Error>) {
    let repo = &plan.pr_ref.full_name;
    match provider.rerun_failed(repo, plan.run.id).await {
        Ok(()) => {
            let mut seen = RerunOutcome::Accepted;
            for i in 0..3 {
                if i > 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                seen = outcome(
                    plan.run.attempt,
                    &provider.run_info(repo, plan.run.id).await,
                );
                if seen != RerunOutcome::Accepted {
                    break;
                }
            }
            (seen, None)
        }
        Err(e) if e.may_have_applied() => (
            RerunOutcome::Unknown(format!(
                "the answer was lost ({e}); the re-run may have started"
            )),
            None,
        ),
        Err(e) => {
            let scope = if e.to_string().contains("HTTP 403") {
                "; re-running needs the repo scope, or Actions write for a fine-grained token"
            } else {
                ""
            };
            let failed = RerunOutcome::Failed(format!("{e}{scope}"));
            (failed, e.stops_all().then_some(e))
        }
    }
}

/// Every run of `head` that ended and has a job that did not pass, each
/// with those jobs (`gic ci rerun`). Nothing is sent.
pub async fn plans<P: Provider>(
    provider: &P,
    pr: &PrId,
    pr_ref: &PrRef,
    head: &str,
) -> crate::Result<Vec<RerunPlan>> {
    let mut out = Vec::new();
    for run in provider.runs_for_head(&pr_ref.full_name, head).await? {
        if run.status != "completed" || !did_not_pass(run.conclusion.as_deref()) {
            continue;
        }
        let failed = provider.failed_jobs(&pr_ref.full_name, run.id).await?;
        let plan = RerunPlan {
            pr: pr.clone(),
            pr_ref: pr_ref.clone(),
            run,
            failed,
            pr_head: Some(head.to_owned()),
        };
        if refusal(&plan).is_none() {
            out.push(plan);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_proto::Host;

    /// NEX-290: a failed job, as a run fails. Its check is what the job
    /// log reads: the log opens at the first error only when it reads
    /// as failed. A cancelled or running job is no failing job.
    #[test]
    fn a_job_fails_as_a_run_fails_and_reads_as_a_check() {
        use crate::checks::{Outcome, outcome};
        let job = |status: &str, conclusion: Option<&str>| JobInfo {
            id: 7,
            name: "build".into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: Some(1),
            completed_at_ms: Some(2),
        };
        for (status, conclusion, failed, shown) in [
            ("completed", Some("failure"), true, Outcome::Failed),
            ("completed", Some("timed_out"), true, Outcome::Failed),
            ("completed", Some("cancelled"), false, Outcome::Cancelled),
            ("completed", Some("success"), false, Outcome::Passed),
            ("in_progress", None, false, Outcome::Running),
        ] {
            let j = job(status, conclusion);
            assert_eq!(j.failed(), failed, "{conclusion:?}");
            let c = j.check("Tests", "push");
            assert_eq!(outcome(&c), shown, "{conclusion:?}");
            assert_eq!(c.key, "run:7");
            assert_eq!(c.workflow.as_deref(), Some("Tests"));
        }
    }

    fn plan(status: &str, failed: &[&str], head: &str) -> RerunPlan {
        RerunPlan {
            pr: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 7,
            },
            run: RunInfo {
                id: 42,
                name: "Lint".into(),
                attempt: 1,
                status: status.into(),
                conclusion: Some("failure".into()),
                head_sha: "a".repeat(40),
            },
            failed: failed.iter().map(|s| (*s).to_owned()).collect(),
            pr_head: Some(head.into()),
        }
    }

    #[test]
    fn a_running_or_green_run_is_refused_before_asking() {
        assert!(refusal(&plan("in_progress", &["a"], &"a".repeat(40))).is_some());
        assert!(refusal(&plan("completed", &[], &"a".repeat(40))).is_some());
        assert_eq!(refusal(&plan("completed", &["a"], &"a".repeat(40))), None);
    }

    #[test]
    fn the_confirmation_names_the_run_the_jobs_and_an_old_commit() {
        let p = plan("completed", &["lint", "vet"], &"b".repeat(40));
        let lines = describe(&p);
        assert_eq!(lines[0], "Re-run the failed jobs of Lint on o/r#7");
        assert_eq!(lines[1], "run 42, attempt 1 then 2, commit aaaaaaaaaaaa");
        assert_eq!(lines[2], "jobs: lint, vet");
        // NEX-127: the endpoint also re-runs the dependent jobs.
        assert_eq!(
            lines[3],
            "GitHub also re-runs the jobs that depend on them."
        );
        assert_eq!(
            lines[4],
            "This run is for commit aaaaaaaaaaaa; the PR's head is bbbbbbbbbbbb now."
        );
        assert_eq!(
            describe(&plan("completed", &["a"], &"a".repeat(40))).len(),
            4
        );
    }

    /// NEX-45: a dry run's plan ID confirms only what it showed. Another
    /// head, another run, a new attempt or another PR is another plan;
    /// the order the host lists runs in is not.
    #[test]
    fn the_plan_id_names_the_head_and_each_run_attempt() {
        let head = "a".repeat(40);
        let me = AccountId {
            host: gic_proto::Host::github_com(),
            user_db_id: 7,
        };
        let one = plan("completed", &["a"], &head);
        let two = RerunPlan {
            run: RunInfo {
                id: 43,
                ..one.run.clone()
            },
            ..one.clone()
        };
        let id = |plans: &[RerunPlan]| plan_id(&me, &one.pr, &head, plans);
        let both = id(&[one.clone(), two.clone()]);
        assert!(both.starts_with("p1.aaaaaaaaaaaa."), "{both}");
        assert_eq!(both, id(&[two.clone(), one.clone()]));
        assert_ne!(both, id(std::slice::from_ref(&one)));
        assert_ne!(
            both,
            plan_id(&me, &one.pr, &"b".repeat(40), &[one.clone(), two.clone()])
        );
        let again = RerunPlan {
            run: RunInfo {
                attempt: 2,
                ..two.run.clone()
            },
            ..two.clone()
        };
        assert_ne!(both, id(&[one.clone(), again]));
        let other_pr = PrId {
            number: 8,
            ..one.pr.clone()
        };
        assert_ne!(
            both,
            plan_id(&me, &other_pr, &head, &[one.clone(), two.clone()])
        );
        // #645: another user, and another host.
        for (host, user_db_id) in [("github.com", 8), ("ghe.corp", 7)] {
            let other = AccountId {
                host: gic_proto::Host::parse(host).unwrap(),
                user_db_id,
            };
            assert_ne!(
                both,
                plan_id(&other, &one.pr, &head, &[one.clone(), two.clone()])
            );
        }
        // NEX-127: another set of failed jobs at the same attempt is
        // another plan; their order is not.
        let more = RerunPlan {
            failed: vec!["a".into(), "b".into()],
            ..two.clone()
        };
        assert_ne!(both, id(&[one.clone(), more.clone()]));
        let reordered = RerunPlan {
            failed: vec!["b".into(), "a".into()],
            ..two
        };
        assert_eq!(id(&[one.clone(), more]), id(&[one.clone(), reordered]));
    }

    #[test]
    fn only_a_new_attempt_proves_the_rerun_started() {
        let run = |attempt| RunInfo {
            attempt,
            ..plan("completed", &["a"], "x").run
        };
        assert_eq!(
            outcome(1, &Ok(run(2))),
            RerunOutcome::Started { attempt: 2 }
        );
        // A 201 whose attempt does not show yet, or whose run cannot be
        // read: accepted, never "may have started".
        assert_eq!(outcome(1, &Ok(run(1))), RerunOutcome::Accepted);
        let unread = Err(crate::Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        });
        assert_eq!(outcome(1, &unread), RerunOutcome::Accepted);
    }
}
