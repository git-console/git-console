# Preview dispatch under a busy cache reader

Date: 2026-11-04. Base: `f6e328d9`.
Follow-up to finding P1 in [the system review](42-system-review.md).
The founder requested this work without a dedicated Linear issue.

## Finding

The session awaited each preview read before accepting another command.
It also awaited a shared refresh-schedule read after each loop event.
Both reads use the single cache reader. A long read could therefore hold
new preview selections and unrelated commands behind work the user had
already left. The terminal could still paint, but the session could not
replace that work.

The regression holds the real cache reader with an explicit gate. After
an initial cached preview, it sends activity, two new preview selections,
and a doctor command that needs no cache in this test setup. The original
implementation cannot handle that command within one second. The gate opens before
assertion, so a failed test does not leave its cache thread blocked.
This is a controlled reproduction, not a measured production delay.

## Change

Preview reads now have one pending slot. A newer selection replaces the
old future. The cache already skips queued reads whose caller left; this
change lets it use that rule for previews. A read that already started
still finishes. The session checks the selected PR, account path and
cache owner/scopes before sending a result.

Routine refresh-schedule reads also have one pending slot. A local state
change replaces that read. A completed read keeps an earlier promised
wake, so another process's completed sync still reaches the list on time.
The timer still checks the current shared schedule before a host sync;
claiming a slot and checking rate limits remain unchanged.

Prefetch still sends the stored section before refreshing the preview.
No cache rows, ages, host requests, write rules or public fields change.
No dependency is added.

## Evidence and limits

The regression failed on the original code and passed with the change.
Two separate mutations restored the inline preview wait and the inline
schedule wait. Each compiled, ran the test and failed the same
assertion. The saved source was restored. Both parts of the fix are
therefore needed by this test.

All 228 session tests passed, including refresh cadence, account changes,
rate limits, the follower cache timer, write behavior and the randomized
cache model. Formatting and workspace Clippy with all targets and
warnings denied passed. The full locked workspace test run, with
`--no-fail-fast`, exited 0: all executed tests passed, including 816 core,
25 terminal, 21 MCP and 735 render tests. Ignored tests are not covered.
The 43 release frame tests were ignored in this debug run; release speed
gates still need CI. No live host write was sent.

This change does not make all session handlers independent of cache I/O.
Opening a PR, handling timer work and applying sync results still contain
ordered reads. It does not interrupt a running SQLite or Markdown job.
The test proves command dispatch and selection replacement under a held
reader. It does not prove a 16 ms end-to-end preview budget or a speed lead
over another tool. Large-description, concurrent-sync and matched peer
measurements remain separate work.
