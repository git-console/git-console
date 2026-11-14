# Section sync recovery through HTTP and the cache

Date: 2026-11-14. Baseline: `c82885f5`. This is the second of five
follow-ups approved in the conversation. The founder waived a Linear
issue for this work.

Report 56's live soak injected no faults. Separate client tests reject
bad answers, and session tests preserve data after a failed page. This
follow-up joins the real GitHub HTTP client, section sync and cache in
one bounded test. It adds no production behavior or dependency.

## What the test checks

`sync_recovery::failed_search_pages_preserve_rows_accounts_and_indexes_then_recover`
starts with a good section in one account and different content for
the same PR IDs in another account. Each fault uses its own cache.
The required PR fields come from the existing public detail fixture.
Head and CI facts remain unknown so the test covers section rows.

A later page fails with HTTP 403, HTTP 429, malformed JSON or a
request timeout. The first page had a replacement PR. A separate
connection fault closes a real accepted TCP socket before its reply.
That fault occurs on the first page. Retry waits are not timed here.

After each failure the test checks:

- The original PR rows and their read times stay equal.
- The last successful start and end times do not move.
- The stored error is visible and has the right error code.
- The other account's section and search results stay equal.
- Search finds the original text and no uncommitted replacement text.
- SQLite integrity and foreign keys are valid. FTS5 external-content
  integrity checks use `rank = 1`, which compares each index with its
  content. SQLite's ordinary integrity check alone does not do this.

A later complete successful read replaces section membership, clears
the error and makes the new text searchable. It leaves the other
account unchanged. Old PRs can remain in the cache outside a section;
removing section membership is not cache retention.

The test does not start the TUI or model release timings. The existing
session test `a_failed_page_keeps_the_rows_and_the_sync_state` covers
pages shown before a later failure: those valid host rows stay, no old
member is pruned, and no new successful sync is claimed. Existing
stored-rate-limit tests cover scheduling and holds across processes.
This follow-up does not claim a fault-injected long soak or a new
memory bound.

## Proof

A temporary mutation deletes section membership while recording a
failed sync. The matching recovery test must compile and fail on its
retained-row assertion. The saved source is restored after the probe.

Formatting, workspace Clippy with warnings denied and the complete
workspace suite passed. The prune mutation compiled, ran the matching
test and failed at the retained-row assertion. The restored test
passed all five fault cases and their recovery reads. These error
paths required no production change.
