# Speed and data accuracy: what established tools do

Date: 2026-09-27. How Codex CLI, Claude Code, helix, yazi, gitui,
lazygit, k9s, fzf, nucleo, television, atuin, zellij, bottom, btop,
Kubernetes client-go, Linear, Replicache/Zero, ElectricSQL, gh, gh-dash
and others stay fast and keep their data true, compared with ngt on
`89cf153`. It builds on docs 02, 03, 07 and 24 and does not repeat them.
Evidence: **H** source, docs or issue read; **M** secondary; **L** not
checked. The issues that act on this doc are in "Conclusions".

## 1. Rendering and input

- **Draw on demand, join requests, cap the rate.** Codex keeps one frame
  deadline and caps at 120 fps (`frame_requester.rs`); fzf keeps events in
  a map, so many requests give one redraw; television keeps only the last
  `Render`; zellij debounces renders by 10 ms; bottom draws only on an
  event. ratatui's maintainers: "only render when there's updates (not at
  some FPS)" (#1338). A fixed fps cap on keys adds latency (television
  #1108). **H** ngt already does this: no tick, joined frame requests,
  120 fps cap (`crates/tui/src/event.rs`).
- **Drain ready input, then do the costly work once.** yazi and lazygit's
  gocui drain the queue and draw once; atuin drains every ready key, then
  queries once. helix and yazi rate-limit background redraws (33 ms and
  10 ms), never keys. **H** ngt uses a fair `select!` (`event.rs:143`):
  keys and session updates are picked at random. Not measured under a
  sync burst.
- **Keep only the newest job.** gitui's `AsyncSingleJob`, lazygit's task
  IDs, yazi's preview cancel, helix's version counter: a newer request
  replaces or cancels an older one. **H** ngt does this for finds and
  diffs; one detail fetch at a time delays a second open
  (`session/mod.rs:1622`).
- **Load in windows.** gitui keeps 1,200 commits around the cursor;
  lazygit loads 300, then all on demand; yazi sends a large folder in
  chunks. **H** ngt draws only visible rows; lists stop at `LIST_LIMIT`.
- **Cache layout per width, and bound it.** Codex's transcript
  `LayoutCache` is an LRU of 64 entries or 8 MiB; its markdown cache is
  keyed by width and theme. **H** ngt caches wrapped text per width in the
  PR view; the caches have no stated bound.
- **Allocation is latency.** Claude Code's cell-diff renderer (about 5 ms
  from scene to ANSI in a 16 ms frame) was rolled back once because more
  allocation raised typing latency; they moved the screen buffer to packed
  typed arrays. A stall came from synchronous log flushes on the render
  path. Memory grew in long sessions through caches until they were
  capped. **H** (changelog, HN comments by the author)
- **Probe, do not guess.** Claude Code guessed synchronized-output support
  from the terminal name and garbled Terminal.app, tmux, GNOME Terminal
  and Konsole in turn; zellij asks with DECRQM. ConPTY merges cell-diff
  writes wrongly, so Claude Code repaints fully there. **H**
