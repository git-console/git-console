# 0019. Review writes: prepare, confirm, send once

Date: 2026-09-25
Status: Accepted 2026-09-25 by the founder (NEX-37: sandbox tests, gh-dash
keys, `vi` fallback, grammar later with the CLI).

## Context
The first writes to the host: approve, request changes, comment, reply,
resolve, re-request review, draft and ready. A reviewer acts on what ngt
shows; a write that goes out by accident, twice, or on a commit the user
did not see is worse than no write.

## Decision
Every write has three steps (`ngt_core::review`):
1. **Prepare.** One GraphQL read (about 1 point): the head commit, whether
   the viewer wrote the PR, the viewer's pending review, the reviewers.
   Refusals that need no question (your own PR, already a draft) end here.
2. **Confirm.** The front-end shows the action, the PR, the head commit and
   what else happens (a pending review is submitted; a reply joins it). The
   default is No; only `y` sends. A text comes from `$VISUAL`, `$EDITOR` or
   `vi`, in a 0600 temporary file; it is kept if the write fails.
3. **Send once.** `Client::mutate` never retries. The session sends only a
   write it prepared, for the same account, one at a time. After every
   attempt the PR is fetched again; the view shows what the host says.
   If that fetch fails, the outcome says so and the PR on screen is from
   before the write; it is never called fresh (NEX-105). A write step the
   session's queue refuses was not sent; the flow ends and says so.

Reviews name the commit the user saw (`commitOID`). With a pending review,
it is submitted (`submitPullRequestReview`) instead of adding a second one.

## Why
Checked on github.com with a sandbox repo (2026-09-25): a second review
while one is pending fails; a reply while one is pending joins it and stays
hidden; `convertPullRequestToDraft` on a draft answers `null` with no
error; your own PR cannot be approved. GitHub has no idempotency key, so a
retry after a timeout could apply a write twice: a lost answer is reported
as unknown, never retried.

## Consequences
- One write at a time. A second key press while one runs sends nothing.
- The CLI and `:` bar commands for writes (`--confirm`, dry-run) come with
  the CLI work; they reuse these three steps. NEX-45: the dry run prints a
  `plan_id` (the PR's head and what the write sends); `--confirm` takes
  it, and a changed plan sends nothing (exit 11, `plan_stale`). The
  commands (`ngt pr approve` … `pr request-review`) and their `:` bar
  forms, which open this dialog, shipped with NEX-45.
