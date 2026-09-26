# next-gen tui — Build Handoff Brief

2026-09-20 · @Someone

## The product in one page

next-gen tui is a keyboard-driven terminal UI, in the style of k9s, for navigating repositories, pull requests, commits, review threads and CI across code hosts, backed by a local cache so navigation never waits on the network.

**Problem.** Agentic coding has multiplied the number and size of pull requests while human review capacity has not grown. Reviewers lose the overview of what needs them, what is failing and what is flowing through the system. Existing terminal tools are GitHub-only, fragmented across companion apps, and block the UI on network calls.

**Thesis.** The bottleneck has moved from writing code to reviewing and supervising it. A fast, unified, local-first supervisor console for humans, whose state is also exposed to agents, is more valuable as agent output grows, not less.

**Who it is for, in priority order.**

1. Individual reviewers who want to clear a cross-repo review queue without a browser.
2. OSS maintainers triaging floods of bot- and agent-authored PRs.
3. Developers running several coding agents in parallel who need to supervise their PRs.
4. Tech leads and platform engineers who need team-level PR and CI health.

**Scope.** Everything about the code host: PR and MR lists, detail, diffs, review threads, checks and CI logs, notifications, search, and bulk actions. Plus a headless CLI and MCP server over the same core.

**Non-goals.** Local git operations that lazygit, gitui and tig already do well (stage, rebase, stash); being a CD tool; competing with AI review services on review quality; terminal image protocols in v1; a paid tier for the TUI.

**Differentiators.** Speed from a local cache; one unified tool; cross-host via a provider protocol; k9s-style command bar and drill-down; instant full-text search; an agent-usable CLI with the same command grammar; a security posture that treats all host content as untrusted.

## Decisions

Five decisions are locked, three are explicitly open, and the rest are defaults that stand until someone changes them and records why. Keep this table current; it is the single list of what the team may and may not reopen.

| Decision | Status | Current answer | Notes |
| --- | --- | --- | --- |
| Open source and free | Locked | Yes | The TUI and CLI are free and open source, never relicensed |
| Language and UI stack | Locked | Rust, ratatui, crossterm, tokio | Precedent: Codex CLI; avoids the Ink flicker class of bugs |
| Local storage | Locked | rusqlite, SQLite WAL, FTS5 | Cache is the source of truth for rendering; network only updates the cache |
| First host | Locked | GitHub, via existing `gh` auth | GitLab second through the provider protocol; Azure DevOps, GHE, Gitea later |
| Human-first, agent-usable | Locked | TUI, CLI and MCP share one core and one command grammar | The CLI comes after the TUI is open-sourced; the core keeps one grammar so it can be added without rework |
| Name | Open | Working title "next-gen tui" | Needs: short, lowercase, non-host-specific; crates.io, GitHub org and domain free together |
| Licence | Open | Undecided | Report 3 proposes MIT OR Apache-2.0 with DCO; needs its own research before launch |
| Multi-host as core wedge vs later delighter | Open | Design for it, ship GitHub only | Validate demand before investing in a second provider |
| Config format | Default until changed | TOML | YAML acceptable if it eases k9s-style skins |
| Telemetry | Default until changed | None by default, opt-in only | No-telemetry is a selling point in this category |
| Polling vs webhooks | Decided 2026-09-24 | Adaptive polling per data kind; ETags where the endpoint sends them | ADR 0007. Search has no ETag; CI does not change `updated_at`. Webhooks need a public endpoint
| Provider extensibility | Default until changed | Built-in GitHub, others as stdio provider processes (NDJSON-RPC) | rootle's pattern; no Lua or WASM plugins in v1 |
| Writes | Default until changed | Read-only by default, writes opt-in and confirmed | Bulk writes always show a dry-run first |
| Timestamps | Decided 2026-09-24 | INTEGER Unix milliseconds, UTC, in STRICT tables; host timestamp string kept verbatim for sync watermarks | ADR 0004. Hosts give second precision; nanoseconds add nothing |
| Glyphs | Decided 2026-09-24 | Unicode by default; `icons = "nerd"` opt-in; `icons = "ascii"` fallback | ADR 0005. No tool detects Nerd Fonts reliably; broken glyphs are the top anti-pattern |
| Stable IDs | Decided 2026-09-24 | `pr:gh:<repo_db_id>:<number>` frozen; readable `ref` shown and accepted everywhere | ADR 0006 |
| GitHub client | Decided 2026-09-24 | Own client on reqwest + rustls/ring in `crates/github` | ADR 0008. octocrab hides the headers we need |
| Release and CI | Decided 2026-09-24 | dist, SHA-pinned actions, cargo-deny, gitleaks, zizmor, one PR per Linear issue | ADR 0009 |
| GitHub Pro for rulesets while private | Decided 2026-09-24 | Stay on Free until open-sourcing | Rules on `main` by discipline; rulesets in NEX-19 |
| One binary for TUI and CLI | Decided 2026-09-24 | One binary; no subcommand on a TTY opens the TUI, otherwise usage and exit 2 | ADR 0011, NEX-16 |
| File locations | Decided 2026-09-24 | XDG on Linux and macOS (`~/.config`, `~/.cache`, `~/.local/state`), `%LOCALAPPDATA%`/`%APPDATA%` on Windows | ADR 0010. Same as gh, atuin, helix |
| Encryption at rest | Decided 2026-09-24 | None; files 0600 in 0700 directories; documented in SECURITY.md | ADR 0010. Reader already runs as the user |
| Several accounts | Decided 2026-09-24 | k9s-style contexts: one active per session, pinned at start, `:ctx` to switch, `--account` in CLI, MCP bound to one account | ADR 0010. Merged view deferred until demand appears |
| Foundation crates | Decided 2026-09-24 | clap, shlex, toml, serde_ignored, thiserror, tracing, tracing-subscriber; own log writer and migrations | ADR 0011; vetting in research 13 |

