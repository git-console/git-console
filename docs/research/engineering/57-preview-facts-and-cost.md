# Accurate preview facts with less work

Date: 2026-11-13. Baseline: `746a1b45`. Scope: four preview and
Landed follow-ups, in the order approved in the conversation.

## Causes and changes

| Item | Cause | Change |
|---|---|---|
| Force-push PR link | The row used the legacy `no_pr` flag to hide a stored PR number. That flag also marks every force push. | Render `PrLink` directly. Keep the force-push warning and Direct filter. Keep the existing JSON flag. |
| Missing preview hint | The shared pane named `r`, but Search does not bind it. | Name the global `:sync` command. Say that it syncs the current section. |
| Preview read cost | The pane requested a full `PrView`, including file lists, overlap, since-review comparisons, landing history and comment-code parsing. | Return a separate `PrPreview` with the summary, parsed description and complete detail. Share immutable detail data across pane updates. |
| Repeated render work | Every accepted read dropped the wrapped description. Every frame grouped and sorted checks again. | Compare content on accepted updates. Reuse equal documents and check groups. Keep clock, width, theme and head checks live. |

`PrPreview` is not a partial `PrView`. Its detail has the same meaning
as full detail. No empty collection stands in for omitted facts. Full
PR reads still load files and comparisons, and report errors in them.
The preview read uses the cache worker and one account-scoped read
transaction. It makes no new host request.

The description cache also checks PR ID, width and theme. The check
cache holds only newest outcomes and names. It depends on the full
check records and `events_known`, which controls retry grouping. Both
caches clear on account changes. Failed refreshes retain good content
and its age. Host text still passes through the existing terminal text
cleaner. This change adds no write, child process, dependency or trust
boundary.

## Regression evidence

| Test | Probe that must fail |
|---|---|
| `force_push_keeps_its_stored_pr_link` | Restore the old `no_pr` branch: a known number disappears. Covers Unicode and ASCII, known and unknown links, and the Direct tab. |
| `a_missing_preview_offers_a_working_sync_command_in_every_view` | Restore the `r` hint: the required command is absent. The fixed test executes `:sync` in Next, Search, Overlap and the CI board and checks `Command::Refresh`. |
| `preview_reads_match_full_facts_without_loading_files` | Replace the narrow read with a full read converted to `PrPreview`: it fails on unused file rows. |
| `unchanged_refresh_reuses_body_rows_and_changed_text_replaces_them` | Drop the body cache unconditionally: the shared rows change. Keep it unconditionally: changed text stays stale. |
| `check_rows_reuse_content_and_invalidate_for_results_and_events` | Sort again each time: the shared rows change. Keep them after a changed result: the failed check stays passing. |

Each probe compiled, ran a matching test and reported `FAILED`. The
saved source was restored after each probe. The fixed tests pass.
The read test first compares both preview APIs with full stored facts.
It also covers a cache miss, another host and an error in used check
facts. The cache tests change content at the same timestamp, change
retry grouping, move the head and advance the displayed age.

The new optimized frame gate uses a 2,000-line description and 2,000
current checks, the provider read limit. It asserts that both passing and failing counts appear.
Earlier preview speed fixtures had no known head, so their check
counts were correctly hidden and their check sorting was not measured.

## Measurements

Machine: Apple M3 Pro, macOS 26.5.2, Rust 1.99.1. No local build or
test suite ran during the measurements. Other sessions can load this
machine, so these wall times are observations, not new limits.

The read comparison uses the existing real session, cache, GitHub
client, app and event-source harness from
[report 49](49-preview-latency.md). It has 400 PRs, 65 KB descriptions
and 100-thread details. The host is a loopback fake and output goes to
`io::sink()`. It excludes real network and terminal display time.

Baseline and read binaries were built first, each in its own target
directory, with `cargo test --release -p ngt --test preview_latency
--locked --no-run`. The read variant has the narrow API and shared
detail, with render reuse disabled. Each scenario ran three times,
with alternating build order. All times below are milliseconds, pooled
over 360 selections per row.

