# The stored body in a long session

Date: 2026-11-26. Issue #788, from [report 74](74-gh-dash-benchmark.md).

## Result

- **Cause, measured:** the session loop awaited each save of a state
  file. A save writes the file, flushes it and its folder to the disk
  (`paths::write_private`), and takes 9 to 17 ms at the median. While
  the disk is busy it takes 0.7 s at the median and up to 2.3 s. `p`
  saves the view choices and Esc saves the visit. An `Open` sent after
  them waited behind the saves, so the stored body came late. Report 74
  pressed `p` `p` before each Enter. Its `j`, `p` and Esc samples end on
  the list's own rows, so they could not show a held session.
- **Reproduced:** under a busy disk (one process that writes 256 MB and
  flushes it, again and again), the build before the change showed the
  body after 1.1 s at the median. 116 of 116 opens were over 50 ms, and
  20 more never showed before the next key. Machine load was 2 to 7. That
  is report 74's slow block.
- **Change:** the saves go to a queue off the loop (`session/files.rs`).
  Under the same disk load the median is 1.6 ms. 32 of 127 opens are
  still over 50 ms: the cache read itself waits for the disk then (below).
- **Not met:** under 50 ms at p99. In a 33-minute live run with the
  change, p99 is 156 ms. 33 of the 34 slow opens had the stored PR read
  in 1 to 24 ms; the TUI took it from its queue 50 to 210 ms later,
  without a slow frame or a slow update. That also happens before the
  change (p99 104 and 212 ms). Its cause is not known (below).

## Method

A release build of `bab2863c`, and the same with the change, each with
a probe that logs numbers and fixed names only, from a thread of its own:

- each cache job over 5 ms (and each `get_pr`): reader or writer, the
  job's function name, time in the queue, time to run;
- the reader's wait at the WAL gate, each `empty_wal`, each state-file
  save;
- each arm of the session loop that held it over 3 ms, by command;
- the parts of `get_pr` (since review, detail, thread code, files,
  overlap, drift);
- in the TUI: Enter on a list row (`Action::Open`) to the first
  `Update::Pr` for that PR ("body"), the session's send to that update,
  frames over 5 ms, updates over 3 ms;
- a thread that sleeps 2 ms and logs a wake-up later than 25 ms.

The drive (live, public repos, read-only config, scratch directories,
deleted after): two sections, `repo:rust-lang/rust is:pr is:open` (1,000
rows) and `repo:cli/cli is:pr is:open`, and `[changes]` with three
repos. Each round: 8 × (`j`, `p`, `p`, Enter, Esc, 0.12 to 0.15 s apart,
1.2 s in the view); then Activity, Landed, `:next`, `:ci`, `r` (a sync of
the 1,000-row section) or `g`. World syncs, section syncs, file, request
and link reads, and prefetch ran as usual. 120×35, tmux. Load is the
1-minute load average of the 12-core Mac, which other sessions used to
build. "Never": the next key came first (1.2 s or more).

## Numbers

Enter to the stored PR in the TUI, ms:

| Run | Opens | Never | Median | p95 | p99 | Max | Over 50 ms | Save median / p99 | Loop holds by saves | Load |
|---|---|---|---|---|---|---|---|---|---|---|
| before, 36 min | 984 | 0 | 10.0 | 56.9 | 212.2 | 634 | 62 | 17 / 173 | 2,973 | 8 to 52 |
| before, 33 min | 896 | 0 | 10.8 | 35.2 | 103.7 | 185 | 30 | 12 / 75 | 2,703 | 5 to 36 |
| change, 33 min | 904 | 0 | 9.5 | 38.5 | 155.8 | 235 | 34 | 9 / 87 | 0 | 7 to 42 |
| before, busy disk, 6 min | 116 | 20 | 1,099.6 | 1,719.2 | 1,916.6 | 2,069 | 116 | 682 / 1,244 | 289 | 2 to 7 |
| change, busy disk, 6 min | 127 | 17 | 1.6 | 1,020.0 | 1,746.0 | 2,280 | 32 | 724 / 1,725 | 0 | 2 to 8 |

The two busy-disk runs ran one after the other in the machine's timing
turn, with the same disk load.

What the slow opens (over 50 ms) waited for, by the largest part:

| Run | Loop held by a save | Read ran long | Read queued | Taken by the TUI late | Loop busy, no save |
|---|---|---|---|---|---|
| before, 36 min | 10 | 3 | 0 | 46 | 3 |
| before, busy disk | 116 | 0 | 0 | 0 | 0 |
| change, 33 min | 0 | 1 | 0 | 33 | 0 |
| change, busy disk | 1 | 13 | 6 | 1 | 12 |

## What is left

1. **The TUI takes the answer late at load peaks** (33 of 34 slow opens
   with the change). The session sent the update in time. The TUI drew
   no frame over 21 ms and no update took over 3 ms, and the 2 ms
   heartbeat thread woke on time in all but one of them. They come in
   minutes with load over 20. Not known: whether the UI thread waits for
   the CPU, or a step of the loop under 3 ms runs many times. Next step:
   time each turn of the TUI loop and each wait in `Events::next`.
2. **The PR's read grows with the section.** `get_pr` took 0.7 ms at the
   start and 7 to 10 ms after 30 minutes, when the 1,000 rows had their
   file lists. Of that, the overlap takes 6 ms: it counts the other open
   PRs on the base, and reads columns behind each PR's body. The run
   read `get_pr` 4,372 times for 904 opens: the open, then other reads
   of the same PR after it. A covering index or an overlap read after
   the body would cut it; both are schema or core changes.
3. **On a busy disk the reads wait too.** `get_pr` took up to 3 s, the
   overlap part up to 3 s, and the reader waited up to 0.7 s at the WAL
   gate while `empty_wal` ran (up to 2.9 s). The cache writer and its
   checkpoint are #781's.

The fix is a loop that does not wait for the disk on the user's path.
It does not change what is saved, or when it is on the disk: the session
still saves each change in order, and before it ends.