## Non-negotiables

These hold for every feature, every release and every contributor. A change that violates one is rejected regardless of what it adds.

**Data accuracy.** What the tool shows is true, or clearly marked unknown or stale, with its age visible. A failed, partial or rate-limited fetch never overwrites or removes good cached data. Invariants live in the schema, not only in code. Wrong data is worse than no data, because reviewers act on it.

**Speed.** Cold start to first painted screen under 100 ms from cache. Keystroke to repaint under 16 ms for navigation and filtering. Zero network calls on the render path; all I/O runs in background tasks and posts events. Lists are virtualized; diffs are highlighted lazily for the visible viewport only. Every frame is wrapped in synchronized output (DEC mode 2026) to prevent flicker. ratatui does not do this itself; we wrap each draw (confirmed 2026-09-20).

**Setup.** The first run works with no config file, reusing the token from `gh auth` (later `glab auth`). Tokens live in the OS keychain or the host CLI's store, never in plain-text config. Rendering degrades to plain Unicode or ASCII when Nerd Font glyphs are unavailable.

**One tool.** PR lists, detail, diffs, review threads, CI status and logs, notifications, search and bulk actions live in one binary with one navigation model. No companion apps required. Hand off to `$EDITOR` and to local git tools rather than reimplementing them.

**Navigation.** A `:` command bar with resource names and user-defined aliases; Enter drills down, Esc backs out, one consistent escape everywhere; `/` filters the current view against the local cache; breadcrumbs show the drill stack; the header shows the active keybindings. Keybindings and config change only additively between releases.

**Security.** PR titles, bodies, comments and CI logs are attacker-controlled input. They are never executed and are tagged as untrusted wherever they are passed to an agent. Reads are inert by default; every write to a host requires an explicit confirmation, and every bulk write shows a dry-run first. Tokens are requested at the narrowest scope that works.

**Agent-usability.** The CLI mirrors the TUI command grammar exactly, outputs JSON when not attached to a TTY, supports field selection, uses stable IDs, and emits machine-readable errors with remediation hints. Its flags and JSON field names are frozen at 1.0 and change only additively.

**Scope discipline.** Requests for local git features, deployment control or AI review quality are declined with a pointer to the non-goals. Incoming PRs not tied to an accepted issue are closed by default.

## Architecture summary

One Rust core crate owns state, cache, sync and the command grammar; three thin front-ends (TUI, CLI, MCP server) render or serialize it. This is the Codex CLI split (`codex-core` / `codex-tui` / `codex-exec` / `codex-app-server`) applied to a code-host client. Report 2 holds the full blueprint; this is the version the team starts from.

