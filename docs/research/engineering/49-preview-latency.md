# Selection to correct preview under background work

Date: 2026-11-07. Baseline: `d302cd23` (the harness alone). Candidate:
`d26823b3`. Issue #412 (review finding P3,
[review 42](42-system-review.md)). It builds on
[report 44](44-preview-dispatch.md) (dispatch) and
[report 45](45-colour-cancellation.md) (colouring), and does not reopen
either.

## Result

A key took a median of 10 to 12 ms to show the selected PR's preview.
About 8 ms of that was a wait, not work. The cache answered in a median
of 1.4 ms, then the answer waited for the next update frame. The frame
limit (8.3 ms, 120 frames a second) holds update frames (NEX-218).

Now the answer to the read a key started draws at once, as the key's
own frame does. Pooled over every scenario, key to correct preview went
from a median of 10.6 to 5.5 ms, a p95 of 13.1 to 10.7 ms and a p99 of
14.1 to 12.4 ms. No scenario showed a stale preview, before or after.
Every selection that a later one did not replace was shown.

The next stage is the preview read itself: a median of 3.5 ms for a PR
with 100 stored review threads or a 65 KB description, and a p95 of 8
to 11 ms while the session stores prefetched details. This report
measures that stage and does not change it.

## The journey

`crates/ngt/tests/preview_latency.rs` (ignored, release build) wires
the real session, cache, GitHub client, app and event source
(`ngt_tui::event::Events`, with its frame limit) as `ngt` wires them.
Two things differ from a run in a terminal:

- GitHub is a fake on a loopback port, with no added delay.
- Keys come from a fixed schedule, and frames are written to
  `io::sink()`.

