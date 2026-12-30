# System review: speed, accuracy, reliability and security

Date: 2026-10-23. Baseline: `7406e64` on `origin/main`.

## Assessment

Keep the current architecture. A cache-backed Rust application, separate
read and write connections, background host work, and one command grammar
are sound choices for this product. A rewrite, new runtime, or new database
is not supported by the evidence from this review.

The project has strong internal speed and correctness gates. It has **not
yet proved a performance lead over competing tools**. Its timing tests
cover warm-cache startup, settled list navigation and many bounded views.
They do not cover the whole path from input to display under realistic
background load. The largest near-term gain is to close that gap, then
optimize the slow paths that the measurements identify.

This review found a client-text logging leak and two small reliability defects suitable for correction:
a child process can block while ngt writes stdin, before its timeout loop;
and an xray follow-up can hide a cache read error. It also found a startup
input delay and gaps in the performance and resource-limit evidence.
Findings below distinguish defects, measurement gaps, and design limits.

## Scope and method

The review followed these paths:

| Area | Code and evidence inspected | Result |
|---|---|---|
| Startup and input | `ngt/src/session.rs`, `tui/src/lib.rs`, `event.rs`, `terminal.rs`, real-binary terminal tests | Fast painting is separate from input readiness |
| Rendering and navigation | Component key maps, list/diff/PR view paths, frame budgets, instruction benchmarks | Visible-row rendering and prepared data are strong; burst and arrival timing need more proof |
| Cache and sync | `core/src/cache/{mod,read,write,schema}.rs`, session and schedule, model tests | Transactions, completeness, stable IDs and stale-fetch rejection are well established |
| Host API | GitHub client, auth, partial GraphQL handling, fixture and failure tests | Bounded reads, distinct mutation path, rate-limit handling and contract checks |
| Writes and agents | Plan/confirm/send, provider guard, CLI records, MCP transport and dispatch | Shared semantics; MCP input/resource limits need separate assessment |
| Security | Child processes, text cleaning, URLs, credentials, file modes, threat model, CI audits | Multiple useful boundaries; child stdin timeout defect found |
| Architecture and delivery | Crate dependencies, ADRs, canonical specs, workflows, release profile | No reason to change the stack; handoff brief had stale implementation descriptions |
| Other tools | Pinned source from gitui, lazygit, gh-dash and k9s; tig and nucleo documentation | Useful design comparisons, not a current speed ranking |

Local source paths in this report are under `crates/` unless stated
otherwise. Findings refer to the baseline; line numbers can move after fixes.
This is a focused system review, not a proof of absence of defects or a
line-by-line audit of every function. No production cache was changed.
No private repository content was copied into this report. Live host-to-cache
reconciliation and a real-emulator comparison were not run; do not infer
those results from fixture tests.

## Findings and priorities

Priority 1 means a material reliability or accuracy problem. Priority 2
means a bounded defect or an evidence gap that matters before a speed
claim. Priority 3 means a follow-up after the higher priorities.

| ID | Priority | Finding | Evidence | Action |
|---|---|---|---|---|
| R1 | 1 | A child that does not read stdin bypasses the timeout | Runtime reproduction and `core/src/child.rs` | Corrected with concurrent stdin delivery and a regression test |
| R2 | 1 | Xray follow-up hides cache failures | `core/src/session/mod.rs`, `xray_followup` | Corrected to report the failure; regression makes a required cache table unavailable |
| R3 | 2 | A painted startup screen can wait on the terminal probe before handling a key | Measured with a no-reply PTY probe: 230–250 ms in debug | Corrected by handing stdin back at the first key; release PTY regression passes |
| R4 | 2 | Speed gates exclude important queueing and output delays | Test harness inspection | Extend the real-loop benchmark matrix below |
| R5 | 2 | MCP output bounds do not bound incoming requests or total work | Transport and handler inspection | Measure and define request size and in-flight work limits |
| R6 | 2 | No matched competitor timing study supports a speed-lead claim | Current tests and upstream evidence | Run the comparison protocol below before making that claim |
| R7 | 3 | Long-session memory, WAL growth and first-fresh-data latency lack a consolidated baseline | Coverage review | Add a repeatable local soak and record resource slopes |
| R8 | 3 | Handoff brief describes an older cache and MCP implementation | ADR 0029, MCP implementation and CLI spec | Corrected in the brief |
| R9 | 1 | MCP dependency logs can contain client-supplied private text | Real-binary cancellation-notification reproduction | Disable unsafe dependency logs and exclude arbitrary rejected tool names |
| R10 | 1 | MCP result-size refusal can hide an already-sent write outcome | Code path from send to result cap | Preserve sent/unknown outcome; add a cross-CLI/MCP plan regression |
| R11 | 2 | GHE.com auth errors recommend a token variable the resolver does not use | Auth resolver and remediation test | Corrected to recommend `GH_TOKEN` for cloud tenancies |

