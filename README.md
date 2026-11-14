<div align="center">

<h1>ngt</h1>

**What waits on you, what is red, and what landed.<br>Across all your GitHub repos, in the terminal.**

[Quick start](#quick-start) · [What it does](#what-waits-on-you) · [For agents](#ask-from-your-agent) · [How it compares](#how-ngt-compares) · [Changelog](CHANGELOG.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo/media/hero-dark.gif">
  <img alt="ngt: the review queue, the reason each PR waits on you, one PR, its diff with threads, what landed on main, what is red, and search" src="docs/demo/media/hero-light.gif" width="900">
</picture>

<sub><kbd>:next</kbd> what waits on you · <kbd>⏎</kbd> open · <kbd>d</kbd> diff · <kbd>L</kbd> landed · <kbd>:ci</kbd> what is red · <kbd>:search</kbd> search. Demo data.</sub>

</div>

ngt shows the part of code review that happens on GitHub: the PRs that
wait on you and why, the CI that is red, and what merged on the default
branches. It draws its views at once from a local cache, and keeps
working while GitHub is slow or down. When ngt does not know something,
it says "unknown". It never guesses.

- **One queue, with reasons.** Every PR that needs you, across all
  your repos, with the reason: a review request, a reply in your thread,
  three new commits since your review, a red check on your PR.
- **Past the merge.** What landed on main, with its CI and the first
  release that holds it. When main is red: since when, and the first
  landing that failed after the last green run.
- **Fast and true.** From a warm cache the first frame is on screen
  about 15 ms after start, and a key reaches the screen in under 5 ms
  at p95 (release build, Apple silicon, October 2026;
  [measurements](docs/research/engineering/32-system-performance-and-reliability-review.md)).
  Old data says how old it is.

> [!NOTE]
> ngt is pre-alpha, and `ngt` is a working name. It works for daily use
> on github.com. Names, keys and JSON output can change before 1.0.
> GitHub Enterprise Server is not yet tested on a live server.

## Quick start

Until the first release, build from source. You need
[rustup](https://rustup.rs/) (it gets the Rust version that
`rust-toolchain.toml` pins), a C compiler and the
[GitHub CLI](https://cli.github.com/).

```sh
git clone https://github.com/torbenlabs97/next-gen-tui && cd next-gen-tui
cargo install --locked --path crates/ngt
gh auth login   # once: ngt takes the token from gh
ngt
```

ngt needs no config file and no Nerd Font. `?` shows every key in the
view you are in, and `ngt doctor` checks the setup.

## What waits on you

`:next` lists the PRs that need you, in lanes: waiting on me, your move,
returned to you, working, merging, ready to merge. Each row says why it
is there. `z` snoozes a PR until it changes. Open one to see its checks,
reviews and threads, and what is new since you last looked, also after a
force push. `T` shows each version of the PR and where each thread was
written.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo/media/next-dark.gif">
  <img alt="The :next queue in lanes with a reason per PR, then one PR, then its versions in the x-ray" src="docs/demo/media/next-light.gif" width="900">
</picture>

## What landed, and when main turned red

`:landed` (`L`) lists the commits on the default branches of your repos.
Each row has its PR, its CI and the first release that holds it. When
main is red, ngt says since when, and names the first landing that
failed after the last green run and the changes between them. `n` goes
to the next landing whose CI failed. `C` opens its workflow runs, and
Enter opens the failed job's log at its first error. `:ci` shows
everything that is red in your work.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo/media/landed-dark.gif">
  <img alt="The landed feed with a red main branch, the runs of the first red landing, and the failed job's log at its first error" src="docs/demo/media/landed-light.gif" width="900">
</picture>

## Review without the browser

The diff shows word changes and syntax colour, and each review thread
under its line. `n` and `N` go to the open threads. From 160 columns the
diff is side by side. Approve, comment, reply, resolve, merge and re-run:
ngt shows each write and asks before it sends it, and sends it once.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/demo/media/review-dark.gif">
  <img alt="A PR's diff with threads under their lines, then the approve dialog that shows what will be sent" src="docs/demo/media/review-light.gif" width="900">
</picture>

## Ask from your agent

The CLI uses the grammar of the TUI's `:` bar. It prints JSON when
piped, with stable IDs, and `ngt schema` prints the JSON Schema of every
record. `ngt mcp` serves the same commands to coding agents as MCP
tools, read-only unless you allow writes. Host text is tagged untrusted.

The CLI reads the local cache and spends no API calls. Open `ngt` once
first, or add `--sync` to read GitHub.

```sh
# What waits on me, and why
ngt next | jq -r '.items[] | "\(.repo)#\(.number)  \(.lane)  \([.reasons[].code] | join(","))"'

# What landed in the last day, with its CI (red streaks in meta.red_streaks)
ngt landed

# Add the MCP server to Claude Code (read-only), or the skill to your agents
claude mcp add --transport stdio --scope user -e PATH="$PATH" ngt -- "$(command -v ngt)" mcp
ngt skill install
```

Agent commands include `next`, `agent-context`, `activity`, `landed`,
`search`, `pr status`, `pr threads`, `pr overlap`, `xray pr` and
`ci failures`; `ngt --help` lists them all. `ngt watch pr` prints a
line each time a PR's checks or reviews change, and stops at the state
you ask for, so an agent waits on one command. See
[docs/specs/cli.md](docs/specs/cli.md).

## Accounts and keys

ngt takes the token from the GitHub CLI (or `GH_TOKEN`). It never
stores the token, and sends it only to the account's GitHub host. With
several accounts, pick one with `--account login@host`.

| Key | Does |
|---|---|
| `:` | the command bar, with completion: `:next`, `:landed`, `:ci`, `:search`, `:activity`, `:theme` |
| `/` | filter the list (`author:lena ci:fail fix`) |
| `⏎` `esc` | open, back |
| `d` `C` `T` | the diff, the checks, the x-ray of a PR |
| `?` | every key, in the view you are in |

From the first release on: a shell installer, and binaries with
checksums for macOS, Linux and Windows. To run a checkout without
installing it, see [Test a checkout](CONTRIBUTING.md#test-a-checkout).

## How ngt compares

| | ngt | [gh-dash] | [GitHub's PR dashboard][pulls] | [GitHub MCP server][mcp] |
|---|---|---|---|---|
| PRs across all your repos | ✓ in lanes | ✓ sections | ✓ sections | through search tools |
| A reason per PR | ✓ | – (the section only) | – (the section only) | – |
| What landed on main, its CI and release | ✓ all repos | – | per repo | per repo, through list tools |
| Local cache: views draw at once, also offline | ✓ SQLite (job logs read live) | – (in memory) | – | – |
| Search | ✓ PRs, comments, commits in the cache | GitHub search: PRs, issues | GitHub search | GitHub search |
| Output for scripts and agents | ✓ JSON CLI and MCP | – | – (gh CLI: `--json`) | ✓ MCP |
| Read-only mode | ✓ | – | – | ✓ |
| Issues and notifications | – | ✓ | ✓ on github.com | ✓ |
| Nothing to install | – | – | ✓ | ✓ hosted |

Checked against each tool's documentation on 2026-11-14. Use gh-dash
for one dashboard of PRs and issues; its notifications view has GitHub's
reason filter. lazygit and gitui work on your local repository; ngt does
not touch it.

[gh-dash]: https://www.gh-dash.dev/
[pulls]: https://github.blog/changelog/2026-07-09-new-pull-requests-dashboard-is-now-generally-available/
[mcp]: https://github.com/github/github-mcp-server

## Privacy and safety

- **No telemetry.** ngt sends no usage data, crash reports or analytics.
  It runs gh with telemetry off.
- **One daily check for a new version**, from the TUI only: one GET with
  no token and no identifiers. Off with `NGT_NO_UPDATE_NOTIFIER` or
  `DO_NOT_TRACK`; never in the CLI or CI.
- **Reads change nothing.** Every write is shown and confirmed first.
  `NGT_READ_ONLY=1` turns all writes off.
- **Host text is data.** Titles, bodies, comments and logs are cleaned
  of escape sequences and hidden characters before they reach the
  screen, and tagged untrusted in agent output.
- **Your data stays local.** The cache holds text of the repos you can
  read, in files only you can read (0600). It is not encrypted; use disk
  encryption. See [SECURITY.md](SECURITY.md) and the
  [threat model](docs/specs/threat-model.md).

## Hosts

github.com, GHE.com and GitHub Enterprise Server, through the accounts
`gh auth` knows. Each week CI checks every GraphQL query ngt sends
against the schemas of github.com, GHE.com and each supported GitHub
Enterprise Server. Other code hosts come later through a provider
protocol.

Not in scope: local git (lazygit and gitui do that well), deployment
control, AI review, and a paid tier.

## How it is built

One person builds ngt with coding agents (Claude Code and Codex). Each
pull request runs the tests and lints in CI. The speed gates run on
pull requests that change the render path, the cache or sync, and daily
on main: a cold start under 100 ms from the cache and a key to the
screen under 16 ms are tests, not goals. The contribution rules in
[CONTRIBUTING.md](CONTRIBUTING.md) apply to agents too. Decisions are in
[docs/adr](docs/adr/).

The demos above are recorded from the real app with demo data:
[docs/demo](docs/demo/README.md).

## Licence

Not decided yet. All rights reserved until a licence is chosen.
