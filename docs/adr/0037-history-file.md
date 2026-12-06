# 0037. A history file that outlives the cache

Date: 2026-11-24
Status: Accepted 2026-11-24 by the founder (NEX-440). The schema details
are the plan; the build amends them here.

## Context
"CI here usually takes 12 minutes" needs past landings. The cache keeps
30 days and a rebuild empties it. GitHub does not give all of it back: a
re-run replaces the first attempt's times in our rows, and workflow runs
expire. Measured on synthetic rows: one numeric row per landing is 74
bytes; 50 repos for a year are 13 MB. Daily roll-ups were not smaller,
and they fix the questions in advance.

## Decision
- **First, in the cache:** a run keeps its first attempt's start and end
  when ngt saw them; unknown when ngt first saw a later attempt. Nothing
  overwrites them.
  Built in schema step 98 (`workflow_runs.first_started_ms`,
  `first_ended_ms`, `first_conclusion`; `cache-schema.md` rule 98): the
  conclusion is kept too, so a cancelled or failed first attempt is never
  read as a green one.
- **`history.db`**, one per account, in the state directory (0600, WAL).
  It holds one row per landing (repo ID, time, PR number, author kind, CI
  outcome and its scope, first-attempt times, queue time, attempts,
  release and revert times, gone, the rule's version), red spans, and
  which hours were read. **No titles, logins, branch names or tag names.**
- **Writes:** after a landed sync, and once a day before the cache prunes;
  idempotent upserts keyed on stable IDs. A row stays open for 31 days
  for re-runs, reverts and releases, then it is sealed.
- **Gaps are data.** An hour that was not read is unknown, never zero.
- **Retention:** 400 days. `ngt stats forget` removes the file.
- It migrates forward only. An older ngt that finds a newer file reads
  and writes nothing in it, and says so; it never rebuilds it.
- It has its own connection and thread. Its failure never delays or
  stales a view: the number is "not read".
- Only repos the account can see now are shown. No query crosses
  accounts.
- Numbers from it carry their count, window, source and rule
  (`core::stats::Measure`), and two rules are never compared.

## As built (2026-12-05, NEX-440 slice 6)

The spec is `docs/specs/history.md`. What the build changed or settled:
- **Path:** `<state dir>/stats/<host>-<user ID>/history.db`, the folder
  named by the account's stable ID.
- **One row per landed commit**, keyed by (repo ID, commit ID), as the
  landed feed has them: a push of five commits is five rows, the four
  inside it with `ci_of = push_tip`. The commit ID is the stable key;
  it adds about 40 bytes a row.
- **CI outcome and its scope:** `ci` is the feed's word (newest
  attempts, all checks); `ci_of` says whose CI it is (`own` or
  `push_tip`); `first` is attempt 1 of its own push runs by #663's rule
  (`main_ci_time::FirstAttempts`, one rule for both). Attempt 1 is final
  once green, failed, cancelled or skipped.
- **Red spans are not rows.** They follow from the landings' `ci` in
  order; a span stored apart could contradict them. A reader builds
  them, and a span across an hour not read is not known.
- **Hours read:** NEX-262's rule over the landed feed's window, stored as
  spans of whole hours. The window's first hour and the newest are never
  written.
- **Writes:** the file's own thread reads the cache on its own read-only
  connection. After a landed sync nothing waits; before the daily prune,
  the prune waits for it and prunes even when it failed. The daily write
  seals and deletes old rows also when no repo has a landed sync, and
  makes no file for an account with none. Dropping the cache waits for
  nothing; a one-shot process waits up to 3 s when it ends for the
  writes queued (`history_file::flush`), so a command's sync is kept.
  A write waits at most 5 s for another ngt.
- **Only what was read:** a row's CI and first attempt are as of the
  write (`ci_at`, `timing_at`); a commit with no push run of its own
  gets no green or failed. When the feed's row limit cuts it, the hours
  before its oldest commit's hour are not written as read.
- **Older ngt:** it checks the version before any pragma, so a newer
  file stays byte for byte; doctor warns.
- **The first reader** (NEX-440, 2026-12-05): main CI's usual time,
  when the cache's 30 days hold under 20 green first attempts. It reads
  one repo's rows of the last 90 days in the newest span of hours read
  whole, up to the first row of another rule, read-only and with no
  lock wait, off the cache's threads; a view waits at most 200 ms in
  all. A file it cannot read leaves the cache's
  answer, marked `history_not_read`. The running checks of a PR (#875)
  do not read it: its rows hold no PR-head checks.
- **`ngt stats forget`** (founder 2026-12-05): every account's file by
  default, `--account` for one; a preview without `--confirm` (exit 6).
  The doctor line gives counts only (founder 2026-12-05).

## Alternatives
- Longer retention of raw rows: about 7 MB per repo and year, with titles
  and logins.
- Reading on demand: points, time-outs on busy repos, nothing offline,
  and first attempts still lost.
- Keeping rows in the cache over a rebuild: an older build drops tables
  it does not know.

## Consequences
- A threat-model entry: private repo IDs, PR numbers and times stay on
  disk for 400 days.
- A doctor line, `ngt stats forget`, and a spec page with the rules.
- "Usual" needs some weeks of use. Before that the line is not shown.
