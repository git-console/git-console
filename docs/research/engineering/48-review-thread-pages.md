# Review threads past the first page

Date: 2026-11-07. Baseline: `f439df2c`. Issue #411 (review finding A2,
[review 42](42-system-review.md), [report 46](46-detail-snapshot-contract.md)).

## Result

The A2 concern does not reproduce. GitHub lists a PR's review threads
oldest first, by each thread's first comment. A thread only leaves the
first 100 if an older thread leaves GitHub's list: it was deleted, or
the reader lost access to it. Neither is a reason to keep the row (see
the issue's guidance). A new thread goes to the end of the list. It
never pushes a stored thread off the first page. No change to retention
or freshness is made.

The investigation found a different, larger gap. Because threads come
oldest first, ngt held only the oldest 100. On a long review, the open
discussion is in the newer threads. ngt said so: counts were floors and
merge readiness was "not known". But it did not show those threads.
This PR reads them. ADR 0017 had deferred paging "until a real PR needs
it", and kubernetes/kubernetes#140629 is that PR.

## Public-host evidence

Only public repositories were read. No host writes were made. Output
held IDs, counts, cursors and times, not comment text.

The PRs with more than 100 threads came from bounded searches
(`comments:>300` in rust-lang/rust, kubernetes/kubernetes, nodejs/node
and python/cpython, `comments:>100` in cli/cli). Every thread of six of
them was read page by page (`reviewThreads(first: 100, after:)`, with
each thread's first comment):

| PR | State | Threads | Comments | Null nodes | Order by first comment |
|---|---|---|---|---|---|
| nodejs/node#22712 | merged | 352 | 791 | 0 | ascending |
| kubernetes/kubernetes#139596 | merged | 327 | 642 | 0 | ascending |
| kubernetes/kubernetes#128010 | merged | 259 | 537 | 0 | ascending |
| nodejs/node#61478 | closed | 231 | 265 | 0 | ascending |
| python/cpython#137215 | merged | 201 | 539 | 0 | ascending |
| kubernetes/kubernetes#140629 | open | 183 | 764 | 0 | ascending |

Both creation time and comment database ID go up across every page.
The first 100 of the paged list equal what `reviewThreads(first: 100)`
returns, for each PR. The cursor GitHub returns names a time and an ID.
No thread in these PRs had more than 26 comments, so the limit of 50
comments per thread was not reached.

The open PR was read twice: 13:15:43Z and 13:32:18Z, with the same head
`c8872d17c7` and 183 threads. The first page held the same 100 IDs. It
had no activity between the two reads, so this only shows that the
first page stays the same while nothing changes. It does not prove what
happens when a thread is added. The ordering shown above is the stronger
evidence on that point.

kubernetes/kubernetes#140629 shows what was missing. 8 of its 62
unresolved threads were in the first 100, and 54 came after them.

## What changed

- `detail.graphql` reads its first page with `pageInfo`, using a
  `Threads` fragment that it shares with `detail::THREADS_PAGE`.
- `detail::more` reads the pages of checks (NEX-89) and then up to 9
  more pages of threads, by the PR's node ID and cursor. That makes
  1,000 threads at most. Each page is about 1 point.
- No page is read after the threads already read hold 2,500 comments.
  One page adds at most 5,000, so a detail holds at most 7,500 comments.
  Every PR in the table reads whole.
- A thread that a page repeats is added once. The total comes from the
  last page.
- A page that fails fails the read. The cache then keeps the threads it
  had, and never stores a first page alone where a whole read stood.
  This is the rule for failed reads in report 46.

## Speed

The PR view's first frame grows with the number of comments it holds.
These are release builds on an M3 Pro, with the frame budget tests in
`crates/tui/tests/frame_budget.rs`, each with the long description:

| Threads × comments | First frame | Worst key to frame |
|---|---|---|
| 100 × 50 (5,000) | 4.0 ms | 6.3 ms |
| 150 × 50 (7,500, the new limit) | 5.9–6.0 ms | 9.5 ms |
| 200 × 50 (10,000) | 7.7 ms | 11.9 ms |
| 1,000 × 10 (10,000) | 9.2 ms | 13.3 ms |
| 1,000 × 50 (50,000) | 37.6 ms | 57.1 ms, over budget |

That last row is why paging stops on comments, not only on pages. The
frame budget tests now build the view at 150 threads of 50 comments,
the most a detail can hold. Every budget test that uses this fixture
passes there. The Callgrind benchmarks keep their 100-thread fixture,
so their counts stay comparable with past runs.

## Limits

- The change to a first page under thread deletion was not observed on
  the host. Doing that would need host writes, which were not made.
- Pages are not one snapshot. A thread deleted between two page reads
  stays in that read, and the count is then above GitHub's total. The
  views treat a count above the total as whole. Merge readiness counts
  it only when the two are equal.
- Threads with more than 50 comments still show their first 50 and say
  so. None was found.
- The weekly fixture contract run for this change reported two
  unrelated shape changes, in `merged_search_cli.json` and
  `merged_cli_trunk.json` (`author.login`). They are not part of this
  change.
