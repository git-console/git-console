# The prefetch's pick, and the preview read behind it

Date: 2026-11-08. Baseline: `9eb77cb4` (main, with #443). Candidate:
`0eca57f9`. A follow-up to [report 49](49-preview-latency.md), which
left the preview read as the next stage: a median of 3.5 ms and a p95
of 10 to 11 ms for a large PR.

## Result

The preview read was slow because it waited, not because it worked.
In isolation, a whole `get_pr` takes 0.3 ms for a plain PR and 1.25 ms
for the largest one in the fixture. That PR has 100 threads and a
65 KB description, and parsing its markdown takes 0.86 ms of that.

The wait came from the prefetch. To pick its next PR, the session read
each wanted PR whole with `get_pr`. That is up to 11 PRs: the selected
row, the 5 below it and the top 5. Each read parsed the body and loaded
every thread, just to compare two times and take a node ID. That added
up to about 10 whole reads a key. They ran on the cache's one reader
thread, and the session loop awaited them, so it could not start the
preview read the key asked for.

`Cache::prefetch_pick` reads the node ID and both times in one reader
job: 0.04 ms at the median. Reader work on the journey fell by 90 % in
the idle and no-change scenarios. Key to correct preview fell from a
p95 of 13.1 to 8.2 ms and a p99 of 22.0 to 11.6 ms, pooled. In the
bursts, the selected row is now prefetched sooner, so its NEX-254
refresh runs more often. That raised one scenario's p95 (see the
bursts section).

## Isolated cost of a preview read

A temporary probe test, not committed, read each kind 200 times from
a fresh cache in a release build (ms):

| PR | `get_pr` median | p95 | Markdown parse | Hidden-code scan | Rest |
|---|---|---|---|---|---|
| 12 KB description | 0.30 | 0.34 | 0.16 | 0.00 | 0.14 |
| 65 KB description | 0.96 | 1.02 | 0.86 | 0.00 | 0.10 |
| 100 threads, 12 KB | 0.31 | 0.33 | 0.16 | 0.00 | 0.16 |
| 100 threads, 65 KB | 1.25 | 1.32 | 0.86 | 0.00 | 0.39 |

On the journey, from read sent to answer, the same kinds took a
median of 2.4 ms and a p95 of 14 to 16 ms (baseline, second run). Most
of that was waiting.

## Where the reader's time went

`scripts/probe_jobs.py` patches `Cache::run` for one run. It logs each
cache job: its thread, its closure's type name, its queue wait and its
duration. One run per scenario and build. The patch is reverted
afterwards and is not in this PR. The job counts do not depend on
machine load. Aggregates are in [`jobs.tsv`](50-prefetch-pick/jobs.tsv).

| Scenario | Reader busy, base → cand | Whole `get_pr` reads | `prefetch_pick` |
|---|---|---|---|
| idle_held (240 keys) | 3,031 → 304 ms | 2,624 → 242 | 0 → 425, 20 ms in all |
| no_change_held | 2,728 → 365 ms | 2,083 → 246 | 0 → 424, 20 ms |
| burst_held | 1,265 → 951 ms | 777 → 486 | 0 → 300, 7 ms |

After the change, there is about one whole read per selection: the
preview's own. In bursts the gain is smaller. The prefetch reaches its
hourly budget (300 reads) in these runs, so it picks less often. And
the selected row's refresh adds section reads (124 → 307 in
`burst_held`).

## Journey timing

The harness is report 49's (`crates/ngt/tests/preview_latency.rs`), on
the same fixture, scenarios and boundary. Each build has its own
worktree and target directory, and binary hashes are recorded. The
reps alternated, three per build.

This machine was shared with other sessions that ran test suites. The
load average was 14 to 34 in the first run. `run2/load.txt` records
the load before each rep of the second run. In it, the top process
used 602 % CPU during baseline rep 2 and 1,058 % during candidate
rep 3. Read the tails below as indications. The job counts above are
the firmer evidence.

Second run, pooled, ms, baseline → candidate:

| Stage | Kind | Median | p95 | p99 |
|---|---|---|---|---|
| key → shown | all (4,086 / 4,040) | 3.1 → 2.6 | 13.1 → 8.2 | 22.0 → 11.6 |
| key → shown | 100-thread detail | 4.2 → 2.9 | 17.7 → 10.7 | 25.6 → 12.8 |
| key → shown | 65 KB description | 3.8 → 3.0 | 16.4 → 8.9 | 23.7 → 10.3 |
| read → arrived | all | 1.5 → 1.1 | 11.6 → 4.2 | 20.2 → 6.8 |
| read → arrived | 100-thread detail | 2.4 → 1.6 | 15.9 → 6.0 | 24.2 → 7.7 |

