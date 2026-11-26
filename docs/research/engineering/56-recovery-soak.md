# Soak with the CLI on the TUI's cache: one 30-minute run

Date: 2026-11-11. Issue #413 (NEX-330). Build: `6ed257f0`, release.
This is the first part of the issue: the long run with the TUI and the
CLI on one cache, and integrity checks. It injects no faults. The
fault part waits for a scope decision on the issue: the fake host works
only in a debug build, with no waits and no retries
(`NGT_DEBUG_GITHUB_URL`), so it cannot test backoff or give release
numbers.

One run of 30 minutes shows no leak and proves none absent.

## What the script does now

`scripts/soak [minutes] [binary]` ran the TUI in tmux and wrote RSS,
CPU time, idle wakeups, cache size and WAL size once a minute. New:

- It copies the binary first, so another build cannot replace it.
- Once a minute the CLI reads the same cache: `ngt next` (the cache
  only) and `ngt doctor --full` (`integrity_check`,
  `foreign_key_check`, ngt's own times). `cli.csv` gets each exit
  status and time. The output goes to files and is never printed.
- After the TUI quits, `ngt doctor --full --verify` compares a sample
  of the cache with GitHub.
- It prints the least-squares growth per minute of RSS, cache and WAL
  after the warm-up, and exits 1 when a doctor run failed.

The fail path was proved: on a copy of a soak cache with 60 pages
overwritten, `ngt doctor --full` exits 1 with the cache check failed.

## The run

- Lima VM on Apple silicon: Linux 7.2 aarch64, 10 CPUs, tmux 3.8. The
  Mac had no tmux. Built with the VM's nightly (rustc 1.102.0, 2026-11-09),
  not the pinned 1.99.1.
- A live account, scratch directories, the script's config: one
  section (`repo:cli/cli is:pr is:open`), `[changes] repos` cli/cli and
  ratatui/ratatui. The built-in `:next` searches read the account's
  own queue as well. An empty cache at the start.
- Each minute: a PR, its diff, activity, landed, `:next`, `:ci`, then
  idle for the rest of the minute.

Samples: [`56-recovery-soak/`](56-recovery-soak/) (numbers only).

| Measured | Result |
|---|---|
| CLI runs on the shared cache | 30 `next`, 30 `doctor --full`: all exit 0 |
| `doctor --full --verify` at the end | exit 0; 20 PRs, 0 drift; the section, 0 missing, 0 extra; 20 landed commits, 1 differs (below) |
| RSS | 46 MB at the start, 51 to 63 MB after the warm-up |
| RSS growth after the warm-up | +0.39 MB a minute over 25 samples; flat at 62.2 MB for the last 9 |
| Cache | 2.1 to 11.4 MB, +0.26 MB a minute, still growing at the end |
| WAL | 3.6 MB at most, back under 0.4 MB at the end |
| CPU | 17 s in 30 minutes |
| Frames | 2,315; p95 2.5 ms; 2 over 16 ms (20.6 and 18.7 ms, the PR list) |
| Keys | 750; p95 3.2 ms; none over 16 ms |

## What it found

1. **`doctor --verify` warns about a landed commit whose stored link
   is right.** The squash merge commit of a merged PR in a private
   repo is stored with that PR. That is right: the PR's `mergeCommit`
   is this commit. GitHub's `associatedPullRequests` for the commit is
   empty, in GraphQL and in REST (`commits/{oid}/pulls`), five hours
   after the merge. `verify` reads only `commit_prs`, which uses that
   list, so it says the commit was pushed directly and counts drift.
   The sync found the link through the merged PR list. Two things
   follow: `verify` can warn falsely, and a place that has only
   `commit_prs` to go on would show such a merge as a direct push. Not
   filed yet.
2. **One slow `doctor --full`.** The run at minute 7 took 43 s; the
   others took 0.1 to 1.7 s. The two frames over 16 ms came in the
   same minute. Doctor does not log its steps, so the cause is not
   known. It happened once.
3. **RSS is not settled.** It rose from 51 MB at minute 8 to 62 MB at
   minute 20 and then stayed. The cache grew through the whole run,
   because a new cache reads its history for hours. A run on a warm
   cache, or a longer one, is needed to tell bounded from sustained
   growth. The hour on 2026-10-23 (`crates/ngt/AGENTS.md`) saw no
   growth.

## Not covered

Faults (403, 429, partial or malformed answers, disconnects), writes,
two accounts, selected IDs across a sync, and the FTS consistency
check. `integrity_check` and `foreign_key_check` do not prove that the
rows are true; `--verify` samples 20 PRs, one section and 20 landed
commits.

## Follow-up (2026-11-14)

[Report 59](59-sync-failure-recovery.md) adds bounded fault and recovery
checks through the real HTTP client, section sync and two account
caches. It also checks FTS5 indexes against their content. These are
automated tests, separate from this live soak. They do not establish
a release memory or timing bound.

## Second run (2026-11-25): main, and faults on one cache

Issue #413 (NEX-330). Build: `b10c5409`, release. The schema went from
80 to 90 since the first run; the preview beside the list, triage,
Viewed marks, scopes, the x-ray and the diff's line card came.
The run and the fault test each prove what they saw, and nothing more.

### What the script does now

- Its own tmux server, a read-only config (no key can write to GitHub)
  and public repos and issue tabs only. The built-in `:next` searches
  still read the account's queue, so the scratch folder holds private
  data; the samples here hold numbers and fixed words only.
- Even minutes run the cycle of the first run. Odd minutes run the newer
  views. The last 5 minutes get no key.
- A counter on the pane's output counts frames by their marker (3,522
  counted, 3,521 in ngt's own numbers). It keeps times and byte counts.
- It records the memory footprint (RSS drops when macOS compresses
  memory), the WAL each second, and context switches. macOS's IDLEW
  stayed 0 for 40 minutes on a busy Mac, so it is gone.
- A second writer: `ngt pr list --sync` each 5 minutes.

### The 40-minute run

Apple M3 Pro, macOS, tmux 3.6b, 24-bit colour (so the fades run), a live
account, an empty cache at the start. Other builds ran on the Mac, with
a load of about 8. Samples:
[`56-recovery-soak/2026-11-25/`](56-recovery-soak/2026-11-25/).

| Measured | Result | First run (Linux VM, 30 min) |
|---|---|---|
| CLI on the shared cache | 40 `next`, 40 `pr list`, 40 `doctor --full`, 8 `pr list --sync`: all exit 0 | 30 + 30, all exit 0 |
| `doctor --full --verify` | exit 0: 20 PRs, 0 drift; section 0 missing, 0 extra; 20 landed commits, 0 differ | 1 landed commit differed (#519, fixed) |
| RSS | 57 to 111 MB, 85 to 87 MB at the end | 46 to 63 MB |
| Footprint (macOS) | 32 to 81 MB; 67 to 72 MB from minute 13 | not measured |
| Slope after the warm-up | RSS −0.38, footprint +0.15 MB a minute over 30 samples | RSS +0.39 |
| Cache | 3.1 to 24.4 MB, +0.23 MB a minute. 11.6 MB of it are the bodies and search indexes of 1,016 issues | 2.1 to 11.4 MB, +0.26 |
| WAL, largest (each second) | 6.4 MB, in the first 3 minutes; at most 2.5 MB after minute 5 | 3.6 MB (once a minute) |
| WAL at the end | 0.06 MB before the quit, 0 after | under 0.4 MB |
| CPU | 26 s (0.65 s a minute); 0.28 s a minute with no key | 17 s in 30 min (0.57) |
| Frames | 3,521; p95 1.6 ms; largest 12.7 ms; none over 16 ms | 2,315; p95 2.5 ms; 2 over 16 ms |
| Keys | 909; p95 2.3 ms; none over 16 ms | 750; p95 3.2 ms; none |

The 43 s `doctor --full` of the first run did not come again: 41 runs,
the slowest 0.9 s.

### Against the first run's build, on the same Mac

The first run was in a Linux VM, so its memory numbers do not compare.
The build of the first run (`6ed257f0`) and main ran side by side for 20
minutes, with the first run's cycle only.

| Measured | `6ed257f0` | `b10c5409` |
|---|---|---|
| Footprint at minute 14 | 75.8 MB | 75.8 MB |
| RSS at minute 14 | 104.9 MB | 109.3 MB |
| Footprint slope, minutes 5 to 14 | +3.0 MB a minute | +2.8 |
| CPU to minute 18 | 11.9 s | 12.4 s |
| Largest WAL | 2.6 MB | 4.2 MB |
| Frames over 16 ms | 3 (largest 64 ms) | 2 (largest 50 ms) |
| Frames a minute with no key (5 minutes) | 24.0 | 29.0 |
| Second pair, 8 minutes with no key: frames a minute | 22.9 | 28.3 |
| Second pair: context switches in 10 s, median | 170 | 267 |

- **No memory regression.** Both builds take the same footprint. It grows
  for about 12 minutes and settles near 72 MB in the 40-minute run. A
  10-minute sample looks like a leak of 4 MB a minute and is none.
- **The slow frames are not ngt's.** Each spent 28 to 63 ms in the write
  to tmux, and at most 1.5 ms drawing.
- **About 5 more frames a minute with no key.** A debug build that logs
  each update shows `PreviewRefresh` twice a minute, each with a read of
  the preview. That update came after the first run (it refreshes the
  selected PR's preview each 30 s). It is the likely cause of the rest
  of the difference in context switches too; only the frames were
  counted by update.
- **The WAL's largest size** comes in the first minutes: a new cache
  stores more (issues, previews). `journal_size_limit` is 4 MB in both
  builds; a reader that holds a snapshot lets it grow past that.

### Frames when nothing happens

26 to 49 frames a minute in the 5 quiet minutes, 178 in all. 151 of them (85 %) wrote the 41 bytes of an empty frame: nothing
on screen changed. No animation runs on: the longest burst was 0.8 s
and at most 6 frames. The age tick is 2 of them a minute. The others
follow an update from the session (a debug build, 9 minutes): the
section's rows 14.2 a minute (one for each search page of 10 PRs, two
syncs a minute), the preview 6.2, the sync's start and end 4.1, the
feeds 2.8, `PreviewRefresh` 2.0. `frame_after_update` asks for a frame
for every update, so an update that changes nothing draws too. The cost
is 0.28 CPU s a minute with the sync itself in it.

**Since then (2026-11-25): an unchanged frame is not written.** `Out`
holds a whole frame before its one write. A frame with no changed cell
and the same cursor is dropped there: no markers, no write, no flush.

| 10 minutes with no key, side by side, live account | Before | After |
|---|---|---|
| Frames written | 288 (28.8 a minute) | 46 (4.6) |
| Frames of 41 bytes in the whole run | 329 of 457 | 0 of 127 |
| CPU, 9 of the minutes | 2.22 s | 2.16 s |
| Context switches in 10 s, median (mean) | 239 (376) | 244 (324) |

So the terminal gets 84 % fewer frames, and ngt's own CPU and context
switches stay within the noise. What tmux or the terminal saves was not
measured. Samples: `idle-write-before.csv` and `idle-write-after.csv`.

A scratch build that logs each update and each frame, 10 quiet minutes
(380 updates, 20 age ticks, 301 frames drawn, 237 of them unchanged):

| Updates | | Unchanged frames after | |
|---|---|---|---|
| `Section` | 142 | `Section` alone | 85 |
| `Preview` | 60 | `Preview` alone | 40 |
| `EventsChanged` | 42 | `EventsChanged` | 40 |
| `SectionSizes` | 42 | the age tick | 20 |
| `Syncing` | 40 | `PreviewRefresh` | 20 |
| `Values` | 23 | `Preview`, `Section` and `SectionSizes` | 18 |
| `PreviewRefresh` | 20 | others | 14 |

The draws took 278 ms of 2.48 s CPU, the unchanged ones 219 ms: 22 ms a
minute. They stay. The step that draws also asks for the preview reads
(`ask_prefetch`; `PreviewRefresh` needs the frame after it), sends a
command again and sets the next timers, so an update that skips it can
lose one of them.

The fault test checks the same against the fake host: 0 frames in 4 s
once the marks of the last change have faded (at most 3 seen, when a
timer ran).

### Faults against the TUI and the CLI on one cache

`crates/ngt/tests/fault_soak.rs` runs the debug binary in tmux and as a
command on one cache, with a second account's cache beside it, against a
scripted fake host. Each fault meets the TUI, then the CLI; then the host
answers again, with one PR changed, one gone and one new:

| Fault | What holds |
|---|---|
| dropped connection, HTTP 403, HTTP 429 with `retry-after`, malformed JSON, an answer past the read timeout | the rows, their stable IDs, heads and times equal the good ones; the last good sync's times do not move; the error's code is stored; the TUI says the failure and the age; the CLI exits 1 or 5, with the code, and reads the old rows with `synced_at_ms` |
| the second page fails | whole rows the host gave may show; none is removed |
| a short answer (one page, the host counts more) | not complete: no member leaves |
| a late answer | the old rows stay, for the CLI too, until it is whole |

After each one a whole sync applies the update and the removal and clears
the error on both front-ends; the chosen row stays chosen. After the
429 the CLI sends no request while the hold lasts. A burst of 800 new PRs
comes from the TUI and the CLI at once. Then, after each step:
`quick_check`, `foreign_key_check`, the FTS5 check of every index against
its content, rows without an owner, and neither account's text in the
other's search. With a slow reader holding a snapshot the WAL grew to 52
MB in the burst; a checkpoint after it left 0.

The short run takes 35 to 40 s (two tests that share the time) and is in
the suite. The long run takes its minutes as `NGT_SOAK_MINUTES`:
`NGT_SOAK_MINUTES=20 cargo test -p ngt --test fault_soak -- --ignored
--nocapture`. On 2026-11-25 it ran 72 faults and 9 bursts in 13.5
minutes, with the real waits, and 56 faults in 10 minutes; both passed.

What it does not show: a debug build sends with no gaps and no retries,
so the client's own pacing and retries are not tested. The waits in the
cache are: the short run ends a stored wait by hand, the long run waits
it out. A machine without tmux skips it, as CI's check job does.

**Proof.** Five rules were broken on purpose, one at a time, and each
failed at its own assertion: a failed fetch that deletes the section's
members; an error the TUI does not show; a short answer that prunes; a
CLI that ignores the stored hold; a failure that moves the last good
sync's time. The source came back from a copy.

### The cache grew from 34 to 139 MB while the bodies stayed the same

In the long run each burst changes the titles of the same 900 PRs. Their
bodies (4 KB each, 5.5 MB) stay. The `pr_fts` and `pr_trigram` indexes
of the same text grew from 27 MB to 127 MB, then fell, and the file kept
its largest size. Copies after each burst, with `dbstat`:

| After | File | Free pages | `pr_fts` | `pr_trigram` |
|---|---|---|---|---|
| 1 burst | 34.6 MB | 0.5 MB | 7.6 MB | 19.4 MB |
| 2 | 62.1 | 1.3 | 15.1 | 38.4 |
| 6 | 118.0 | 1.2 | 31.7 | 77.5 |
| 8 | 134.5 | 0.1 | 30.8 | 95.9 |
| 9 | 139.0 | 55.5 | 38.3 | 37.6 |
| `optimize` on the last | 139.0 | 105.0 | 7.5 | 19.1 |
| and `VACUUM` | 33.9 | 0 | 7.5 | 19.1 |

(Follow-up the same day: the daily prune now merges each index a part at a
time when it deletes no PR or issue, `cache-schema.md`, "Retention". Titles in
indexes of their own would make 900 changed titles 7 ms instead of 1.9 s,
but change the ranking and need a schema step.)

A changed title indexes the body again: a delete marker and a new copy.
FTS5 drops them when it merges the segments, so the size is a sawtooth.
A second measure rewrote titles in a copy 72,000 times in a whole list
of 900 and 15,000 times, 10 rows at a time: the two indexes took 27 MB
live and at most 143 MB (5.4 times), and the file at most 160 MB (4.7
times).

**It is bounded**, at about 5 times the live index, and it is not a
defect: no row or text is wrong, and `quick_check` and the FTS5 check
pass. Two things to know: free pages stay in the file (ngt has no
`VACUUM`), and `optimize` runs only after a prune that deleted a PR. A
real section changes a few titles a day; the 40-minute run's file had 2
free pages of 5,946.

### What it found

1. #760: after a failure the open TUI waits out its own backoff (at
   least 60 s after a host error, up to 15 min) although another
   process synced the section well. The rows have their age and the
   failure, so nothing is false. `r` shows the new rows. (Fixed: ADR
   0015, amendment of 2026-11-25; the soak presses no `r` now.)
2. #761: pages of one sync that come while change marks are pending go
   above one another, so the list holds the last page's rows on top
   under `newest update first`.

### Not covered

Writes, a second TUI on the same cache, a host slower than one answer
at a time, and a run on a warm cache of many repos. The soak's search
for `doctor --verify` samples 20 PRs, one section and 20 landed commits.