```mermaid
flowchart TD
  TUI[tui: ratatui] --> CORE[core: state, cache, sync, grammar]
  CLI[cli: JSON / NDJSON] --> CORE
  MCP[mcp: small tool set] --> CORE
  CORE --> DB[(SQLite WAL + FTS5)]
  CORE --> GH[github provider, built in]
  CORE --> EXT[stdio providers: gitlab, ado, gitea]
  GH --> API[host APIs, ETag polling]
  EXT --> API
```

Every front-end goes through core; providers are the only code that talks to a host.

| Concern | Choice | Why |
| --- | --- | --- |
| Workspace | `core`, `proto`, `github`, `tui`, `cli`, `mcp` crates (`github` added by ADR 0008) | Shared types in `proto`; front-ends stay thin and testable |
| Runtime | tokio multi-thread; main thread renders; `tokio::select!` over crossterm events, worker results and a render tick | Never block the render loop on I/O |
| UI | ratatui 0.30+, crossterm backend, small internal component trait | Immediate mode with an Elm-style state store; mitigates the known composability pain |
| Widgets | tui-tree-widget, ratatui-textarea (ratatui-org fork of tui-textarea, which is stuck on ratatui 0.29; multi-line, Ctrl-U is undo: for comment editing only), tui-input, tui-scrollview, tui-markdown, throbber-widgets-tui | Cover xray trees, comment editing, command bar, long lists, PR bodies |
| Storage | rusqlite bundled, WAL, FTS5 external-content table via triggers (ADR 0010), unicode61 tokenizer, BM25 | Instant offline search; one dedicated DB thread (ADR 0011) |
| Schema | hosts, repos, pull\_requests, commits, review\_threads, review\_comments, ci\_runs, ci\_jobs, notifications, sync\_state | Every row carries a host discriminator and a stable ID |
| Sync | Background worker per (host, org) context; REST with `If-None-Match`; GraphQL only for initial hydrate and detail views; cursors and `updated_at` watermarks per section; token bucket per host; backoff on 403/429 honoring `Retry-After` | GitHub 304s with auth do not count against the primary limit; GraphQL has no ETags; GitLab.com allows about 2,000 req/min |
| Diffs | syntect first, tree-sitter later for semantic diffs; highlight only visible hunks; cache spans by blob SHA | Large agent PRs must stay smooth |
| Terminal | Kitty keyboard protocol with fallback; mouse optional; test matrix tmux, Ghostty, WezTerm, Alacritty, kitty, Windows Terminal, VS Code terminal | tmux below 3.7 lacks synchronized output (corrected 2026-09-20, was 3.6); VS Code terminal is the slowest renderer |
| Providers | GitHub in-tree; others as child processes speaking NDJSON-RPC over stdio | Out-of-tree hosts without touching core |
| Testing | ratatui TestBackend + insta snapshots for views; golden JSON for CLI; schema drift check for MCP and JSON output; VHS tapes for demos | Same approach as Codex CLI |
| Distribution | dist 0.33 (ADR 0009) producing static binaries, Homebrew tap, winget, shell installer; crates.io for cargo-binstall; Nix flake | One-line install on every platform |
| Updates and crashes | Checksum-verified self-update; panic hook restores the terminal then writes a local log; uploads opt-in | Never leave a broken terminal |

## Command grammar

One grammar, three surfaces: what a human types after `:` in the TUI is what an agent runs as a subcommand and what the MCP server exposes as a tool. `tool` stands for the final binary name. Resources are nouns, actions are verbs, filters are flags; the grammar is frozen at 1.0 and grows only by addition.

