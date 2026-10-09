# 0024. Re-run failed jobs: a REST write in the three steps of 0019

Date: 2026-09-29
Status: Accepted 2026-09-29 by the founder (NEX-31: re-run failed jobs in
the TUI and the CLI, key `R`, the CLI re-runs every failed run of the PR).

## Context
A failing check is the most common reason a PR waits, and a flaky job is a
common reason it fails. GitHub re-runs a run's failed jobs with
`POST /repos/{o}/{r}/actions/runs/{id}/rerun-failed-jobs` (201). It is the
first REST write and the first write that is not a review. It is not
idempotent: a second POST starts a second attempt.

## Decision
A re-run uses the three steps of ADR 0019, with its own small types
(`ngt_core::rerun`) instead of the review write's:
1. **Prepare.** Two REST reads: the job (`/actions/jobs/{id}`) for its
   run, the run for its state, attempt and commit, and the run's
   latest-attempt jobs that did not pass. A run that has not ended, or
   has no failed job, is refused before anything is asked (since NEX-169
   the dialog is already open; the refusal closes it and says why).
2. **Confirm.** The dialog of ADR 0019: the workflow, the PR, the run and
   its attempt (1 → 2), the jobs, and a warning when the run is for an
   older commit than the PR's head. The default is No; only `y` sends.
3. **Send once.** `Client::rest_post_once` never retries. The session
   sends only the plan it prepared, for the same account, one write at a
   time (it shares the review writes' slot). Afterwards it reads the run:
   a higher attempt means the re-run started. GitHub shows the new attempt
   a moment after its 201 (seen live on the sandbox: the first read still
   said attempt 1), so it reads up to three times, a second apart; a 201
   without a visible attempt is "accepted". A lost answer is "may have
   started", never retried; a 403 names the permission (the `repo` scope,
   or Actions write for a fine-grained token). The PR is fetched again, and
   the outcome says if that failed (NEX-105).

## Why
- The review types carry a pending review, reviewers and a head for a
  review; forcing a re-run into them would give each a meaning it does
  not have.
- The attempt is the host's own proof. GitHub has no idempotency key, so a
  lost answer must not be sent again; the next read shows what happened.

## Consequences
- The CLI's `ngt ci rerun <pr>` (NEX-31, next) uses the same steps: without
  `--confirm` it prints what it would re-run and exits 6 (`refused_write`).
  Since NEX-45, `--confirm` takes the dry run's `plan_id` and sends only
  those runs at those attempts (exit 11 when they changed).
- A single job's re-run (`/actions/jobs/{id}/rerun`) can follow the same
  way when it is asked for.

## Amended 2026-10-09 (NEX-169): the dialog opens before prepare answers

As for review writes (ADR 0019, NEX-154), `R` opens the dialog in the
next frame with the PR's ref and "reading the run on GitHub…". `y`
sends nothing until the plan comes; the dialog then shows it, and `y`
sends. Esc, `n`, `q` or Enter cancel before the answer; a late answer
then opens nothing. A refusal closes the dialog and says why.
