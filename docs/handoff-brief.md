# Git Console — Build Handoff Brief

2026-09-20 · decisions and roadmap current to 2026-11-30

## The product in one page

Git Console is a keyboard-driven terminal UI, in the style of k9s, for navigating repositories, pull requests, commits, review threads and CI across code hosts, backed by a local cache so navigation never waits on the network.

**Problem.** Agentic coding has multiplied the number and size of pull requests while human review capacity has not grown. Reviewers lose the overview of what needs them, what is failing and what is flowing through the system. Existing terminal tools split this work across host dashboards and local Git clients. Several already run slow work in the background; a speed advantage must be measured on comparable tasks.

**Thesis.** The bottleneck has moved from writing code to reviewing and supervising it. A fast, unified, local-first supervisor console for humans, whose state is also exposed to agents, is more valuable as agent output grows, not less.

**Who it is for, in priority order.**

1. Individual reviewers who want to clear a cross-repo review queue without a browser.
2. OSS maintainers triaging floods of bot- and agent-authored PRs.
3. Developers running several coding agents in parallel who need to supervise their PRs.
4. Tech leads and platform engineers who need team-level PR and CI health.

**Scope.** Everything about the code host: PR and MR lists, detail, diffs, review threads, checks and CI logs, issues and their triage (NEX-420), notifications, search, and bulk actions. Plus a headless CLI and MCP server over the same core.

**Non-goals.** Local git operations that lazygit, gitui and tig already do well (stage, rebase, stash); being a CD tool; competing with AI review services on review quality; terminal image protocols in v1; a paid tier for the TUI.

**Differentiators.** Speed from a local cache; one unified tool; cross-host via a provider protocol; k9s-style command bar and drill-down; instant full-text search; an agent-usable CLI with the same command grammar; a security posture that treats all host content as untrusted.

## Decisions

Five decisions are locked, two are explicitly open, and the rest are defaults that stand until someone changes them and records why. Keep this table current; it is the single list of what the team may and may not reopen.

| Decision | Status | Current answer | Notes |
| --- | --- | --- | --- |
| Open source and free | Locked | Yes | The TUI and CLI are free and open source, never relicensed |
| Language and UI stack | Locked | Rust, ratatui, crossterm, tokio | Precedent: Codex CLI; avoids the Ink flicker class of bugs |
| Local storage | Locked | rusqlite, SQLite WAL, FTS5 | Cache is the source of truth for rendering; network only updates the cache |
| First host | Locked | GitHub, via existing `gh` auth | GitLab second through the provider protocol; Azure DevOps, GHE, Gitea later |
| Human-first, agent-usable | Locked | TUI, CLI and MCP share one core and one command grammar | The CLI is built. `gic skill install` writes the agent skill for Claude Code, Codex and Copilot (NEX-164) |
| MCP server | Decided 2026-10-05 | Not deferred: a small MCP server over the same core follows soon after the CLI work (NEX-174) | Founder, NEX-164. rmcp, stdio only, read-only by default, writes through the plan and `--confirm` rule. `gic skill install` prints the client setup lines; it never edits other tools' config. Built (ADR 0028): `gic mcp` exposes read tools and `pr_write_plan`; `--allow-writes` adds `pr_write_send`. The current tool list is in `docs/specs/cli.md` |
| Name | Decided 2026-12-30 | Git Console; the command is `gic`, the package `git-console` | ADR 0043. `ngt` in older ADRs, research and reviews means `gic` |
| Licence | Decided 2026-11-24 | MIT OR Apache-2.0 | No CLA, no DCO sign-off at the start (ADR 0035, NEX-8) |
| Multi-host as core wedge vs later delighter | Open | Design for it, ship GitHub only | Validate demand before investing in a second provider |
| Config format | Default until changed | TOML | YAML acceptable if it eases k9s-style skins |
| Telemetry | Default until changed | None by default, opt-in only | No-telemetry is a selling point in this category |
| Polling vs webhooks | Decided 2026-10-29 | 15 s for feeds and open PR detail while focused, 30 s for section/search syncs, also without keys; slower while unfocused; ETags where available | ADR 0007; current rules in research 37. Search has no ETag; CI does not change `updated_at`. Webhooks need a public endpoint
| Provider extensibility | Default until changed | Built-in GitHub, others as stdio provider processes (NDJSON-RPC) | rootle's pattern; no Lua or WASM plugins in v1 |
| Writes | Decided 2026-10-24 | Read-only by default; writes need a plan and `--confirm`; in agent mode the CLI also needs `GIC_ALLOW_WRITES=1` or `[safety] agent_writes = true` (founder, 2026-10-24, NEX-230); MCP needs `--allow-writes` | Bulk writes always show a dry-run first. A person in a terminal is not asked; read-only mode wins over all |
| Lead feature and launch line | Decided 2026-11-24 | Follow every change, from review to release, for you and your agents | Founder. Follow (doc 69, NEX-438), Shipped and numbers in place (doc 72, NEX-440), one UI (doc 73, NEX-441). Build contract: `docs/specs/follow.md` |
| Who acted (NEX-80) | Decided 2026-10-24 | Host facts only: author kind user/bot/unknown from the host's own type; bot approvals counted apart from people's; no agent detection, no trailer badges | founder |
| Timestamps | Decided 2026-09-24 | INTEGER Unix milliseconds, UTC, in STRICT tables; host timestamp string kept verbatim for sync watermarks | ADR 0004. Hosts give second precision; nanoseconds add nothing |
| Glyphs | Decided 2026-09-24 | Unicode by default; `icons = "nerd"` opt-in; `icons = "ascii"` fallback | ADR 0005. No tool detects Nerd Fonts reliably; broken glyphs are the top anti-pattern |
| Stable IDs | Decided 2026-09-24 | `pr:gh:<repo_db_id>:<number>` frozen; readable `ref` shown and accepted everywhere | ADR 0006 |
| Issues | Decided 2026-11-16 | In scope before launch: an issue view on `I` (Assigned, Reported, Mentioned, Triage), the fix chain from issue to release, triage writes through the confirm dialog | Founder, NEX-420. ID `issue:gh:<repo_db_id>:<number>` (ADR 0034); spec `docs/specs/issues.md` |
| GitHub client | Decided 2026-09-24 | Own client on reqwest + rustls/aws-lc-rs in `crates/github` (ring until 2026-10-26) | ADR 0008. octocrab hides the headers we need |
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