| TUI command | CLI mirror | MCP tool | Kind |
| --- | --- | --- | --- |
| `:pr` / `:pr --needs-review` | `tool pr list --needs-review --json --fields id,repo,title,ci,threads` | `pr_list` | read |
| Enter on a PR | `tool pr show <id> --json` | `pr_show` | read |
| `d` in PR view | `tool pr diff <id> [--file <path>]` | `pr_diff` | read |
| `t` in PR view | `tool pr comments <id> --unresolved --json` | `pr_comments` | read |
| `:ci` / `:ci --failed --since 24h` | `tool ci failures --since 24h --json` | `ci_failures` | read |
| `l` on a job | `tool ci log <run-id> --tail` (NDJSON stream) | `ci_log` | stream |
| `/` or `:search <q>` | `tool search "<q>" --json` | `search` | read, local FTS5 |
| `:xray pr <id>` | `tool pr tree <id> --json` | `pr_tree` | read |
| `:inbox` | `tool inbox --json` | `inbox` | read |
| `:pulse` | `tool pulse --json` | `pulse` | read |
| `:ctx` / `:ctx <host/org>` | `tool ctx list` / `tool ctx use <name>` | none | local |
| `v` on a PR (ADR 0019) | `tool pr approve <id> --confirm` | `pr_approve` | write, confirmed |
| `m` on a PR | `tool pr merge <id> --strategy squash --dry-run` then `--confirm` | `pr_merge` | write, confirmed |
| `s` on a thread (ADR 0019) | `tool pr resolve <id> <thread-id> --confirm` | `pr_resolve` | write, confirmed |
| `c` on a PR (P2, not P0: NEX-34) | `tool pr checkout <id> [--worktree]` | none | local |
| `:fleet <filter>` | `tool fleet merge --filter "author:bot ci:pass" --dry-run` | `fleet_preview` | bulk, dry-run first |
| none | `tool agent-context <id> --format md` | `agent_context` | read, untrusted text tagged |
| `w` on a PR | `tool watch pr <id>` (NDJSON events) | none | stream |

Output rules for the CLI: human text on a TTY, JSON when piped; `--json`, `--fields`, `--raw` (compact), `--no-color`, `--no-truncate` always available; errors as JSON on stderr with `code` and `remediation`; exit codes 0 ok, 2 usage, 3 auth, 4 not found, 5 rate limited, 6 refused write. The MCP tool list stays small and lazy-loaded; a short skill file and `AGENTS.md` teach agents the entry point and progressive `--help` discovery.

## Roadmap

Build a vertical slice first, prove the speed budgets on it, then widen. Nothing in P1 starts before the P0 gates pass. Durations are estimates for one engineer part-time plus agents.

```mermaid
flowchart LR
  M0[M0 skeleton<br/>week 1] --> M1[M1 vertical slice<br/>weeks 2-3]
  M1 --> M2[M2 speed gates<br/>week 4]
  M2 --> P0[P0 MVP GitHub<br/>weeks 5-10]
  P0 --> DF[dogfood 2 weeks]
  DF --> L[launch]
  L --> P1[P1 CLI, GitLab, MCP, inbox]
  P1 --> P2[P2 fleet, flow, more hosts]
```

Each box ends with a gate; the dogfood phase is the one that decides whether the daily loop is right.

**M0 — skeleton (week 1).** Cargo workspace with `core`, `proto`, `tui`, `cli`, `mcp`; CI with fmt, clippy, tests; cargo-dist config; README with the scope statement; CONTRIBUTING.md with the AI-contribution policy; issue templates; a decision log folder with the first ADRs (ratatui, rusqlite, polling).

**M1 — vertical slice (weeks 2–3).** Read the `gh` token, fetch PRs where review is requested, write them to SQLite, render a list, Enter opens the PR detail, Esc returns. No config file, no themes, no writes. The `cli` crate exists only as an empty shell so the core stays front-end-agnostic; its commands come after launch.

**M2 — speed gates (week 4).** Automated tests for cold start under 100 ms from cache and keystroke-to-repaint under 16 ms; a test that fails if the render path awaits I/O; synchronized-output frames; terminal matrix smoke tests. These tests stay in CI forever.

**P0 — MVP, GitHub only (weeks 5–10).**

P0 order (founder, 2026-09-25, after `docs/research/engineering/19-change-flow-and-correlation.md`; Linear is the source of truth). Next, in order (founder, 2026-09-26, after `20-flow-market-and-inbox.md`): `:landed` (NEX-50), correlation links (NEX-51), `ngt activity|landed --ndjson` with an agent skill (NEX-62, moved from P1), then diff highlighting (NEX-47).

Direction (founder, 2026-09-25): ngt is not a full review tool. Its focus is a stellar overview of change flow: what changed, merged, was committed or pushed, when, and how it correlates, designed for an agentic future. Line comments and merge stay in the browser.

