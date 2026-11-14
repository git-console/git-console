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