Key to correct preview by scenario, second run (first run in
brackets):

| Scenario | Median | p95 |
|---|---|---|
| idle_held | 3.9 → 2.2 (5.4 → 3.0) | 17.1 → 5.7 (12.6 → 6.0) |
| idle_settled | 7.4 → 2.6 (6.9 → 3.1) | 17.3 → 6.0 (13.5 → 8.6) |
| no_change_held | 3.8 → 2.7 (5.9 → 3.0) | 19.6 → 8.2 (19.2 → 6.0) |
| one_update_held | 3.5 → 2.5 (3.6 → 3.2) | 9.7 → 8.5 (9.4 → 9.5) |
| burst_held | 3.1 → 2.9 (3.2 → 2.7) | 9.2 → 8.1 (9.5 → 8.3) |
| burst_settled | 2.8 → 2.7 (2.8 → 2.8) | 6.0 → 10.5 (6.0 → 12.3) |
| superseded_burst | 2.2 → 2.4 (2.3 → 2.6) | 6.4 → 8.1 (4.3 → 9.6) |

No scenario showed a stale preview. Every selection that a later one
did not replace was shown. The JSON files hold every count.

The baseline here is faster than report 49's candidate, which ran the
same code: a median of 3.1 against 5.5 ms. The two days had different
machine load. Compare builds within one run, not across reports.

### The bursts

In `burst_settled` and `superseded_burst`, the candidate's p95 was
higher in both runs (6.0 → 10.5 and 12.3 ms). The read barely changes
there (p95 4.1 → 5.2 ms). What grows is the app's work per frame: key
to selection frame went from a p95 of 1.1 to 3.6 ms, and answer to
shown from 1.6 to 2.6 ms.

The cause is NEX-254. When the prefetch stores the PR the preview
shows, the session sends the whole section again and reads the
preview again, so the list and the pane agree on the head. With an
instant pick, the selected row's prefetch now often ends while the
row is still selected. Before, the slow pick meant it usually ended
after the cursor had moved on. So the refresh runs more: section reads
rose from 124 to 307 in `burst_held`, and the pane gets the fresh
detail sooner. Each such section send rebuilds the app's list while
60 PRs move every 300 ms. A real sync does not change 60 PRs every
300 ms. The p95 stays within the 16 ms budget.

The follow-up is to send the one changed row, not the whole section,
after that prefetch. It would be a row update in the app, like
`show_fresh_pr`'s (NEX-200). It is a separate change.

## The change

- `read::prefetch_pick` takes the wanted IDs, in order. For each
  stored PR of this host, it reads `node_id`, the row's
  `updated_at_ms` and the detail's `pr_updated_at_ms` (a `LEFT JOIN`
  on `pr_detail_state`). It returns the first PR with no detail, or
  with a detail older than its row. This is the rule
  `changed_since_detail` applied to a whole read. The function is
  removed.
- `start_prefetch` leaves out the open PR and the PR the detail fetch
  reads, then asks once. A failed read is logged and checked again in
  60 s, as before.
- Test: `cache::tests::the_prefetch_picks_the_first_pr_whose_detail_is_missing_or_old`.
  It covers order, a missing detail, an old detail, a current detail,
  a PR not stored and another host's PR. Changing `>` to `>=` makes it
  fail. The session's prefetch tests pass unchanged.

## Also seen

In the idle and no-change runs, the writer stores a prefetched
100-thread detail in a median of 12 to 20 ms. In bursts the p95 reaches
75 ms. That is about 300 new comments
with their search indexes each time, because the fake gives every PR
new threads. It runs on the writer thread, and reads do not wait for it
(WAL). It delays sync writes. A real PR with 100 new threads is rare.
This is not changed here.

## Data

- `run2/` has, per build, three reps of CSV and JSON, the commit and
  binary hash, and `load.txt`.
- `run1/` has the JSON counts and `tables.md`. Its CSVs are left out
  to keep the folder small.
- `jobs.tsv` holds the job aggregates; `machine.txt` the machine.

To reproduce, use report 49's `scripts/run_all.sh` and
`scripts/compare.py`.
