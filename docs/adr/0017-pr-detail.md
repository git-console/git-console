# 0017. PR detail: one query, stored as a snapshot

Date: 2026-09-25
Status: Accepted (NEX-26). Extends 0013 and 0015.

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
