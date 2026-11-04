# Detail snapshots: failed reads and bounded windows

Date: 2026-11-04. Baseline: `216b43f7`.
Follow-up to accuracy finding A2 in [review 42](42-system-review.md).
The founder requested this work without a Linear issue.

## Result

Do not use A2 alone to justify a retention rewrite. The original probe
proved that the cache replaces detail rows. It did not prove that a failed
host read removes them, or that an ordinary append displaces an earlier
review-thread comment from the provider's first page.

This investigation confirms a different, expected case: the conversation
is a rolling window of the last 50 comments. A comment can leave that
window without being deleted on GitHub. This is already explicit in the
cache spec and in the TUI. It is not evidence that review-thread retention
is broken. No production code or retention rule changes in this follow-up.

The general rule that partial reads never delete good data still needs
precise scope when applied to declared windows. This report does not grant
an exception to it or choose a new history-storage contract.

## Trace the three cases separately

1. **Failed detail read.** `GitHub::pr_detail` and `pr_by_number` use the
   strict `Client::graphql`, not `graphql_partial`. A response with GraphQL
   errors fails before detail conversion and storage. The session reports
   a failed detail read and retains its cached PR. An HTTP 200 status alone
   does not make a response successful.
2. **Bounded review-thread read.** `detail.graphql` asks for the first 100
   threads and first 50 comments per thread. The cache replaces the stored
   threads in one transaction and keeps host totals. This is the original
   A2 path. Appending at the end of a first-page list does not, by itself,
   demonstrate loss of a previously returned row. Ordering, visibility,
   nullable nodes, and real host omissions need evidence of their own.
3. **Bounded conversation read.** The same query asks for the last 50
   conversation comments. `conversation_json` holds that window, not a
   history archive. A newer snapshot replaces it; an older fetch cannot
   roll it back. The TUI says `the last 50 of 59 comments` when appropriate.
   Conversation text is not the review-comment FTS index, so do not extend
   the original claim about lost searchable review text to this field.

Canonical sources: [cache schema, rules 13 and 35](../../specs/cache-schema.md),
`crates/github/src/detail.graphql`, `crates/github/src/lib.rs`,
`crates/github/src/client.rs`, `crates/core/src/cache/write.rs`, and
`crates/tui/src/components/pr_detail.rs`.

GitHub documents that `first` and `last` select bounded pages. With `last`,
`before` moves to an older page. A page boundary is not proof of deletion.
[GitHub pagination guide](https://docs.github.com/en/graphql/guides/using-pagination-in-the-graphql-api)

## Public-host check

Only public repositories were queried. No host writes were made. Requests
asked for counts, stable IDs, cursors, and creation times, not comment
bodies or author names.

[cli/cli#9208](https://github.com/cli/cli/pull/9208) had 59 conversation
comments. A `comments(last: 51)` read supplied the newest comment's cursor.
Two reads then requested:

```graphql
latest: comments(last: 50) {
  totalCount
  nodes { databaseId createdAt }
}
prior: comments(last: 50, before: $newestCursor) {
  totalCount
  nodes { databaseId createdAt }
}
```

Each returned 50 IDs, with 49 in common. One ID leaves and one enters.
Both host totals remain 59: `before` changes the selected window, not the
host's current total. The `prior` response models an adjacent older
window. It is not a recording of a past production fetch, and this check
did not observe a new comment being posted between two reads.

The same PR had 29 threads, all returned. Six more public cli/cli PRs
were sampled: #10513, #12444, #8698, #10621, #13057, and #13541. Their
thread totals were 84, 64, 60, 58, 31, and 44; all were returned. None of
these seven answers had a thread with more comments than its returned
first 50. This small convenience sample establishes no absence rate and
does not exercise the 100-thread boundary.

## Cache and failure checks

A temporary test used the two real conversation-ID lists with synthetic
bodies and an isolated cache. It called the production
`Cache::record_pr_detail` at fetch times 200 and 300, then read the detail
back. Each read contained exactly the supplied window. A late write of
the older window at time 250 left the newer one intact. The test passed;
its temporary source was then restored. This is a cache-contract probe,
not a regression fix or a full provider-to-cache replay.

Existing checks were run for GraphQL errors despite a data payload,
resource-limit partial data, and a failed detail fetch retaining cached
state. Each of the three targeted tests passed (one test executed per
filter, no skips). These tests support the failure-path trace; they do not
prove that every error-free bounded host response is complete.

Workspace format, clippy with warnings denied, and `cargo test --workspace
--locked --no-fail-fast` also passed. Release-only timing tests were
ignored in this debug run. The final diff contains documentation only.

## Next useful evidence

Keep A2 open as an unproved retention concern. Before a code change,
reproduce a first-page review-thread transition that removes a previously
stored row without a confirmed deletion or intended access loss. Record
the IDs, totals, query, ordering, head, and fetch times. Then test the
current display, search index, and merge-readiness result against the host.

If retaining older conversation history is wanted, treat that as a separate
product decision. It needs a retention limit and per-record observation
state. Combining old rows with a new snapshot and assigning them its age
would overstate freshness. Replacing the current last-50 view with an old
complete snapshot would instead hide new comments. Neither is a safe
implicit fix for A2.
