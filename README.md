# ngt (working title)

What waits on you, what is red, and what landed, across all your repos,
in the terminal. A local cache shows every view at once and keeps working
while GitHub is slow or down. Coding agents get the same data as JSON.

<!-- The demo GIF goes here after the rename (NEX-86, NEX-7): see docs/demo/README.md. -->

**Status:** private pre-alpha. It works for daily use on GitHub, but
names, keys and output can still change before 1.0.

## Install

Until the first release, build from source (Rust 1.99.1, pinned in
`rust-toolchain.toml`):

```sh
cargo run --release --locked --bin ngt
```

For local runs, see [Test a checkout](CONTRIBUTING.md#test-a-checkout).
It explains the runner's modes, update commands, and optional `mbx` support.

From the first release on: binaries with checksums for macOS, Linux and
Windows, and a Homebrew tap. A shell installer is one choice, never the
only one.
The macOS binaries are not notarized. Homebrew and the installer are not
affected; after a download in a browser, clear the quarantine flag first:
`xattr -d com.apple.quarantine ./ngt`.

ngt needs no config file and no Nerd Font. It takes the token from the
GitHub CLI: sign in with `gh auth login` first (or set `GH_TOKEN`). ngt
never stores the token, and sends it only to the account's GitHub host. With several accounts, pick one with
`--account login@host` or `NGT_ACCOUNT`. `ngt doctor` checks the setup.

## What it does

- **Your queue, from the cache.** The review queue and your own sections
  paint from the local cache before any network call. `:next` lists the
  PRs that wait on you, each with its reasons; `z` snoozes a PR until it
  changes.
- **The PR view.** Checks, reviews, review threads, and what changed since
  your last review (also after a force push). `T` shows the PR as a tree:
  its commits, their files, and each thread under the commit it was
  written on.
- **A diff to review in.** Word changes and syntax colour; each review
  thread under its line (`n`/`N` go to the open ones); side by side from
  160 columns, wrapped lines, and the unchanged lines around a hunk on
  `e` or the whole file on `E`. With 24-bit colour, changed lines get a
  soft tint. `t` shows the file tree with GitHub's Viewed marks.
- **CI that is true.** `:ci` shows what is red in your work: your PRs whose
  CI fails, runs or waits, and the default branches that are red now and
  since when. `:ci <pr>` (`C`) groups a PR's checks by workflow; `l` opens
  a job's log at its first error; `R` re-runs failed jobs after you
  confirm. Unknown CI says "unknown", never "passing".
- **What landed.** `:landed` (`L`) lists the commits on the default
  branches, each with its PR, the CI on it, the first release that holds
  it, and what changed since a red workflow was last green. `:activity`
  (`A`) shows what happened in your repos since you last looked.
- **Search, local and instant.** `:search <terms>` finds cached PRs by
  title, body, review comments and commit messages, and landed commits by
  headline, as you type.
- **Confirmed writes.** Approve, request changes, comment, reply,
  resolve, merge, close and re-run, each shown and confirmed before it is
  sent, and sent once. `NGT_READ_ONLY=1` turns all writes off.
- **For agents and scripts.** `ngt next`, `activity`, `landed`, `search`,
  `pr status`, `pr threads`, `pr overlap`, `xray pr` and `ci failures`
  print JSON or NDJSON records
  with stable IDs (`ngt schema` prints their JSON Schema). `ngt watch pr`
  waits for a PR without polling. `ngt mcp` serves the same commands as
  MCP tools, read-only unless you allow writes. `ngt skill install` adds
  the agent skill for Claude Code, Codex and Copilot.
- **A k9s-style UI.** A `:` command bar with completion, a `/` filter,
  `?` help, breadcrumbs, back and forward.

## Why ngt when gh, gh-dash and lazygit exist

- **GitHub's PR dashboard** gives you a queue in the browser. ngt follows
  a change across repos and past the merge: is main green, what broke it,
  which release holds a commit, what changed since your last review.
- **gh-dash** is a good PR and issue dashboard. ngt adds the change flow
  after the merge, a cache you can search, data marked stale when it is,
  and writes that ask first.
- **lazygit and gitui** work on your local repository. ngt does not touch
  it: it shows what happens on the code host.
- **gh** is the command line for GitHub. ngt uses gh's sign-in and adds a
  view that stays open and up to date.
- **Agent tools** (GitHub's MCP server, CI watching in coding agents) read
  one PR live. ngt answers across repos and past the merge, from its
  cache, without spending rate limit, and says "unknown" when it does not
  know.

Measured, not claimed (release build, Apple silicon, 2026-10): a warm
start shows cached rows in about 3 ms; a key reaches the screen in under
4 ms at p95, also while a sync runs.

## Hosts

github.com, GHE.com and GitHub Enterprise Server, through the accounts
`gh auth` knows. Each week CI checks every query ngt sends against the
schemas of github.com, GHE.com and each supported GitHub Enterprise
Server. GitHub Enterprise Server has no native stacks, so a PR's stack
shows as unknown there. ngt is not yet tested on a live GitHub Enterprise
Server. Other hosts come later through a provider protocol.

## Privacy and safety

- **No telemetry.** ngt sends no usage data, crash reports or analytics.
  It runs gh with telemetry off.
- **One daily check for a new version**, from the TUI only: one GET with
  no token and no identifiers. Off with `NGT_NO_UPDATE_NOTIFIER` or
  `DO_NOT_TRACK`; never in the CLI or CI.
- **Reads change nothing.** Every write is shown and confirmed first.
- **Host text is data.** Titles, bodies, comments and logs are cleaned of
  escape sequences and hidden characters before they reach the screen,
  and tagged as untrusted in agent output.
- **Your data stays local.** The cache holds text of the repos you can
  read, in files only you can read (0600). It is not encrypted; use disk
  encryption. See `SECURITY.md` and `docs/specs/threat-model.md`.

## Scope

Everything about the code host: PRs, reviews, checks and CI logs, what
landed, activity and search. Not in scope: local git operations (lazygit
and gitui do that well), deployment control, AI review, and a paid tier.

## Built with AI

ngt is built by one person with coding agents (Claude Code and Codex).
Every change goes through review, tests and speed gates in CI; the
contribution rules in `CONTRIBUTING.md` apply to agents too.

## Read next

- `docs/specs/config.md`: the config. `docs/specs/cli.md`: the CLI, its
  JSON and exit statuses. `docs/specs/terminals.md`: what ngt needs from a
  terminal.
- `CONTRIBUTING.md`: how to build, test a checkout and contribute.
- `docs/handoff-brief.md` and `docs/adr/`: decisions and architecture.

## Licence

Not decided yet. All rights reserved until a licence is chosen.