Fixture: one section of 400 open PRs in one repository. Every 5th PR has
a stored detail with 100 review threads of 3 comments each, built from
a real answer (cli/cli#13788). PRs whose number ends in 0 or 3 have a
65,000-character description: prose, a table and code blocks. So the
PRs ending in 0 have both. Each description starts with a marker line.
Each PR has its own update time, so the list is in number order. The
screen is 200×50. Before the schedule starts, the first sync stores
every PR and `g` moves to the first row.

Scenarios (fixed schedules):

| Scenario | Keys | Syncs during the keys |
|---|---|---|
| `idle_held` | 240 × `j`, every 33 ms (key repeat) | none |
| `idle_settled` | 120 × `j`, each 50 ms after the last preview shows | none |
| `no_change_held` | held | every 300 ms, nothing changed |
| `one_update_held` | held | every 300 ms, 1 PR updated |
| `burst_held` | held | every 300 ms, 60 PRs updated (they move to the top) |
| `burst_settled` | settled | the same burst |
| `superseded_burst` | 100 pairs: 2 keys 4 ms apart, every 120 ms | the same burst |

Background work in every scenario: the app's detail prefetch after each
frame, which the fake answers with a 100-thread detail that the session
stores. In the sync scenarios there are also section syncs (13 search
pages each), the waiting reads, and the cache writes that follow them.
The preview path never asks for syntax colouring: `colour_commands` is 0
everywhere. Colouring runs only in the diff view, and report 45 covered
it there.

## Timing boundary

Monotonic clock (`tokio::time::Instant`). Each selection is matched by
a generation number and the PR's stable ID:

| Timestamp | When | Includes |
|---|---|---|
| `key` | the first key since the last selection, read from `Events` | crossterm's decoding is not involved (keys are events, not bytes); excludes the terminal and the OS input path |
| `sel_frame` | end of the frame that drew the new selection | the app's key handling and a full draw |
| `cmd` | the preview read sent to the session (`Command::Preview`) | — |
| `arrived` | the session's answer for that PR | session dispatch, the cache read and building the view |
| `shown` | end of the first frame whose preview pane holds that PR's marker | the app's update, the frame wait, ratatui's diff and crossterm's encoding into the synchronized-update markers |

A loading frame never counts as `shown`. The timing ends when the
frame's bytes are written, so it excludes the terminal emulator's
parsing and rendering, the compositor and the display.
`crates/ngt/tests/terminal.rs` covers the pseudo-terminal path for
plain keys (ADR 0014). It also excludes the network: preview reads
come only from the cache. First-use hydration (the detail prefetch)
runs during the journey as background load and is not timed.

Counted per scenario:

- **stale delivery:** an answer for a PR the cursor has left.
- **stale display:** a frame whose pane shows another PR, after the
  read for the new selection was sent.
- **superseded:** a selection replaced before it was shown.
- **reread:** the selected PR read again with no key since, because a
  sync changed its row. A reread is not a new selection.

## Method

- Machine: Apple M3 Pro (12 cores, 36 GB), macOS 26.5.2 (25F84), rustc
  1.99.1 (aarch64-apple-darwin, LLVM 23.1.1). See `machine.txt`.
- Separate worktrees and target directories for baseline and candidate.
  Binary SHA-256: baseline `fa7022ad…`, candidate `e3db90e3…` (see
  `binary.sha256`).
- Both binaries were built first. Then the reps alternated: baseline,
  candidate, baseline and so on, three of each, so drift on the machine
  hits both builds alike. Each rep runs all seven scenarios. Times are
  pooled over the three reps.
- With pooled samples of 300 to 720 per scenario, a p99 is the 3rd to
  7th slowest sample. Read it as a tail indication, not a precise
  estimate; the pooled table at the end has 3,900 samples.
- `not-alternating/` holds one more rep of each build. A bug in the
  script (`seq 1 0` prints `1 0` on macOS) ran them back to back while
  building. They are kept, but left out of the tables.

Raw samples: [`49-preview-latency/`](49-preview-latency/). There is one
CSV per scenario per rep (one row per selection, times in µs from the
start), and a JSON summary with the counts. To reproduce:
`scripts/run_all.sh <out> <baseline worktree> <candidate worktree>
<target root>`, then `scripts/compare.py <out>`.

### A harness flaw found on the way

The first round measured the same change, with similar medians, but on
the wrong rows. All PRs had the same update time, and the cache orders
equal times by insertion. The PRs with stored details were inserted
first, so they sat below the 240 rows the keys reached. The 65 KB
descriptions were on the same PRs, so no large PR was ever selected.
That round also counted a sync's reread of the selected row as a new,
keyless selection, and marked the real one superseded. Both are fixed
in the harness commit. Every number here comes from the fixed harness:
852 selections of 100-thread PRs and 540 of 65 KB descriptions per build.

## Baseline: where the time went

Pooled over every scenario (ms):

| Stage | Median | p95 | p99 | Max |
|---|---|---|---|---|
| key → selection frame | 0.5 | 3.4 | 3.6 | 9.8 |
| read sent → answer arrived | 1.7 | 9.0 | 11.9 | 41.8 |
| answer arrived → shown | 7.5 | 9.9 | 10.8 | 17.8 |
| key → shown | 10.6 | 13.1 | 14.1 | 53.4 |

The answer waited for the frame limit. After a key's frame, the next
update frame can draw only 8.3 ms later. The read was sent right after
the key's frame and answered in about 1.5 ms, so it waited about 7 ms.
That made up 70 % of the median.

## The change

`App::ask_prefetch` records the new row whose preview it asks for
(`preview::Key::of_read`). When `App::update` gets that row's answer
(`Key::of_answer`: the PR, a failed read, a PR by number from the
cache, or a landing's runs), `take_answered` returns true once.
`ngt_tui::frame_after_update` then asks for an input frame, which draws
at once; any other update asks for an update frame, as before.

These keep the frame limit:

- a second answer for the same row (a sync changed it);
- a late answer for a row the cursor left;
- a host read's answer after the cache had none;
- every other update.

Test: `render.rs`
`preview::only_the_answer_for_a_new_row_draws_at_once`.

This adds no worker, cache or scheduling layer. It moves one frame
request, at the stage the measurement blamed.

## Candidate against baseline

All times in ms, baseline → candidate, 3 reps pooled; superseded
selections excluded.

### Key → shown

| Scenario | n base / cand | Median | p95 | p99 | Max |
|---|---|---|---|---|---|
| burst_held | 720 / 720 | 11.6 → 5.6 | 13.3 → 9.8 | 13.9 → 11.1 | 15.0 → 11.7 |
| burst_settled | 360 / 360 | 11.3 → 7.1 | 12.9 → 11.3 | 13.5 → 12.3 | 20.5 → 13.2 |
| idle_held | 720 / 720 | 10.0 → 5.3 | 11.7 → 10.4 | 14.5 → 12.9 | 21.9 → 22.6 |
| idle_settled | 360 / 360 | 10.2 → 6.8 | 12.8 → 12.0 | 18.0 → 14.1 | 53.4 → 22.1 |
| no_change_held | 720 / 720 | 10.0 → 3.9 | 11.4 → 10.1 | 18.6 → 14.3 | 20.9 → 21.6 |
| one_update_held | 720 / 720 | 11.2 → 5.9 | 13.2 → 9.8 | 13.9 → 11.5 | 16.3 → 19.6 |
| superseded_burst | 300 / 374 | 11.8 → 4.6 | 13.2 → 8.8 | 13.7 → 9.9 | 20.4 → 12.1 |

### Answer arrived → shown

| Scenario | n base / cand | Median | p95 | p99 | Max |
|---|---|---|---|---|---|
| burst_held | 720 / 720 | 8.0 → 1.7 | 10.1 → 2.5 | 11.1 → 2.6 | 12.0 → 5.4 |
| burst_settled | 360 / 360 | 6.5 → 1.7 | 9.8 → 2.7 | 10.9 → 3.0 | 11.7 → 3.3 |
| idle_held | 720 / 720 | 6.3 → 0.6 | 9.8 → 0.8 | 10.6 → 0.9 | 10.8 → 2.6 |
| idle_settled | 360 / 360 | 3.9 → 0.8 | 9.1 → 1.1 | 9.7 → 1.2 | 10.7 → 2.3 |
| no_change_held | 720 / 720 | 7.5 → 0.6 | 9.8 → 0.8 | 10.6 → 0.9 | 11.7 → 2.3 |
| one_update_held | 720 / 720 | 7.5 → 1.6 | 10.1 → 2.5 | 10.9 → 2.7 | 13.2 → 6.1 |
| superseded_burst | 300 / 374 | 8.3 → 1.6 | 10.5 → 2.3 | 11.3 → 2.8 | 17.8 → 3.1 |

In the burst scenarios, arrived → shown stays 1.6 to 1.7 ms. That is
the draw itself while 60 PRs move in the list. Without a burst it is
0.6 ms.

### Read sent → answer arrived (unchanged stage)

| Scenario | n base / cand | Median | p95 | p99 | Max |
|---|---|---|---|---|---|
| burst_held | 720 / 720 | 1.5 → 1.4 | 4.8 → 4.7 | 6.2 → 6.1 | 6.7 → 6.5 |
| burst_settled | 360 / 360 | 2.4 → 2.0 | 6.2 → 5.9 | 7.0 → 6.7 | 8.7 → 7.4 |
| idle_held | 720 / 720 | 2.9 → 4.1 | 9.8 → 9.3 | 13.0 → 11.7 | 17.5 → 21.4 |
| idle_settled | 360 / 360 | 5.8 → 5.5 | 11.5 → 10.8 | 14.3 → 12.7 | 41.8 → 16.2 |
| no_change_held | 720 / 720 | 2.0 → 2.7 | 9.6 → 9.1 | 12.6 → 12.5 | 17.4 → 15.8 |
| one_update_held | 720 / 720 | 1.6 → 1.6 | 5.9 → 5.9 | 6.5 → 6.5 | 8.0 → 7.2 |
| superseded_burst | 300 / 374 | 1.5 → 1.4 | 5.3 → 4.8 | 5.7 → 6.0 | 6.8 → 7.2 |

The read itself did not get slower; its p95 and p99 are the same or
lower. The idle medians move between reps of either build, for
example 2.9 against 4.1.

### By PR kind, every scenario pooled

| Stage | Kind | n base / cand | Median | p95 | p99 | Max |
|---|---|---|---|---|---|---|
| key → shown | all | 3900 / 3974 | 10.6 → 5.5 | 13.1 → 10.7 | 14.1 → 12.4 | 53.4 → 22.6 |
| key → shown | 100-thread detail | 852 / 853 | 10.3 → 7.9 | 12.6 → 11.8 | 13.8 → 12.8 | 53.4 → 22.6 |
| key → shown | 65 KB description, no detail | 540 / 543 | 10.6 → 6.9 | 12.6 → 10.8 | 13.8 → 12.1 | 20.9 → 13.6 |
| key → shown | plain | 2508 / 2578 | 10.7 → 5.3 | 13.2 → 8.4 | 14.2 → 11.0 | 21.9 → 22.1 |
| read → arrived | 100-thread detail | 852 / 853 | 3.5 → 3.4 | 11.1 → 10.4 | 11.8 → 11.1 | 41.8 → 21.4 |
| read → arrived | 65 KB description, no detail | 540 / 543 | 3.6 → 3.7 | 8.3 → 8.0 | 12.1 → 10.3 | 14.5 → 12.4 |
| read → arrived | plain | 2508 / 2578 | 1.4 → 1.4 | 6.8 → 6.2 | 11.8 → 9.8 | 16.3 → 16.2 |

### Counts, 3 reps summed: baseline → candidate

| Scenario | Frames | Stale deliveries | Stale displays | Superseded | Not shown |
|---|---|---|---|---|---|
| burst_held | 1829 → 1924 | 61 → 48 | 0 → 0 | 0 → 0 | 0 → 0 |
| burst_settled | 1245 → 1267 | 36 → 36 | 0 → 0 | 0 → 0 | 0 → 0 |
| idle_held | 1446 → 1446 | 0 → 0 | 0 → 0 | 0 → 0 | 0 → 0 |
| idle_settled | 726 → 727 | 0 → 0 | 0 → 0 | 0 → 0 | 0 → 0 |
| no_change_held | 1493 → 1509 | 0 → 1 | 0 → 0 | 0 → 0 | 0 → 0 |
| one_update_held | 1504 → 1521 | 24 → 25 | 0 → 0 | 0 → 0 | 0 → 0 |
| superseded_burst | 1530 → 1621 | 165 → 175 | 0 → 0 | 300 → 226 | 0 → 0 |

The JSON summaries also hold syncs, searches, rereads and refreshes.
The syncs and searches are the same for both builds in every scenario
with syncs.

Frames grew by 0 to 6 %. The extra frames are answers that used to
join a later update frame. In `superseded_burst`, 74 fewer first keys
of a pair were superseded. The first row's preview now shows in the
4 ms before the second key. That is a correct preview, shown sooner.
It cost one more frame of about 1.7 ms.

## Budgets

Neither product budget moves. With the change, keystroke to repaint
(16 ms) holds for the preview too, at p99 in every scenario. Before,
`no_change_held` and `idle_settled` went over it at p99 (18.6 and
18.0 ms). Four single samples go over it, at 19.6 to 22.6 ms. In three
of them the read took 16 to 21 ms. In the fourth, the key's own frame
took 17.3 ms, the only frame that slow among 3,974 selections. The 16 ms budget is for repainting, not
for reading or hydrating a detail. The cold-start budget (100 ms) is
not on this path.

## What is left

The read is now the largest stage for large PRs. It has a median of
3.5 ms and a p95 of 10 to 11 ms with 100 threads. A plain PR takes 1.4
ms at the median, so most of the time goes to the threads. The tail
grows while the session stores prefetched details, even with no sync
running (`idle_*`, p95 9 to 11 ms). Before any change, three things
need measuring:

- whether the preview read waits behind those writes (the WAL gate,
  #416), or competes with them for CPU;
- how much of the 3.5 ms goes to loading threads and comments that the
  preview does not show;
- whether the description's size matters on its own: 65 KB costs the
  same 3.6 ms as 100 threads.

This needs no new layer. It needs a split of the session's read into
its own timestamps, in the same harness.

The harness's fake does not serve the repository events endpoint. The
activity sync logs `not found` for it once per sync. That is background
work this journey does not need. (Fixed in NEX-332: the fake answers
`GET /repositories/4242/activity` with an empty list and an ETag. A run
on 2026-11-14 logged 0 `not found` lines, against 13 before.)

## The PR view's body (#787, 2026-11-25)

[Report 74](74-gh-dash-benchmark.md) found the same wait on Enter: the
stored body showed 11.6 to 12.0 ms after the key. `App` now keeps the PR
that a key opened (`opening`); its first stored answer, with its view on
top, draws at once. A later answer (the read from GitHub), and one for a
view the user left or covered, keep the frame limit. Test: `render.rs`
`preview::only_the_first_answer_of_an_opened_pr_draws_at_once`.

Two scenarios measure it: `idle_open` and `burst_open`, 120 × (`j`,
Enter, Esc), with the same fake, fixture and syncs as above. `shown` is
the first frame of the PR's view with its description. Baseline: the same
commit without the one line that keeps `opening`. Three reps per build in
turn, n = 360, 0 not shown, 0 stale displays; the machine's load fell
from 30 to 1 during the reps. ms, baseline → candidate:

| Scenario | Stage | Median | p95 | p99 | Max |
|---|---|---|---|---|---|
| idle_open | key → shown | 12.0 → 2.9 | 13.3 → 5.8 | 14.7 → 7.6 | 36.9 → 9.2 |
| idle_open | read sent → answer arrived | 1.4 → 1.3 | 3.7 → 2.9 | 4.0 → 4.5 | 34.3 → 6.4 |
| idle_open | answer arrived → shown | 10.3 → 1.4 | 11.8 → 2.6 | 12.1 → 2.8 | 14.5 → 4.1 |
| burst_open | key → shown | 11.8 → 2.9 | 13.4 → 5.3 | 14.0 → 7.6 | 14.5 → 8.3 |
| burst_open | answer arrived → shown | 10.1 → 1.3 | 11.6 → 2.3 | 12.1 → 2.9 | 12.7 → 3.2 |
| idle_settled | key → preview shown (unchanged) | 3.8 → 3.5 | 9.2 → 8.5 | 11.5 → 10.1 | 13.2 → 13.0 |

The session here has no state directory, so it saves no files. The slow
block of report 74 is #788, not this wait.
