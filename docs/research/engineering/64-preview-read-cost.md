# Repeated preview read cost

Date: 2026-11-15. Base: `e20e059e`. Measured source: `886ba2a6`,
with the first three approved follow-ups and the probe added here.
The founder approved this fourth follow-up without a Linear issue.

## Question and result

Measure repeated description parsing before adding another cache.
Keep the complete stored facts and the 30-second freshness target.

Keep the current read. The long description takes about 0.98 ms to
parse. A complete preview takes about 1.35 ms, or 2.56 ms with 2,000
checks. This work runs on the cache reader, outside rendering and
command dispatch. These results do not show a material latency problem
that needs another cache. No speedup is claimed.

A parsed-body cache could remove some repeated work. It would also
retain more data and need a bounded policy and exact content checks.
A last-body cache would miss navigation from A to B and back to A.
The current pane already reuses equal wrapped descriptions and check
groups; see [report 57](57-preview-facts-and-cost.md). Measure a real
navigation bottleneck before adding more retained state.

## Method

Machine: Apple M3 Pro, macOS 26.5.2, Rust 1.99.1. Build with the pinned
optimized bench profile. Finish local builds and test suites first.
Other sessions can load this machine, so these wall times are observations.

The ignored `cache::tests::repeated_preview_read_cost` probe uses the
real SQLite cache reader. It stores a known head, failed checks, review
threads, and a description with headings, tasks, links and folded text.
Each case warms the parser and reader 20 times, then takes 200 samples
for each operation. Five separate processes repeat all three cases.
Setup, result comparisons, output and cleanup are outside the timers.

Each round measures description parsing, a complete preview by stable
ID, and repository/number lookup followed by a complete preview. Every
parsed document and returned preview must equal the expected stored
facts. The actual body sizes and row counts are in the numeric record.
The 2,000-check case is the provider limit, not a typical PR.

The timers run inside the reader. Core tests add a blocking reply wait
to hold paused test clocks. Timing the public async API in this probe
would include that test-only handoff. This experiment excludes session
queuing, host requests, rendering and terminal output. It does not
measure key-to-preview latency or a before/after optimization.

| Fixture | Body bytes | Checks / threads | Parse median | ID read median | Number read median |
| --- | ---: | ---: | ---: | ---: | ---: |
| Small | 1,892 | 20 / 10 | 0.031 ms | 0.200 ms | 0.215 ms |
| Long | 65,532 | 100 / 100 | 0.977 ms | 1.353 ms | 1.374 ms |
| Many checks | 65,532 | 2,000 / 100 | 0.989 ms | 2.559 ms | 2.570 ms |

These are medians of five process medians. ID-read medians ranged from
0.198 to 0.201 ms, 1.347 to 1.366 ms, and 2.547 to 2.596 ms. The
per-process ID-read p95 ranges were 0.206–0.329 ms, 1.371–1.414 ms,
and 2.625–2.713 ms. [All samples and binary checksums](64-preview-read-cost.json)
are retained. No host data is in that file.

Reproduce with the same package selection, which controls unified features:

```sh
cargo test --profile bench --locked -p ngt -p ngt-tui -p ngt-core \
  --lib --test frame_budget --test preview_latency --no-run
cargo test --profile bench --locked -p ngt -p ngt-tui -p ngt-core \
  --lib -- --ignored --exact cache::tests::repeated_preview_read_cost --nocapture
```

Run the second command five times after builds finish. The probe rejects
a debug build. Each `PREVIEW_COST` JSON line contains one case. Sort each
200-value array; average positions 99 and 100 for the median, and use
position 189 for p95 (zero-based). Do not run a build during measurements.

## Accuracy and limits

Every preview still reads current stored facts in one transaction.
No timestamp or database counter stands in for content equality.
SQLite's [data_version contract](https://sqlite.org/pragma.html#pragma_data_version)
is local to a connection. It changes for commits from other connections,
but not that connection's own commits. It is not an account-wide content
revision. This is another reason not to add a counter-based shortcut.

The source predates the base-drift additions in `f3313cc4`. Those additions
change full PR reads; the measured narrow preview read is unchanged.
These figures describe the stored fixtures above. They do not prove a
bound for every description, host response, machine or future read.

Formatting, workspace Clippy with warnings denied, and the full workspace
suite passed on the measured source with the probe: 3,192 tests passed,
74 ignored. All five optimized measurement processes passed their fact
comparisons. The first three fixes also passed a public Activity live check:
automatic refresh at 30.0 seconds, stored PR facts and 30 checks equal to
a separate GitHub read, and SQLite integrity and foreign-key checks clear.
No screen or host text was printed. A script replaced the browser.

After integrating `f3313cc4` with all three fixes, workspace Clippy and
the full suite passed again: 3,214 tests, 75 ignored, no failures. All
57 optimized frame checks passed. No limit changed. The cost samples
above remain from the measured source named at the start of this report.

After the three fixes merged, integration with main `723394ce` passed
workspace Clippy and the full suite: 3,215 tests, 75 ignored, no failures.
The production source matches that main; only this probe and its notes
are added. The main source passed all 57 optimized frame checks in
[PR #586](https://github.com/torbenlabs97/next-gen-tui/pull/586).
The optimized probe was run again on this integrated source and passed
all three fixtures and their stored-fact comparisons. Those timings are
not combined with the original five measurement processes.