### R1. Child input can block before timeout enforcement

`child::run` originally called `stdin.write_all` before it entered the
loop that checks elapsed time and shutdown. Clipboard input can contain
100,000 bytes. A clipboard process that stops reading can fill the pipe;
ngt then cannot reach its kill/reap logic. This is a real failure mode for
an unavailable or stalled clipboard service, not an unbounded-input theory.

An isolated harness using the unchanged source sent 100,000 bytes to
`/bin/sleep 2` with a 100 ms limit. It returned after about 2,006 ms with
`BrokenPipe`, rather than returning `TimedOut` at the limit.

The correction moves stdin delivery to its own thread. The caller keeps
ownership of timeout, shutdown, kill and reap. It waits for the input result
only within the remaining time. This uses the existing standard-library
process model and adds no dependency. The regression must fail against the
old implementation and pass against the correction. It uses a finite child
so a failed test cannot hang the suite forever.

This does not promise control over arbitrary descendants of a trusted
helper. The helper is chosen by the local user; the existing output reader
already has this distinction. Do not join a pipe worker indefinitely after
a timeout.

### R2. Xray follow-up must distinguish no work from a failed read

The original `xray_followup` used `.await.ok()??` and `.await.ok()?` for
cache reads. These expressions convert a cache error into no follow-up.
A replaced cache, corruption or disk error can therefore stop refresh
without an error update or a log entry. The normal `open_xray` path already
reports errors, so the two paths disagree.

The fix returns and handles the error, emits the existing xray failure
update, and logs only `Error::log_text()`. A regression makes the commit-list table unavailable before the follow-up
read and requires the failure to reach the tree without a host commit fetch.
The test checks behavior, not just the presence of a match branch.

### R3. First paint is not interactive readiness

The terminal probe has a 250 ms deadline (`tui/src/terminal.rs`,
`PROBE_WAIT` and `read_probe`). Until it finishes, the normal event stream
is disabled. Keys read by the probe are saved, then replayed. A terminal
that does not reply can therefore show the cached list but delay a key
for the remaining probe interval.

The current key-latency test waits 500 ms before measuring. It cannot
catch this delay. The existing replay test proves that the key is kept;
it does not establish that the key acts within 16 ms.

A temporary real-binary PTY probe withheld replies, waited for the cached
list, sent `j` at once, and required selection to move to the next row. Five
debug-build samples were 235.838, 230.103, 249.571, 239.433 and 240.572 ms.
This confirms the startup input delay; these are not release render times.
The follow-up below records the fix and its permanent regression. The
late-reply guard can still hold a possible Escape prefix for 100 ms. Do not
remove the guard or start two readers:
late OSC replies and crossterm's shared input lock already caused real bugs.
A solution must preserve reply filtering and one owner of terminal input.

### R3 follow-up: first-frame input handoff

2026-10-29. The probe now returns as soon as it reads a complete key.
The TUI applies its answer, replays the key and starts one crossterm event
stream. Without input, the terminal still has the full 250 ms to answer.
A possible late background answer still goes through the existing guard.
The release PTY regression
`a_key_after_the_first_frame_is_ready_without_probe_reply` checks the
16 ms budget; the old path measured about 247 ms and failed. The fixed
path measured 0.706 ms in the local macOS release run. All 23 release
terminal tests passed. Cached startup was 15.2 ms median and 16.0 ms p95;
normal key to frame was 2.75 ms median and 4.31 ms p95. With 24 busy
threads, key to frame was 1.40 ms median, 6.81 ms p95 and 13.88 ms maximum.
These are local gates, not a matched timing comparison with k9s.

