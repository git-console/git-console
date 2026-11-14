# 0017. PR detail: one query, stored as a snapshot

Date: 2026-09-25
Status: Accepted (NEX-26). Extends 0013 and 0015. Amended 2026-11-08 (#465): the refresh is 15 s, see the note at the end.

## Context
The PR view needs checks, reviews and review threads with their code. Each
is a nested GraphQL connection, and we feared nested connections would
multiply the point cost of a refresh.

Measured on 2026-09-25 with `rateLimit(dryRun: true)`: one query with 100
checks, 100 threads and 50 comments per thread costs 1 point. GraphQL cost
counts connection requests (101 here) divided by 100, not nodes.

## Decision
- One GraphQL query per PR (`crates/github/src/detail.graphql`), by the PR's
  node ID. The PR's own fields go through the search mapping, so the list and
  the view read a PR the same way. Checks must belong to the head commit, or
  the fetch fails and is retried.
- The cache stores the answer as a snapshot (schema step 3): one fetch
  replaces the PR's checks and threads in one transaction; a fetch that
  started before the stored one never replaces it. Totals from the host are
  stored, so a cut list says so.
- Check status and conclusion are stored verbatim. `core::checks` maps the
  values it knows; a new value shows as "unknown" with its raw text, instead
  of failing the fetch or guessing.
- Refresh: on open if the stored detail is older than 30 s; every 30 s while
  the PR is on screen and the user is here; paused while away; stopped when
  the view closes. A rate limit shares the section backoff. A PR that is gone
  (`not_found`) is not asked for again.

## Why
- One call, about 1 point: 120 points per hour while a PR stays open.
- Snapshots keep the view consistent: no mix of two moments.
- Verbatim values follow the data rule: show what the host said, or say we
  do not know.

## Consequences
- Up to 100 checks, 100 threads and 50 comments per thread; beyond that the
  view says "showing N of M". Paging comes when a real PR needs it.
- Update 2026-11-07 (#411): checks page since NEX-89. Threads page now:
  open kubernetes/kubernetes#140629 had 183 threads, and 54 of its 62
  unresolved ones were after the first 100 (GitHub lists threads oldest
  first). The detail reads up to 9 more pages (1,000 threads), and no
  page after threads that hold 2,500 comments, so the view holds at
  most 7,500 comments; its frame budget is measured there. Each page
  is about 1 point. A page that fails fails the read: the stored
  snapshot stays. 50 comments per thread stay the limit.
- Review comments are stored, ready for full-text search (NEX-32).

## Amended 2026-11-08 (#465): refresh every 15 s

The refresh rule above says 30 s. ADR 0015's amendment of 2026-10-29
made it 15 s (the founder asked for faster focused updates), and this
ADR was not updated then. The rule as built
(`DETAIL_FOCUSED`, `crates/core/src/session/schedule.rs`):

- On open, the detail is read in the user lane when the stored one is
  older than 15 s. Otherwise it is read once it is 15 s old.
- While the PR is on screen and the user is here, it is read every
  15 s in the background lane: about 1 point each, so about 240 points
  an hour while a PR stays open. It pauses while away and stops when
  the view closes.
- `r` reads it at once, in the user lane.
- GitHub's merge state `UNKNOWN` is read again after 5 s, at most 3
  times in a row (`merge::RETRY`, `merge::RETRIES`).
- Prefetch (NEX-94) reads details ahead of an open, for the rows near
  the cursor. It waits until the cursor rests, and it leaves a tenth of
  the token's GraphQL budget (report 52; ADR 0008's amendment for
  #459). A prefetched detail younger than 15 s opens without a read.
  Landed and Activity name their PRs by repo and number (NEX-381): a
  PR the cache does not hold is read by number, with its detail, in
  the same query `find` uses, in the background lane. It goes alone and
  ends a batch of stored details (#551), so the rows keep their order.
  Enter on a PR the
  prefetch reads drops that read and reads it in the user lane; the
  prefetch skips a PR that Enter or the preview reads, and passes over
  the open PR, also when it is wanted by number. When the cursor moves
  onto a PR the prefetch reads, with the preview on, the read goes on and
  answers the preview; the preview reads the PR itself only if that read
  fails.

The other rules above stand.
