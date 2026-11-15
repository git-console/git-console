# Keep diff colours with one path index

Date: 2026-11-15. The founder asked for reliable fixes and performance.
This is a separate prerequisite for the four preview follow-ups.

## Evidence and cause

[PR #581](https://github.com/torbenlabs97/next-gen-tui/pull/581) passed the regular CI suite. Three optimized frame tests failed
on three successive heads: file-pane arrival, filtered file-pane arrival,
and tree arrival. Each uses the existing 3,000-file diff. The latest
[failed run](https://github.com/torbenlabs97/next-gen-tui/actions/runs/43676290836) medians were 17.33 ms, 17.39 ms and 16.03 ms; the limit is 16 ms.
No fixture, sample rule or limit changes here.

A [separate run on main](https://github.com/torbenlabs97/next-gen-tui/actions/runs/43675716219) `f3313cc4` passed all 57 frame checks. Its medians
for these cases were 6.84 ms, 7.37 ms and 6.89 ms. The two runs used the
same Ubuntu image. The logs do not identify the CPU model, so they do
not establish why their wall times differ. Across 123 shared wall-time
labels, the median ratio was 1.90. The largest absolute difference in
the five reference instruction benchmarks was less than 0.00007 percent.
Those five benchmarks do not isolate these file-arrival paths.
The [numeric CI comparison](65-diff-colour-ci.json) retains the inputs.

Source review found repeated work in `DiffView::set_diff`. For every
incoming file, it searched all old file paths to find retained syntax
colours. Matching 3,000 unique paths in unchanged order takes 4,501,500
path comparisons. Each arrival repeats that work, even when colours are
still pending. These refreshes run on the UI thread.

## Change and accuracy

Build one temporary index from the old paths, then look up each incoming
path. The keys borrow the old paths. The index is bounded by the stored
diff file count and is dropped at the end of the update.

Keep exact, case-sensitive matching. Keep the first old match, as the
previous search did. Keep the existing head and base checks, row-range
length checks and slice bounds. Keep the same retained paths: these also
preserve requests whose colours have not arrived yet. There is no new
host read, persisted cache, dependency or trust boundary.

## Measurement

Before: `bdb9b9f3`, with all four approved follow-ups and current main.
After: the same source with only the six-line lookup change at runtime.
Build both with the pinned optimized bench profile and the same package
selection. Each checkout has its own target directory. Save the binaries
before later Cargo commands and warm both with `--list`.

The local machine is an Apple M3 Pro with macOS 26.5.2 and Rust 1.99.1.
Finish this task's builds and suites before timing. Other sessions use
this machine; wall times are observations, not a hardware-independent
bound. Run five separate processes per version and case. Alternate the
before/after order each round. Use the existing fixtures and assertions.

| Case | Before median / p99 | After median / p99 | Process CPU before / after |
| --- | ---: | ---: | ---: |
| File pane | 7.794 / 7.935 ms | 2.667 / 2.855 ms | 0.328 / 0.232 s |
| Filtered file pane | 7.796 / 7.925 ms | 2.676 / 2.880 ms | 0.348 / 0.253 s |
| File tree | 7.997 / 8.352 ms | 3.210 / 3.424 ms | 0.278 / 0.187 s |

The table uses medians of the five process medians and p99 values.
Each process uses the existing 20-run gate. Full-process CPU includes
setup, key tests and cleanup; it is not an isolated arrival measurement.
[All process results and binary checksums](65-diff-colour-lookup.json)
are retained. The files contain numeric fixtures and no host content.

Reproduce the optimized build in each checkout:

```sh
cargo test --profile bench -p ngt -p ngt-tui -p ngt-core \
  --test frame_budget --test preview_latency --locked --no-run
```

Run each emitted frame binary with `--exact`, `--nocapture` and
`--test-threads=1`, for these test names:

- `a_move_in_the_files_pane_repaints_within_budget`
- `the_file_filter_at_its_limit_repaints_within_budget`
- `the_file_tree_at_its_limit_repaints_within_budget`

## Validation and limits

On the integrated source, workspace Clippy with warnings denied passed.
The full workspace suite passed: 3,214 tests, 75 ignored. The first run
hit the existing CLI hanging-`gh` fixture before its PID file existed;
the full rerun passed. The lookup code is not used by that CLI fixture.
All 57 optimized frame checks passed. All 30 paired processes passed.

The existing colour-reorder test passed. A compiled mutation that mapped
every path to the first old file failed its colour-placement assertion;
restoring the lookup passed. This proves that semantic check observes the
mapping. The performance evidence is the paired measurement above and
the earlier unchanged CI gates, not the wrong-index mutation.

The scoped PR applies the lookup change to main without the preview
follow-ups. Workspace Clippy passed on that source. The full workspace
suite also passed: 3,200 tests, 74 ignored, no failures.

This removes a measured quadratic path. It does not establish a speed
bound for every host response or machine. The exact-head CI speed suite
must pass before merge. The 16 ms gates remain unchanged.
