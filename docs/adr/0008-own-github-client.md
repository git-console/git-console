# 0008. Own GitHub client on reqwest, with aws-lc-rs

Date: 2026-09-24
Status: Accepted. M1 uses GraphQL only (0013); ETag and Link handling wait for a REST endpoint. Amended 2026-09-27 (NEX-57), as built: REST now serves activity, PR files, Actions runs and compares (ETag and Link in use); one 16 MiB body cap for every answer, counted by chunk; no `X-GitHub-Api-Version` header yet (pinning it is NEX-63); a refused token stops automatic tries until `r` (ADR 0015) instead of re-reading it once. Amended 2026-09-29 (NEX-31): job logs, see the note at the end. Amended 2026-10-04 (NEX-154): two lanes, the user first. Amended 2026-10-09 (NEX-169): one request in flight per lane. Amended 2026-10-24 (NEX-220): the walk on screen first in the background lane. Amended 2026-10-26: rustls uses aws-lc-rs instead of ring, with post-quantum key exchange first. Amended 2026-11-08 (#419): tests mock GitHub with httpmock, not wiremock (ADR 0032). Amended 2026-11-08 (#459): the client keeps the GraphQL budget each answer names; prefetch leaves a tenth of it, see the note at the end. Amended 2026-11-24 (NEX-310): the first approval checks go first too. Amended 2026-12-30: ngt sets the order of the key exchange groups. Amended 2026-12-30 (#1009): up to three background requests at once, see the note at the end. Amended 2026-12-31 (#934): a ping finds a dead connection.

## Context
The sync design depends on raw response headers: ETags, rate-limit headers,
`retry-after`, `Link`. octocrab's typed API hides them. We need two REST
calls and a few GraphQL queries.

## Decision
- Write our own small client in a new crate `crates/github`. The host-neutral
  `Provider` trait lives in `crates/core`; `crates/github` implements it.
- Dependencies: `reqwest` 0.13 (`default-features = false`, features
  `rustls-no-provider`, `http2`, `gzip`, `json`, `system-proxy`), `rustls`
  with the `aws-lc-rs` provider (`ring` until 2026-10-26, see the
  amendment), `serde`, `serde_json`, `secrecy`. Test only: `wiremock`.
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
  5. Timeouts: 5 s connect, 15 s read, 30 s total. An open connection
     that is silent for 5 s while a request waits gets a ping, and is
     closed after 5 s with no answer (see the last amendment).
  6. Read the body with a cap (8 MiB REST, 1 MiB GraphQL); parse only the
     fields we need.
  7. Classify: 304 fresh; 401 re-read token once (reads only, #1020);
     403/429 per ADR 0007;
     5xx and network errors retried up to 3 times with backoff; GraphQL
     `errors` never overwrite good cached rows.

## Why
- reqwest is the common choice (Codex CLI, atuin, rootle) and gives us h2,
  pooling, gzip and safe cross-host redirect handling.
- ring over aws-lc-rs (superseded 2026-10-26, see the amendment),
  measured on the founder's Mac: 3.90 MB vs 5.34 MB binary, 15 s vs 25 s
  clean build. aws-lc-rs has a history of zigbuild and musl cross-build
  failures, and dist uses zigbuild. TLS speed does not matter at one
  request per second.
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
- Switching to aws-lc-rs later is a feature flag change if ever needed
  (done 2026-10-26).

## Amended 2026-11-25 (#775): a renamed repo
GitHub answers `/repos/{name}` with a 301 when the repo has another name
now. `Client::rest_get_repo` follows it once, and only to
`/repositories/{id}` below the host's own REST root: no other host gets
the token. Every other redirect stays an error.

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

NEX-310 (2026-11-24): the first 3 approval checks of that sync (10 heads
each) go first too. They start while the walk runs. On cli/cli they gave
the first rows their CI after 5 s in place of 32 s; page 3 came about
1.5 s later. Going first in all 6 was no faster. The later checks and
the file lists keep arrival order.

## Amended 2026-10-26: aws-lc-rs instead of ring
rustls now uses its aws-lc-rs provider, with the features `aws_lc_rs` and
`prefer-post-quantum`. `install_crypto_provider` in
`crates/github/src/client.rs` installs it. `deny.toml` no longer bans
`aws-lc-rs` and `aws-lc-sys`.

Why (facts checked on 2026-10-26):
- Post-quantum key exchange. Of the two built-in rustls providers, only
  aws-lc-rs has the hybrid group X25519MLKEM768. The ring provider has
  X25519, P-256 and P-384 only (rustls 0.23.46 source). The hybrid keeps
  recorded traffic safe from a future quantum computer and is still as
  strong as X25519 today.
  `prefer-post-quantum` puts it first: the first ClientHello carries its
  key share and an X25519 share. Without the feature, rustls lists it last
  and sends no share for it (rustls 0.23.22, 2025-01-30).
- It is the rustls default: aws-lc-rs since rustls 0.23.0 (2024-02-29),
  `prefer-post-quantum` since 0.23.27 (2025-05-05). Go's TLS offers
  X25519MLKEM768 by default since Go 1.24 (February 2025).
- The build tool reasons of 2026-09-24 no longer hold (the size and
  build time costs do; see below). aws-lc-sys needs no CMake on any
  target since aws-lc-rs 1.15.3 (2026-01-14), only a C compiler. Its
  bindings come pregenerated, so it needs no clang or bindgen; Go is for
  FIPS builds only. The `aws_lc_rs` feature of rustls
  turns on `prebuilt-nasm`, so Windows x86_64 needs no NASM. The zigbuild
  issue (aws/aws-lc-rs#931) closed on 2026-05-13, and our release does
  not use zigbuild: the last Release run (v0.0.1-rc.1, 2026-10-19) built
  both musl targets on native Ubuntu runners with `musl-tools`.
- getrandom 0.2 and windows-sys 0.52 came only through ring. They are no
  longer duplicates.

GitHub does not take X25519MLKEM768 yet. On 2026-10-26, api.github.com
and github.com refused a handshake that offered only that group (alert
40), and chose X25519 when both were offered. So today the change on the
wire is a ClientHello about 1.2 KB larger. A network device that cannot
read a ClientHello split over two TCP segments breaks such a handshake
(tldr.fail). Go clients have sent hellos of this size since Go 1.24.

Costs (measured 2026-10-26, release, Apple M3 Pro, 12 cores):
- Build time. rustls with its provider takes 20.5 s from clean, against
  8.8 s. The aws-lc-sys build script takes 13.1 s; ring took 2.6 s for
  its build script and 1.2 s for the library. A clean `ngt` build took
  119 s against 118 s (one run each), because aws-lc-sys builds next to
  the bundled SQLite and the final link (68 s) is the longest step. CPU
  time: 356 s against 321 s.
- Binary size: 20.14 MB against 18.70 MB (+1.44 MB, +7.7%).
- Crates in `ngt`'s normal and build tree: 230 against 226 on macOS,
  277 against 283 for all targets. New: aws-lc-rs, aws-lc-sys, cmake,
  dunce, fs_extra, jobserver. Gone: ring, getrandom 0.2 (and windows-sys
  0.52 with its target crates). New build scripts: aws-lc-rs and
  aws-lc-sys; ring's is gone. The licences are in the allow list.
- More C. AWS-LC is a large C and assembly library. aws-lc-sys had five
  advisories in 2026 (RUSTSEC-2026-0044 to -0048: X.509, PKCS7, CRL and
  AES-CCM). rustls uses none of those parts; rustls-webpki checks
  certificates. `cargo deny` reports such advisories all the same.
- Since aws-lc-rs 1.17.1 (2026-06-30), aws-lc-sys links a system AWS-LC
  when `OPENSSL_DIR`, `OPENSSL_LIB_DIR` or pkg-config points to one,
  instead of building its own copy. It rejects OpenSSL (seen here with
  Homebrew's OpenSSL 4), so it builds and links AWS-LC statically unless
  a build machine has a real AWS-LC install. `AWS_LC_SYS_USE_SYSTEM=0`
  turns the search off.
- Windows and both musl targets must pass the Platforms workflow's
  manual `portability=true` mode before merge (ADR 0009). It runs the
  Windows tests and builds both musl binaries with the release profile
  on native runners. Ordinary PR CI covers Linux x86_64 with glibc.
  macOS aarch64 was built and checked live (`ngt doctor --online`).

## Amended 2026-11-08 (#459): the shared GraphQL budget

Every tool on a token shares its 5,000 GraphQL points an hour: gh,
editors, other ngt processes. ngt read the budget only from a refused
request. The client now keeps the budget each answer names in its
`x-ratelimit-*` headers, for the `graphql` resource. Within one window
it keeps the lowest count, because the two lanes' answers can arrive
out of order; a later window replaces it.

The provider hands the budget to the session (`graphql_budget`). While
less than a tenth of the limit is left (500 of 5,000), prefetch waits
until the window ends. Reads in the user lane do not wait, and neither
does the section on screen. The tenth is about an hour of a busy
foreground session: a two-page section walk every 30 s and an open PR's
detail every 15 s are about 480 points an hour. An end more than an hour away is clock skew or a proxy and
holds nothing, as `MAX_WAIT_SECS` does for a refused request. Refused
requests keep their rules: `retry-after`, then the reset, then 60 s.

## Amended 2026-12-30: our own order of key exchange groups
`crypto_provider` in `crates/github/src/client.rs` names the groups:
X25519MLKEM768, X25519, P-256, P-384.

rustls 0.23.48 put P-384 before X25519 in its default list, and 0.23.49
sends key shares only for the first post-quantum and the first classical
group. On 2026-12-30, api.github.com and github.com took X25519 and
P-256 only. They refused X25519MLKEM768 alone and P-384 alone (alert 40).
With the default list, GitHub answered the first ClientHello with a
`HelloRetryRequest`: one more round trip on every new connection. With
X25519 first among the classical groups there is none
(`openssl s_client -msg` with both sets of key shares).

The test `the_first_hello_has_an_x25519_key_share` reads the ClientHello
that ngt sends. Check GitHub's groups again on a rustls update that
changes its defaults.

## Amended 2026-12-30 (#1009): up to three background requests at once
**Status: accepted by the founder on 2026-12-30. It changes the choice of
2026-10-09 (one request per lane).**

A first run was slow because each background request waited for the one
before it. GitHub took 800 s of answers for 12 busy public repos, and ngt
waited for them one by one.

The background lane now sends up to three requests at once, but only
while the last minute was light: less than 20 s of GraphQL response time
and less than 45 s in all, in both lanes, with the requests in flight.
After a busier minute it is serial, as before. After a rate limit it is
serial for ten minutes. The user lane does not change: one request, the
newest ask first. `min_gap` still holds between two starts.

Why these numbers:
- GitHub allows 100 requests at once, 60 s of GraphQL CPU time a minute
  and 90 s for all requests. It says to estimate CPU time by the response
  time. ngt opens the lane below a third of the first and half of the
  second.
- GitHub's best-practice page still says to send requests serially. Its
  own Octokit throttling plugin sends ten reads at a time. `gh status`
  and gh-dash read side by side too.
- Three, not ten: ngt runs all day, and other tools share the token.

Measured on 2026-12-30: an empty cache, 3 sections and 12 busy public
repos, on a busy Mac. Two runs of each build, in turn. Times in seconds
after the start.

| | One at a time | Up to three |
| --- | --- | --- |
| Every PR of the sections stored | 663, 638 | 155, 156 |
| First landing shown | 281, 262 | 88, 83 |
| Landings of all 12 repos stored | not within 900 | 330, 325 |

No request was refused in these runs. A third run of the old build lost
the network and does not count.

The world sync uses the room: it reads three repos at a time, and stores
the landings of every new repo before their runs, releases and sizes.

## Amended 2026-12-31 (#934): a ping finds a dead connection

All requests to a host share one HTTP/2 connection. A request that times
out does not end that connection, so the next one waits on it too. When a
laptop wakes up or changes its network, the open connection can be dead
with no word, while a new one would work. In a live check `gic` stayed on
such a connection for 15 minutes, until the check ended; every read and
every `r` timed out.
reqwest limits this on Linux only (`TCP_USER_TIMEOUT`, 30 s).

Every client now sends an HTTP/2 ping when a request waits and nothing came
for 5 s, and closes the connection when no answer comes in 5 s more. The
read then gets a new connection by its normal retry; a write is not sent
again, as before. No ping goes out while no request waits. Go's client and
Kubernetes had the same fault and the same fix (golang/go#39750,
kubernetes/kubernetes#87615).
