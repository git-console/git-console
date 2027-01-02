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
   `vi`, in a 0600 temporary file that ngt deletes when the editor exits.
   The TUI keeps the text as a draft for that PR and write, so a write
   that fails opens the editor with it again.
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
  `plan_id` (the account since #645, the PR's head and what the write
  sends); `--confirm` takes it, and a changed plan sends nothing (exit
  11, `plan_stale`). The
  commands (`ngt pr approve` … `pr request-review`) and their `:` bar
  forms, which open this dialog, shipped with NEX-45.

## Amended 2026-10-04 (NEX-154): the dialog opens before prepare answers
The TUI draws the dialog in the frame after the key, from what the PR
view shows: the action, the PR, the head the user saw, and "checking the
head on GitHub". Step 1 runs meanwhile, in the user lane of the client
(ADR 0008). Until it answers, `y` sends nothing and the dialog says why.
- The head it reads must be the head the user saw. When it differs, the
  dialog says so and nothing can be sent from it; the user reads the PR
  again (`r`) and starts over. Before, it only warned.
- A refusal or a failed read replaces the dialog's text.
- A write that needs a text or a reviewer opens the editor or the choice
  only after step 1, as before.
The three steps stay: nothing is sent without a prepared write.

## Amended 2026-10-07 (NEX-167): merge, close, reopen, review from anyone
Founder decision NEX-163 (2026-10-04). The same three steps:
- **Merge** (`m`). Step 1 reads the PR's detail again, then the write
  context (1 point: state, `isMergeQueueEnabled`, `isInMergeQueue`,
  `autoMergeRequest`, `viewerCanEnableAutoMerge`, the repo's
  `autoMergeAllowed`, `viewerDefaultMergeMethod` and allowed methods).
  Core computes the merge line (NEX-79) from that read
  (`review::merge_how`). Only "ready" merges: `enqueuePullRequest` when
  the base has a queue, else `mergePullRequest` with the viewer's default
  method (or the first one allowed). One exception: blocked only by
  required checks that still run, with auto-merge allowed for the
  viewer, it is `enablePullRequestAutoMerge`. Only when ngt sees every
  blocker it can know (NEX-180): the base's rules and the checks read
  whole, the review known (GitHub's `null` decision counts only when no
  rule asks for an approval), and the threads when a rule asks for them.
  A draft is blocked, though GitHub says CLEAN or UNSTABLE for one (its
  `DRAFT` state is deprecated). Unknown, not read, queued,
  auto-merge already on, or any other blocker: refused with the merge
  line's words, nothing sent. Each mutation sends `expectedHeadOid` (the
  head step 1 read and the dialog shows); the plan ID names the way, the
  method and that head.
- **Close / reopen** (`x`): `closePullRequest`, `reopenPullRequest`.
  Refused before the question when the PR is closed already, open, or
  merged.
- **Request review from anyone** (`R`): past reviewers first, then the
  first 100 users the repo can assign (`assignableUsers`), without the
  viewer and the author. The CLI searches them for its login
  (`query: $login`).

Checked on github.com with a private sandbox repo on the Free plan
(2026-10-07, answers in `crates/github/tests/fixtures/write_sandbox_answers.json`):
- `mergePullRequest` with a wrong `expectedHeadOid`: UNPROCESSABLE "Head
  branch was modified. Review and try the merge again." On a merged PR:
  "Pull Request is not mergeable". A method the repo turned off: "Rebase
  merges are not allowed on this repository."
- `viewerDefaultMergeMethod` follows the allowed methods (SQUASH when
  only squash is on).
- `closePullRequest` on a closed PR and `reopenPullRequest` on an open
  one answer the PR with no error. Reopening a merged PR: "Could not open
  the pull request."
- `requestReviews` for the author, or for a user with no access, answers
  the PR with no error and requests nobody. So ngt offers only people the
  repo can assign.
- On the Free plan a private repo has no auto-merge (turning it on leaves
  `allow_auto_merge` false) and no merge queue; both mutations then fail
  with the host's words ("Auto merge is not allowed for this
  repository", "Merge queues are not enabled for …"). Their success
  answers were not seen live.
- The live CLI run: a dry run, `--confirm` merged (squash), a second dry
  run said "merged already"; a push after the dry run gave `plan_stale`
  (exit 11) and nothing was sent.

## Amended 2026-11-24 (NEX-297): Viewed marks, one question for many files
Founder decision D3 (2026-11-03). `V` in the diff marks files in memory
while the user reads; one dialog sends them when the diff leaves. The
same three steps:
- **Prepare** reads the PR's head (1 point). Another head than the one
  the user read: refused, nothing is sent. The dialog opens at once and
  names the files; `y` waits for the answer. New commits that show while
  it is open close it. Several diffs that leave at once are asked about
  one after another.
- **Confirm** asks once for all files of a PR. `n`, Esc, `q` and Enter
  keep the marks local; quitting sends nothing.