- **ratatui** 0.30.2 (our pin) already has the width fast path and the
  allocation-free buffer diff; unmerged work would cache widths per cell
  (#1339). **H**

## 2. Startup and perceived speed

- **First frame first.** Codex reads its update check from a cached file
  and refreshes it in the background; Claude Code moved hooks, MCP
  start-up, git reads, telemetry and the update check after the first
  frame, and captures keys typed before the app is ready. **H**
- **Lazy assets.** bat went from 45 ms to about 8 ms with lazy syntaxes
  and themes; helix loads a grammar on first use. **H** ngt loads syntect
  lazily.
- **TLS roots cost.** `rustls-native-certs` takes about 300 ms on macOS;
  uv made its client lazy for this reason. reqwest 0.13 with the platform
  verifier moves the macOS cost to the first handshake; with a network
  filter it reached 5–10 s in Copilot CLI (#3330). **H** ngt builds the
  client off the render path (`crates/ngt/src/session.rs:155`), so only
  the first fresh data waits. Not measured.
- **Instrument startup.** Codex logs `bootstrap_ms`, `initial_session_ms`
  and probe times; starship has `starship timings`; btop `--debug` shows
  collect and draw time. **H** ngt logs no phase or frame times.
- **Startup queries must use an index.** A Codex startup query
  (`MAX(a), MAX(b)` in one statement) scanned a 944 MB table: 1.87 s.
  Two scalar subqueries use the indexes (openai/codex #38373). **H** Check
  ngt's first-frame queries with `EXPLAIN QUERY PLAN` on a large cache.
- **Runtime start.** tokio's multi-thread runtime starts all its worker
  threads at build, one per core by default. **H** No public cost figure;
  measure before changing (NEX-93).
- **Perceived speed.** Nielsen: 0.1 s feels instant. Superhuman keeps a
  local store, aims under 50 ms and preloads the threads you are likely to
  open next. Linear reads every view from a local pool. None of gh-dash,
  k9s or lazygit paints from a persistent cache at cold start; ngt does.
  **H/M**

## 3. Keeping speed in CI

- rustc-perf counts instructions on one dedicated machine and flags a
  change against each benchmark's own history. ruff and uv use CodSpeed's
  instruction simulation on PRs; Deno and TigerBeetle keep wall time as a
  trend on `main`, not a PR gate; Mozilla needs 12+ points and a t-test.
  **H**
- Wall time on shared runners: a 16-day A/A test on GitHub Actions gave
  1.00 ± 0.05 with a range of 0.51–1.36; only 50% regressions were
  reliable. **H**
- CodSpeed is free for a private repo with up to 5 users (simulation,
  600 bare-metal minutes a month, 3 months of history). **H**
- For ngt: precision stays in the gungraun instruction bench (ADR 0014);
  the wall-clock cache test becomes a coarse smoke gate (NEX-74).

## 4. Data accuracy

- **Start again cheaply, in one step.** client-go relists on 410 Gone and
  marks keys missing from a full list as `DeletedFinalStateUnknown`;
  ElectricSQL's `must-refetch` swaps rows only at `up-to-date`; Replicache
  sends `clear`, and never wipes on a plain I/O error. **H**
- **Unknown is a result type.** Zero returns `unknown | complete` and says
  "not found" only when complete; kubectl prints "No resources found" only
  when nothing failed; Grafana separates NoData from Error. **H**
- **Keep data and error apart.** TanStack Query keeps `dataUpdatedAt` and
  `errorUpdatedAt`; RFC 5861: stale content "SHOULD still be visibly
  stale". **H**
- **Poll a cheap fingerprint.** lazygit polls refs and HEAD and refreshes
  fully only when they change; a failed probe keeps the old baseline
  (#5662). k9s drops a refresh that overlaps a running one. **H** ngt's
  ETag polls follow the same idea.
- **Caches that lie.** `gh api --cache` caches 429s and GraphQL errors,
  which kept "rate limit 0" for 24 h (cli/cli #12812); gh-dash's `r`
  clears rows before fetching; k9s keeps old rows with no marker;
  Claude Code's PR chip stops updating after one slow fetch (#80209). **H**
- **Check against the source.** Facebook TAO samples replicas; Stripe's
  ledger checks every source ID; Firefox runs integrity checks when idle
  and rebuilds on corruption. Contract tests compare fixtures with the
  live API on a schedule. **H**
- **Test like a simulation.** TigerBeetle, FoundationDB and Antithesis
  drive time, randomness and I/O from one seed and check invariants after
  each step. For a single-client poller, tokio's paused clock plus
  wiremock (which ngt uses) gives most of this; a model-based test
  (`proptest-state-machine`) would add random fetch sequences. **H**

Where ngt already matches: prune only after a complete fetch
(`cache/write.rs:198-278`); page-shift detection (`github/src/lib.rs:212-258`);
older fetches dropped; failures keep data and show their age
(`pr_list.rs:469-486`); never "0" without a successful sync; `cursor_gone`;
rebuild on version or owner change; rate limits stored apart from data;
writes send the head the user saw; renames keyed on `repo_db_id`.

Gaps found (checked in code):

| Gap | Where |
|---|---|
| G1 Unknown CI or review from the list stored as "none" | `github/src/search.rs:267-301`, `cache/write.rs:67-72` |
| G2 Rows not seen in the last sync look current | `section_members.last_seen_ms` not read for display |
| G3 A backward clock step freezes a section | `cache/write.rs:218` |
| G4 Search-index lag not explained | spec |
| G5 A re-run beyond page 1 of the runs list is missed | `landed.rs:1166-1176` |
| G6 No drift check, no manual resync | — |
| G7 `doctor` runs no integrity check | `core/src/doctor.rs:342-381` |
| G8 The PR view has no stale rule | `pr_detail.rs:560` |
| G9 No model-based tests | — |

## Conclusions

| Issue | What |
|---|---|
| NEX-90 | G1: unknown CI or review from the list query stored as "none" (High, P0) |
| NEX-91 | G2–G5, G8: rows that look current but are not |
| NEX-92 | G6, G7, G9: integrity checks, drift check, `:resync`, fixture contract job |
| NEX-93 | Measure where users are: startup phases, slow frames, keys during a sync, memory, first fresh data |
| NEX-94 | Prefetch the likely next PRs; never wait behind another detail fetch (decision) |

Corrected in `AGENTS.md`: SQLite 3.53.0 (bundled 3.53.2) can add a CHECK
with `ALTER TABLE … ADD CONSTRAINT`; tested on 3.53.3, and the release log
says so. The handoff brief now names tmux 3.7b.

Updated: NEX-74 (CI timing noise, instruction counts, CodSpeed option),
NEX-78 (probe for sync output, ConPTY repaint), NEX-32 (query once per
batch of keys, drop stale results), NEX-75 (comment: one "unknown"
representation with NEX-90).

Not verified: how GitHub's web UI pushes live updates; whether
`statusCheckRollup` is briefly `null` after a push; the length of
search-index lag; network measurements (the network research thread
stopped at a usage limit before it reported).

## Sources

github.com/openai/codex (`codex-rs/tui`: `frame_requester.rs`,
`frame_rate_limiter.rs`, `transcript_view/layout.rs`,
`history_cell/markdown_render_cache.rs`, `streaming/`, `app/startup.rs`,
`updates.rs`; issues #21945, #11877, #24397, #38373, #36209);
github.com/anthropics/claude-code (CHANGELOG.md; issues #769, #3648,
#28763, #80209, #95447, #93711); news.ycombinator.com items 46701013,
46706040, 46701325; code.claude.com/docs/en/fullscreen;
github.com/helix-editor/helix (`application.rs`, `helix-event`,
PR #8023); github.com/helix-editor/nucleo; github.com/sxyazi/yazi;
github.com/gitui-org/gitui (`asyncgit/src/asyncjob`); github.com/jesseduffield/lazygit
(`pkg/tasks/tasks.go`, PRs #5662, #5758, #5934); github.com/derailed/k9s
(issues #1462, #2193); github.com/junegunn/fzf; github.com/alexpasmantier/television
(PRs #1107, #1108, #1074); github.com/atuinsh/atuin (#3553, #2919);
github.com/zellij-org/zellij (PR #4100); github.com/ClementTsang/bottom;
github.com/aristocratos/btop; github.com/ratatui/ratatui (#1338, #1339);
github.com/rustls/rustls-native-certs #30; github.com/astral-sh/uv
#2346, #2362; github.com/github/copilot-cli #3330; github.com/sharkdp/bat
#951, #2545; github.com/kubernetes/client-go (`reflector.go`,
`delta_fifo.go`, `shared_informer.go`); github.com/kubernetes/kubectl
(`get.go`); doc.replicache.dev; github.com/rocicorp/mono;
github.com/electric-sql/electric; github.com/cli/go-gh (`cache.go`);
cli/cli #12812; github.com/dlvhdr/gh-dash #745; sqlite.org/pragma.html;
kobzol.github.io (rustc benchmark suite); rustc-perf
`docs/comparison-analysis.md`; astral-sh/ruff and uv workflows;
codspeed.io (pricing, docs); dev.to/quansightlabs (GitHub Actions
benchmarks); arxiv.org/abs/2411.05491; treeherder `perfalert`;
tigerbeetle `devhub.zig`; nngroup.com (response times, skeleton
screens); blog.superhuman.com/superhuman-is-built-for-speed;
github.com/wzhudev/reverse-linear-sync-engine; martinfowler.com
(ContractTest).
