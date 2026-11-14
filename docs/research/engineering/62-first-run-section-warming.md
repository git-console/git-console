# Bounded first-run section warming

Date: 2026-11-14. Baseline: `c82885f5`. Fifth follow-up approved in the
conversation. The founder waived a Linear issue.

## Evidence and scope

Report 52 shows that a section never visited has no cached rows. Only
its first visit starts the host search. The current account connection
first resolves the token, asks GitHub for its numeric owner, checks a
requested login, then opens that owner's cache. This boundary must stay.

The implemented improvement warms a small amount of useful content
after the visible section's load. It adds no render-path I/O and changes
no startup auth or ownership check. Combining viewer and search into a
bootstrap query would need a separate provider contract and error policy.
Running both on the same background lane would still serialize them.
This change does not claim faster time to the first active-section row.

## Behavior

A verified TUI session queues at most the first two other sections. Each
checks its cache. Rows or any stored sync attempt, including a known empty
result or failure, skip the extra host read. An unknown empty section
gets one page, at most 10 PRs. The provider's additive page limit keeps
`complete` and `read_all` false when a next cursor remains. Existing
bounded retries may reduce a page that the host stops for cost or time.

Work starts only after visible sync scheduling is known and while no
section, open detail, prefetch, feed or `:next` request runs. Focus,
backoff and the shared GraphQL reserve apply. A queue item is attempted
once; account changes and focus loss drop a running read. A visit to its
target drops it so the normal prioritized full walk can start.

Rows use the existing page transaction, which cannot prune or advance the
full-sync time. The UI therefore says not synced. Opening the section
shows the cached page first and starts a normal full read. An empty warm
page records no claim that the section is fully synced. A failure stores
the existing section error and keeps good data. Rate limits persist the
shared hold; account-wide and network failures stop the rest of the queue.

No dependency, schema, host write, process, new trust boundary or polling
interval is added. The account cache stays the storage boundary. Host
query results stay data, under existing client limits and text cleaning.
CLI and MCP do not request this optional work.

## Tests

- A session warms only two of three off-screen sections, stores only 10
  of 30 rows, claims no full sync, shows them first on a visit, then
  completes the normal 30-row walk.
- No search starts before the connection verifies the new account. Warm
  rows go to that account alone; the preloaded account stays unchanged.
- A rate limit records an error and backoff, and stops later warm pages.
- The reserve blocks warming; focus loss still blocks it after the budget
  resets. Returning resumes it.
- A section already known to be empty is not read again by the warmer.
- The real GitHub client stops at one page, marks the capped result
  incomplete and leaves the next page unread. An ordinary full search
  still reads it and reports completion.

## Proof and validation

Disabling the provider page cap compiles and fails the one-page test.
Disabling the budget reserve compiles and fails the reserve/focus test.
Removing the prior-sync check compiles and fails the known-empty test.
Saved sources were restored before validation. Workspace fmt, Clippy
with warnings denied and the full locked workspace suite pass. All 54
optimized frame gates pass without a changed limit.

An optimized TUI run used a fresh cache, an empty visible public section,
and off-screen `cli/cli` and `astral-sh/uv` sections. Each off-screen
section received ten rows and no full-sync time. All twenty rows matched
a separate GitHub query for identity, state, head, title and body. SQLite
integrity and foreign keys passed. The tmux session closed after the
check. No host text or screen was printed.

## Integration with main

After merging main `8048471f`, workspace fmt and Clippy with warnings
denied pass. The locked workspace run passes all data and session tests,
including 187 GitHub client tests. Two snapshots added by #555 still
expected the Life line from before #556. They now show the first person's
review after four days and the earlier bot review as a note. No production
render code changed. The full render rerun passes all 1,200 tests.

The startup timing gate failed with a 110 ms median against its unchanged
100 ms limit. A retry timed out before its first screen. A separate binary
from merged #551, without warming, also failed at a 900 ms median. Machine
load rose from about 46 to over 80 during these runs. Local wall time does
not establish the startup budget here. Fresh CI and dedicated speed checks
must pass on the updated PR head before merge.

The optimized frame run passed one of 55 checks; 54 exceeded their
unchanged limits. For example, list navigation measured 1.74 ms median
and 50.34 ms p99; the command bar measured 3.59 ms median and 64.00 ms
p99. Load was about 85. These failures span unchanged render paths.
Report 61 also records a separate main build exceeding a frame limit.
This run cannot establish the frame budget. The dedicated CI speed gate
remains required.
