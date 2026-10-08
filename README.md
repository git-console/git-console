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
- `:ci` alone: what is red in your work, whatever section is on screen:
  your PRs whose CI fails, runs or waits, the default branches that are
  red now and since when, and your PRs in a merge queue.
- `:ci <pr>` (`C`): a PR's checks, grouped by workflow, worst first; `l`
  opens a job's log at its first error; `R` re-runs failed jobs after
  you confirm.
- `:search <terms>`: the cached PRs whose title, body, review comments or
  commit messages hold every term, and the landed commits whose headline does, as you
  type: words, parts of names like `refresh_token`, and text inside words.
  Local only, in milliseconds.
- `:next`: the PRs that wait on you, each with its reasons, others' PRs
  first. `z` snoozes a PR until it changes; the snoozed PRs have their
  own tab.
- `:activity` (`A`): what happened in your repos since you last looked.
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

Requires Rust 1.99.0 (pinned in `rust-toolchain.toml`).

## Test a checkout

Pulling and building updates the code. It keeps your ngt files, so a normal
launch tests a returning user. Choose the setup you want to test:

| Mode | Use it to test | Config | Cached GitHub data | Saved local state |
|---|---|---|---|---|
| `cached` (default) | Normal use by a returning user | Your existing config | Your existing cache | Your existing state |
| `cold` | First fetch with your own settings | Your existing config | Starts empty | Starts empty |
| `fresh` | A first ngt run with the default config | Defaults; no config file | Starts empty | Starts empty |

Config includes your sections, extra repos, aliases and UI settings. The
cache holds fetched PRs, checks, activity and commits. Local state includes
command history, snoozes, read markers, the last account, logs and run times.
`cold` therefore resets more than the cache: it also starts with no saved
local state. `fresh` adds the default config and ignores `NGT_ACCOUNT`.
If you have no config file and no `NGT_ACCOUNT`, `cold` and `fresh` use the
same setup.

All three modes sync with GitHub as usual. `cached` can show saved rows at
once. `cold` and `fresh` must fetch data first, so lists can start empty
while the first sync runs.

Use these commands from the main checkout:

```sh
git pull --ff-only origin main
./scripts/run-ngt cached   # returning user: use all existing ngt files
./scripts/run-ngt cold     # first fetch: keep your config, start with no saved data
./scripts/run-ngt fresh    # first ngt run: default config and no saved data
```

Each command builds this checkout in release mode with `--locked` before
launching it. A failed build stops the command. Run one mode at a time.
Use `git pull --ff-only origin main && ./scripts/run-ngt fresh` to update,
build and test a fresh setup in one command. The helper does not update Git;
omit the pull to test local changes on a branch. `cargo clean` is not needed
to reset ngt data: it removes build output, not config, cache or state.

`cold` and `fresh` create a new private temporary folder on each run. They
leave your normal files unchanged. `cached` uses and updates your normal
cache and state. `cold` keeps `NGT_ACCOUNT`, but has no saved last account.
`fresh` ignores `NGT_ACCOUNT` and uses first-run account selection. You can
pass `--account login@host` in any mode.

All modes reuse your GitHub authentication: your gh sign-in or token
variables. They also keep other environment settings, including
`NGT_READ_ONLY` and `NGT_KITTY_KEYBOARD`. Thus `fresh` tests a new ngt setup
for your GitHub account, with any remaining environment overrides still
active. It does not create a new GitHub user or sign you out of gh.

The helper prints the temporary folder and keeps it after exit for logs
and cache checks. These files can hold private repo data. Delete the printed
folder when you no longer need it. To repeat a run with the data it saved,
use that folder's absolute path:

```sh
NGT_CONFIG_DIR=/absolute/path/to/ngt-fresh.XXXXXX/config \
NGT_CACHE_DIR=/absolute/path/to/ngt-fresh.XXXXXX/cache \
NGT_STATE_DIR=/absolute/path/to/ngt-fresh.XXXXXX/state \
./scripts/run-ngt cached
```

Arguments after the mode go to ngt. For example,
`./scripts/run-ngt fresh doctor --json` checks a fresh setup without opening
the TUI. It uses a new folder, separate from any earlier fresh run.
The helper requires a POSIX shell (Linux, macOS or WSL).

## Read next
- `docs/handoff-brief.md` — decisions, non-negotiables, architecture, roadmap.
- `AGENTS.md` — rules for contributors and coding agents.
- `docs/adr/` — architecture decision records.

## Licence
Not decided yet. All rights reserved until a licence is chosen.