### R4. Measure the complete interaction

The existing gates measure different boundaries:

| Gate | What is measured | Limit of the evidence |
|---|---|---|
| Startup, `ngt/tests/terminal.rs` | Spawn to cached list, 30 starts after a warm-up | Median <100 ms; p95 stall gate <500 ms. This is not every start <100 ms, nor first-install launch time |
| List key, same harness | PTY key to any changed formatted screen | Settled `j` input, 20 ms spacing, p95 <16 ms in release; excludes the probe and much frame-cap delay. An unrelated update can also satisfy its predicate |
| `tui/tests/frame_budget.rs` | Handler/update plus frame and ANSI encoding at 200×50 | Uses an output sink; excludes actual terminal backpressure, display and production event scheduling |
| `tui/benches/frame.rs` | Instruction counts for selected operations | Stable regression signal on pinned Linux; not wall time or total process cost |
| Ignored cache tests | Cache open/list and search fixtures | Useful storage checks; not input-to-result timing through the UI |

The scheduler caps frames at 120 Hz, so a new request can wait roughly
8.33 ms. A handler and frame that take nearly 16 ms in isolation do not
prove a complete interaction below 16 ms. Some arrival tests assert the
median of a small sample; also report their maximum and first-use cost.

Strengthen the PTY predicate to require the expected selected PR, including
scrolling at the bottom of the viewport. A changed screen alone is not proof
that a key acted, especially in the proposed sync-load test.

Keep instruction gates and real-time tests. They answer different
questions. Do not raise a threshold to make a noisy run green without
checking the sample and the workload.

### R5. MCP needs its own resource budget

MCP reuses the CLI grammar and execution path, which avoids a second
implementation of writes. Its result limit is 64 KiB. However, a result
limit checked after execution does not bound memory used to create that
result. The pinned rmcp stdio reader also grows an input buffer while
waiting for a newline; no ngt ingress byte limit was found in this path.

This is a local agent-interface availability concern. It is not evidence
of remote code execution or a network-exposed service: this server uses
stdio. A normal client can still send an accidentally large request or
many requests. Before setting limits, measure large request strings,
large read results and concurrent calls with a synthetic cache. Define
bounds at ingress and before expensive work, preserve cancellation, and
return an explicit error. The current output cap is not sufficient proof
that the whole server is bounded. Do not add a new transport or dependency
without a separate decision.

### R9. Client text must not reach MCP logs

The pinned rmcp version logs cancellation notifications at INFO, including
the client-supplied reason and metadata. A real-binary test with a synthetic
private-text marker reproduced that marker in ngt's default log. The local
client can quote host text, so an INFO cap does not enforce the privacy rule.
Unknown tool names are also client input; logging a refused name verbatim
has the same problem.

Disable rmcp log events and keep ngt's own safe lifecycle and tool logs.
WARN alone is not sufficient: other SDK events can include client-controlled
request IDs or error data. Log a tool name only after it matches the static
tool registry. The regression must exercise cancellation text, metadata and
a refused tool name through the real binary, and require that none reaches
the log. This is a local log disclosure, not evidence of external exfiltration.

### R10. A result cap must not erase a write outcome

`mcp/src/lib.rs::call` runs the command before it checks the 64 KiB result
cap. Write records echo the body (`core/src/agent.rs`), while the host body
limit is 65,536 characters, not bytes (`core/src/review.rs`). A confirmed
write can therefore finish and then become a generic usage error because
its serialized result is too large.

Normal MCP planning often rejects the same large report before a send.
That reduces exposure, but a valid plan obtained through the CLI can be
submitted to MCP. This finding is based on the control flow and size limits;
no real host write was sent during this review.

A separate fix should check representable plan/output limits before sending,
and must preserve `sent` and the actual `outcome` after any send attempt.
It must not invite an automatic retry of an action that may already have
applied. Prove the path with a CLI-created plan, a fake provider that counts
sends, and a long Unicode body. This is a contract change that needs its own
focused implementation and output tests; it is not solved by this report.

