# Skip repeated section row updates

Date: 2026-11-14. Baseline: `95144ade`. Fourth follow-up approved in the
conversation. The founder waived a Linear issue.

## Evidence and change

Search stores each page early with `record_section_page`. On success,
`record_section_fetch` stores the full result again, then records completion
and prunes members. Both writes use the same fetch start time. An audit
trigger counted 18 repeated row updates for two already stored PRs. The
existing body and title FTS triggers already skip equal text; this change
does not claim to remove duplicate FTS writes.

SQL guards now skip updates whose assigned values already match. They
compare effective retained values, including known CI when a later answer
has none. They use null-safe comparisons. A new read time takes the short
branch. Changed facts at the same time still store. Helper writes for body,
stack, size, mergeability and read mark still run independently.

The existing ordering rules, transactions, logical result counts,
completion and pruning stay in place. There is no new schema, dependency,
receipt or timestamp-only shortcut. All host pages are still read. The
current 30-second freshness target stays in place for every section row.
The change adds no host write, process or trust boundary. Bound parameters
still carry host text as data. Account cache boundaries do not change.

## Measurements

The ignored integration probe in `crates/core/tests/section_write_probe.rs`
runs alone with `cargo test --profile bench -p ngt-core --test
section_write_probe -- --ignored --nocapture`. It stores 2,000 PRs, with
20 pages of 100, then completes the full result. Rows include a description
of about 2 KB, CI, size, mergeability, stack state and read mark. A fresh
fetch time is used each round. Setup is outside the timed phases.

Before and after binaries used separate target directories and the same
probe. Their checksums differ. Both used the optimized bench profile on
macOS ARM64, Rust 1.99.1. Six processes per build ran in alternating order,
with seven rounds each. [The numeric samples](63-section-cache-writes.json)
include checksums, all 84 rounds and process CPU times.

| Phase | Before median | After median |
| --- | ---: | ---: |
| Store all pages | 53.975 ms | 52.735 ms |
| Finish full result | 52.828 ms | 23.892 ms |
| Both phases | 107.910 ms | 82.420 ms |
| Process CPU, including setup and cleanup | 1.117 s | 0.918 s |

Final storage took about 55% less time; both phases took about 24% less.
Every paired process used less CPU after the change. Page storage showed
no measured regression. Do not treat the small page difference as a speed
claim. The shared machine had other builds, and wall times varied, most
in the first pair. These figures describe this fixture, not network sync
latency or a guaranteed production gain. They do not measure WAL bytes.
Earlier debug-profile probes varied too much to guide the choice. The
optimized result supports keeping the narrow SQL guards.

## Accuracy proof

The first regression audits updates after storing two pages, then completes
the same fetch with absent CI. It checks zero repeated row updates, retained
CI and body, correct membership pruning, and the final sync time. A later
full read must advance the stored PR, CI and member times. The old code
compiles and fails this test with 18 updates instead of zero.

The second regression changes host facts at the same fetch time. Title,
body, CI, size, read mark and mergeability must all store. A probe that
skips equal fetch times compiles and fails it. Saved sources were restored
after both probes. The wider suite also checks partial reads, failures,
ordering, account isolation and cache integrity.

## Validation

Workspace fmt and Clippy with warnings denied pass. The full locked
workspace run passes all cache, session, provider and render suites. One
CLI fixture failed before cache access: its fake `gh` did not write a PID
before the two-second auth timeout. That fixture passes alone, and the full
CLI target passes on rerun (108 tests). No production timeout or gate changed.

An optimized TUI used fresh scratch directories and one public section
with 11 `cli/cli` PRs. All 11 stored identities, states, draft flags, heads,
sizes, titles and bodies matched a separate GitHub GraphQL read. Known CI
states matched too. The section recorded complete success. SQLite integrity
and foreign-key checks passed. No screen or host text was printed.
A second full sync advanced the success time, retained all 11 members,
and matched a fresh host read again. The scratch TUI was then closed.

The optimized frame run passed 52 of 55 tests. Scoped feeds, the Next
preview and unchanged preview refresh exceeded the 16 ms p99 gate, with
medians of 1.2–3.0 ms. Both preview cases passed exact isolated reruns
(10.838 ms and 1.565 ms p99). Scoped feeds still failed: the Activity filter
had 17.504 ms p99. A saved pre-optimization prefetch build also failed that
same case at 22.970 ms p99, with both medians below 0.6 ms. These render
fixtures do not execute the changed SQL. This proves a timing failure also
exists without this cache change; it does not prove a clean local frame
suite. No gate was raised. The PR keeps the speed label for CI validation.


## Review after integration

After #563 and #564 merged, this branch integrated the current `main`.
Workspace format, Clippy with warnings denied, and the full locked workspace
suite pass. This run includes 1,146 core tests, 109 CLI tests and 1,233 render
tests. All 55 optimized frame-budget tests pass in one run. No limit changed.
The SQL guards and the two regression tests remain scoped to this change.