- Sync worker with backoff and a shared schedule, "last synced" indicator (done: ADR 0015)
- PR detail: checks, reviews, review threads with code context (done: ADR 0017)
- Saved sections in a TOML config with good defaults (done: `docs/specs/config.md`)
- `:` command bar, aliases, `/` filter, `?` help overlay, breadcrumbs (NEX-28)
- Quick review actions without a diff: approve, request changes, comment, reply, resolve, re-request review, draft/ready, each behind a confirmation (NEX-37). Dogfooding can start here.
- Changes since my last review (NEX-38; moved from P1)
- Diff view, read-only (done: NEX-29); word-level and syntax highlighting (NEX-47). Line comments and merge: dropped (NEX-30)
- Change flow: event store (NEX-48), `:activity` (NEX-49), `:landed` (NEX-50), correlation links PR ↔ merge commit ↔ CI ↔ release (NEX-51). A release is a published GitHub Release, else a tag; CI on main counts `push` and `merge_group` workflows only.
- `ngt activity|landed --ndjson` with a cursor, and an agent skill (NEX-62)
- CI: runs, jobs, logs of finished jobs, re-run (NEX-31; GitHub has no live log API)
- FTS5 search over titles, bodies, comments and commit messages (NEX-32), after the change-flow work
- `:xray pr` tree: deferred until after dogfooding (NEX-33). Checkout: P2 with worktree-per-PR (NEX-34)
- Core API shaped so the CLI can be added after launch without rework (stable IDs, serializable state)
- Plain-Unicode fallback, no Nerd Font requirement

**Dogfood (2 weeks).** Daily use by the founder before anyone else sees it. Exit criterion: reaching for it instead of the browser for the review queue on most days.

**Launch.** The first public release.

**P1.** The matching MCP tools first, then "what broke main" and a watch mode on the event store; headless CLI (pr list/show/diff/comments, ci failures/log, search, agent-context, stable IDs, --fields, JSON errors); GitLab provider via the stdio protocol; MCP server and skill file; `:inbox` (open decision: a derived action queue with reason codes and snooze until change is recommended over a notifications inbox; see doc 20); `:pulse`; `w` watch mode with notifications; themes and skins; tmux, zellij and OSC 52 polish; untrusted-text tagging in `agent-context`; "changes since I last looked" per PR.

**P2.** `:fleet` bulk operations with dry-run, per-repo results and undo where the API allows; deployments in the change flow (many teams do not use GitHub Deployments); worktree-per-PR and "send thread to local agent"; Azure DevOps, GitHub Enterprise, Gitea and Forgejo providers; native stacked PR awareness.

## Quality gates and definition of done

A feature is done when it passes every gate below, not when it works on the author's machine.

- [ ] Cold start under 100 ms from a warm cache, measured in CI on a fixture of 2,000 PRs
- [ ] Keystroke to repaint under 16 ms for list navigation and `/` filtering on that fixture
- [ ] No `await` on network or disk I/O inside the render path (lint or test enforced)
- [ ] Every frame emitted inside synchronized-output markers
- [ ] Snapshot tests (insta + TestBackend) for every view at 80x24 and 200x50
- [ ] Renders correctly in tmux, Ghostty, WezTerm, Alacritty, kitty, Windows Terminal and the VS Code terminal
- [ ] Works without a Nerd Font; no box-glyph garbage in plain fonts
- [ ] CLI command has a golden JSON test, documented exit codes and a `--help` an agent can read
- [ ] JSON field names and flags are additive relative to the last release (schema drift check)
- [ ] Writes require `--confirm`; bulk writes print a dry-run first; a test proves both
- [ ] Untrusted host text is tagged in `agent-context` output
- [ ] A rate-limit response (403/429) never crashes the UI; backoff and a visible sync status instead
- [ ] Keybinding and config changes are additive; removed ones print a deprecation hint for one release
- [ ] An ADR exists for any new dependency or architectural choice
- [ ] The README demo GIF still reflects the current UI

## Open questions and research backlog

Three questions block the launch and should be answered before P0 ends; the rest can wait for P1.

