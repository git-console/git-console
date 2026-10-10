# 0029. A read-only connection beside the cache's writer

Date: 2026-10-10
Status: Accepted 2026-10-10 (founder chose option 1 of NEX-187).

## Context
One thread owned the cache's only connection and ran every job in order
(ADR 0010, `cache/mod.rs`). A read therefore waited for the write before
it. NEX-150 measured it (release, 10,000 PRs with comments and commits):

- The daily prune, which runs after the first good sync of the day, held
  every search and PR open for about 530 ms when 100 PRs left, and 1,220
  ms when 8,000 PRs left. Most of that is FTS5 `optimize`, which the
  privacy rules need (NEX-32, NEX-83).
- A 50-PR section sync write delayed a read by about 22 ms.

The budget is 16 ms from key to screen.

## Decision
The cache keeps one writer thread, which runs every `call`, and adds one
reader thread with its own connection, which runs every `read`. The
reader's connection is `query_only`. In WAL mode it reads the last
committed state and never waits for the writer.

## Why
- SQLite in WAL mode lets readers and one writer run at once. Each
  logical change is already one transaction, so a reader never sees half
  a change (AGENTS.md). Read jobs already went through `Cache::read`, and
  none writes.
- The other options lost:
  - **Run the prune when the user is idle.** The 0.5 s stall stays; it
    only moves.
  - **An incremental FTS5 `merge` instead of one `optimize`.** It needs
    new proof that deleted text leaves the file, and sync writes still
    delay reads.
  - **A pool of readers.** One reader is enough: reads are short (search
    4 ms at 10,000 PRs), and the reader keeps NEX-145's rule that a
    replaced read never runs.

## Consequences
- **Emptying the WAL.** A checkpoint cannot truncate the WAL while a read
  holds a snapshot. The prune must empty the WAL (NEX-83), so the reader
  holds a gate shared for each job, and `write::empty_wal` takes the gate
  whole. It waits for one short read at most, never for another process.
- **Close order.** The last connection to close folds the WAL into the
  file. With both closing at once the WAL stayed after the cache closed
  (a cache test caught it), so the writer waits for the reader thread
  before it closes.
- **Ordering.** A read sees every write that finished before it was sent,
  not a write still queued or running. Code that needs a write first must
  await it, as the session already does. Tests that read while the
  session writes must wait for the session's step, not for a queue.
- **Same rules on both threads.** The reader checks before each job that
  the file is still this handle's cache (NEX-125).
- **Memory.** The reader adds a second connection's page cache (about
  2 MB by default).