### R11. Authentication recovery must match token resolution

The resolver uses `GH_TOKEN`/`GITHUB_TOKEN` for `*.ghe.com`, but its
remediation selected `GH_ENTERPRISE_TOKEN`. Following the error message
could leave a user unable to authenticate. The correction uses the same
host classification for the hint. A test covers an interactive session,
CI and GitHub Actions, then proves the recommended token variable works.

## What is already strong

### Data accuracy

The cache is designed around information the host actually supplied.
Section updates are transactional; removal requires a complete fetch;
older fetches cannot overwrite newer ones. Detail writes preserve good
stored values when a list query did not ask for those fields. A partial
commit list is not evidence that an old commit disappeared. CI and review
state have explicit unknown cases. Run attempts cannot move backward.

These rules have meaningful tests in `core/src/cache/tests.rs`: partial
fetch preservation, transaction rollback, owner/scope isolation, fetch
ordering, CI preservation and head changes, stale run snapshots, private
text erasure, reader/writer separation and abandoned read jobs. The
session also has model tests. Retain this approach: test the state after
failure, not only the returned error.

`core/src/verify.rs` samples stored PRs and landed links against the host.
It separates changed-since data from drift and deliberately excludes CI
from the unchanged-`updatedAt` comparison. That is correct: CI can change
without a PR timestamp change. The sample is bounded and is not a full
cache proof. The weekly contract checks compare API shapes, not every
semantic claim made by the product.

The next useful accuracy exercise is one public-repository reconciliation
run that records counts, stable IDs and differing field names, with a
controlled failure between pages. Compare stored rows before and after;
require no deletion or false freshness after the failure. Keep private
text and credentials out of the evidence. This review did not perform
that live exercise.

### Rendering and navigation

The frame scheduler joins requests and draws on demand. Age refresh is
periodic rather than a continuous redraw loop. Large diffs, syntax colour
and file text are prepared outside the UI loop and shared with views.
Views draw visible rows. The frame suite includes large lists, filters,
completion, facets, long descriptions, review threads, context expansion,
feeds, CI, overlap, xray, and 4 MiB ASCII and Unicode log lines.

The diff checks that fetched context matches the displayed changed lines
before it shows that context. This is a valuable accuracy constraint:
fast navigation must not show text from a different revision.

Key dispatch, hints and help use shared registries. Top-level navigation
replaces the relevant stack rather than creating duplicate views. Keep
these invariants in performance scenarios: repeated refresh must preserve
the selected stable ID and scroll location, and a late result must not
replace the current query or account.

### Security and reliable writes

The review found controls worth preserving:

- Host text is cleaned before terminal display and marked untrusted in
  agent records. Code uses a separate cleaner that preserves indentation.
- The HTTP client builds checked paths, suppresses redirects on tokened
  requests, caps decoded response bodies, and uses a separate tokenless
  path for signed log downloads.
- Mutations have a distinct send-once path. Prepare/confirm/send binds
  actions to a plan; provider read-only guards give a second boundary.
- Cache/state permissions, account ownership and scope changes are
  explicit. Private text erasure covers FTS as well as source tables.
- Error logs use a sanitized form; raw host errors are not log messages.
- CI pins actions, drops checkout credentials, scans secrets and workflow
  risks, and checks dependency advisories.

These are controls, not a security certification. Prompt-injection labels
help an agent interpret data; they do not force the agent to obey. A plan
ID proves a bound action, not human intent. Preserve the read-only MCP
default and the explicit write flow. The threat model should stay clear
about same-user processes, inherited environment, trusted helpers and
unencrypted local cache data.

## Architecture assessment

The actual dependency direction is useful: GitHub implements core's
provider interface; core does not depend on the GitHub crate. The binary
assembles the provider and front-ends. MCP delegates to CLI execution.
The architecture diagram in the brief is a logical data-flow diagram,
not a Cargo dependency graph.