| Question | Blocks | Owner | Notes |
| --- | --- | --- | --- |
| Licence: MIT OR Apache-2.0 with DCO, or something else? | Launch | Founder | Consider patent grant and contributor friction; a CLA would signal relicensing intent |
| Name | Launch, crate and org names | Founder | Short, lowercase, typo-proof, non-host-specific; check crates.io, GitHub org, Homebrew formula and a .dev or .sh domain together |
| Is multi-host a core wedge or a later delighter? | P1 priority | Team | All demand evidence is GitHub-first; validate with interviews or launch feedback before building GitLab |
| Exact SQLite schema and ID scheme across hosts | M1 | Engineering | Stable IDs must survive host migrations and renames |
| GraphQL point budget for the initial hydrate of large orgs | P0 | Engineering | Load-test against an org with hundreds of repos |
| How much of the notifications API to mirror in `:inbox` | P1 | Product | GitHub notifications drop after days; local archive and snooze states must be ours |
| Worktree-per-PR and agent hand-off UX | P2 | Product | Which agents first: Claude Code, Codex, OpenCode? |
| Fleet operation safety rails | P2 | Product | Preview format, per-repo result table, undo scope |
| Should `pulse` be team-level (needs shared data) or personal only? | P1 | Product | Team-level needs shared data; keep it personal |

## Risks and mitigations

| Risk | Likelihood | Mitigation |
| --- | --- | --- |
| Scope creep from feature requests (the lazygit tension) | High | Scope statement in README; non-goals list; close unattached PRs by default |
| GitHub ships a native overview that covers the daily loop | Medium | Compete on multi-host, local-first speed, terminal-native flow and the agent CLI, none of which GitHub will do |
| AI-generated PR and issue floods after launch | High | AI-contribution policy, issue templates, interaction limits from day one |
| Prompt injection through PR content reaching an agent | Medium | Tag untrusted text, inert reads, confirmed writes, narrow token scopes, documented threat model |
| Rate limits under heavy sync or agent use | Medium | ETag polling, per-host token bucket, backoff, cache-first reads |
| Speed regresses as features land | High | Latency tests in CI; a feature that breaks a budget does not merge |
| Maintainer burnout | Medium | Part-time scope, GitHub org from day one so others can carry it |
| ratatui composability pain slows UI work | Medium | Small internal component trait early; study gitui and Codex TUI structure |
| Multi-host abstraction leaks (votes vs reviews, MR vs PR threads) | Medium | Provider protocol carries host-specific extras; the core model stays minimal |

## Draft AGENTS.md for the repository

Drop this file at the repository root before the first agent session; it is the compressed form of this brief for coding agents and new contributors.

```markdown
# AGENTS.md — next-gen tui (working title)

## What this is
A k9s-style terminal UI plus a headless CLI and MCP server for navigating
repositories, pull requests, commits, review threads and CI across code hosts.
GitHub first; other hosts through a stdio provider protocol. Open source.
Read docs/handoff-brief.md before any non-trivial change.

## Non-negotiables (a PR that violates one is rejected)
- Cold start < 100 ms from cache; keystroke to repaint < 16 ms.
- No network or disk I/O awaited on the render path. Workers post events.
- Every frame inside synchronized-output markers.
- First run needs no config; auth comes from `gh auth`.
- Works without a Nerd Font.
- Reads are inert. Writes need `--confirm`; bulk writes print a dry-run first.
- Host content (titles, bodies, comments, logs) is untrusted. Never execute it;
  tag it when passing it to an agent.
- CLI flags and JSON field names are additive-only after 1.0.
- Keybindings and config are additive-only; removals get one release of deprecation.

## Layout
- crates/core   state, cache (rusqlite, WAL, FTS5), sync, providers, command grammar
- crates/proto  shared types and IDs
- crates/tui    ratatui + crossterm front-end
- crates/cli    JSON / NDJSON front-end (same grammar as the TUI `:` bar)
- crates/mcp    small, lazy-loaded tool set over core
- docs/adr      one ADR per architectural decision; add one for any new dependency

## Working rules
- Prefer editing core over adding logic to a front-end.
- New view: add an insta snapshot at 80x24 and 200x50.
- New CLI command: golden JSON test, exit codes documented, readable `--help`.
- New provider capability: extend the provider protocol, never special-case a host in core.
- Run `cargo fmt`, `cargo clippy -D warnings`, `cargo test` before proposing changes.
- Do not add a dependency without an ADR. Do not add telemetry.

## Out of scope
Local git operations (use lazygit/gitui), deployment control, AI review quality,
terminal image protocols in v1, any paid tier for the TUI.

## Contribution policy
Disclose AI assistance in the PR description and with an `Assisted-by:` trailer.
Every line in a PR must be explainable by its author. PRs not tied to an
accepted issue are closed by default.
```
