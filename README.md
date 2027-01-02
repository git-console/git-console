<div align="center">

<h1>Git Console</h1>

**Follow every change, from review to release, for you and your agents.**

A terminal UI, a CLI and an MCP server for GitHub pull requests, CI and releases, across all your repos.

[Quick start](#quick-start) · [What it does](#what-waits-on-you) · [For agents](#ask-from-your-agent) · [How it compares](#how-git-console-compares) · [Changelog](CHANGELOG.md)

<img alt="Git Console: the review queue, the reason each PR waits on you, one PR, its diff with threads, what landed on main, what is red, and search" src="docs/demo/media/hero-dark.gif" width="900">

<sub><kbd>gic</kbd> what waits on you · <kbd>⏎</kbd> open · <kbd>d</kbd> diff · <kbd>L</kbd> landed · <kbd>:ci</kbd> what is red · <kbd>:search</kbd> search. Demo data.</sub>

</div>

A pull request is not done when it merges. Its CI on main can fail, and it can
wait for a release. Git Console shows where each change is: which PRs wait on
you and why, what merged, what broke main, and what reached a release. Each
view comes from a local cache, so it opens in milliseconds and keeps working
while GitHub is slow or down. What it does not know, it calls "unknown". It
never guesses.

- **One queue, with reasons.** Every PR that needs you, across all
  your repos, with the reason: a review request, a reply in your thread,
  three new commits since your review, a red check on your PR.
- **Past the merge.** What landed on main in the repos you work in,
  with its CI and the first release that holds it. When main is red:
  since when, and the first landing that failed after the last green
  run.
- **Fast, and honest about old data.** From a warm cache your queue is
  on screen about 30 ms (median) after start (December 2026), and a key
  reaches the screen in under 5 ms at p95 (October 2026; both: release
  build, Apple silicon;
  [measurements](docs/research/engineering/32-system-performance-and-reliability-review.md)).
  Old data says how old it is.

> [!NOTE]
> This is an early release (0.1). It works for daily use on github.com.
> Names, keys and JSON output can change before 1.0.
> GitHub Enterprise Server is not yet tested on a live server.

## Quick start

```sh
# macOS and Linux, with Homebrew
brew install git-console/tap/git-console

# macOS and Linux, without it
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/git-console/git-console/releases/latest/download/git-console-installer.sh | sh

# macOS and Linux, with mise
mise use -g github:git-console/git-console

# Windows
powershell -ExecutionPolicy Bypass -c "irm https://github.com/git-console/git-console/releases/latest/download/git-console-installer.ps1 | iex"
```

Look around first: `gic demo` opens the app on demo data. It reads no
token, opens no connection and leaves no file behind. Then sign in once
with the [GitHub CLI](https://cli.github.com/), and start:

```sh
gh auth login   # Git Console takes the token from gh
gic             # short for Git Console
```

<details>
<summary>Build from source, check a download, shell completion</summary>

**From source.** You need [rustup](https://rustup.rs/) (it gets the Rust
version that `rust-toolchain.toml` pins; open a new terminal after you
install it) and a C compiler (on macOS: `xcode-select --install`). The
first build takes several minutes.

```sh
git clone https://github.com/git-console/git-console && cd git-console
cargo install --locked --path crates/gic
```

To run a checkout without installing it, see
[Test a checkout](docs/test-a-checkout.md).

**Check a download.** Each [release](https://github.com/git-console/git-console/releases)
has archives with checksums and a signed build provenance. With `gh`
2.102.0 or later, this passes only for an archive that our release
workflow built from that tag:

```sh
gh attestation verify <archive> --repo git-console/git-console \
  --signer-workflow git-console/git-console/.github/workflows/release.yml \
  --source-ref refs/tags/<tag>
```

`gh release verify-asset <tag> <file> --repo git-console/git-console`
checks any file of a release, the installers too. Homebrew and mise
check the archive's checksum, and mise its provenance too. The shell
installer checks it where `sha256sum` is installed, and says so when it
cannot. The PowerShell installer does not: it relies on HTTPS.

**A browser download on macOS.** The binary has no Apple signature, so macOS
blocks `gic` from an archive that you got with a browser. Homebrew, mise and the
installer have no such block. Check the archive as above, then remove the mark:
`xattr -d com.apple.quarantine gic`.

**mise** waits 24 hours before it takes a new release. For one that is
younger, add its version: `mise use -g github:git-console/git-console@0.1.1`.

**What the shell installer changes.** It puts `gic` in `~/.cargo/bin`, also
without Rust, and adds that folder to your PATH in `.profile`, `.bashrc`,
`.zshrc` and fish's `conf.d`. To keep those files as they are, end the
command with `| INSTALLER_NO_MODIFY_PATH=1 sh`.

**Shell completion.** Homebrew installs it. Else `gic completions zsh`
(or bash, fish, powershell, elvish) prints the script, and
`gic completions --help` says where to save it.

</details>

`gic` opens the queue of what waits on you (`git console` does the same
when Homebrew or an installer installed it). `esc` goes from there to
your PR sections: GitHub searches such as "Needs my review" and "My
PRs". `?` shows every key in the view you are in, `q` goes back (and
quits at the queue and the list), and `gic doctor` checks the setup. To
start on the list, set `start = "prs"` under `[ui]` in the config. Git Console needs no config file
and no Nerd Font. The first start fetches from GitHub: the lists fill
in seconds, `:landed` within a minute.

The keys to start with:

| Key | Does |
|---|---|
| `:` | the command bar and palette, with completion: `:next`, `:landed`, `:ci`, `:search`, `:activity`, `:theme` |
| `/` | filter the list (`author:max ci:fail fix`) |
| `⏎` `esc` | open, back |
| `d` `C` | the diff, the checks |
| `T` | on a PR, the x-ray: each version of the PR and where each thread was written |
| `Q` `I` `L` `M` `A` | what waits on you, issues, what landed, the CI board, activity |
| `?` | every key, in the view you are in |

## What waits on you

The queue (`:next`, `Q`) lists the PRs that need you, in lanes: waiting on me (your
review), your move (your PR needs you), returned to you (a reply waits
on you), working (your drafts), merging, and ready to merge. Each row
says why it is there. `z` snoozes a PR until it changes. Open a PR to
see its checks, reviews and threads, and what is new since you last
looked. This works after a force push too. `T` shows each version of
the PR and where each thread was written.

<img alt="The :next queue in lanes with a reason per PR, then one PR, then its versions in the x-ray" src="docs/demo/media/next-dark.gif" width="900">

## Review in the terminal

The diff shows word changes and syntax colour, and each review thread
under its line. `n` and `N` go to the open threads. `s` shows the diff
side by side, and a wide screen starts that way. You can approve, comment, reply, resolve, merge
and re-run. Git Console shows each write and sends it only after you confirm.
To comment on lines, press `J` in the diff: it puts a cursor on a line, `j` and
`k` move it, `J` and `K` choose more lines, and `c` writes the comment.

<img alt="A PR's diff with threads under their lines, then the approve dialog that shows what will be sent" src="docs/demo/media/review-dark.gif" width="900">

## Follow a change after the merge

Your own PRs are followed by themselves. `*` follows another change, or
mutes one of yours. `F` opens Following, tab 3 of `:next`: each followed
change is off track, on the way or arrived. Four cells show where it is
on its path: the PR (its review and CI), merge, CI on main and release.
The PR view shows the same path in one line. While `gic` runs in a terminal you are not looking at, it
tells you when main is red since your change landed, and when a change
left the merge queue, was reverted or was released. `gic shipped --json`
counts the PRs you opened in a window: merged, released, reverted, closed
and still open. A count that Git Console cannot prove says so.

## What landed, and when main turned red

`:landed` (`L`) lists the landings: the commits that landed on the
default branches of the repos Git Console knows. These are the repos of the PRs
in your sections and in `:next`, and the repos you add under
`[changes] repos` in the [config](docs/specs/config.md). Each row has
its PR, its CI and the first release that holds it. When main is red,
Git Console says since when. It names the first landing that failed after the
last green run, and the changes between them. `n` goes
to the next landing whose CI failed. `C` opens its workflow runs, and
Enter opens the failed job's log at its first error. `:ci` (`M`)
shows everything that is red in your work.

<img alt="The landed feed with a red main branch, the runs of the first red landing, and the failed job's log at its first error" src="docs/demo/media/landed-dark.gif" width="900">

## Ask from your agent

The CLI shares most commands with the TUI's `:` bar. It prints JSON
when piped, with stable IDs, and `gic schema` prints the JSON Schema of every
record. `gic mcp` serves the agent commands to coding agents as MCP
tools, read-only unless you allow writes. Text from GitHub (titles,
comments, logs) is tagged untrusted.

Most commands read the local cache and spend no API calls. Open `gic`
once to fill it, or run `gic sync`.
`ci failures`, `watch pr`, `watch mine` and the writes read GitHub.

```sh
# What waits on me, and why (needs jq)
gic next | jq -r '.items[] | select(.snoozed|not) | "\(.repo)#\(.number)  \(.lane)  \([.reasons[].code] | join(","))"'

# What landed in the last day, with its CI (red streaks in meta.red_streaks)
gic landed

# Claude Code: the skill and the read-only MCP server, as one plugin.
claude plugin marketplace add git-console/git-console
claude plugin install git-console@git-console

# Or one by one: the MCP server (-e PATH gives it your PATH, so it finds gh),
# and the skill for each agent you have.
claude mcp add --transport stdio --scope user -e PATH="$PATH" gic -- "$(command -v gic)" mcp
gic skill install
```

Read-only stops writes. It does not limit what the agent reads: the
agent reads the same local cache as you, whatever token it has. To give
an agent less, give it its own `GIC_CACHE_DIR`, `GIC_STATE_DIR` and
`GH_TOKEN` (which token: [SECURITY.md](SECURITY.md#a-token-for-an-agent)).

Agent commands include `next`, `agent-context`, `activity`, `landed`,
`search`, `pr status`, `pr threads`, `pr overlap`, `xray pr` and
`ci failures`; `gic --help` lists them all. `gic watch pr` prints a
line each time a PR's checks or reviews change, and stops at the state
you ask for, so an agent waits on one command. `gic watch mine` prints
what happens to every change you follow, for 8 hours by default. See
[docs/specs/cli.md](docs/specs/cli.md).

## Good to know

- **Accounts.** Git Console takes the token from the GitHub CLI (or
  `GH_TOKEN`). It never stores the token, and sends it only to the
  account's GitHub host. With several accounts, pick one with
  `--account login@host`. As in gh, `GH_HOST` picks the host, and in a
  clone `gic pr show 123` takes the repo from its git remote (or
  `GH_REPO`).
- **Config.** Git Console needs none. `gic config example` prints every key
  with its default; `[[sections]]` in the file replace the default PR
  lists, so copy the ones you want to keep.
- **Terminals.** Git Console works from 80×24, without a Nerd Font, and without
  colour (`NO_COLOR`). It runs on macOS and Linux; on Windows the
  tests run each week.
- **Data.** The config is in `~/.config/gic`, the cache in
  `~/.cache/gic`, and logs in `~/.local/state/gic`. `gic --help` names
  the variables that move them.
- **Uninstall.** Undo what you set up for your agent:
  `claude plugin uninstall git-console@git-console`,
  `gic skill uninstall`, `claude mcp remove gic`. Remove the binary as you installed it (`cargo uninstall git-console`; an installer puts
  `gic` and `git-console` in `~/.cargo/bin`), then delete the three folders above and
  the installer's receipt in `~/.config/git-console` (Windows: `%APPDATA%\gic`,
  `%LOCALAPPDATA%\gic` and `%LOCALAPPDATA%\git-console`). Details:
  [docs/specs/cli.md](docs/specs/cli.md#uninstall).
- **Problems.** `gic doctor` checks the setup and says what is wrong;
  `gic doctor --online` also asks GitHub for each token's scopes. An
  org's PRs missing: authorize the token for the org's SSO, or run
  `gh auth refresh --scopes repo`. `:landed` empty: wait for the first
  sync, or add repos under `[changes] repos`. Report a bug in a GitHub
  issue.

## How Git Console compares

| | Git Console | [gh-dash] | [github.com][pulls] (PR dashboard) | [GitHub MCP server][mcp] |
|---|---|---|---|---|
| PRs across all your repos | ✓ in lanes | ✓ sections | ✓ sections | through search tools |
| A reason per PR | ✓ | – (the section only) | – (the section only) | – |
| What landed on main, its CI and release | ✓ the repos you work in | – | per repo | per repo, through list tools |
| Local cache: views draw at once, also offline | ✓ SQLite (job logs read live) | – (in memory) | – | – |
| Search | ✓ PRs, comments, commits in the cache | GitHub search: PRs, issues | GitHub search | GitHub search |
| Output for scripts and agents | ✓ JSON CLI and MCP | – | – (gh CLI: `--json`) | ✓ MCP |
| Read-only mode | ✓ | – | – | ✓ |
| Issues | ✓ list, triage queue, the release that holds the fix | ✓ sections | ✓ on github.com | ✓ |
| Notifications inbox | – | ✓ | ✓ on github.com | ✓ |
| Nothing to install | – | – | ✓ | ✓ hosted |

Checked against each tool's documentation on 2026-12-30. Use gh-dash for a notifications view with GitHub's reason
filter.

[gh-dash]: https://www.gh-dash.dev/
[pulls]: https://github.blog/changelog/2026-07-09-new-pull-requests-dashboard-is-now-generally-available/
[mcp]: https://github.com/github/github-mcp-server

## Privacy and safety

- **No telemetry.** Git Console sends no usage data, crash reports or analytics.
  It runs gh with telemetry off.
- **One daily check for a new version**, from the TUI only: one GET to
  api.github.com with no token and no identifiers. Off with `GIC_NO_UPDATE_NOTIFIER` or
  `DO_NOT_TRACK`; never in the CLI or CI.
- **Reads change nothing.** Every write is shown and confirmed first.
  `GIC_READ_ONLY=1` turns all writes off.
- **Host text is data.** Titles, bodies, comments and logs are cleaned
  of escape sequences and hidden characters before they reach the
  screen, and tagged untrusted in agent output.
- **Your data stays local.** The cache holds text of the repos you can
  read, in files only you can read (0600). It is not encrypted; use disk
  encryption. See [SECURITY.md](SECURITY.md) and the
  [threat model](docs/specs/threat-model.md).

## Hosts

github.com, GHE.com and GitHub Enterprise Server, through the accounts
`gh auth` knows. Each week CI checks every GraphQL query Git Console sends
against the schemas of github.com, GHE.com and each supported GitHub
Enterprise Server. Other code hosts come later through a provider protocol.

Not in scope: local git (lazygit and gitui do that well; Git Console does not
touch your repository), deployment
control, AI review, and a paid tier.

## How it is built

One person builds Git Console with coding agents (Claude Code and Codex). Each
pull request runs the tests and lints in CI. The speed gates run daily
on main, and on pull requests labelled `speed` (those that change the
render path, the cache or sync): a start from a warm cache under 100 ms
(median) and a key to the screen under 16 ms are tests, not goals. The contribution rules in
[CONTRIBUTING.md](CONTRIBUTING.md) apply to agents too. Decisions are in
[docs/adr](docs/adr/).

The demos above are recorded from the real app with demo data:
[docs/demo](docs/demo/README.md).

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your choice.
Unless you say otherwise, a contribution you submit is licensed the same
way, with no other terms. The licences and copyright notices of the
work in Git Console by others are in two files, and every release archive
carries both: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for the
Rust crates used to build Git Console and the theme palettes, and
[THIRD-PARTY-NOTICES-SYNTAXES.md](THIRD-PARTY-NOTICES-SYNTAXES.md) for
the syntax definitions and themes that colour code in diffs.

Git Console is an independent project. GitHub, Inc. and the Git project do not
make, sponsor or endorse it. GitHub is a trademark of GitHub, Inc. Git is
a trademark of Software Freedom Conservancy, Inc.
