# next-gen tui (working title)

A keyboard-driven terminal UI, in the style of k9s, for navigating repositories,
pull requests, commits, review threads and CI across code hosts. A local cache
means navigation never waits on the network. A headless CLI and an MCP server
share the same core, so coding agents can use it too.

**Status:** private, pre-alpha skeleton. Nothing works yet.

## Why
Agentic coding multiplies pull requests. Human review capacity does not grow.
Reviewers lose the overview of what needs them, what fails and what is flowing.
Existing terminal tools are GitHub-only, fragmented and block on network calls.

## Scope
Everything about the code host: PR lists, detail, diffs, review threads, checks
and CI logs, notifications, search and bulk actions. GitHub first; other hosts
through a provider protocol.

**Not in scope:** local git operations (lazygit and gitui do that well),
deployment control, competing with AI review services on review quality,
terminal image protocols in v1, a paid tier for the TUI.

## Layout
```
crates/core   state, cache (SQLite WAL + FTS5), sync, providers, command grammar
crates/proto  shared types and stable IDs
crates/github GitHub provider and HTTP client
crates/tui    ratatui + crossterm front-end
crates/cli    JSON / NDJSON front-end, same grammar as the TUI `:` bar
crates/mcp    small MCP tool set over core
docs/         handoff brief, research reports, ADRs
```

## Build
```
cargo build
cargo run -p ngt-tui
```
Requires stable Rust 1.89 or newer.

## Read next
- `docs/handoff-brief.md` — decisions, non-negotiables, architecture, roadmap.
- `AGENTS.md` — rules for contributors and coding agents.
- `docs/adr/` — architecture decision records.

## Licence
Not decided yet. All rights reserved until a licence is chosen.
