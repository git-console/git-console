# System review: speed, accuracy, reliability and security

Date: 2026-11-03. Initial baseline: `8191f636`.
Self-review: after merging main `1b7e5a85` into this branch (`5b54edc5`).
Historical measurements below belong to the initial run, not the merged tree.
Crate paths below are relative to `crates/` unless written in full.
Scope: the seven-crate workspace, its critical data and interaction paths,
performance gates, security boundaries, and relevant peer tools.
The founder requested this review without a Linear issue.

## Follow-up status

The doctor correction landed in PR #390. MCP admission and read
cancellation landed in PR #394; see [report 43](43-mcp-work-limits.md).
The preview and routine schedule waits are addressed in
[report 44](44-preview-dispatch.md), with a held-reader regression.
Version-diff syntax cancellation is measured and addressed in
[report 45](45-colour-cancellation.md).
The partial-detail finding was rechecked in
[report 46](46-detail-snapshot-contract.md): failed reads and declared
windows are different cases; first-page review-thread loss remains unproved.
A later CI measurement failure is recorded in
[report 47](47-instruction-gate-diagnostics.md). The speed job now keeps
failed benchmark output for diagnosis.
[Report 48](48-review-thread-pages.md) closes the first-page question:
GitHub lists threads oldest first, so no stored thread leaves the first
page without leaving GitHub; the detail now reads threads past it.
The measurements and findings below describe the original review state.

## Tracked follow-ups

The founder requested GitHub issues for the remaining work on 2026-11-05:

