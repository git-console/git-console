# Narrow reads after a PR fetch

Date: 2026-11-13. Baseline: `c82885f5`. This is the first of five
follow-ups approved in the conversation. The founder waived a Linear
issue for this work.

## Cause and change

A preview fetched from the host called `fetch_by_number`. That helper
stored the complete host answer, then read a full `PrView`. The caller
converted it to `PrPreview`. Find also used the full view, then kept
only its summary. Cached Find took the same full read.

Those reads loaded data the caller did not use: the full file list,
overlap, comparisons, landing history and parsed comment code. An
error in one of those reads could fail an otherwise valid Find or
preview. Report 57 removed this work from cached previews. This
change covers the host fetch and Find paths.

The shared fetch now returns the stored stable ID. Each caller reads
its result from the account's cache. Find uses one SQL statement with
the list columns and no body. The preview uses its existing read
transaction with the description and complete detail. The full view
keeps all its reads and errors. No unknown field receives a default.

The fetch stores the complete host answer before either read. It
keeps the user request lane, selection guards and account-path guard.
No dependency, schema, host request, trust boundary, child process,
CLI field or write permission changes.

## Evidence

`find_and_fetched_previews_skip_full_view_reads` runs the session and
cache. Each PR has a stored viewer review and head. The test makes the
full view's comparison table unavailable. A full PR read fails. Cached
Find, host-fetched Find and a host-fetched preview must still work.
The returned preview must equal the stored preview, including its
failed check. The test restores the table before the session quits.

`summary_reads_skip_bodies_and_detail` first compares the narrow
summary with a full read. It then makes body and check tables
unavailable. The summary must stay equal. Missing PRs and a different
host must return no row.

The session probe restores each extra full read separately, then runs
the matching test. Each probe must compile and fail at its own result:
cached Find, fetched Find and fetched preview. Saved source is restored
after every probe. This checks that each path avoids the unused work.

These are work and correctness checks. No latency gain is claimed.
Report 57 found no reliable general latency gain on a fixture without
stored full file lists.

## Validation

- Formatting and workspace Clippy with warnings denied passed.
- The workspace suite passed: 3,004 tests, no failures; 69 ignored.
- All 54 optimized frame checks passed. No limit changed.
- All three session mutations compiled and failed at their own result.
  Replacing the summary API with a full read also compiled and failed
  `summary_reads_skip_bodies_and_detail`. Saved source was restored.
- An optimized binary ran in tmux with scratch cache, state and config
  directories and a public `cli/cli` section. Find fetched an absent
  `cli/cli#14837`. Its stored state, head, comment count, title and body
  matched a separate `gh api` read. Cached Find opened the same PR.
  No screen or host text was printed, and a script replaced the browser.

The live check covers Find and the shared host fetch. The session
regression covers the fetched preview result and its complete detail.
