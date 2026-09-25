# 0007. Adaptive polling per data kind

Date: 2026-09-24
Status: Accepted. Supersedes parts of 0003. Review-queue source changed by 0013 (GraphQL search).
Pollers, search cap and lease replaced by 0015.

## Context
ADR 0003 assumed that ETag polling makes "did anything change" checks free,
and that the list's `updated_at` tells us when to refresh details. Two facts
break this:
- The Search API, our only cross-org "needs my review" query, sends no ETag
  even when authenticated (checked 2026-09-24). Each poll costs 1 of 30
  search requests per minute.
- A finished CI run does not change a PR's `updated_at`. Refreshing details
  only on `updated_at` leaves CI state stale.

## Decision
Poll each data kind on its own schedule, slow down when the user is away,
and coordinate processes through SQLite.

| Data | Focused | Away | Source |
|---|---|---|---|
| Review queue section | 60 s | 10 min, stop after 30 min idle | REST Search |
| CI of PRs with pending checks | 30 s | 5 min | GraphQL `nodes(ids:)` batch |
| PR on screen | 60 s | paused | GraphQL |
| Review decision and merge state of queued PRs | 10 min | 10 min | GraphQL batch |

- "Away" means `FocusLost`, or 5 minutes without a key press. No focus event
  ever means focused (tmux sends none by default).
- Global cap: 10 search requests per minute across all processes.
- Jitter ±10 % per interval and a random 0–10 s start offset.
- Backoff: `retry-after`, then `x-ratelimit-reset`, then full-jitter
  exponential from 60 s to 15 min. `next_allowed_at` lives in SQLite.
- `r` refreshes now, at most once per 5 s. After our own write, refresh the
  PR now and after 10 s.
- Several processes share one schedule: a lease row in `sync_state` taken
  with `BEGIN IMMEDIATE`. Other processes read the cache and repaint when
  `PRAGMA data_version` changes.
- ETags are still used on every endpoint that sends them.

## Why
- GitHub Desktop, VS Code's GitHub extension and gh-dash all poll lists
  slowly, the visible item fast, and slow down when hidden. VS Code (60 s
  visible, 5 min hidden) is closest to our case.
- 60 s per section with a global cap keeps freshness close to a browser tab
  while staying at a third of the search budget.
- SQLite already holds our state. Using it as the lock avoids a daemon.

Details: `docs/research/engineering/07-polling.md`.

## Consequences
- `sync_state` gains `next_due_at`, `next_allowed_at`, `lease_owner`,
  `lease_until`.
- The status bar shows "synced Ns ago" per section and a clear state when
  backing off.
- Multi-process coordination is part of the P0 sync worker. The M1 slice
  runs one process and one fetch.