**One tool.** PR lists, detail, diffs, review threads, CI status and logs, issues, notifications, search and bulk actions live in one binary with one navigation model. No companion apps required. Hand off to `$EDITOR` and to local git tools rather than reimplementing them.

**Navigation.** A `:` command bar with resource names and user-defined aliases; Enter drills down, Esc backs out, one consistent escape everywhere; top-level views (`:activity`, `:landed`, `:next`, `:ci`, `:search`) replace the stack above the view Git Console starts with (the queue, or the list), so no view is open twice (NEX-158, NEX-453); `/` filters the current view against the local cache; breadcrumbs show the drill stack; the active keys show whole, never cut: in a grid by group in the large header from 120x35, else in a footer line, with back, quit and help always there (NEX-253). Keybindings and config change only additively between releases.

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
| Workspace | `core`, `proto`, `github`, `gic` (the one binary, ADR 0011), `tui`, `cli`, `mcp` crates (`github` added by ADR 0008) | Shared types in `proto`; front-ends stay thin and testable |
| Runtime | tokio multi-thread; main thread renders; `tokio::select!` over crossterm events, worker results and a render tick | Never block the render loop on I/O |
| UI | ratatui 0.30+, crossterm backend, small internal component trait | Immediate mode with an Elm-style state store; mitigates the known composability pain |
| Widgets | tui-input for one-line inputs (command bar, filter); `$EDITOR` for comment text (ADR 0018); lists, scrolling and text are our own components | Few dependencies; a widget crate is added only with an ADR when a view needs it |
| Storage | rusqlite bundled, WAL, FTS5 external-content table via triggers (ADR 0010), unicode61 tokenizer, BM25 | Instant offline search; one writer thread and one read-only thread, each with its own connection (ADR 0029) |
| Schema | One cache per account (ADR 0010); tables and rules in `docs/specs/cache-schema.md` | Stable IDs (ADR 0006); invariants live in the schema |
| Sync | One session worker per account; GraphQL search for sections (ADR 0013) and PR detail (ADR 0017); REST with `If-None-Match` for activity and Actions runs; a shared schedule across processes (ADR 0015); backoff on 403/429 honoring the reset time | GitHub 304s with auth do not count against the primary limit; GraphQL has no ETags; GitLab.com allows about 2,000 req/min |
| Diffs | Patches from REST (doc 18); word-level changes in reverse video (ADR 0021); syntax colour with syntect + two-face from the file text (doc 23, NEX-72) | Large agent PRs must stay smooth |
| Terminal | Kitty keyboard protocol with fallback; mouse optional; test matrix tmux, Ghostty, WezTerm, Alacritty, kitty, Windows Terminal, VS Code terminal | tmux below 3.7b lacks working synchronized output (corrected 2026-09-20, was 3.6; 3.7 and 3.7a lose the redraw at the end of an update, doc 24); VS Code terminal is the slowest renderer |
| Providers | GitHub in-tree; others as child processes speaking NDJSON-RPC over stdio | Out-of-tree hosts without touching core |
| Testing | ratatui TestBackend + insta snapshots for views; golden JSON for CLI; schema drift check for MCP and JSON output; VHS tapes for demos | Same approach as Codex CLI |
| Distribution | dist 0.33 (ADR 0009): static binaries with shell completion scripts, shell and PowerShell installers, a Homebrew formula (built, not published, NEX-225). The Homebrew tap, winget and Nix come at open-sourcing (NEX-19) | One-line install on every platform |
| Updates and crashes | No self-update (`install-updater = false`). The TUI says when a newer release exists: at most one tokenless check a day, a header message and a line after quit, off with `GIC_NO_UPDATE_NOTIFIER` or `DO_NOT_TRACK`, never in the CLI or CI (NEX-165, NEX-191). macOS binaries are not notarized (founder, 2026-10-19; 14 of 16 popular CLIs ship so). The panic hook restores the terminal, then writes a local log that keeps quoted host text out (NEX-190); nothing is uploaded | Never leave a broken terminal |

