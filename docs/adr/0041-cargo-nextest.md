# 0041. cargo-nextest for the CI tests

Date: 2026-12-06
Status: Accepted 2026-12-10 (#939, NEX-357): cargo-nextest is not adopted.

## Context
The CI check job bills about 21 minutes a run (NEX-357). The research on
#939 found that `cargo test` spends most of it in two parts: the test
build (414 s median) and the test binaries, which run one after another
(about 775 s median: render 251 s, ngt-core lib 187 s, fault_soak 64 s).
cargo-nextest runs every test in its own process and runs tests of all
binaries side by side. The research estimated a gain of 1.5 to 3
minutes. The founder decided on 2026-12-06: measure first, with one
probe.

### The probe
One run of a temporary workflow on a branch, 2026-12-06 (run
47699299301, deleted after). The same runner, toolchain, cache key
and pinned actions as `ci.yml`, with `save-if: false` on the cache.
cargo-nextest 0.9.152 came from `taiki-e/install-action` at the SHA
`ci.yml` pins (v2.90.10); the action checks the tool's sha256 from its
manifest. `.config/nextest.toml` put `ngt::terminal` and
`ngt-tui::frame_budget` in a test group with one thread. The probe ran
before #952 (line tables only, shorter soak waits).

Steps, against two `ci.yml` runs of the same day:

| Step | Probe | CI, fast runner (47696244004) | CI, slow runner (47692910468) |
|---|---|---|---|
| clippy | 76 s | 63 s | 97 s |
| Test build | 387 s | 262 s | 435 s |
| Tests run | 859 s (nextest) + 8 s (doc-tests) | 566 s (`cargo test`) | 863 s (`cargo test`) |
| terminal.rs alone (probe only, for comparison) | 43 s | in the line above | in the line above |
| Ignored cache tests | 34 s | 27 s | 38 s |
| Job | 24.4 min (25 billed) | about 16.3 min | about 24.7 min |

Which runner group: clippy and the build fall between the two groups.
The CPU work of the tests matches the fast group. The binaries that
have no setup per process used the same thread time as in the fast run
and much less than in the slow run (ngt-github lib 34 s against 36 s
and 58 s; ngt-tui lib 53 s against 50 s and 80 s; github client 101 s
against 99 s and 152 s). So the fair comparison for the test run is
the fast run: **859 s with nextest against 566 s with `cargo test`,
293 s (4.9 min) slower.**

Where the time went. nextest kept both threads busy the whole run: the
sum of all test times was 1,717 s, twice the 859 s wall time. So it
removed every idle tail, as expected. But each test now pays its
process's setup. Thread time per binary (for `cargo test`, wall time
times 2, which is an upper bound):

| Binary | nextest | `cargo test`, fast run | Why |
|---|---|---|---|
| ngt-core lib | 684 s | 252 s or less | The cache seed template (NEX-360, `cache/seed.rs`) is migrated once per process. Under nextest that is once per test: about 1,000 tests at about 0.3 s |
| ngt-tui render | 561 s | 406 s or less | Setup per process; median test 37 ms |
| ngt cli | 100 s | 76 s or less | The real binary per test, same in both; plus process starts |
| The other 13 | 372 s | 389 s or less | About the same |

The same tests ran: 4,883 passed and 102 ignored in both.

### Failures that only nextest shows
None. No test failed and none was flaky (no retries were set). Checks
made before the run:
- Temporary folders and tmux sockets name the PID
  (`ngt-term-{name}-{pid}`, `ngt-fault-{pid}-{n}`). One process per test
  keeps them apart.
- No test sets an environment variable in its process (`set_var` is not
  used) or binds a fixed port.
- Three test locks are in-process mutexes: `SERIAL` in `terminal.rs` and
  `frame_budget.rs`, and `COUNTED` in `tui/src/terminal.rs`. Across
  processes they lock nothing. `COUNTED` guards a counter of its own
  process, so one process per test is enough. The other two keep timing
  tests off a shared CPU; nextest needs a test group for them.
- nextest does not run doc-tests. The workspace has none; a separate
  `cargo test --doc` took 8 s.

### The timing gates
With the one-thread group, `terminal.rs` ran beside other test binaries.
Its debug gates passed, but with less margin than alone:

| Gate (debug build) | In the group, beside other tests | Alone (as `cargo test` runs it) | Budget |
|---|---|---|---|
| Cold start to list, median | 77 ms | 47 ms | 100 ms |
| Key to frame, median | 9.4 ms | 6.1 ms | 50 ms |

The cold start lost 30 ms of its 53 ms margin. On a slow runner it can
fail with no change in ngt. `frame_budget.rs` runs only in release
builds (`speed.yml`), so the CI check job does not run it.

## Decision
Keep `cargo test` in the CI check job. Do not adopt cargo-nextest now.

If we revisit it, this is the setup the probe proved:
- Install: `taiki-e/install-action` at the SHA that `ci.yml` pins, with
  `tool: cargo-nextest@0.9.152` (an exact version; the action checks
  its sha256).
- Config: `.config/nextest.toml` with `fail-fast = false` and the
  timing binaries in their own group. Better still: leave
  `ngt::terminal` out of the main run and run it alone after, as
  `cargo test` does now, so its gates keep their margin.
- A `cargo test --doc` step, or a note that the workspace has no
  doc-tests.

## Why
- Measured, nextest makes the check job about 5 billed minutes slower
  per run (a run bills about 21 minutes), not 1.5 to 3 minutes faster. On 2 vCPU runners the
  idle tails of `cargo test` cost less than the setup that every test
  pays in its own process.
- Removing the largest setup cost would not be enough. If the core seed
  template were shared between processes (for example, a file written
  once per build), ngt-core would save about 216 s of wall time. nextest
  would still be about 77 s slower than `cargo test`, from the setup of
  render and the CLI tests.
- The timing gates lose margin when they share the CPU, or cost about
  43 s more when they run alone after.
- Alternative kept: `cargo test`. It needs no new tool, no config, and no
  change for contributors. The research's other options (#939: line
  tables only, shorter soak waits, lighter PR runs) save minutes without
  these costs; #952 took the first two.

## Consequences
- No change to CI, to the docs or to local work.
- The probe cost 25 billed minutes, once.
- Revisit when one of these changes: the CI runners get more CPUs
  (nextest uses one thread per CPU), the setup per test process gets
  small, or a few long tests again hold whole binaries. A new probe
  with the setup above answers it.