| Variant | Scenario | Key to shown median / p95 / p99 | Read to arrived median / p95 / p99 |
|---|---|---|---|
| Baseline | idle, settled | 6.776 / 10.440 / 11.334 | 1.415 / 5.341 / 6.101 |
| Narrow read | idle, settled | 6.726 / 10.176 / 11.540 | 1.375 / 5.818 / 6.316 |
| Baseline | burst, settled | 6.714 / 10.215 / 11.488 | 1.388 / 5.218 / 6.805 |
| Narrow read | burst, settled | 6.893 / 10.233 / 11.489 | 1.353 / 5.321 / 6.712 |

This cached-PR fixture shows no reliable general latency gain. It has
no file lists, so it does not measure the queries removed from that
path. The regression probe proves those file rows are not read. The
preview still parses the description and reads complete detail.

The render comparison uses the same 100-check frame case in both
builds: a long description, checks for a known head, unchanged refreshes
and scrolls. The final gate also checks 2,000 current checks, the
provider read limit. It runs the app update, draw, terminal diff and byte encoding.
Each build ran three times in alternating order, 300 samples per run.
Both selected `ngt` and `ngt-tui`; the read build used release, and the
final build used bench. Those profiles have the same optimization,
thin LTO and one codegen unit. Bench retains symbols. These runs are
separate from the read comparison above.

| Variant | Median of run medians | Median of run p99s |
|---|---:|---:|
| Render reuse disabled | 0.949 | 1.208 |
| Render reuse enabled | 0.690 | 0.968 |

Each final run had a lower median than each run with reuse disabled.
Both versions already met the 16 ms frame limit. The change reduces
repeated work and leaves more room in that limit.

The final build completed all seven journeys: 1,400 selections, zero
stale displays, and every selection that was not replaced was shown.
The paired read runs added 1,440 selections with zero stale displays.
The committed summary script checks those facts from the raw rows.

Late deliveries are different from stale displays. In the rapid-pair
scenario, 58 final-build reads arrived after the cursor left their PR.
The pane rejected all of them. A separate baseline run also returned
late reads (9), with zero stale displays. These counts depend on when
keys, reads and queued updates meet. They are not a promise that work
already started can be cancelled. The selected-key guard must remain.

Raw samples, run counts and binary hashes are in
[`57-preview-facts-and-cost/`](57-preview-facts-and-cost/).
Run `python3 57-preview-facts-and-cost/summarize.py` from this directory
to rebuild the tables. `journey.csv` keeps the harness timestamps in
microseconds. `frames.csv` keeps the per-run frame results in
milliseconds. The final journey samples are stored but excluded from
the read timing comparison: that binary also selects the TUI test
package and includes render reuse.

To repeat a journey, build and copy its test executable first. Set
`NGT_LATENCY_ONLY=idle_settled` (or `burst_settled`) and
`NGT_LATENCY_OUT=<directory>`, then run the executable with
`--ignored --exact selection_to_preview_latency --nocapture`.
Omit `NGT_LATENCY_ONLY` to check all seven scenarios. Use separate
target directories for baseline and candidate, alternate their runs,
and keep compilers stopped during measurement.

## Validation

- `cargo fmt --all -- --check`: passed.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed.
- `cargo test --workspace --locked --no-fail-fast`: passed. After the
  last hint wording change, the TUI unit and render suites passed again
  (229 unit tests and 1,183 render tests).
- `cargo test --profile bench -p ngt -p ngt-tui --test frame_budget
  --locked -- --nocapture`: the initial 100-check run passed all 54.
  The expanded 2,000-check case passed; later full-run limits are below.
- The final latency executable completed all seven scenarios. The raw
  data passes the no-stale-display and no-missing-active-selection
  checks in `summarize.py`.

The first 100-check full frame run passed all 54 tests. After the gate
was expanded to 2,000 checks, two full reruns hit different wall-time
failures in existing cases: a diff arrival at 85 ms, an Activity arrival
at 25 ms, and preview p99s at 24 and 31 ms. The expanded case passed in
both runs. The four affected cases then passed in two alternating
runs of each build (16 test passes). No limit was raised.

A third full run with the expanded fixture passed 49 tests and hit five
other timing failures. A full control run with render reuse disabled
also failed the same bar and Activity gates (p99 19.4 and 17.0 ms).
Those tests did not change in this PR. The expanded preview case then
passed alone: median 0.771 ms, p99 1.795 ms. The local full wall-time
gate remains noisy on this shared machine. The PR requires its CI
speed job as well; no limit or unrelated code was changed to obtain
a pass.