One writer thread and one read-only thread per account cache (ADR 0029)
keep reads out of the writer queue. WAL permits concurrent reading and
writing, but it still has one writer; long readers can delay checkpoint
progress. Do not describe it as unlimited concurrency. Preserve short
read transactions and measure checkpoint behavior during prune and
concurrent CLI/TUI use. [SQLite WAL documentation](https://sqlite.org/wal.html)

The large session module combines dispatch, scheduling and result handling.
That raises review cost, but file size alone is not a reason to rewrite
it. Extract a part only when a concrete change needs clearer ownership or
tests. Keep state transitions and failure propagation together; the xray
error suppression shows why these paths deserve paired review.

The dedicated cache threads fit Tokio's guidance for persistent blocking
workers. Short CPU-heavy jobs can use `spawn_blocking`, but started jobs
cannot be aborted by aborting their handle. If measurements show CPU work
accumulating, bound active jobs and discard obsolete results; do not assume
cancellation stops computation. No new executor is justified yet.
[Tokio blocking-task guidance](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)

Keep polling adaptive and bounded. GitHub recommends conditional reads,
respect for retry/reset headers, and avoiding uncontrolled concurrency.
A network fan-out optimization must include API cost and secondary-limit
behavior. A background service or public webhook endpoint would change
the operating model and cost; it is not needed to address this review.
[GitHub REST guidance](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api)

## Comparison with other tools

The four source revisions below were fetched from their default branches
on the review date. These are source observations, not installed-release
benchmarks. Local git tools and Kubernetes tools are design peers; only
tools that browse host PRs are direct workload peers.

| Tool | Observed design | What ngt should learn | Comparison limit |
|---|---|---|---|
| gitui | `AsyncSingleJob` holds one next job and overwrites it until execution; worker completion sends a notification | Queue the latest requested preview, bound backlog, and distinguish progress from completed data | Local Git workload, not cross-repo host synchronization |
| lazygit | Task identities and queued view work; current guidance says a refresh can return before the UI model update is applied | Reject obsolete output and make completion semantics explicit; retain selection across refresh | Git commands and pager costs differ from ngt's cache/HTTP path |
| gh-dash | PR fetches produce messages; `LastFetch.TaskId` selects accepted results; pagination appends rows | Compare the actual review workflow, not only a generic scrolling list | Source does not establish its current latency or durable-cache behavior |
| k9s | Dynamic shared informer factories and cache-sync checks | Make initial sync, resync and readiness explicit; separate displayed data from connection health | Kubernetes provides watch/resource-version semantics that GitHub search does not |
| tig | Git-backed browser/pager; documented date, path and commit-count limits | Make scope limits clear and useful rather than loading all history by default | Different task, source data and renderer |
| nucleo | Worker-based fuzzy matching designed for interactive use | Consider only if ngt's measured matching cost becomes material | A library pattern, not a competing review product or a reason to add a dependency now |

Sources:

- [gitui async job source, d7214ec](https://github.com/gitui-org/gitui/blob/d7214eccb3cac52ce3f8d9ca18f218671821eeee/asyncgit/src/asyncjob/mod.rs).
- [lazygit tasks, 4e1eebe](https://github.com/jesseduffield/lazygit/blob/4e1eebe278790f257a875da6633234391a5a85b3/pkg/tasks/tasks.go) and [refresh completion guidance](https://github.com/jesseduffield/lazygit/blob/master/AGENTS.md).
- [gh-dash PR section, 2f757c0](https://github.com/dlvhdr/gh-dash/blob/2f757c0c8804f8b71f344c31968eb477963222a0/internal/tui/components/prssection/prssection.go).
- [k9s informer factory, ac1bcc6](https://github.com/derailed/k9s/blob/ac1bcc620cb153a647160c68bc4886f47dee4391/internal/watch/factory.go).
- [tig manual](https://github.com/jonas/tig/blob/master/doc/manual.adoc).
- [nucleo design and usage](https://github.com/helix-editor/nucleo).

Gitui's README includes an author-run Linux-repository benchmark: 24 s
and 0.17 GB for gitui, compared with larger figures for lazygit and tig.
It is useful historical motivation, but not a current controlled comparison
and not evidence about ngt. Do not repeat it as a present-day ranking.
[Gitui benchmark context](https://github.com/gitui-org/gitui#benchmarks)

Kubernetes can restart a watch from a resource version and signals expired
history with `410 Gone`. GitHub cursor pages do not supply that same
snapshot contract. Borrow explicit completeness and recovery states from
k9s/client-go; do not import assumptions that make a partial GitHub search
look authoritative. [Kubernetes API semantics](https://kubernetes.io/docs/reference/using-api/api-concepts/)

Current measurement practice also supports keeping two kinds of evidence:
stable work counters and real elapsed time. rustc-perf tracks benchmark
history; CPU simulation tools estimate work and cache costs. Simulation
cannot establish terminal latency, network delay or real scheduling tails.
No paid measurement service is needed for the next steps here.
[Rust performance infrastructure](https://github.com/rust-lang/rustc-perf),
[CPU simulation scope](https://codspeed.io/docs/instruments/cpu)

## A credible performance benchmark

Use the existing fixtures and PTY harness first. Extend existing CI jobs;
do not add a new paid runner or service. Keep expensive local comparisons
separate from per-PR gates until they are stable.

### Workloads

| Scenario | Workload | Required evidence |
|---|---|---|
| Startup | Empty cache and 2,000-PR cache; replies present/absent; first launch and warmed launch separate | Spawn-to-list and spawn-to-first-accepted-key, median/p95/max |
| Navigation | List → PR → diff → thread → back, repeated 100 times | Correct selection, key-to-frame distribution, output bytes, peak RSS |
| Filter | Type, paste, erase and change facets at list limit | Latest query wins; no stale result flash; key-to-result latency |
| Sync pressure | Navigate while sections, detail and CI updates arrive; include slow/error responses | Latency tails, pending work, error visibility, unchanged good data |
| Large content | Max diff/log/description, long Unicode lines, resize and context expansion | First arrival and warm movement measured separately; no lost input |
| Storage pressure | Prune and FTS maintenance while searching; second process reading | Read latency, WAL growth/recovery, DB integrity and private-text erasure |
| Long session | Repeat navigation and sync for an hour, then idle | RSS trend, CPU when idle, queue growth, child/thread cleanup |
| Faults | Timeout, 403/429, malformed response, partial page, stale/out-of-order result | No false success, no deletion from partial reads, useful stale/error marker |

Use 80×24 and 200×50, ASCII and normal Unicode. Run at least one native
terminal, tmux, and the editor's terminal. A PTY parser measures emitted
screen state; it does not measure pixels reaching the display. Label this
boundary in every result. A synchronized-output marker prevents partial
frames in supporting terminals; it does not make a slow frame fast.

Record CPU, RAM, OS, terminal and tmux versions, build profile, git SHA,
fixture size and cache state. Run one timing workload at a time. Alternate
baseline/candidate runs, warm up separately, and report the sample count,
median, p95, p99 where the count supports it, and maximum. Keep raw samples.
Investigate outliers instead of discarding them without a rule.

For competitor runs, pin versions and match the task and data as closely
as possible. Use gh-dash for review-queue tasks; use gitui/lazygit/tig for
large diff and navigation behavior only. Report unsupported tasks as not
applicable. Do not compare local Git throughput with GitHub request latency
and call the ratio a UI speedup. Separate network, cache, CPU and terminal
cost. Record accuracy and failure behavior alongside time: a faster view
that hides missing data is not a win.

### Proposed acceptance criteria

These are proposals for follow-up work, not changes to the locked budget:

1. Keep <100 ms warm-cache first paint and <16 ms key-to-frame targets.
   Add an explicit input-readiness result so first paint cannot hide a stall.
2. Require stable identity and query correctness in every speed test.
   A fast response for the wrong PR or old filter fails.
3. Extend real-loop key tests to startup, bursts and sync load. Report tails;
   keep a coarse CI stall gate where shared-runner noise prevents precision.
4. Add resource bounds only from measured workloads and the documented
   product limits. Report long-session growth before choosing an RSS cap.
5. Publish comparative numbers only with reproducible scripts, versions,
   raw samples and limitations. Until then, describe ngt as designed and
   tested for fast cached navigation, not the fastest tool.

## Verification and delivery

The commands, results and measured local timings are recorded below after
the final checks. Release frame and terminal tests must run without another
Cargo build competing for CPU. Linux instruction counts require Valgrind
and are left to the existing CI job on this macOS machine.

No Linear connector was available during this review. R3–R7 and R10 are ready for
triage, but this report does not claim that issues were created or that
older issue numbers still represent open work. The September report
`25-speed-and-accuracy-patterns.md` is historical evidence; its gap list
must not be copied as today's backlog without checking current code.

### Local measurements

Machine: Apple M3 Pro, 36 GiB RAM, macOS 26.5.2 arm64. Compiler:
`rustc 1.99.1 (58cf8f9c3 2026-10-13)`. These are local samples, not a
cross-machine guarantee or competitor ranking.

| Measurement | Result | Boundary |
|---|---|---|
| Warm-cache startup | median 19.552 ms; p95 20.885 ms; max 24.217 ms | Release, 30 measured launches after warm-up, 2,000 cached PRs; first 1,000 loaded |
| Settled list key | median 1.924 ms; p95 4.665 ms; max 5.331 ms | Release PTY test; any formatted screen change, as noted in R4 |
| Long PR description | first frame 4.375 ms; navigation median 0.380 ms; p99 5.934 ms; max 6.741 ms | Release handler/render/encode to sink |
| Full xray tree | arrival median 0.777 ms; navigation median 0.610 ms; p99 0.802 ms | Release handler/render/encode to sink |
| Input just after first paint, no probe reply | 235.838, 230.103, 249.571, 239.433, 240.572 ms | Five debug PTY samples; expected selected row, no settling delay |

Startup again on 2026-12-30, when `gic` started to open on the queue
(NEX-453): the same Mac, Rust 1.101, the same 2,000 cached PRs, 30 starts
a sample, from the command to a screen that shows rows. Other builds ran
on the Mac (load 12 to 22). The three quietest of 11 samples:

| First view | Median | p95 |
|---|---|---|
| The queue | 26.6, 28.0, 28.6 ms | 38.8, 45.8, 37.0 ms |
| The PR list (`start = "prs"`) | 15.8, 16.7, 15.8 ms | 21.6, 17.9, 24.5 ms |

In all 11 samples the median was 26.6 to 69.6 ms for the queue and 15.8
to 45.4 ms for the list. The queue takes longer because the session reads
the stored list first, then the queue.

Both views again later that day, at a load of 3 to 6, on `184c3ffa6`:

| Measurement | Runs | Median | p95 |
|---|---|---|---|
| Start to the queue, 30 starts a run | 5 | 22.0 to 22.3 ms | 22.5 to 23.8 ms |
| Start to the PR list, 30 starts a run | 13 | 12.6 to 13.6 ms | 12.9 to 15.9 ms |
| `j` in the queue, 60 keys a run | 6 | 2.9 to 3.3 ms | 4.0 to 4.3 ms |
| `j` in the PR list, 60 keys a run | 6 | 2.2 to 3.3 ms | 3.9 to 4.2 ms |

A key is timed to the frame that selects the next row
(`a_key_moves_the_queue_within_budget`,
`a_key_reaches_the_screen_within_budget`).

The release run passed 31 frame-budget cases and 17 terminal cases;
four terminal cases were correctly ignored because they require debug
hooks. tmux smoke ran. These results do not include Linux instruction counts.

To reproduce the no-reply diagnostic, temporarily add a test to
`crates/ngt/tests/terminal.rs` using its existing helpers. Hold `serial()`,
create `Sandbox::new("review-no-reply")`, and repeat this body five times:

```rust
let mut pty = Pty::spawn(&sb);
pty.answer = None;
assert!(pty.until(Duration::from_secs(5), shows_the_list));
assert_eq!(selected(pty.screen.screen()), Some(FIRST_ROW));
let start = Instant::now();
pty.master.write_all(b"j").unwrap();
assert!(pty.until(Duration::from_secs(2), |s| {
    selected(s) == Some(FIRST_ROW + 1)
}));
eprintln!("no-reply key: {:?}", start.elapsed());
assert_eq!(pty.quit().0, Some(0));
```

Run only that test with `cargo test --locked -p ngt --test terminal
<test-name> -- --nocapture`, then restore the saved file. This diagnostic
measures the defect; a permanent regression for its fix must assert the
chosen input budget and fail against the old implementation.
