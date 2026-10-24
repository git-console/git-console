# 0008. Own GitHub client on reqwest, with ring

Date: 2026-09-24
Status: Accepted. M1 uses GraphQL only (0013); ETag and Link handling wait for a REST endpoint. Amended 2026-09-27 (NEX-57), as built: REST now serves activity, PR files, Actions runs and compares (ETag and Link in use); one 16 MiB body cap for every answer, counted by chunk; no `X-GitHub-Api-Version` header yet (pinning it is NEX-63); a refused token stops automatic tries until `r` (ADR 0015) instead of re-reading it once. Amended 2026-09-29 (NEX-31): job logs, see the note at the end. Amended 2026-10-04 (NEX-154): two lanes, the user first. Amended 2026-10-09 (NEX-169): one request in flight per lane. Amended 2026-10-24 (NEX-220): the walk on screen first in the background lane.

## Context
The sync design depends on raw response headers: ETags, rate-limit headers,
`retry-after`, `Link`. octocrab's typed API hides them. We need two REST
calls and a few GraphQL queries.

## Decision
- Write our own small client in a new crate `crates/github`. The host-neutral
  `Provider` trait lives in `crates/core`; `crates/github` implements it.
- Dependencies: `reqwest` 0.13 (`default-features = false`, features
  `rustls-no-provider`, `http2`, `gzip`, `json`, `system-proxy`), `rustls`
  with the `ring` provider, `serde`, `serde_json`, `secrecy`. Test only:
  `wiremock`.
- GraphQL queries are hand-written `const` strings with serde structs. A test
  validates each query against a vendored copy of GitHub's schema.
- One pipeline for every request:
  1. Allow only https URLs on the configured host and API path.
  2. Headers: `User-Agent`, `Accept: application/vnd.github+json`,
     `X-GitHub-Api-Version` per host (`2026-03-10` for github.com,
     `2022-11-28` for GHES), `X-Github-Next-Global-ID: 1` on GraphQL,
     `Authorization` from a `SecretString`, marked sensitive.
  3. `If-None-Match` when the cache has an ETag for the exact URL.
  4. Wait for the per-host token bucket (serial, one in flight; one per
     lane since NEX-169, see the amendment) and `next_allowed_at`.
  5. Timeouts: 5 s connect, 15 s read, 30 s total.
  6. Read the body with a cap (8 MiB REST, 1 MiB GraphQL); parse only the
     fields we need.
  7. Classify: 304 fresh; 401 re-read token once; 403/429 per ADR 0007;
     5xx and network errors retried up to 3 times with backoff; GraphQL
     `errors` never overwrite good cached rows.

## Why
- reqwest is the common choice (Codex CLI, atuin, rootle) and gives us h2,
  pooling, gzip and safe cross-host redirect handling.
- ring over aws-lc-rs, measured on the founder's Mac: 3.90 MB vs 5.34 MB
  binary, 15 s vs 25 s clean build. aws-lc-rs has a history of zigbuild and
  musl cross-build failures, and dist uses zigbuild. TLS speed does not
  matter at one request per second.
- GitHub sends gzip but not brotli (measured), so only `gzip` is enabled.
- Deserializing only needed fields takes 0.33 ms for 100 PRs (measured).
  No faster JSON crate is needed.
- A separate crate keeps `core` free of host code and tests the trait
  boundary from day one.
- Codegen GraphQL crates add compile cost for a 1.55 MB schema; we have
  one to three queries.

Details: `docs/research/engineering/08-http-client.md`.

## Consequences
- The layout in the brief and AGENTS.md gains `crates/github`.
- Logs contain only method, host, path, status and duration. Never headers,
  bodies, query strings or raw reqwest error text.
- `cargo deny` in CI watches rustls, h2 and friends for advisories.
- Switching to aws-lc-rs later is a feature flag change if ever needed.

## Amended 2026-09-29 (NEX-31): job logs
GitHub answers a job-log request with a 302 to a signed link on its log
storage (Azure blobs, valid for 10 minutes). The client still follows no
redirect by itself. `Client::job_log` reads the `Location` and fetches it
with a second client that:
- never sends the token or GitHub's headers;
- reads only `https://*.blob.core.windows.net` or the account's own host;
- never logs the link or puts it in an error (its query string is a
  credential);
- reads a window (`Range`), the last 4 MiB of a bigger log.

Tested with a fake storage (no `Authorization`, an unknown host refused, an
expired link, a tail read) and live on cli/cli.

## Amended 2026-10-04 (NEX-154): two lanes, still serial
Requests stay serial: one in flight, `min_gap` between starts. The wait
for a turn is no longer first come, first served. A request the user
waits for (`ngt_core::provider::Lane::User`) goes before every waiting
background request; within a lane, arrival order holds. The order is
decided when the gate is free and the gap has passed, so a user request
that comes during the gap still goes first. A request dropped while it
waits leaves the queue.

The lane is a tokio task-local that core sets with `provider::as_user`
around the work the user waits for. The client reads it when it sends.
Before, a key behind a sync waited for every queued read: `d` took 2.0 to
2.3 s idle and 4.2 to 6.4 s just after a PR opened.

## Amended 2026-10-09 (NEX-169): one request in flight per lane
A user request no longer waits for the background request in flight. Each
lane is serial, with `min_gap` between its own starts; one user request
and one background request can be in flight at once, never more. Before,
a 25-PR search page (2 to 6 s) held every key: `d` 50 ms after opening a
PR took a median of 6.9 s, with user requests waiting up to 3.7 s. After:
4.5 s, waits up to 1.7 s (release, warm cache, cli/cli, 5 runs each).

GitHub's best-practice page says to send requests serially. Its limits
allow 100 concurrent requests (REST and GraphQL together), 2,000 GraphQL
points a minute, and 60 s of GraphQL CPU time per minute. Two at once stay
far below the first two. The CPU limit is the one to watch: a long walk
of slow search pages comes near it even when serial, and two lanes can
at most double the load. A rate limit holds the background schedule
(sections, the world sync, prefetch, the open PR's diff fetched ahead:
NEX-217); a request already in flight in the
other lane finishes, and user reads are not held, as before.

The founder chose this over smaller background pages, which cost about
2.5 times the points (NEX-169, 2026-10-09).

### Newest ask first in the user lane (NEX-169)
`provider::as_user` gives each ask a turn, and the gate starts the
waiting user request with the highest turn, then the first to come.
Work the user asks for now but that starts later (a queued colour job,
the detail of the PR just opened, a diff's Viewed marks) takes its turn
when the user acts (`provider::next_turn`, `as_user_at`), so it never
jumps ahead of a newer ask. A diff opened while the PR's detail is still
being read no longer takes turns with the detail's next reads: `d` 50 ms
after opening a PR, median 4.0 s to 3.6 s (5 runs each, measured after
the lane change); the diff waits for the request in flight.

## Amended 2026-10-24 (NEX-220): the walk on screen first in the background lane
The TUI shows each search page of a section's sync as it comes. A
background request that waited for the lane went between two pages in
arrival order: a 982 ms prefetch between pages 2 and 3 held the next
rows. The section's search now runs in `provider::as_walk`, and the gate
starts its next page before other waiting background requests (turn 1
against 0 in the background lane), for the first 3 pages (10 + 25 + 25
rows fill a screen) and only while the section is on screen
(`provider::Walk::end`). Then its pages take turns in arrival order: a
705-PR section's 28 pages (134 s) must not hold prefetch, the world sync
and `:next` back. The walk's later reads (waiting workflows,
file lists) and `ngt sync` keep arrival order. One walk runs at a time
in a session, so walks never take turns with each other.
