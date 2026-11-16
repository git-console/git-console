# Large review-thread reads

Date: 2026-11-16. Base: `4ca781d0`. Issue: NEX-388.

## Question and result

The detail read of kubernetes/kubernetes#137050 took about 10 s and
returned 2.3 MB. Some reads failed with HTTP 502. Find which part is
slow and which part is large, and choose a smaller read.

The time and the size have different causes:

- **Time: the thread's own `startLine`.** GitHub computes it for each
  outdated thread. On the first 100 threads of #137050 (90 of them
  outdated) this one field took 6.5 to 9.3 s. The other thread fields
  took 0.7 s each. The detail query then took 8.3 to 10.8 s, and 2 of
  10 reads failed with HTTP 502 after about 11 s. The same query
  without `diffHunk` failed 3 of 3 times.
- **Size: `diffHunk` on every comment.** It was 2.04 MB of the
  2.29 MB answer (89%). It added little time: the comments with
  `diffHunk` took 1.7 to 2.2 s, the comment IDs alone 1.1 to 1.3 s.

ngt now asks for each comment's `startLine` and takes the first
comment's value as the thread's start line. It no longer asks for the
thread's `startLine`. The read of #137050 takes 3.1 s instead of
8.9 s, at the same cost (1 point). The size does not change.

GitHub's thread `startLine` was also wrong for threads whose range
moved. It kept the start from before the move. The first comment's
`startLine` is the start in the current diff. See "Which start line".

## Method

All reads used `gh api graphql --input` with ngt's own query text (the
`BY_NUMBER` detail query, `rateLimit { cost }` added). Only public
PRs. Variants were interleaved, 3 runs each; the tables give medians.
Times are wall time from this machine, with the network. `dryRun`
costs were checked first; each variant cost 1 point unless the table
says other.

## Which part is slow

kubernetes/kubernetes#137050, the first 100 of 158 threads, 318
comments. A query of `reviewThreads(first: 100)` with only the fields
named:

| Fields | Runs (ms) |
|---|---|
| `id` | 822, 775 |
| `id` and comment IDs | 1,279, 1,076 |
| `id` and full comments (with `diffHunk`) | 1,700, 2,151 |
| `id viewerCanResolve viewerCanUnresolve isResolved path` | 914, 804 |
| `id isOutdated line originalLine startLine diffSide` | 9,272, 6,405 |
| `id line` | 715, 701 |
| `id originalLine` | 759, 791 |
| `id isOutdated` | 685, 781 |
| `id diffSide` | 664, 914 |
| `id startLine` | 6,478, 9,346 |
| `id originalStartLine` | 803, 884 |
| `id startDiffSide` | 776, 815 |
| comments with `startLine line` | 1,126, 1,161 |

`startLine` by node IDs: 10 live threads took 0.5 to 0.7 s; 90
outdated threads took 8.3 to 8.9 s. The cost is per outdated thread.
On kubernetes#140629 (97 outdated threads) it added about 1.4 s.

## Before and after

The detail query (`BY_NUMBER`), medians of 3 interleaved runs:

| PR | Threads | Before (ms) | After (ms) | Bytes | Cost |
|---|---|---|---|---|---|
| kubernetes#137050 | 158 (100 read) | 8,937; HTTP 502 in 2 of 10 | 3,074 | 2.29 MB | 1 |
| kubernetes#140629 | 210 (100 read) | 5,906 | 4,699 | 3.81 MB | 1 |
| kubernetes#140084 | 165 (100 read) | 3,108 | 2,931 | 0.58 MB | 1 |
| microsoft/vscode#280236 | 111 (100 read) | 5,046 | 2,675 | 0.35 MB | 1 |
| cli/cli#14952 | 7 | 1,812 | 1,620 | 0.11 MB | 1 |
| astral-sh/uv#23082 | 18 | 1,973 | 1,467 | 0.08 MB | 1 |

The second thread page of #137050 (`THREADS_PAGE`, 58 threads):
2,510 ms before, 1,623 ms after (medians of 3). The whole read of
#137050 (detail and one thread page) goes from about 11.4 s, or a
failure, to about 4.7 s.

## Which start line

GitHub's two `startLine` fields differ. Over 425 threads of the six
PRs above:

| First comment's `startLine` against the thread's | Threads |
|---|---|
| Same | 357 |
| Comment `null`, thread equal to `line` (one line) | 48 |
| Comment `null`, thread another value | 5 |
| Both set, different | 5 |

The 10 that differ are threads whose lines moved. On cli/cli#14952
one thread is at lines 342 to 344 now and was at 219 to 221 when
written. The comment says `startLine: 342`; the thread says
`startLine: 219`, with `line: 344`. On kubernetes#140084 a one-line
thread at line 217, written at line 85, has the thread `startLine:
85`. The thread's value is the old start; the comment's value is the
start in the current diff. GitHub's REST review comments agree with
the comment's value (`start_line` `null` for one line).

`line` is `null` (outdated) does not mean `startLine` is `null`:
Project-Tick/MeshMC#9 has `line: null`, `startLine: 1` on the thread
and on the comment. `originalStartLine` and `startDiffSide` do not
tell which threads have a start line either.

## Options not chosen

- **Read the thread's `startLine` in a second request.** It keeps the
  old value, which is wrong for moved threads. It is as slow by node
  IDs: 50 threads took 2.7 to 4.1 s. For a PR with few threads it adds
  0.6 to 0.8 s and 1 point.
- **Ask `diffHunk` only for the first comment.** An alias
  `comments(first: 1) { nodes { diffHunk } }` cut #137050 from 2.29 MB
  to 0.86 MB, but it costs 2 points instead of 1 for every detail read,
  and it did not make the read faster (2.4 to 3.0 s with or without
  it). The views read only the first comment's hunk (the PR view shows
  its last 3 lines, `pr threads` its last 8), so a later change can
  stop storing the other hunks if their size becomes a problem.
- **Retry a timed-out read with a smaller page.** A 502 or 504 that
  comes after the client's 8 s limit is "the query took too long", and
  the client does not send it again: each timeout costs rate-limit
  points for an hour. The PR view shows "detail sync failed" and keeps
  the stored detail. With the thread `startLine` gone, the read stays
  far below the limit, so this path did not need a change.

## Conclusions

- Do not ask for `PullRequestReviewThread.startLine`. Take the first
  comment's `startLine`.
- Keep `diffHunk` on every comment for now: it is the size, not the
  time, and a smaller read costs a point more.
- A slow 502 stays a failed read that keeps the cache. A test that
  asks a query for the thread's `startLine` fails
  (`the_thread_page_never_asks_for_the_threads_start_line`).
