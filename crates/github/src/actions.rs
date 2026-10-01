//! GitHub Actions runs and jobs over REST (NEX-31): what a re-run needs.
//! Checked on cli/cli (2026-09-29): a job names its run; a run has its
//! attempt, status, conclusion and head; `filter=latest` lists the jobs of
//! the latest attempt.

use ngt_core::rerun::{RunInfo, did_not_pass};
use ngt_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::files::checked_name;

#[derive(Deserialize)]
struct Job {
    run_id: u64,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: Option<String>,
    run_attempt: Option<u32>,
    status: Option<String>,
    conclusion: Option<String>,
    head_sha: String,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Jobs {
    jobs: Vec<JobState>,
}

#[derive(Deserialize)]
struct JobState {
    name: String,
    conclusion: Option<String>,
}

fn run_info(r: Run) -> Result<RunInfo> {
    // Without these the run cannot be judged: say so, never guess.
    let bad = |what: &str| Error::Host {
        host: "github.com".into(),
        message: format!("unexpected answer: a run without its {what}"),
    };
    Ok(RunInfo {
        id: r.id,
        name: r.name.unwrap_or_default(),
        attempt: r.run_attempt.ok_or_else(|| bad("attempt"))?,
        status: r.status.ok_or_else(|| bad("status"))?,
        conclusion: r.conclusion,
        head_sha: r.head_sha,
    })
}

pub async fn run_of_job(client: &Client, full_name: &str, job_id: u64) -> Result<RunInfo> {
    let name = checked_name(full_name)?;
    let (job, _) = client
        .rest_get::<Job>(&format!("/repos/{name}/actions/jobs/{job_id}"))
        .await?;
    run(client, full_name, job.run_id).await
}

pub async fn run(client: &Client, full_name: &str, run_id: u64) -> Result<RunInfo> {
    let name = checked_name(full_name)?;
    let (r, _) = client
        .rest_get::<Run>(&format!("/repos/{name}/actions/runs/{run_id}"))
        .await?;
    run_info(r)
}

/// Pages of 100 a rerun's lists read, at most: 1,000 jobs of a run, 1,000
/// runs of a commit. GitHub allows 256 jobs per matrix (NEX-127).
const MAX_PAGES: u32 = 10;

/// The list is longer than `MAX_PAGES`: a plan from part of it would look
/// complete, so the read fails (NEX-127).
fn too_many(client: &Client, what: &str) -> Error {
    Error::Host {
        host: client.host().to_string(),
        message: format!(
            "more than {} {what}; ngt does not read them all",
            MAX_PAGES * 100
        ),
    }
}

/// The names of the latest attempt's jobs that did not pass, from every
/// page: a failure can be on page two (NEX-127). A page that fails fails
/// the read.
pub async fn failed_jobs(client: &Client, full_name: &str, run_id: u64) -> Result<Vec<String>> {
    let name = checked_name(full_name)?;
    let mut failed = Vec::new();
    for page in 1..=MAX_PAGES {
        let (jobs, next) = client
            .rest_get::<Jobs>(&format!(
                "/repos/{name}/actions/runs/{run_id}/jobs?filter=latest&per_page=100&page={page}"
            ))
            .await?;
        failed.extend(
            jobs.jobs
                .into_iter()
                .filter(|j| did_not_pass(j.conclusion.as_deref()))
                .map(|j| j.name),
        );
        if !next {
            return Ok(failed);
        }
    }
    Err(too_many(client, "jobs in this run"))
}

/// The runs of one commit: by `head_sha`, never by branch (a fork PR's
/// branch name belongs to the fork). Every page, as `failed_jobs`.
pub async fn runs_for_head(
    client: &Client,
    full_name: &str,
    head_sha: &str,
) -> Result<Vec<RunInfo>> {
    let name = checked_name(full_name)?;
    if !crate::since::is_oid(head_sha) {
        return Err(Error::Internal(format!("`{head_sha}` is not a commit")));
    }
    let mut out = Vec::new();
    for page in 1..=MAX_PAGES {
        let (runs, next) = client
            .rest_get::<Runs>(&format!(
                "/repos/{name}/actions/runs?head_sha={head_sha}&per_page=100&page={page}"
            ))
            .await?;
        for r in runs.workflow_runs {
            out.push(run_info(r)?);
        }
        if !next {
            return Ok(out);
        }
    }
    Err(too_many(client, "workflow runs for this commit"))
}

/// Sent once: GitHub has no idempotency key (ADR 0019).
pub async fn rerun_failed(client: &Client, full_name: &str, run_id: u64) -> Result<()> {
    let name = checked_name(full_name)?;
    client
        .rest_post_once(
            &format!("/repos/{name}/actions/runs/{run_id}/rerun-failed-jobs"),
            &serde_json::json!({}),
        )
        .await
}

#[derive(Deserialize)]
struct AnnotationJson {
    path: Option<String>,
    start_line: Option<u32>,
    end_line: Option<u32>,
    annotation_level: Option<String>,
    title: Option<String>,
    message: Option<String>,
}

/// A check run's annotations (NEX-81), at most 50: Actions keeps at most
/// 10 errors and 10 warnings per step. A field GitHub leaves out is
/// empty or 0, which `Annotation::about_code` drops.
pub async fn check_annotations(
    client: &Client,
    full_name: &str,
    check_run_id: u64,
) -> Result<Vec<ngt_core::failures::Annotation>> {
    let name = checked_name(full_name)?;
    let (rows, _) = client
        .rest_get::<Vec<AnnotationJson>>(&format!(
            "/repos/{name}/check-runs/{check_run_id}/annotations?per_page=50"
        ))
        .await?;
    Ok(rows
        .into_iter()
        .map(|a| ngt_core::failures::Annotation {
            path: a.path.unwrap_or_default(),
            start_line: a.start_line.unwrap_or(0),
            end_line: a.end_line.or(a.start_line).unwrap_or(0),
            level: a.annotation_level.unwrap_or_default(),
            title: a.title.unwrap_or_default(),
            message: a.message.unwrap_or_default(),
        })
        .collect())
}