- [#410: restore reliable instruction measurements](https://github.com/torbenlabs97/next-gen-tui/issues/410).
- [#411: establish a realistic thread-retention trigger](https://github.com/torbenlabs97/next-gen-tui/issues/411).
- [#412: measure selection through correct preview arrival](https://github.com/torbenlabs97/next-gen-tui/issues/412).
- [#413: run the combined recovery soak](https://github.com/torbenlabs97/next-gen-tui/issues/413).
- [#414: run matched peer navigation benchmarks](https://github.com/torbenlabs97/next-gen-tui/issues/414).

These issues separate confirmed failures from evidence gaps. Completed
fixes remain recorded in the follow-up reports above.

## Assessment

Keep the architecture. Rust, a local SQLite cache, background host work,
prepared display data, and one core for TUI, CLI and MCP remain a good fit.
There is no evidence here for a new database, UI framework or runtime.

The project has made substantial progress since [review 32](32-system-performance-and-reliability-review.md).
Input no longer waits for the update frame limit. The terminal tests now
check the selected PR, cover bursts, and exercise CPU load. Cache reads
have their own connection. The HTTP client gives user work a separate lane.
These are useful improvements with specific tests, not just design claims.

One accuracy defect is reproduced: the doctor can report a valid stack
change as cache drift. This review includes a small fix. A separate cache
contract probe shows that incomplete thread/comment snapshots can replace
stored rows. A realistic host sequence that loses previously visible rows
is not yet established. Resolve that evidence gap before choosing a fix;
retained rows must not be presented as freshly verified facts.

The most valuable performance work is now measurement of complete user
journeys under background activity. Use it to decide where cancellation
of obsolete work is worth adding.
A fast frame does not prove that the requested data arrived quickly.
No matched experiment in this review establishes a speed lead over peers.
Do not make that claim yet.

## Method and limits

This is a risk-based review of the critical paths. It is not a line-by-line
security certification. The review:

1. Read the handoff brief, crate guidance, prior review, refresh research,
   cache and CLI contracts, threat model, and CI definitions.
2. Traced terminal input through dispatch and drawing; followed session
   work into the provider and cache; inspected stale and partial writes.
3. Inspected HTTP limits, mutation handling, MCP dispatch and its pinned
   SDK, child-process handling, output cleaning, and release controls.
4. Ran the workspace tests, release speed suite, dependency audit and
   targeted accuracy probes. Results and limits are recorded below.
5. Synced a small public-only section in isolated config, cache and state
   directories, then compared stored rows with independent GitHub REST reads.
6. Consulted current upstream documentation and source. Peer timings were
   not inferred from language choice, stars or advertised benchmark numbers.

No private cache was read for this review. No host write was sent. The
public check used `cli/cli`, with `read_only = true`. A synthetic partial
snapshot is a cache contract probe; it is not proof that GitHub returned
that exact response in production. Local timing is on an Apple M3 Pro,
arm64 macOS. Linux instruction counts and Windows were not run here.

## Findings, ranked by value

P1 means a high-impact defect with a realistic, demonstrated trigger.
No finding here meets that bar. P2 means a bounded defect or an important
performance/reliability gap.
P3 means useful maintenance work after these items. Evidence strength is
separate from priority. IDs P1–P3 identify performance topics, not severity.

| ID | Priority | Finding | Evidence | Disposition |
|---|---|---|---|---|
| A1 | P2 | Doctor mistakes a stack change for cache drift | Existing comparison and a failing regression | Small fix included |
| A2 | P2 | Partial-detail retention contract is unresolved | Cache write path and a synthetic probe; no realistic host loss reproduced | Establish the trigger before choosing retention and freshness changes |
| P1 | P2 | A cached preview read holds the session dispatcher until it completes | Direct control-flow trace | Measure blocked-reader navigation before refactoring |
| P2 | P2 | Dropping a colour future does not stop its running CPU job | Core source and Tokio's contract | Add cooperative cancellation if the switching workload shows material wasted work |
| P3 | P2 | Current speed gates do not establish complete navigation or peer leadership | Test boundary review | Add a repeatable journey and peer benchmark |
| S1 | P2 | MCP has message/result caps, but no application admission bound or read cancellation | Pinned rmcp 3.7.0 and handler source | Measure a bounded burst; define overload and cancellation semantics |
| R1 | P2 | Long-session resource and failure-recovery evidence remains incomplete | Gate and coverage review | Run a fixed-duration soak with TUI and CLI together |
| D1 | P3 | The brief overstates competitors' blocking behavior | Current upstream sources | Corrected in the brief |

### A1. A valid stack change can produce a false drift warning

In `crates/core/src/verify.rs`, `compare_prs` uses an unchanged PR
`updated_at_ms` as evidence that differing fields indicate cache drift.
`pr_fields_that_differ` included the native stack's place. But the recorded
GitHub investigation in `crates/github/AGENTS.md` states that adding a PR
to a stack does not move `updatedAt`. The cache correctly stores these
facts by fetch time elsewhere. The doctor used a different rule.

Effect: a valid host-side stack change can trigger a drift warning and an
unnecessary `sync --full` recommendation. This does not corrupt the cache,
but it undermines the tool intended to verify accuracy.

The fix excludes stack comparisons from the timestamp-based drift check,
as it already excludes CI. The regression changes a known stack while
keeping the PR timestamp equal, and requires no drift. It still requires
a changed head to be reported. This narrows the doctor's claim; it does
not prove stack data is always correct. A future stack verifier needs its
own version or observation contract.

### A2. Snapshot replacement conflicts with partial-read retention

`github/src/detail.graphql` asks for the first 100 review threads and the
first 50 comments of each. `detail::to_record` accepts these bounded lists
and retains their host totals. In `core/src/cache/write.rs`,
`record_pr_detail` deletes all `review_threads` for the PR; cascading
foreign keys delete their comments. It then inserts only the received rows.
It does not gate replacement on `threads_total` or `comments_total`.

At the cache boundary, an accepted snapshot that omits a stored comment
removes it. An incomplete thread list has the same replacement behavior.
HTTP failures already avoid this write path. The probe below supplies one
comment with a total of two; the provider's `first: 50` limit does not by
itself explain that response. Growing an append-only list past the limit
also does not by itself prove loss of a previously stored row. The probe
proves replacement behavior, not a production data-loss sequence.

There is a contract conflict to resolve. The cache spec describes detail
as a replaceable snapshot, while the brief and root guidance say partial
reads never remove good rows. The current UI's totals can disclose that
only part of the list is shown, but disclosure does not preserve the lost
cache data or its searchable text if such a sequence occurs.

Do not fix this by blindly merging old rows and assigning them the new
snapshot's age. That would create false freshness and could retain a
resolved thread as unresolved. A focused fix should choose one of these
explicit contracts: retain historical rows with their own observation age,
or keep the prior complete snapshot while exposing the new partial result
as partial. Complete snapshots must still remove deleted comments.

Required tests: whole → partial → whole; partial comments inside a whole
thread list; stale fetch ordering; changed thread state; cache search;
merge readiness; CLI completeness and TUI ages. Use real response shapes,
then remove rows in a controlled fixture. No live occurrence rate was
established by this review.

### P1. Off-thread work can still delay the session dispatcher

`core/src/session/mod.rs` handles `Command::Preview` by awaiting
`send_preview`, which awaits `cache.get_pr`. The read builds the full PR
view, including Markdown and comment code blocks, on the cache reader.
While this branch awaits, the same session loop cannot receive a newer
preview or poll its other pending futures. The terminal loop remains live;
the delay is in delivery and cancellation, not frame drawing.

This is particularly relevant when holding `j` through large PRs. A single
cache read thread also means a long read can delay other reads even though
writes have a separate connection. The app coalesces pending commands and
checks selected IDs, which reduces stale display risk; those controls do
not interrupt a cache job that has started.

Before changing the dispatcher, measure selection → correct preview with
a held reader, large descriptions, and concurrent section sync. Count
superseded reads. If material, make preview a cancellable pending read,
like search, and reject late results by selected ID. Keep ordered local
state writes ordered. Do not turn every branch into an independent task.

### P2. Obsolete syntax work can keep consuming CPU

`core/src/syntax.rs::colour_lines` works line by line but has no
cancellation check. Session colour work runs through `spawn_blocking`.
Leaving a view can drop the awaiting future; it cannot abort a blocking
closure that has already started. Tokio documents this distinction and
recommends bounding CPU-heavy blocking work. [Tokio blocking tasks](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)

The existing 400-character line limit is valuable. It does not limit how
many short lines a job processes. The project already records multi-second
colour work for large blobs. This review did not measure a user-visible
stall caused by several abandoned colour jobs, so this is a specific
performance risk, not a reproduced freeze.

Test rapid switching among large files. Record active jobs, abandoned-job
CPU time, newest-request time and peak memory. If waste is material, pass
a generation/cancellation token and check it between lines, preserving
plain-text delivery before colour. Yazi's maintainer documents a similar
per-line ticket check. [Yazi performance design](https://github.com/sxyazi/yazi/issues/143)

### P3. Measure complete journeys, not only handlers and frames

Current gates are stronger than review 32 described. `Events::next`
prioritizes ready input, draws due frames without waiting for a runtime
timer, and keeps the 120 Hz limit for updates only. The PTY suite now
checks the selected item, including scrolling, and covers burst input,
first-frame input without a probe reply, and input under CPU load.
Do not reopen those fixed findings.

Important limits remain:

- Frame tests draw through an ANSI backend into a sink. They exclude the
  emulator's rendering and output backpressure.
- A PTY parser proves emitted terminal state, not when pixels become visible.
- Most view tests begin with prepared data. They do not measure selection
  through session scheduling, cache read, parsing, update and paint.
- Public host latency, empty-cache first use, and current-cache navigation
  need separate numbers. Combining them conceals the limiting stage.
- A small sample's reported p99 is often its maximum. It is useful as a
  gate, but not a precise estimate of a production tail distribution.

Keep the current gates. Add the journey protocol below. Do not increase
limits merely because a noisy run fails, or lower limits without defining
the machine, workload and expected result.

### S1. MCP bounds individual messages, but not admitted work

The earlier report's unbounded-input warning is partly obsolete. The
locked SDK is rmcp 3.7.0. Its stdio transport uses a 16 MiB line cap.
ngt caps ordinary results at 64 KiB and rejects oversized write bodies
before execution. It preserves send outcomes after mutation attempts.
These are useful controls and should remain.

However, rmcp's service loop spawns a handler for each admitted request.
`mcp/src/lib.rs::Server::call_tool` has no ngt admission limit and ignores
its `RequestContext`, including its cancellation token. Cache job channels
are unbounded, although abandoned queued reads are skipped. None of these
individual facts proves exhaustion under ordinary use. Together they mean
a result-size cap is not a process-memory or work limit.

Use a synthetic client to send a fixed burst of slow reads, cancel most,
and measure live handlers, queued cache work, threads and memory. Then
choose a small in-flight allowance or explicit overload response. An
unbounded queue behind a semaphore would not solve admission. Preserve
write outcome semantics: cancelling a response must not imply that a
possibly applied mutation did not happen. This is a local stdio service,
not an exposed network endpoint.

### R1. Extend and run the existing soak harness

`scripts/soak` already cycles through major views in tmux and records RSS,
CPU, wakeups, cache size and WAL size. It defaults to 60 minutes and uses
the authenticated account; built-in review-queue reads can include private
repos. This review did not run it. Reuse it where suitable, with a controlled
fixture for failure injection and checks of selected IDs and stored facts.
The missing evidence is a recorded combined run, not a missing soak tool.

Follow-up, 2026-11-04: the launch script cleared only four agent markers.
It left 13 markers that `cli::output::agent` also checks, including
`CODEX_THREAD_ID` and `CODEX_SANDBOX`. These select agent mode and prevent
TUI startup. The script now clears all 17 markers inside the tmux pane,
where it also covers values retained by an existing tmux server. This
changes only the local test launcher; normal CLI agent detection stays on.

A launch probe ran the complete old and new scripts in a separate tmux
server with all 17 markers set. It used zero cycles and a small executable
that recorded whether stdout was a terminal and which markers remained.
Both launches had a terminal. The old launch retained 13 markers; the new
launch retained none. This checks the shell and tmux launch boundary. It
does not test the real TUI, navigation, long-session resource use or failure
recovery. The combined 30-minute run below remains open.

Existing tests cover many local invariants. They do not replace a combined
run of repeated sync, navigation, search, prune, CLI reads and failed host
pages over a long session. Record process RSS, database and WAL sizes,
queue depth, request counts, stale ages, and selected stable IDs.

SQLite WAL allows readers and a writer to work concurrently, but long
readers can prevent a checkpoint from finishing. ngt has an in-process
checkpoint gate; another process is outside that gate. This is a reason
to measure checkpoint recovery, not evidence that the present cache grows
without bound. [SQLite WAL](https://sqlite.org/wal.html)

Run for 30 minutes on a fixed fixture, then stop writes and require work
and memory to settle. Inject one 429, timeout, malformed response, and
page failure. Compare canonical rows and freshness before and after each.
The expected result is retained good data, an explicit error, a respected
retry deadline, and recovery without a forced cache rebuild.

## Architecture and security assessment

| Area | Current strength | Boundary or next useful check |
|---|---|---|
| Shared core | CLI and TUI use core; MCP builds and runs CLI commands | Keep write validation and host semantics out of front-ends |
| Provider | Core owns the trait; GitHub implements it; binary composes them | A second host still needs capability and unknown-state contract tests |
| Cache | Stable keys, STRICT schema, transactions, reader/writer separation, stale-fetch guards | Audit each replacement path for completeness, not just section sync |
| Host scheduling | Separate user/background lanes and newest-user priority | Measure arrival-to-useful-data; API concurrency is not UI responsiveness |
| Navigation | Shared key maps, stable-ID selection, bounded lists, visible-row drawing | Validate Back, query and scroll state while updates arrive |
| HTTP | Checked endpoints, no tokened redirects, decoded-body cap, timeouts | Keep signed log download tokenless; test each new URL boundary |
| Writes | Plan/confirm/send, head binding, read-only provider guard, send once | Unknown outcomes must remain unknown; plan IDs are not human authorization |
| Host text | Terminal cleaning, hidden-code marks, untrusted output fields and fences | Labels guide agents; they do not enforce an agent's behavior |
| Local data | Account-scoped cache, Unix modes, retention and FTS erasure tests | Windows ACL and real device-loss protection remain outside proved coverage |
| Supply chain | Locked dependencies, SHA-pinned actions, cargo-deny, secret/workflow scans | Release provenance and public-repo protections remain launch work |

The session module is large and combines many schedules and view requests.
Its size raises review cost, but a rewrite is not justified. Prefer small
extractions around a measured queue or a repeated invariant. Keep stable
IDs, fetch times, completeness and account identity together at boundaries.

Do not add a new fuzzy matcher merely because its microbenchmark is fast.
First identify whether parsing, filtering, sorting, formatting, queueing,
output volume or terminal rendering dominates the actual slow interaction.
Likewise, do not replace SQLite to solve a long transaction or a poor query
plan. The existing mature-cache fixtures are the right starting point.

Recent prompt-injection research supports evaluating deterministic action
controls separately from text-level defenses. A June 2026 preprint tests
an out-of-band policy approach but explicitly limits its conclusions to
its model and attack setup. It does not establish that any agent interface
is safe. For ngt, retain default read-only MCP, bound actions to current
host facts, and treat all host text as data. Do not add an LLM sanitizer
on the critical path. [Adaptive evaluation, 2026](https://arxiv.org/abs/2606.26479)

GitHub recommends conditional reads and restrained request concurrency.
Authenticated 304 responses can save primary-limit budget. ngt already
uses these where supported; search and expensive GraphQL fields still
need measured budgets. Increasing polling frequency alone cannot guarantee
freshness when the host search index lags. [GitHub REST guidance](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api)

## Peer assessment

These are design comparisons, not measured rankings. Documentation was
checked on 2026-11-03. Default-branch revisions were recorded separately
below. A local Git browser and a Kubernetes browser do different work from
a cross-repository PR tool; compare interaction patterns, not raw startup
numbers across unequal tasks.

| Tool | Relevant evidence | What ngt should adopt or retain | Comparison limit |
|---|---|---|---|
| gh-dash | Saved GitHub sections, a preview pane, configurable fetch limits and refetch interval | Closest peer for queue → preview → detail; benchmark the same public PR set | Its polling interval is not input latency. [Configuration](https://www.gh-dash.dev/configuration/defaults/) |
| lazygit | Git refresh work runs on workers; model updates are queued on the UI thread | Keep I/O and model application separate; reject stale refresh results | Local git work differs from GitHub sync. [Refresh contract](https://github.com/jesseduffield/lazygit/blob/c9c0db40bd47894e95c4fdaab0f3eadb40edb55c/AGENTS.md) |
| gitui | Async git API and a published Linux-history benchmark | Keep interaction live during expensive work; publish reproducible workloads | Its historical benchmark is not a current ngt comparison. [README](https://github.com/gitui-org/gitui/blob/d7214eccb3cac52ce3f8d9ca18f218671821eeee/README.md) |
| k9s | Resource navigation, refresh controls, timeouts and read-only configuration | Use it as a benchmark for predictable context, filtering and drill-down | Kubernetes watch/poll semantics do not transfer directly to GitHub. [Configuration](https://k9scli.io/topics/config/) |
| Yazi | Chunked loading, preloading and discardable preview/highlighting work | Deliver useful rows early; stop work for a view the user left | File previews differ from remote PR facts. [Maintainer explanation](https://github.com/sxyazi/yazi/issues/143) |
| nucleo / Helix | Dedicated fuzzy matching; README explicitly limits its own benchmark claims | Study incremental search only if matching is the measured bottleneck | ngt's structured filters are not fuzzy scoring. [README](https://github.com/helix-editor/nucleo/blob/8c16d47cdfa9607d3e44df5f81c635c6f43c65ee/README.md) |
| Tig | Explicit manual, automatic and periodic refresh modes | Keep refresh behavior understandable and preserve view context | Local history and subprocess cost differ. [Configuration manual](https://jonas.github.io/tig/doc/tigrc.5.html) |
| rootle | A provider trait and external stdio adapters; offline full-path tests | Retain the provider boundary; test real adapters end to end when added | Protocol documentation is not evidence of faster rendering. [Provider protocol](https://rootle.dev/docs/provider-protocol.html) |

The differentiator should be **fast navigation with trustworthy facts**.
Background work is common among peers. The handoff brief's blanket claim
that existing tools block on network calls was unsupported and is removed.

Default-branch heads observed through the GitHub API:

| Repository | Revision |
|---|---|
| dlvhdr/gh-dash | `e6752f8f2cf10f650d4f6e136385ba70f57d11f1` |
| jesseduffield/lazygit | `c9c0db40bd47894e95c4fdaab0f3eadb40edb55c` |
| gitui-org/gitui | `d7214eccb3cac52ce3f8d9ca18f218671821eeee` |
| derailed/k9s | `2ea684ce8976d75d0302870c0117bb9a288424fa` |
| sxyazi/yazi | `606096f6af225d0d433d77fa77cff074bde63279` |
| helix-editor/nucleo | `8c16d47cdfa9607d3e44df5f81c635c6f43c65ee` |
| jonas/tig | `5a8fd507cd7e866833fa029fa7c7c098736a72c2` |

These revisions record the research date. Not every repository was fully
source-audited or built. rootle was assessed from its protocol documentation.

## Protocol for a defensible performance lead

Run the same machine, terminal, dimensions, font, theme and workload.
Record exact tool revisions and settings. Use 80×24 and 200×50, ASCII and
Unicode, then a real supported terminal directly and through tmux. Include
VS Code's terminal separately. Keep network and CPU conditions explicit.

| Scenario | End condition | Main measure |
|---|---|---|
| Warm cache startup | Correct cached queue painted and input accepted | Spawn → useful frame; first-key latency |
| Empty cache | First usable rows, then complete section with truthful age | First rows and full fetch separately |
| Navigate and preview | Selected stable ID and its matching preview | Key → correct preview; abandoned work |
| Filter and Back | Correct results, then restored selection and scroll | Key → correct state; state preservation |
| Diff open and switch | Correct revision's plain rows, then colour | Plain-text and colour times separately |
| Arrival under input | Expected selection survives new rows | p95/p99 input latency; wrong-row count |
| Failure and recovery | Old facts remain, error shown, later refresh succeeds | Time to error and recovery; zero false freshness |
| Long session | Idle resource use settles after work stops | RSS/WAL growth, CPU and request rate |

Use at least 30 launches and hundreds of interactions per navigation
scenario. Publish median, p95, p99, maximum, sample count and failures.
Interleave tools and variants to reduce load and thermal bias. Preserve
raw samples. Do not average away a wrong selection or false CI state.

The existing <100 ms cached-start and <16 ms input targets remain the
product goals. A proposed stronger internal target is to leave substantial
headroom within 16 ms for queueing and output, rather than let isolated
handlers consume the whole budget. Set a new numeric gate only after the
combined workload is stable. Network freshness gets a separate service
budget and visible stale/unknown states.

Start the peer run with gh-dash for the PR journey. Use lazygit/gitui/Tig
for shared local diff navigation only, and k9s/Yazi for interaction design
and loaded-input behavior. A feature a peer lacks is “not comparable”,
not an infinite latency that makes ngt win.

## Validation ledger

### Accuracy probes

The doctor regression ran against the unfixed comparison and failed:
`unknown_details_are_not_drift`, actual drift count **1**, expected **0**.
This was a compiled, executed test, not a build error or an empty filter.
The implementation change then removed only the unversioned stack check.

A temporary test in `core/src/cache/tests.rs` used the existing helpers:

```rust
#[tokio::test]
async fn review_probe_partial_detail_keeps_comments() {
    let dir = Dir::new("review-20261103-partial-comments");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let whole = detail(vec![], vec![thread("T_review_probe", false, &[91, 92])]);
    cache.record_pr_detail(100, whole).await.unwrap();
    let mut partial = detail(vec![], vec![thread("T_review_probe", false, &[91])]);
    partial.threads[0].comments_total = 2;
    cache.record_pr_detail(200, partial).await.unwrap();
    assert_eq!(stored(&cache).await.threads[0].comments.len(), 2);
}
```

`cargo test --locked -p ngt-core --lib review_probe_partial_detail_keeps_comments`
ran one test and failed: actual **1**, expected **2**. The probe was then
removed by restoring its saved source. It is reproduced here so the
retention follow-up can start from evidence without shipping a failing test.
It exercises the cache boundary, not an actual GitHub page failure.

### Public host reconciliation

The debug baseline ran `ngt pr list --section "Public review" --sync --json`
with an isolated section query `repo:cli/cli is:pr created:2026-10-20`.
It returned in **2.61 s** and stored **6 PRs in 1 repository**. This is one
network sample, not a latency distribution or release startup measurement.

Independent `gh api repos/cli/cli/pulls/<number>` reads checked the six
stored titles, states, draft flags and head OIDs. All six still had the
same update timestamp; all compared fields matched. SQLite `quick_check`
returned `ok`; `foreign_key_check` returned no rows. This verifies those
fields for this small public sample. It does not verify CI, stack changes,
private access loss, pagination failure or every derived view.

### Build and performance checks

The initial checks passed `cargo fmt --all`, workspace Clippy with all
targets and `-D warnings`, `cargo shear`, and `cargo deny --locked check`.
`cargo deny` reported duplicate-crate and unencountered-license warnings;
advisories, bans, licenses and sources passed. The targeted doctor test
passed after the fix. A later core-only run passed 815 tests, with 6 ignored.

`cargo test --workspace --locked --no-fail-fast` **did not pass**.
Its terminal binary passed 24 tests,
failed `a_burst_of_keys_reaches_the_screen_within_budget`, and ignored 4.
Burst p95 was **51.51 ms** against the **50 ms** debug gate. Other test
binaries passed, including 815 core tests and 687 render tests. The 43
frame-budget tests were ignored in debug mode. CPU-load input was also
ignored in debug mode; that run did not validate it.

`cargo test --release --locked -p ngt-tui -p ngt --test frame_budget
--test terminal -- --nocapture` requested both suites without
`--no-fail-fast`. Terminal
passed 24 tests, failed `a_key_right_after_a_frame_draws_at_once`, and ignored
4. The failure measured p95 **10.08 ms** against **6 ms**. Cargo then stopped:
**the release frame-budget suite did not run**. Passing terminal measurements
included burst p95 **4.73 ms**, CPU-load p95 **8.58 ms**,
first-key-without-probe **1.41 ms**, and cold-start median **21.35 ms**.

Neither timing run was isolated. Compilation and other worktree tests ran
on the same machine. Load is a confounder, not a proven explanation for
either failure. These runs do not establish a regression against main or
a clean performance gate. The original report incorrectly claimed that
all workspace tests passed and that release testing removed build load.
This self-review corrects both claims.

The failing 6 ms gate is valuable evidence. Do not weaken it in this review.
Repeat it on the pinned CI image and under a controlled process load. If it
remains reproducible, profile terminal output, PTY scheduling and the frame
predicate before changing the event loop. The product goal remains 16 ms;
the 6 ms test is a headroom guard.

The current worktree has no new dependency and no schema change. The only
code change is the doctor comparison rule. The partial-detail test was a
probe and is not part of the final tree.

### Checks after merging main

On merged source `5b54edc5`, the targeted doctor regression passed. The
render suite passed **693 tests**, with **1 ignored**. No new snapshots
were needed. Formatting and workspace Clippy with all targets and
`-D warnings` passed. `cargo test --workspace --locked --no-fail-fast`
then completed with exit 0: all executed tests passed, including 815 core
tests, 25 debug terminal tests and 693 render tests. Ignored tests remain
outside that result. Release speed tests were not rerun after the merge.
These checks do not erase the historical failures above.

## Self-review of this report

The doctor finding has the strongest evidence: a specific host timestamp
rule, a failing regression before the fix, and a passing regression after it.
The small fix remains justified after merging main. The cache replacement,
preview dispatch and MCP paths were checked again in the merged source.

The report is useful as a prioritized investigation plan, but it does not
complete every part of the requested performance assessment. No matched
peer run, controlled end-to-end latency study, long-session recovery run,
Linux instruction-count run or Windows validation was completed here.
The peer section is a source comparison; Codex CLI was not separately
assessed in this pass. The public reconciliation covers only six PRs and
five fields, not all data paths. Treat the architecture recommendation as
“no evidence to replace it”, not proof that all limits have been found.

The original validation summary overstated success. The corrected ledger
separates failures, ignored tests and suites that never started. A2 is now
P2 pending a realistic trigger. The soak recommendation now builds on the
existing script. The remaining performance and admission findings require
measurement before a code change. Do not use their priorities as proof of
production incidents, or this report as a release sign-off.

## Recommended order

1. Complete the required checks, then land the doctor correction and report.
2. Reproduce a realistic partial-detail loss sequence; then resolve its
   retention and freshness contract together.
3. Measure preview, diff switching and refresh arrival through the real
   session. Fix the largest observed delay; preserve selection and ages.
4. Define MCP admission and cancellation behavior with a bounded burst test.
5. Extend and run the existing soak harness for recovery, then run the
   matched gh-dash study.
6. Publish only the performance claims those results support.

No new dependency, architecture rewrite, polling increase or broad UI
redesign is proposed. The strongest next step is to extend the project's
existing evidence-driven approach across the full user journey.
