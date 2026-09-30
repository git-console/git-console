# next-gen tui (working title)

A keyboard-driven terminal UI, in the style of k9s, for navigating repositories,
pull requests, commits, review threads and CI across code hosts. A local cache
means navigation never waits on the network. A headless CLI and an MCP server
share the same core, so coding agents can use it too.

**Status:** private pre-alpha. It works for daily use on GitHub, but
names, keys and output can still change before 1.0.

What works (see `CHANGELOG.md`):
- The review queue and your own sections, from a local cache: the first
  frame shows cached data before any network call.
- The PR view: checks, reviews, review threads, what changed since your
  review, and the diff. Approve, request changes and comment, each
  confirmed before it is sent.
- `:ci` alone: the PRs of the section on screen whose CI fails or runs,
  failing first, with the checks that fail.
- `:ci <pr>` (`C`): a PR's checks, grouped by workflow, worst first; `l`
  opens a job's log at its first error; `R` re-runs failed jobs after
  you confirm.
- `:search <terms>`: the cached PRs whose title, body, review comments or
  commit messages hold every term, and the landed commits whose headline does, as you
  type: words, parts of names like `refresh_token`, and text inside words.
  Local only, in milliseconds.
- `:next`: the PRs that wait on you, each with its reasons, others' PRs
  first. `z` snoozes a PR until it changes.
- `:activity` (`a`): what happened in your repos since you last looked.
- `:landed` (`L`): what landed on the default branches, with each commit's
  PR, the CI on it, the first release that holds it, and what changed
  since a red workflow was last green.
- A `:` command bar, `/` filter and `?` help.
- For agents and scripts: JSON records from `ngt next`, `activity`,
  `landed`, `search`, `pr status`, `pr threads` and `ci failures`, and
  `ngt watch pr` to wait for a PR without polling (`ngt schema` prints
  their JSON Schema). The skill (`skills/ngt/SKILL.md`, and
  `references/babysit.md` to take a PR to green) installs with
  `gh skill install torbenlabs97/next-gen-tui ngt`. `NGT_READ_ONLY=1`
  keeps an unattended agent from writing.
- `ngt doctor` checks the setup and prints what a bug report needs.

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
crates/ngt    the one binary: TUI on a terminal, headless CLI otherwise
crates/core   state, cache (SQLite WAL + FTS5), sync, providers, command grammar
crates/proto  shared types and stable IDs
crates/github GitHub provider and HTTP client
crates/tui    ratatui + crossterm front-end
crates/cli    JSON / NDJSON front-end, same grammar as the TUI `:` bar
crates/mcp    small MCP tool set over core (empty until the MCP milestone)
docs/         handoff brief, research reports, ADRs
```

## Use
```
cargo build --release
./target/release/ngt            # the TUI, on a terminal
./target/release/ngt doctor     # check the setup
./target/release/ngt landed --ndjson --since 1d   # records for an agent
```
Sign in with `gh auth login` first: ngt takes the token from the GitHub CLI
(or `GH_TOKEN`) and never stores it. With several accounts, pick one with
`--account login@host` or `NGT_ACCOUNT`.

Files live in XDG directories (`~/.config/ngt`, `~/.cache/ngt`,
`~/.local/state/ngt`); `NGT_CONFIG_DIR`, `NGT_CACHE_DIR` and `NGT_STATE_DIR`
override them. Logs are in the state directory; `NGT_LOG=debug` raises the
level. The config is described in `docs/specs/config.md`; the CLI, its JSON
and its exit statuses in `docs/specs/cli.md` and `ngt --help`. What the TUI
needs from a terminal, and known terminal issues, are in
`docs/specs/terminals.md`.

Requires Rust 1.98.1 (pinned in `rust-toolchain.toml`).

## Read next
- `docs/handoff-brief.md` — decisions, non-negotiables, architecture, roadmap.
- `AGENTS.md` — rules for contributors and coding agents.
- `docs/adr/` — architecture decision records.

## Licence
Not decided yet. All rights reserved until a licence is chosen.
