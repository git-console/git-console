# Poll intervals and adaptive polling

Date: 2026-09-24. For NEX-11 and the P0 sync worker. Corrects parts of
`04-github-sync.md` and ADR 0003.

## 1. Hard facts

- **Search sends no ETag, also when authenticated.** Checked on 2026-09-24 with the founder's `gh` token: `GET /search/issues?q=is:pr+is:open+review-requested:@me…` returned `200`, `Cache-Control: no-cache`, no `ETag`, `X-Ratelimit-Resource: search`, `X-Ratelimit-Used: 1`. A control call to `/repos/cli/cli/pulls` returned an `Etag` and used the `core` bucket. Every search poll costs 1 of 30 search requests per minute.
  The endpoint docs still list "304 Not modified". https://docs.github.com/en/rest/search/search
- Unauthenticated probes showed ETags and `max-age=60` on pulls, issues, commit status and check-runs.
- A 304 is free only on the primary limit and only when authenticated. https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api
- `X-Poll-Interval` appears on notifications and events (60 s) and on `HEAD /repos/{o}/{r}/git` (3600 s, used by GitHub Desktop for fetch). Not on search, pulls, status or check-runs.
- GitHub best practice: poll "only as often as you need to, on a fixed schedule"; serial requests; honour `retry-after`; continuing while limited "may result in the banning of your integration". https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api

## 2. How other tools poll

| Tool | Behaviour | Source |
|---|---|---|
| gh-dash | Section refetch every 30 min by default; repo view PRs every 60 s | https://github.com/dlvhdr/gh-dash/blob/main/internal/config/parser.go |
| GitHub Desktop | PR list every 30 min, focused only; commit status every 3 min, focused only; fetch per `x-poll-interval` with 0–30 s skew "to prevent clients from accidentally syncing up" | https://github.com/desktop/desktop/blob/development/app/src/lib/stores/helpers/pull-request-updater.ts , https://github.com/desktop/desktop/blob/development/app/src/lib/stores/helpers/background-fetcher.ts |
| VS Code GitHub PRs | Open PR view 60 s while visible, 5 min hidden, immediate refresh when visible again | https://github.com/microsoft/vscode-pull-request-github/blob/main/src/github/issueOverview.ts |
| JetBrains | Manual refresh only | https://www.jetbrains.com/help/idea/work-with-github-pull-requests.html |
| octo.nvim | Opt-in polling, 10 s, tracked buffers only | https://github.com/pwntester/octo.nvim |
| lazygit | git fetch 60 s | https://github.com/jesseduffield/lazygit/blob/master/docs/Config.md |
| gh `pr checks --watch` | 10 s; parallel runs used up 5,000 GraphQL points/hour for one user | https://github.com/elecnix/lifedraft/issues/274 |

Takeaway: lists poll slowly, the thing on screen polls fast, everything slows down when hidden.

## 3. Adaptive polling patterns

- Do not poll when hidden; refresh at once when visible. MDN Page Visibility API; SWR defaults `revalidateOnFocus: true`, `refreshWhenHidden: false`, `focusThrottleInterval: 5000`. https://swr.vercel.app/docs/api
- crossterm reports focus only after `EnableFocusChange`. tmux `focus-events` is off by default, so "no focus event ever" must mean "focused". A detached tmux session sends no `FocusLost` (UNVERIFIED), so an idle timer is also needed.
  https://docs.rs/crossterm/latest/crossterm/event/struct.EnableFocusChange.html , https://github.com/tmux/tmux/blob/master/options-table.c
- Jitter: AWS recommends full jitter for backoff; GitHub Desktop skews its schedule. https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/

## 4. What changes a PR's `updated_at`

- **CI completion does not.** Probe: in rust-lang/rust 5 of 6 open PRs had check runs completed after the PR's `updated_at` (for example #159084: updated 11:37:48, last check 11:46:59). In cli/cli 2 of 6. Not documented by GitHub, but the data is clear.
- A submitted review appears to update it (8 of 8 cli/cli PRs consistent; small sample, UNVERIFIED).
- `reviewDecision` and `mergeStateStatus` can change with no event on the PR (branch protection, base branch moves). UNVERIFIED either way.
- Commit status and check-runs endpoints return ETags. A GraphQL `nodes(ids:)` batch for `statusCheckRollup { state }` costs about 1 point for up to 100 PRs.

## 5. Several processes

- Several TUI panes, plus the CLI and MCP later, would multiply search use: 3 panes × 5 sections = 15 of 30 per minute.
- gh `--cache` is a per-process TTL file cache with no cross-process lock; it even caches 429 responses. https://github.com/cli/go-gh/blob/trunk/pkg/api/cache.go
- atuin coordinates through a last-sync timestamp, and optionally a daemon on a unix socket. https://blog.atuin.sh/atuin-v18-3-0/
- SQLite can coordinate: WAL allows readers across processes, `BEGIN IMMEDIATE` takes the write lock, `PRAGMA data_version` tells a reader the file changed. https://www.sqlite.org/pragma.html#pragma_data_version

## Conclusions

| Data | Focused | Unfocused or idle 5 min | Notes |
|---|---|---|---|
| Review queue sections (Search) | 60 s per section | 10 min; stop after 30 min idle | Serial; global cap 10 search requests/min; compare results by set of (`node_id`, `updated_at`) |
| CI of PRs with pending checks | 30 s | 5 min | One GraphQL `nodes(ids:)` batch; stop when CI is final; restart when head SHA changes. Never keyed on `updated_at` |
| PR on screen | 60 s, and on open if older than 30 s | paused | GraphQL detail |
| Review decision and merge state of queued PRs | 10 min | 10 min | Catches changes with no PR event |

- Focus: enable focus events; no events means focused; also slow down after 5 minutes without a key; on `FocusGained` refresh the visible view once, at most every 10 s.
- Jitter: each interval × uniform(0.9, 1.1), plus a random start offset of 0–10 s per process.
- Backoff: `retry-after`, then `x-ratelimit-reset`, then full-jitter exponential from 60 s capped at 15 min. Store `next_allowed_at` in SQLite. Never cache error responses.
- `r` refreshes the visible view now, respecting `next_allowed_at`, at most once per 5 s. After our own write, refresh that PR now and again after 10 s.
- Several processes: the SQLite cache is the lock. `sync_state` holds `next_due_at`, `next_allowed_at`, and a 30 s lease. A process takes the lease with `BEGIN IMMEDIATE` before a network call; losers skip. Readers repaint on `PRAGMA data_version` change. No daemon unless MCP later needs push.
- Budget: at most 10 search requests/min in total and a few GraphQL points/min, far below all limits for any number of processes.