- **Send once**: one mutation with a field per file (`markFileAsViewed`,
  `unmarkFileAsViewed`), at most 50 files in a request, so 100 files do
  not take 100 seconds at one write a second. 50 is the batch of GitHub's
  own VS Code extension, which says that more risks a timeout
  (`BATCH_SIZE` in `pullRequestModel.ts`, read 2026-11-24); GitHub stops
  a request after 10 s. GitHub answers each field on its own (seen with
  an unknown node, 2026-11-24): a field with a value ran, whatever else
  failed. The mutation takes no expected head and no `commitOID`, so the
  head is read again before each request (1 point), and the answer's
  `headRefOid` tells that the PR moved in between; the rest is then not
  sent. Marking is idempotent, but a lost answer is still not sent again.
  The marks are read after every send that went out: a mark it shows is
  set; one it does not show leaves the outcome (a lost answer stays "not
  known", and waits for the next leave with what was not sent).

A refused file keeps its old mark and says why, file by file. The
success answer was not seen live: no test writes to a real repo.

## Amended 2026-11-25 (NEX-441): an approve asks for the marks too
Doc 73, founder 2026-11-24: one dialog that names both writes. An approve
of the commit the marks are for lists them in its question. `y` sends the
approve alone. When GitHub confirmed it, the marks of that question are
prepared (the head is read again) and sent once, with no second question.
A refused approve, a lost answer or a moved head sends no mark; they wait
for the diff's next leave, and the report names both writes. No key sends
the approve alone: the dialog stays a yes or a no. Where the marks do not
fit on the screen, the dialog is the approve's alone.

`y` in the dialog of any write (a review write, a merge, a re-run, the
Viewed marks, Triage's send) waits for a frame that showed all of the
question after the check, and does not arm on a screen too small for it.
All of it, except the end of a long text the user wrote or chose (also a
saved reply, or a text staged before): a review's text shows its first
rows, up to 8, fewer on a short screen, Triage's comment its first 3, and
the dialog says how many more lines there are. For a saved or staged text
that is weaker: the user may not have read it lately. Triage's list scrolls
under the count of writes, the account and the age of the read; `y` waits
until each of its rows was on the screen, wrapped as it is now. `k` and `d`
act on a changed issue only while all of it is on the screen, and after `k`
its rows wait for a frame that shows them as kept. A question of the app waits while the view under it has a dialog
open or takes typed keys, and what covers a view leaves its dialog not
armed. In every write's dialog `y` and `Y` send, `n`, `q`, Esc, Enter and
Ctrl-C close, and no other key closes it, but Triage's `d`, which drops
the decision and ends the question.
An update is drawn at the frame limit, a key is taken at once: a `y`
between them approved a text nobody saw.

## Amended 2026-12-30 (#1021): a command's plan goes out once

A PR comment does not move the PR's head, so its plan ID stayed good after
the send, and GitHub has no idempotency key. A command (also over `ngt
mcp`) now stores the plan ID before it sends, in the account's
`sent-plans/` file, and refuses the same ID again. Three choices:

- **Stored before the send, not after.** A crash or a lost answer leaves
  "it may have happened", and the plan does not go again. This is what
  Stripe's idempotency keys do on the server's side.
- **The same write can go again on purpose.** Its next dry run has another
  ID and says when it was sent before. We do not refuse it: people post
  "ping" twice.
- **A plan has no end by time.** It ends when the head moves, the issue
  changes or it was sent. A person may confirm the next morning.

The hash stays FNV-1a. SHA-256 needs a new direct dependency, and helps
only someone who approves an ID without reading the text.

## Amended 2027-01-02: comments on lines of the diff

Founder, 2027-01-02. It takes back the decision of 2026-09-25 that new line
comments belong in the browser: a reviewer reads the diff here, and every
comment sent them away from it. The same three steps.

- **In the diff**, `J` and `K` choose lines with a cursor, and `c` comments
  on them. Shift and a move extend a choice in every editor, so there is no
  mode key to learn. **In the shell and over MCP**, `pr comment` takes
  `--path`, `--line N[-M]` and `--side`.
- **Prepare** finds the lines in the PR's own diff at the head it read, and
  refuses a line the diff does not show. **Confirm** shows the file, the
  lines and up to 4 lines of their code. **Send** is one mutation:
  `addPullRequestReview` with the event COMMENT, the commit and one thread.
  GitHub sends it whole or not at all.
- With a review pending on GitHub, the thread joins it
  (`addPullRequestReviewThread`) and stays hidden until that review is
  submitted; the question says so. That mutation takes no commit, so the
  session reads the head and the pending review again after `y`. It sends
  nothing when one of them changed.

Checked on github.com with a private sandbox repo (2027-01-02):
- It takes an unchanged line by either side's number, a range across hunks,
  and a range from a removed to an added line or back. A line outside the diff:
  "Line could not be resolved", and no empty review stays behind. A range
  that ends before it starts: "Start position could not be resolved".
- A second review while one is pending: "User can only have one pending
  review per pull request".
- `addPullRequestReviewThread` counts lines at the PR's head now, also when
  the review was started on an older commit. A line outside the diff answers
  `thread: null` with no error: gic reports that as a failure.

Not built: to start a review and submit it from gic. A comment goes out at
once, or joins a review that GitHub's page started.
