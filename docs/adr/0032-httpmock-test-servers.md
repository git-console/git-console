# 0032. httpmock for the test servers

Date: 2026-11-08
Status: Accepted 2026-11-08. The founder asked for httpmock in #419; this
ADR records the swap and what it changed in how tests are written.

## Context
The GitHub client's tests (`crates/github/tests/client.rs`, the stack
tests in `crates/github/src/lib.rs`) and the preview latency harness
(`crates/ngt/tests/preview_latency.rs`) ran against wiremock 0.6 (ADRs
0008 and 0011). wiremock's last release is 0.6.5 (2025-08-24); research
13 called it "stagnant but dev-only" in September 2026. httpmock 0.9.0
(2026-10-20, five releases in the year before) has what the tests need:
a pool of local servers, matchers on method, path, headers, query
parameters and partial JSON bodies, `up_to_n_times`, delays, custom
matchers and dynamic responders.

## Decision
Depend on `httpmock` 0.9 as a dev-dependency of `crates/github` and
`crates/ngt`, with `default-features = false`: the `cookies` default adds
the `headers` crate, and nothing here reads cookies. wiremock is gone.

How tests are written now:
- A mock is `server.mock_async(|when, then| { when…; then…; }).await`.
  The test keeps the handle and asserts it: `assert_async().await` for
  "asked once", `assert_calls_async(n).await` for a count. wiremock
  verified `.expect(n)` when the server dropped; httpmock verifies
  nothing by itself, so every count the old tests had is an explicit
  assert now. A mock that `reset_async` deleted cannot be asserted:
  assert before the reset.
- The tests run on a tokio current-thread runtime: use the `_async`
  variants.
- The first mock created that matches a request answers it, as in
  wiremock. `with_priority` has no counterpart; create mocks in priority
  order.
- An answer that several mocks or cases share is an `Answer`
  (`Box<dyn Fn(Then) -> Then>`, built with `answer(|then| …)` in
  `client.rs`) and applied with `then.and(answer)`. It carries a delay,
  which a plain `HttpMockResponse` cannot. A dynamic answer is
  `then.respond_with(|req| …)` with an `HttpMockResponse`.
- httpmock keeps no readable request history. What a test read from
  wiremock's `received_requests` is a matcher now (`header_missing`,
  `header_exists`, `header_matches`, or a sentinel mock asserted at 0
  calls), or a `respond_with` closure records it.
- A request no mock matches gets a 404 with a JSON body ("Request did
  not match any route or mock"); wiremock's was empty. No test depended
  on it.

What it adds to the dev build (`Cargo.lock`): `httpmock`, `path-tree`,
`bstr`, `futures-timer`, and a second `similar` (3.x next to our 2.x;
`multiple-versions` is `warn` in `deny.toml`). Gone: `wiremock`,
`deadpool`, `deadpool-runtime`, `num_cpus`, `hermit-abi`, and the second
`base64`. `assert-json-diff`, `hyper`, `hyper-util`, `http-body-util`,
`regex` and `form_urlencoded` were in the lock already. MIT. Nothing
reaches the shipped binary. `cargo deny check`: advisories, bans,
licences and sources ok; `cargo shear`: no issues.

## Why
- The founder's call (#419).
- Maintained: 0.8.0 (2025-09-25) to 0.9.0 (2026-10-20), against one
  wiremock release since 2024. About 6.8 million downloads in 90 days.
- One pool of local servers (25 by default, `HTTPMOCK_MAX_SERVERS`)
  serves every test; each test takes one and gives it back.
- mockito 1.7, the fallback research 13 named, has no partial JSON
  matcher and no dynamic responder; the client tests use both.

## Consequences
- 257 mounts in `client.rs` became 254 `mock_async` calls (one loop
  makes five mocks; one sentinel mock is new). The matchers, answers,
  delays and `up_to_n_times` are the same, counted by kind before and
  after. 141 explicit asserts replace 122 `expect`s; the extra ones
  stand for the request-history checks.
- The pool caps concurrent servers at 25. A test holds at most two, and
  `cargo test` runs one test per CPU, so no test waits for a server on
  a machine with up to 12 CPUs. A bigger machine sets
  `HTTPMOCK_MAX_SERVERS`.
- A new test that wants to know what the client sent writes a matcher
  or records in a `respond_with` closure, as
  `blobs::every_blob_shape_maps_and_oids_go_as_variables` does.