## Command grammar

One grammar, three surfaces: what a human types after `:` in the TUI is what an agent runs as a subcommand and what the MCP server exposes as a tool. `tool` stands for the final binary name. Resources are nouns, actions are verbs, filters are flags; the grammar is frozen at 1.0 and grows only by addition.

| TUI command | CLI mirror | MCP tool | Kind |
| --- | --- | --- | --- |
| `:pr list` / `:pr list --needs-review` / `--mine` | `tool pr list [--mine \| --needs-review \| --section T] [--head-prefix P] --json` (built, NEX-236) | none (founder, 2026-10-25 and 2026-11-14: `next` and `agent_context` cover it) | read, cache; `--sync` reads the section |
| Enter on a PR | `tool pr show <id> --json` (built, NEX-236: body, reviews, conversation) | `pr_show` (built, NEX-404; founder, 2026-11-14) | read |
| `d` in list or PR view | TUI only today; planned: `tool pr diff <id> [--file <path>]` | planned: `pr_diff` | read |
| `t` in PR view | `tool pr threads <id> --unresolved --json` (built, NEX-81) | `pr_threads` (built, NEX-174) | read |
| Merge line in PR view | `tool pr status <id> --json` (built, NEX-101) | `pr_status` (built, NEX-174) | read |
| `C` in list or PR view / `:ci <pr>` (built, NEX-31) | `tool ci <id> --json` (built, NEX-403: the PR's checks) | `ci_checks` (built, NEX-404) | read, cache; `--sync` reads the PR |
| `:ci` alone: the CI board (built, NEX-162) | `tool ci --json` (built, NEX-403) | `ci` (built, NEX-404) | read, cache; `--sync` reads my PRs and my world |
| `:ci` (built for the section on screen, NEX-31) / `:ci --failed --since 24h` | `tool ci failures <id> --json` (built for one PR, NEX-81) | `ci_failures` (built, NEX-174) | read |
| `l` on a job (built in the TUI, NEX-31) | planned: `tool ci log <run-id> --tail` (NDJSON stream) | planned: `ci_log` | stream |
| `:search <q>` (built, NEX-32; `/` stays the list filter) | `tool search <q> --json` (built) | `search` (built, NEX-174) | read, local FTS5 |
| `:xray pr <id>` / `T` in PR view (built, NEX-33) | `tool xray pr <id> --json` (built, NEX-33; the shared grammar replaced the planned `pr tree`) | `xray_pr` (built, NEX-207) | read |
| `:xray compare <id> <A> <B>` / `c` on a version in the x-ray (built, NEX-233, NEX-345) | `tool xray compare <id> <A> <B> --json [--all]` (built, NEX-345; `A`, `B`: `vN` or a head oid) | `xray_compare` (built, NEX-345) | read, cache; `--sync` reads the compare |
| `:next` (view: NEX-64 part 2) | `tool next --json [--limit N]` (built, NEX-64) | `next` (built, NEX-174) | read |
| `:overlap` / `O` in the list (built, NEX-173) | `tool pr overlap --json [--repo R]` (built, NEX-173) | `pr_overlap` (built) | read, cache only |
| `:sync` / `r` (built) | `tool sync [--full]` (built, NEX-92) | `sync` (built, NEX-230) | read; writes only the local cache |
| `:pulse` (planned) | planned: `tool pulse --json` | planned: `pulse` | read |
| `:ctx` / `:ctx <host/org>` (planned) | planned: `tool ctx list` / `tool ctx use <name>` | none | local |
| `v` on a PR, in the PR view or the diff (ADR 0019; diff: NEX-231) | `tool pr approve <id> [--confirm <plan_id>]` (built, NEX-45) | `pr_write_plan` / `pr_write_send` (built, NEX-174) | write, confirmed |
| `s` on a thread in the PR view, `a` in the diff (ADR 0019; diff: NEX-231) | `tool pr resolve <id> <thread-id> [--confirm <plan_id>]` (built, NEX-45) | `pr_write_plan` / `pr_write_send` (built, NEX-174) | write, confirmed |
| `m` in list or PR view (ADR 0019) | `tool pr merge <id> [--confirm <plan_id>]` (built, NEX-167) | `pr_write_plan` / `pr_write_send`, kind `merge` (built, NEX-167) | write, confirmed, only when ready |
| `x` in PR view (ADR 0019) | `tool pr close\|reopen <id> [--confirm <plan_id>]` (built, NEX-167) | `pr_write_plan` / `pr_write_send`, kinds `close`, `reopen` (built, NEX-167) | write, confirmed |
| `R` in PR view (ADR 0019) | `tool pr request-review <id> <login> [--confirm <plan_id>]` (built, NEX-45; anyone the repo can assign: NEX-167) | `pr_write_plan` / `pr_write_send`, kind `request_review` | write, confirmed |
| The other review keys in the PR view (ADR 0019) | `tool pr request-changes\|comment\|reply\|unresolve\|ready\|draft <id> … [--confirm <plan_id>]` (built, NEX-45) | `pr_write_plan` / `pr_write_send` (built, NEX-174) | write, confirmed |
| `J`/`K` then `c` in the diff (ADR 0019, amended 2027-01-02) | `tool pr comment <id> --path <file> --line <n[-m]> [--side new\|old] [--confirm <plan_id>]` | `pr_write_plan` / `pr_write_send`, kind `comment` with `path`, `line`, `side` | write, confirmed |
| `R` on a failed job in `:ci <pr>` (ADR 0024) | `tool ci rerun <id> [--confirm <plan_id>]` (built, NEX-31) | `pr_write_plan` / `pr_write_send`, kind `ci_rerun` | write, confirmed |
| `:activity` (`A`) | `tool activity --ndjson [--after <cursor>]` | `activity` (built, NEX-174) | read, built (NEX-49, NEX-62) |
| `:landed` (`L`) | `tool landed --ndjson` | `landed` (built, NEX-174) | read, built (NEX-50, NEX-62) |
| `:fleet <filter>` (planned) | planned: `tool fleet merge --filter "author:bot ci:pass" --dry-run` | planned: `fleet_preview` | bulk, dry-run first |
| none | `tool agent-context <id> [--format md\|json]` (built, NEX-236) | `agent_context` (built, NEX-236) | read, untrusted text fenced |
| none (`w` in the diff view wraps lines) | `tool watch pr <id> --until …` (built, NEX-81; NDJSON stream) | none | stream |
| `:doctor` (built, NEX-153) | `tool doctor [--online] [--full] [--verify]` (built) | none | local; `--online` reads the host |
| none | `tool schema [command]` (built, NEX-82) | none | local |
| none | `tool skill install` (built, NEX-164) | none | local; writes the skill files |
| none | `tool mcp [--allow-writes]` (built, NEX-174, ADR 0028) | the tools above | server on stdio |

Merge is back as one guarded key (founder, 2026-10-04, NEX-163; built in NEX-167): `m` merges only when the merge line says ready, the repo's way, bound to the head shown. This replaces NEX-30's "merge is dropped". Labels and assignees stay out (NEX-163). Checkout waits for P2, with worktree-per-PR (NEX-34); it needs another key than `c`, which is comment. Key rule (founder, 2026-10-04, NEX-158): a lowercase letter acts on the chosen item, Shift and a letter opens a view (`A`, `L`, `C`); Ctrl and a letter switches something on or off (Ctrl-D drafts; founder, 2026-10-05, NEX-159). This table is the plan; what exists today, with its flags, JSON and exit statuses, is in `docs/specs/cli.md` and `gic --help`. Each MCP tool runs its CLI command and returns its `--json` object (`docs/specs/cli.md`, "Git Console mcp").

Output rules for the CLI: human text on a TTY, JSON when piped; `--json` everywhere, `--ndjson` on the record commands, `--fields` on `activity`, `landed` and `search`; `NO_COLOR` turns colour off; errors as JSON on stderr with `code` and `remediation`; exit statuses in `docs/specs/cli.md`. The MCP tool list stays small and lazy-loaded; a short skill file and `AGENTS.md` teach agents the entry point and progressive `--help` discovery.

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

**M1 — vertical slice (weeks 2–3).** Read the `gh` token, fetch PRs where review is requested, write them to SQLite, render a list, Enter opens the PR detail, Esc returns. No config file, no themes, no writes. The `cli` crate exists only as an empty shell so the core stays front-end-agnostic; its commands come after launch. (History: the CLI was built before launch, from NEX-62 on.)

**M2 — speed gates (week 4).** Automated tests for cold start under 100 ms from cache and keystroke-to-repaint under 16 ms; a test that fails if the render path awaits I/O; synchronized-output frames; terminal matrix smoke tests. These tests stay in CI forever.

**P0 — MVP, GitHub only (weeks 5–10).**

P0 order (founder, 2026-09-25, after `docs/research/engineering/19-change-flow-and-correlation.md`; Linear is the source of truth). Next, in order (founder, 2026-09-26, after `20-flow-market-and-inbox.md`): `:landed` (NEX-50), correlation links (NEX-51), `gic activity|landed --ndjson` with an agent skill (NEX-62, moved from P1), then diff highlighting (NEX-47).

Direction (founder, 2026-09-25): Git Console is not a full review tool. Its focus is a stellar overview of change flow: what changed, merged, was committed or pushed, when, and how it correlates, designed for an agentic future. New line comments were to stay in the browser; the founder took them back on 2027-01-02 as one more guarded write (`J`/`K` and `c` in the diff, `gic pr comment --path --line`). Merge came back as one guarded key (NEX-163, NEX-167).

- Sync worker with backoff and a shared schedule, "last synced" indicator (done: ADR 0015)
- PR detail: checks, reviews, review threads with code context (done: ADR 0017)
- Saved sections in a TOML config with good defaults (done: `docs/specs/config.md`)
- `:` command bar, aliases, `/` filter, `?` help overlay, breadcrumbs (done: NEX-28, NEX-41 to NEX-44)
- Quick review actions without a diff: approve, request changes, comment, reply, resolve, re-request review, draft/ready, each behind a confirmation (done: NEX-37, ADR 0019). Dogfooding can start here.
- Changes since my last review (done: NEX-38)
- Diff view (done: NEX-29); word-level and syntax highlighting (NEX-47). Comments on lines: dropped (NEX-30), back on 2027-01-02 with a line cursor; merge: back as one guarded key (NEX-167); approve, comment, reply and resolve from the diff, through the same dialog (NEX-231)
- Change flow: event store (done: NEX-48), `:activity` (done: NEX-49), `:landed` (done: NEX-50; its release column: done, NEX-65), correlation links PR ↔ merge commit ↔ CI ↔ release (NEX-51; "what broke main" is NEX-68, reverts NEX-69). A release is a published GitHub Release, else a tag; CI on main is GitHub's rollup of every check and commit status (NEX-333), with the `push` and `merge_group` workflow runs for retries, run links and the red line.
- `gic activity|landed --ndjson` with a cursor, and an agent skill (NEX-62)
- CI: runs, jobs, logs of finished jobs, re-run (NEX-31; GitHub has no live log API)
- FTS5 search over titles, bodies, comments and commit messages (NEX-32), after the change-flow work
- `:xray pr` tree: built (NEX-33; founder decision 2026-10-23). Checkout: P2 with worktree-per-PR (NEX-34)
- Core API shaped so the CLI can be added after launch without rework (stable IDs, serializable state). History: done; the CLI and `gic mcp` were built before launch (NEX-62, NEX-174)
- Plain-Unicode fallback, no Nerd Font requirement

**Dogfood (2 weeks).** Daily use by the founder before anyone else sees it. Exit criterion: reaching for it instead of the browser for the review queue on most days.

**Before launch: Follow, Shipped and one UI (founder, 2026-11-24).** The lead feature and the launch line: follow every change, from review to release (doc 69, NEX-438). Built by 2026-11-30: a change's standing in core, `*` to follow or mute, the Following tab of `:next` (`F`), the Path block in the PR view, the follow file and the event log with its pass after a sync. Open: the star in every list, alerts from the log, `gic changes` and the headless loop (slice 8). Shipped and numbers in place (doc 72, NEX-440): `stats::Measure`, attempt 1's times, the census with `gic shipped --json`, and "usually done by" beside what waits; the Shipped tab and `history.db` are open. One UI (doc 73, NEX-441): one contract for every view, go-to on the dot, one form per fact. Bets done before launch: checked on this commit, `gic demo`, the herdr plugin, quick wins. After launch: stacks, PR triage for maintainers.

**Launch.** The first public release.

**P1.** History: much of this list was built before launch: the headless CLI, `agent-context`, the skill and `gic skill install`, `gic mcp`, `:next`, themes, and "changes since I last looked". Still open: `:pulse`, GitLab, a watch mode with notifications. The original list: The matching MCP tools first, then "what broke main" and a watch mode on the event store; headless CLI (pr list/show/diff/comments, ci failures/log, search, agent-context, stable IDs, --fields, JSON errors); GitLab provider via the stdio protocol; the skill file and `gic skill install` (NEX-164), then the MCP server soon after, not deferred (NEX-174, founder 2026-10-05); `:next`, what waits on me: a derived action queue with a reason per PR and snooze until the PR changes, not a notifications inbox (NEX-64, doc 20); `:pulse`; `w` watch mode with notifications; themes and skins; tmux, zellij and OSC 52 polish; untrusted-text tagging in `agent-context`; "changes since I last looked" per PR.

**P2.** `:fleet` bulk operations with dry-run, per-repo results and undo where the API allows; deployments in the change flow (many teams do not use GitHub Deployments); worktree-per-PR and "send thread to local agent"; Azure DevOps, GitHub Enterprise, Gitea and Forgejo providers; a stack map with review and CI per layer (read-only stack position moved to P1 and shipped: NEX-39).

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
- [ ] Untrusted host text is tagged in agent output: `meta.untrusted_fields` and each row's `trust`; `agent-context` fences it (built, NEX-236)
- [ ] A rate-limit response (403/429) never crashes the UI; backoff and a visible sync status instead
- [ ] Keybinding and config changes are additive; removed ones print a deprecation hint for one release
- [ ] An ADR exists for any new dependency or architectural choice
- [ ] The README demo GIF still reflects the current UI

## Open questions and research backlog

One question blocks P1 priorities; the rest can wait for P1. The licence is
decided (ADR 0035), and so is the name (ADR 0043).

| Question | Blocks | Owner | Notes |
| --- | --- | --- | --- |
| Is multi-host a core wedge or a later delighter? | P1 priority | Team | All demand evidence is GitHub-first; validate with interviews or launch feedback before building GitLab |
| Exact SQLite schema and ID scheme across hosts | Done | Engineering | ADR 0006, ADR 0010, `docs/specs/cache-schema.md` |
| GraphQL point budget for the initial hydrate of large orgs | P0 | Engineering | Load-test against an org with hundreds of repos |
| Worktree-per-PR and agent hand-off UX | P2 | Product | Checkout left P0 (NEX-34); agents already get records and a skill (NEX-62) |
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

## Working rules for agents

`AGENTS.md` at the repository root holds the working rules, the learned
facts and the workflow. It replaced the draft that stood here (NEX-57). This
brief holds no rule that `AGENTS.md` does not hold.
