# CLI contract

The living contract of the headless CLI. ADR 0011 records why it looks like
this; this file says what it is now. Field names, codes and exit statuses are
additive-only after 1.0.

## Output

- Human text on a terminal. JSON when `--json` is given or stdout is not a
  terminal. An output flag without a command is a usage error. `--ndjson` (`activity`, `landed`, `search`, `next`, `pr status`, `pr show`, `pr list`, `pr threads`, `pr overlap`, `xray pr`, `xray compare`, `xray path`, `agent-context`, `ci`, `ci <PR>`, `ci rerun`, `ci failures`, `sync`, `issue list`, `issue show`, `issue status`, `issue triage`, `shipped`, `status` and the issue writes): one JSON record per line. `agent-context` prints Markdown by default, also when stdout is not a terminal: `--format json`, `--json` or `--ndjson` print its records.
- **Agent mode**: when a variable that only AI coding
  agents set is present (`AI_AGENT` with any name, or `AGENT` with a name
  of letters, digits, `-`, `_` and `.`, but not `0`, `false`, `no` or
  `off`; `CODEX_SANDBOX`, `CODEX_CI`, `CODEX_THREAD_ID`;
  `GEMINI_CLI`; `COPILOT_CLI`, `COPILOT_AGENT_SESSION_ID`; `OPENCODE`;
  `ANTIGRAVITY_AGENT`; `AUGMENT_AGENT`; `CLAUDE_CODE_IS_COWORK`;
  `CLAUDE_CODE`; `CLAUDE_CODE_CHILD_SESSION=1`; `CLAUDECODE` when stdin
  or stdout is not a terminal (Claude Code's editor extensions also set it
  in the editor's terminal, where a person types);
  `CURSOR_AGENT`; `CURSOR_EXTENSION_HOST_ROLE=agent-exec`; `CLINE_ACTIVE`;
  `ROO_ACTIVE`, `ROO_CLI_RUNTIME=1`; `QWEN_CODE`; `GOOSE_TERMINAL`;
  `GROK_AGENT=1`; `OPENCLAW_SHELL=exec`; `PI_CODING_AGENT=true`;
  `COPILOT_AGENT=1`; `KIRO_CLI_IS_CHILD_PROCESS=1`, `KIRO_SESSION_ID`;
  `JUNIE_SHIM_PATH`; `AMP_CURRENT_THREAD_ID`; `OZ_RUN_ID` (Warp);
  `AWS_EXECUTION_ENV` with `AmazonQ-For-CLI`), output is JSON
  also on a terminal, `gic` without a command is a usage error instead of
  the TUI, and a usage error's `remediation` holds the full help of the
  command. Variables that terminals people use by hand also set
  (`REPL_ID`, `CURSOR_TRACE_ID`, `TERM_PROGRAM=kiro`, `GOOSE_PROVIDER`,
  `T3CODE_THREAD_ID`)
  do not count. Nothing is recorded or sent. A write with `--confirm`
  (a review write, an issue write or `ci rerun`) also needs a person's opt-in (founder,
  2026-10-24): `GIC_ALLOW_WRITES=1` (`1`, `true`, `on`, `yes`;
  `0`, `false`, `off`, `no` turn it off; any other value is a usage
  error) or `[safety] agent_writes = true` in the config
  (`docs/specs/config.md`). Without it the write stops with `read_only`
  (8) before anything is read, and its `remediation` says how a person
  opts in. A process with no terminal and no such variable needs no
  opt-in: scripts write that way (founder, 2026-12-30). Dry runs
  work as before; read-only mode answers first; `gic
  mcp` is not affected (its writes need `--allow-writes`).
  Sources: gh (`internal/agents/detect.go`), Vercel's
  `@vercel/detect-agent`, the `is-ai-agent` crate, GitLab's CLI
  (`internal/api/coding_agent.go`), and each agent's own docs or source.
- `gic` without a command starts the TUI. It is a usage error (2) when
  stdin or stdout is not a terminal, and when `TERM` is unset or `dumb`
  (`docs/specs/terminals.md`). `gic demo` starts the TUI too, on demo
  data, by the same rules.
- Results go to stdout, errors to stderr. A closed stdout pipe
  (`gic doctor | head -3`) is not an error.
- An error is one JSON object on stderr:
  `{"error":{"code":"auth","message":"…","remediation":"…"}}`.
  Every error has a `remediation` that names the next step (a
  test walks every error kind). For an agent's usage error it holds the
  command's full help. A `rate_limited` error also has
  `retry_after_secs`: the seconds GitHub asked to wait (left
  out for every other code). Only the TUI waits and tries again by
  itself; a command stops.
  An error whose `message` holds GitHub's text has
  `"untrusted_fields":["message"]`: `host`, `host_refused`, a
  `not_found` in GitHub's words (not one that says Git Console has not read the
  thing yet), and the `usage` error of a write that the PR or the issue
  does not allow now, or of a target on another host (it names labels,
  logins and repos). The text
  is cleaned, GitHub's own message is cut at 200 characters, and it is
  still data: a required check's name or a pre-receive hook's output can
  stand in it. The field is left out when the message is Git Console's own. The
  `remediation` is always Git Console's own, and never says to do what the
  message says.
- Nothing prints a token. Host text (titles, bodies) is untrusted and has its
  control characters removed in human output.
- The log file gets each error's code and its own text, never the host's
  message, which can name private repos (ADR 0008). The terminal
  and the JSON error keep the full message. Debug builds fail a command
  with a host error whose message is `GIC_DEBUG_HOST_ERROR`, to test this.
  A release build reads no `GIC_DEBUG_*` variable and holds none of
  their names.

## Account and host

- `--account login@host`, else `GIC_ACCOUNT`, names the account. Its
  token comes from gh only (`gh auth token --hostname <host> --user
  <login>`): a token variable has no account name. When gh has no token
  for it and a token variable of its host is set, the message says that
  the variable is set for that host and not read, and the hint says to
  leave out `--account` and `GIC_ACCOUNT` to use it.
- Without an account, the host is `GH_HOST`, as gh reads it (a
  subdomain of github.com is github.com; a value that is not a host is a
  usage error, 2), else the last TUI session's host, else github.com. The
  token is `GH_TOKEN`, then `GITHUB_TOKEN` for github.com and GHE.com
  hosts, or `GH_ENTERPRISE_TOKEN`, then `GITHUB_ENTERPRISE_TOKEN` for
  the other host that `GH_HOST` names, else gh's active account on the
  host. The Enterprise variables name no server, so Git Console never sends one
  to a host it knows only from the last session or the cache. A read from the
  cache uses the last session's account only when it is on `GH_HOST`'s
  host. A token variable for the other kind of host is named in the
  message, with the hosts it is for. `gic doctor` checks the same host
  (`gh_host` in its JSON).
- **A fine-grained token** (or an app's) reads a private repo with the
  permissions Contents, Issues, Pull requests, Actions and Commit
  statuses, each "read". GitHub has no "Checks" permission for a
  fine-grained token, so it withholds each check run. Git Console then
  shows the state of the CI, which GitHub still gives, and the checks as
  not known: `checks_complete` is false, `checks_total` is GitHub's count,
  and `ci failures` finds no job. It never says that a PR has no checks.
  Without "Commit statuses" the state is refused too: the read fails with
  `host` (1), and the message names the permission. A token from
  `gh auth login` with the `repo` scope reads all of it.
- **Certificates.** Git Console trusts what the system trusts. On Linux it reads
  the root certificates of the `ca-certificates` package, or the PEM file
  that `SSL_CERT_FILE` names. A bare container image has none: each read
  from GitHub then fails with `network` (1), and the message names the
  package. A certificate that the system does not trust has its own
  message too.

## The repo of a bare PR number

A command that names one PR (`pr show`, `pr status`, `pr threads`, the
review writes, `xray pr`, `xray compare`, `agent-context`, `ci <PR>`,
`ci rerun`, `ci failures`, `watch pr`) takes a bare number, as gh does:
`gic pr show 123`. So does a command that names one issue (`issue
show`, `issue status` and the issue writes), as `gh issue view
12` does: `gic issue status 12`. `issue list` takes no issue: its
`--repo` keeps one repo's rows of a tab that spans repos, so the
folder never narrows it (`pr list` does not either). The repo comes
from:

1. `GH_REPO`: `OWNER/REPO`, `HOST/OWNER/REPO` or a repo URL (a scheme,
   or scp-like `git@HOST:OWNER/REPO`). A value that is not a repo is a
   usage error (2) that names the variable.
2. Else the git checkout that holds the current folder: the nearest
   `.git` above it (a folder, or a `gitdir:` file of a worktree or
   submodule; a worktree reads its main checkout's config). As in git,
   the search stops at a `.git` that another user owns, and does not go
   up into a folder of `GIT_CEILING_DIRECTORIES`. Only the remotes on
   the account's host count, as in gh (the host of `--account`, else
   `GH_HOST`, else the last session's, else github.com): an `upstream`
   on gitlab.com is passed over for an `origin` on github.com. Of
   those whose URL (or, with none, `pushurl`) names a repo, the one
   `gh repo set-default` marked (`remote.<name>.gh-resolved`: `base`,
   or the `OWNER/REPO` to use on that remote's host), else the first of
   `upstream`, `github`, `origin`, then the others by name. A remote
   whose name has other characters than ASCII letters, digits and
   `._-/`, or more than 64, is left out.

Git Console reads the files only: it runs no git command and writes nothing.
`url.<base>.insteadOf` rewrites, `include` files and SSH host aliases
are not followed: a remote on an SSH alias is not on the account's
host. When remotes name repos but none is on the account's host, the
command is a usage error (2) that names their hosts; `--account` or
`GH_HOST` picks another host. A `GH_REPO` of another host than the
account's is refused, as a URL of that host is. With no repo found,
the command is a usage error (2) that says how to name one.
Any other argument (`owner/repo#123`, a URL, a stable ID) is used as
given. The errors are the same for an issue's number. The records'
`meta.repo_from` says where the repo came from
(`GH_REPO`, or `git remote <name>`); it is left out when the command
named the repo. `gic mcp` tools and the TUI's `:` bar do not read
`GH_REPO` or the folder (the bar uses the selected row's repo).

## Exit statuses

| Status | Code | Meaning |
|---|---|---|
| 0 | | Success |
| 1 | `config`, `io`, `cache`, `network`, `host`, `not_implemented`, `internal` | Other error |
| 2 | `usage` | Bad command line; also a review write the PR does not allow now (approving your own PR, resolving a resolved thread, a reviewer who never reviewed), or an issue write the issue or repo does not allow now (closing a closed issue, a label the repo lacks, a person it cannot assign, a transfer to another owner's repo): nothing was sent |
| 3 | `auth` | No token, or the host refused it. Also when `gh auth token` gives no token within 65 s: gh waits up to 60 s for a locked keyring's password. Git Console then stops gh; it never leaves gh running when it exits. The remediation never names a command that prints the token. After a timeout it says to run `gh auth status` first: it also asks for the keyring's password, and prints no token. When gh says it is not logged in (gh says so for a locked keyring too) or gives no token, it names `gh auth login` or `GH_TOKEN` first, then `gh auth status`. When gh is not on `PATH`, it says to install gh (https://cli.github.com) first, then `gh auth login`. In `gic mcp` the usual cause is a client's short PATH: the tool's remediation says that first, then "if gh is not installed, install it". In CI, only the token variable |
| 4 | `not_found` | Not on the host, or not in the local cache yet. For a thing Git Console has not read yet (no cache for the account, a PR whose detail or commits it never read) the message says so and the `remediation` says to run the command again with `--sync`, or `gic sync` first for `search` and `pr overlap`. The code stays `not_found`. So does a list that GitHub was never read for (`next`, `pr list`, `issue list`, `issue triage`): no rows with exit 0 mean that GitHub had none. `gic sync` reads the sections and my world, not the queue: `next --sync` does. With no cache for the account and no token either, a read exits 3 (`auth`) instead: a sync could not fill the cache. It looks for the token as a sync does (the environment, then gh) and sends nothing to GitHub |
| 5 | `rate_limited` | |
| 6 | `refused_write` | A write without `--confirm`: a dry run. Its records name the `plan_id` that `--confirm` needs. Also `skill install` over a file that changed since Git Console wrote it, without `--force`: nothing was written, and `config import-gh-dash` without `--confirm` |
| 7 | `cursor_gone` | An `--after` cursor from another cache, or older than the retention: list again without it |
| 8 | `read_only` | A write in read-only mode (`GIC_READ_ONLY` or `[safety] read_only`), or a write with `--confirm` from an agent that no person allowed (`GIC_ALLOW_WRITES`, `[safety] agent_writes`): nothing was sent |
| 9 | `watch_ended` | `watch`: the PR closed or merged before the `--until` state came; not an error, the `end` record says it |
| 10 | `watch_timeout` | `watch pr`: the state had not come at `--timeout`; `watch mine`: its end time came. Not an error, the `end` record says it |
| 11 | `plan_stale` | `--confirm <plan_id>` names another plan than the write would send now: the PR's head moved, the issue changed on GitHub (a comment, a label, an assignee or its state), what the write sends changed since the dry run, or the dry run was as another account. Also a plan that was sent already, or whose answer was lost: each plan goes out once. Nothing was sent; run the dry run again: when the same write was sent before, it says so |
| 12 | `host_refused` | GitHub refused the write as it is: a GraphQL error of type `UNPROCESSABLE` on a mutation (a moved head, a merge method or merge queue the repo does not have, a merged PR), or HTTP 422 on a write. Nothing was applied, and the same write gets the same answer. The message holds GitHub's words; read the PR again before another try. A read never gets this code. `host` (1) stays the code for an outage or another host error |
| 101 | | Crash; the message names the log, and where to report it: the bug form, with the output of `gic doctor` |
| 128 + n | | Stopped by signal n (TUI) |
| 130 | `interrupted` | Reserved: nothing produces it yet |

## Command grammar

One grammar for the CLI and the TUI's `:` bar (brief, "Command grammar";
`crates/core/src/grammar.rs`).

Help and usage errors:

- `gic <command> --help` prints the long help, wrapped at 100 columns. A
  wrapped option row continues under its help text. `-h` prints the short
  help.
- `:<command> --help` (or `-h`) in the TUI shows the short help, wrapped
  to the window with the same indent. PgUp and PgDn scroll it. It leaves
  out what applies only in a shell: exit statuses, the dry run and
  `--confirm` of writes, `--body-file`, and notes such as `gic search --
  --json`.
- Help is for users: it names no issue or ADR numbers. A test
  reads every help page of the shell (`--help` and `-h`) and of the bar.
- A missing argument names the argument and gives a one-line usage:
  `missing argument: <PR>; usage: gic pr show <PR>` (in the TUI without
  `gic`).
- A person's usage error names the help of the command it is about:
  ``Run `gic pr approve --help` for usage.`` (`gic --help` when the words
  name no command). An agent's holds that help whole.
- `gic <command> --help` ends with 1 to 3 examples, as gh's
  help does: a comment line, then the command line. A review write and
  `ci rerun` show the dry run, then the send with `--confirm PLAN_ID`.
  `gic --help` has examples to start with. `-h` and the TUI's bar leave
  them out. A test parses every example as the command it is under.
- The `:` bar does not offer `demo`, `schema`, `watch`, `skill`, `mcp`,
  `agent-context`, `config` and `issue`: they run in a shell. Typed, they say so. It does not
  offer `--confirm`, `--body-file`, `--max-bytes`, `pr list
  --head-prefix` and `--filter` of `activity` and `landed` either: typed, `--head-prefix` and `--filter` say they are
  for the shell (`/` filters the view), and `--max-bytes` changes nothing
  there. `doctor` runs in the TUI too (see below).
- The bar's one-line help for `pr`, `ci rerun`, `ci failures` and
  `doctor` says what the command does in the TUI. Write commands carry a
  `write` tag in the popup. When the next word is an argument, the popup
  names it first (`<PR>` with its help); Tab puts nothing in for it.
- `:pr` alone keeps the bar open as `pr `: the popup lists the
  subcommands. `:pr <PR>` (a number, `owner/repo#123`, a URL or a stable
  ID) is `:pr show <PR>`.
- In the bar, a command that needs a `<PR>` and gets none acts on the
  selected PR: the PR the cursor is on, or the view's PR (the list, the
  PR view, the checks, `:next`, search, the CI board and the diff). The
  PR goes before the other arguments, so `:pr reply PRRT_x --body hi`
  replies on the selected PR. A write still opens its dialog. A bare
  number (`:pr show 123`) is a PR of the selected row's repo. With
  nothing selected, the argument is missing, as in the shell. The shell's
  grammar does not change.
- `--account` and `--json` show on every help page. The feed flags
  (`--ndjson`, `--after`, `--fields`, `--limit`, `--sync`) show only on
  the commands that take them: `activity` all five; `landed`
  `--fields`, `--ndjson`, `--sync`; `search` `--fields`, `--limit`,
  `--ndjson`; `next` `--limit`, `--ndjson`, `--sync`; `pr list`
  `--fields`, `--limit`, `--ndjson`, `--sync`; `pr show`, `pr status`,
  `xray path`, `agent-context`, `ci`, `ci <PR>` and `shipped` `--ndjson`, `--sync`; `pr threads`
  `--after`, `--ndjson`, `--sync`; `xray pr` and `xray compare`
  `--after`, `--limit`, `--ndjson`, `--sync`; `issue list` `--limit`,
  `--ndjson`, `--sync`; `issue show` and `issue status` `--ndjson`,
  `--sync`; `pr overlap`, the review writes, the issue writes, `ci rerun`, `ci
  failures`, `sync`, `status` and `watch pr` `--ndjson`; `watch mine`
  `--after`, `--ndjson`. `gic --help` and the
  pages of `doctor`, `schema`, `skill install`, `mcp` and the
  command groups show none. Every command still parses all five, as
  before: a command refuses the ones it does not take when it runs
  (usage, 2), and `doctor` ignores them, as it always did. Hiding them
  from help changes no command line.
- `gic --help` starts with where to start (`gic doctor`, then `gic`;
  `gic demo` to try it with no token)
  and says what "sections" and "my world" mean. Its environment list
  names `GIC_ALLOW_WRITES`.

The `:` bar is a box near the top of the view: its first row
is the line, the list is under it. While the line holds no more than a
first word, the list is the palette: THIS VIEW (the actions of the view
on top, each with its key at the right), GO TO (the global keys:
activity, landed, back, forward, last view, the header, all keys,
quit), RECENT PRS (on an empty line: the 5 PRs you opened last, then
the newest updated; a PR you open goes first at once), COMMANDS (the
grammar's words, each with its help) and RECENT LINES (the 5 newest
history lines). `#48` looks among the PRs the session sends for
completion (the 200 opened or updated last, of the account on screen;
no read from the host) and lists those whose number starts with 48,
with how many of them match (`1 of the 200 newest cached`); Enter
opens the marked one, as `pr show`. A repo name two owners share shows
its owner. When nothing matches, the box says so and Enter runs
nothing; `:pr show owner/repo#48` reads any PR. `@bil` lists the repos
whose name holds `bil`; Enter shows the PR list with the filter
`repo:org/billing` (founder, 2026-11-01), which Esc clears. A full
name matches only that repo, not `org/billing-api`. Only
actions that work now are
listed; keys that only move or scroll are not. A key for two directions
is two actions (`n` next red, `N` previous red). An action can carry a
note from stored data, in the tone the view shows it in: the merge key
(PR list and PR view) says the PR's Merge line (`✓ ready to merge`,
`✗ blocked: 1 required check failing`, `◉ in merge queue: …`), as the
preview or the PR view reads it; nothing when the verdict for the head
is not read or not known. A typed word ranks the
actions and commands by name (the same name, its start, the start of
one of its words, its letters in order) and lists the commands that
hold it and the recent lines that start with it. The best row is marked
until ↑ or ↓ chooses another, and a chosen row stays chosen while the
view's actions change. Enter runs the marked row: an action closes the
bar and presses its key, unless the word is a command of its own
(`sync` stays the command); `qu` is quit, `diff` opens the diff. Enter
on an empty line runs nothing. When the chosen row's help does not fit
its row, the whole help shows under the list, and the list keeps the
chosen row in view.

The `:` bar's keys: ↑ and ↓ (or Ctrl-P and Ctrl-N) choose a row of the
popup, Tab (or → at the end) accepts it, and Enter runs the line as
typed, or the chosen row after ↑ or ↓. On a typed word past the first
(after a verb and a space) it lists the word's completions first, so the ghost text
and Tab complete the word (`pr s` gives `pr show `); then, marked
`recent`, the 5 newest history lines that start with the typed text
(each once, not the typed text itself). A recent row replaces the whole
line. The chosen row has the cursor
glyph; `n of m` shows when not all rows fit. Completion follows the
cursor at the end of the line, or at the end of a word in it:
there Tab replaces only that word and the rest of the line stays; the
ghost text and the recent rows show only at the end of the line. With no popup (under an
error or help), ↑ and ↓ walk the history by prefix. Text inputs
take the readline keys and, with the kitty keyboard protocol, Cmd keys
(`docs/specs/terminals.md`).

Values in the bar: after a flag, the popup lists its values
at once: clap's values (`--type`, `--until`), presets for `--since`
(`30m`, `12h`, `1d`, `7d`, `30d`, and `last` in `activity`), repos for
`--repo` (every repo in the cache, by name), and logins for `--actor`
(PR authors and the actors of the last 30 days of events, newest first).
For a `<PR>` the popup names the argument, then lists the selected PR,
then the PRs opened last and the newest updated (at most 200), each with
its title; `<LOGIN>` lists the logins. A typed word in a PR argument
matches the ref or title, without case. Ref matches come first. For example,
`:xray pr refresh` finds a cached PR whose title holds `refresh`;
`:xray pr "token refresh"` finds that phrase. Completion inserts the PR ref,
never its title. Other value arguments match their values only. The session reads these lists from the cache after it
connects, after each sync and after new events, and sends them to the
bar: a key never reads the cache. A flag that was given is not offered
again, unless it repeats (`--type`).

Paths in the bar: `:xray path <repo> ` lists the repos of the
cache for `<repo>`, then completes the path from the paths the cache
holds for that repo: the file lists of its stored PRs (open, closed or
merged), its merged PRs (`xray path --sync`) and the commits whose files
it read (the x-ray). It completes one folder at a time, as zsh and fish
do: the folders and files directly in the folder typed so far (the text
up to its last `/`), folders first, each with `folder` or `file`. A
typed word narrows them by the start of the name, then by a part of it,
without case. A folder ends in `/` and Tab puts no space after it, so
the list shows what it holds; a file gets a space. A name with a space
or a quote goes in quoted. The list holds at most 200 rows; a folder
with more says so in a dim `N more` row with `type to narrow` after
them, as fish says "…and N more rows". When the line names a
repo, the bar asks the session once for its paths (at most 20,000, the
ones in the most file lists first), and takes only the answer for the
repo it asked for last. When the repo has more, a dim `more paths` row
after the list says so (`only the 20,000 paths in the most file lists`).
Until the answer comes, a dim `reading paths` row shows; a repo the
cache does not hold shows `org/x is not in the cache` (zsh says "no
matches for"), so a typo shows; a repo with no stored paths shows `no
stored paths` and `type a path and Enter · r there reads the merged PRs`
(the bar has no `--sync`; the path view reads GitHub on `r`); a failed
read shows `paths not read`, and the log says why. These rows
never go into the line. The cache reads the paths; a key never does.
Each new bar reads them again. A path with a control, bidi or invisible
character is not offered. The shell has no path completion: it shares
the grammar, not the bar's completion.

The list filter (`/`) is local: it filters the rows on
screen and never asks the host. Terms are split on spaces, and every
term must match. A term with an upper-case letter matches case; others
ignore it. A plain term matches the title, `owner/repo`, `#number`, the
author or a label. `-` before a term excludes. `|` inside a term is OR:
`repo:api|web`, `ci:fail|pending`, `fix|bump`.

| Term | Matches |
|---|---|
| `author:x`, `@x` | the author's login holds `x` |
| `repo:x` | `owner/repo` holds `x`; a full `owner/name` is that repo only: `repo:org/api` is not `org/api-gateway`, while `repo:org/` holds all of `org` |
| `org:x` | the owner is `x`, whole |
| `label:x` | a label holds `x`; a PR whose list read did not give every label matches neither `label:x` nor `-label:x` when no label it holds has `x` |
| `is:open`, `is:draft`, `is:merged`, `is:closed`, `is:bot` | the state; `is:bot` as `author-kind:bot` |
| `author-kind:bot`, `author-kind:user` | the author's account type as GitHub gives it (also in `:next`): `bot` is an app (Copilot, Dependabot), `user` a person's account, a user from an import, or a deleted account (GitHub's `ghost`). Never read from the login |
| `is:conflict` | GitHub says the head conflicts with the base (an open PR only) |
| `ci:fail`, `ci:pending`, `ci:pass`, `ci:none`, `ci:unknown` | the CI the list shows: `fail` is failure or error, `pending` also counts workflows that wait for approval, `none` is no checks, `unknown` also holds a head not checked for those workflows yet |
| `ci:running`, `ci:waiting` | the parts of `ci:pending`, as the `:ci` board names them, only from a check run's own status: `running` when a check run of the head is `IN_PROGRESS`; `waiting` when each check that has not finished is a run that is `QUEUED`, `WAITING`, `REQUESTED` or `PENDING`, or when workflows wait for approval (`expected`). Only checks read for the PR's head, no earlier than its CI, decide. GitHub's `PENDING` rollup holds both: where no run status says which, the PR is `ci:pending` only, on neither side of `ci:running` and `ci:waiting`. `f` offers `ci:pending` |
| `review:changes`, `review:required`, `review:approved`, `review:unknown` | the review state the list shows: GitHub's decision; with none, what reviewers said (there, a bot's approval alone is not `approved`) |

A value Git Console does not know matches neither a term nor its negation:
CI not read or maybe expired, a review not read, or a merge check that
GitHub has not finished or Git Console has not read for the head. So
`-is:conflict` never shows a PR as free of conflicts when that is not
known, and `-ci:fail` never shows unknown CI as "not failing". An
author whose type GitHub did not give is in neither `author-kind:bot`
nor `-author-kind:bot`, nor in `is:bot` or `-is:bot`. With no
decision from GitHub, whether a review is required is not known: such a
PR is in neither `review:required` nor `-review:required`. There is no
`review:none`: only the PR view reads the base's rules that say "no
review required". `ci:unknown` and `review:unknown` find the rows Git Console
does not know. An unknown field or value is an error under the input;
the last good result stays. Enter keeps the input open until the error
is corrected; Esc clears the filter. The row at the bottom says
`/text (n of m)` (doc 73, rule 9), and what passes while you type. A known
field with no value yet (`repo:`, `@`, `-is:`) is no term: every row
passes while you choose its value. An unknown name is an error with or
without a value (`nope:`).

Ctrl-D in the list hides drafts or shows them again. While
the `/` input has the keys, Ctrl-D deletes a character there. The
header's message names the key that undoes it ("drafts hidden · ctrl-d
shows them"). The list says
`drafts hidden (3)`: the drafts that pass the `/` filter. It works
together with `/` and does not change the section's query. The choice
is per account, in `<state dir>/prefs/<host>-<user id>.json` (0600), and
comes back after a restart. A file that cannot be read gives the
default: drafts show.

With 24-bit colour and a known background (`[ui] background`),
an added or removed line's code sits on a dim tint to the end of the
row, and its changed words on a stronger tint instead of reverse video;
the sign and the line numbers keep the line's colour. The colours are
GitHub's (`Theme::tints`); the colour-blind palette tints added lines
blue. Otherwise the diff draws no tint.

The diff wraps long lines: each further row of a line has no
line numbers and `↪` (ascii `>`) in place of the sign. A line wraps to
at most 100 rows; the last one then ends in the cut mark. `w` cuts long
lines instead (then h/l scroll sideways) and saves the choice in the
same prefs file (`diff_no_wrap`). From 160 columns of diff the old and
the new side show side by side: a hunk's removed and added lines pair
up, a context line is on both sides, and a file that only adds or only
removes stays unified. `s` shows the other layout, then this one again,
then goes by width; the diff's header says which, at its end.

Hidden characters in code are shown, as GitHub's banner for
hidden or bidirectional text does: a file's header says `3 hidden
characters`, and each line that holds some has `◌` (ascii `%`, in the
attention colour) in the cell before its numbers, in place of a
thread's `◉`; the thread's own row is under the line. In the split view
the mark sits beside its side. The header counts the hunks' lines and
the file's lines shown around them (`e`, `E`). A hidden character is
one a text the user sends would be refused for (variation-selector
runs, Tags, bidi and zero-width characters), or a space other than
U+0020; Git Console removes or blanks each one. Control characters, tabs, emoji
sequences, a joiner in a word (Persian, Indic), the subdivision flags
and a byte-order mark at the start of a file's first line do not count.
The PR view marks a thread's code lines the same way.

Code blocks in the description and in comments are marked
too: in the PR view (the description, each open thread's comments, the
first lines of each review, the conversation with `b`) and in a thread
unfolded in the diff. A block
that holds hidden characters starts with a row that counts them (`◌ 3
hidden characters`), and each of its lines that held some has `◌`
before it. A ```suggestion block says `suggestion holds 3 hidden
characters`, in bold: GitHub's "Commit suggestion" commits its text as
it is, hidden characters too.

Each hunk of the diff starts with a row that says how many unchanged
lines come before it, then GitHub's section text: `⋯ 39 unchanged lines
· fn render`. `e`, or Enter on that row when no thread is
above it on screen, shows the 20 lines next to the hunk; `E` shows the
whole file, or only its hunks again. The lines are the file's text at
the diff's head: Git Console reads it once (from the cache, else from GitHub in
the user's lane) and shows it only when every line the diff shows of the
file matches it. Once a file's text is read, a row after its last hunk
says how many lines follow. A removed file, a binary one, or one over
GitHub's text limit (about 512 KB) shows no more lines; the header says
why.

Double quotes keep spaces in a value: `label:"good first issue"`. A
quote with no closing one is text. While a filter is set, the header
shows each field term as a chip in brackets, then the count:
`/[repo:cli/cli] [-is:draft] fix (12 of 347)`. Where the words do not
fit, the count stays: `/… (12 of 347)`.

After a field's token the `/` input offers values in a popup above
it, as the bar does: `repo:` the repos the cache knows,
`org:` their owners, `author:`, `actor:` and `@` the logins (PR authors
and the actors of the last 30 days of events), `label:` the labels of
stored PRs (those of the newest updated PRs first, at most 500), and a
state field (`is:`, `ci:`, `review:`, `kind:`, `reason:`) its fixed
values. A typed value keeps the ones that hold it: exact first, then
those that start with it, then the rest. The best one shows as ghost
text after the cursor. While the popup shows, ↑ and ↓ (or Ctrl-P and
Ctrl-N) choose a value; Tab, or → and Ctrl-F at the end, put it in the
line, and so does Enter after ↑ or ↓. A `-` before the term and the
choices before the last `|` stay; a value with a space is quoted
(`label:"good first issue"`). A value with a control, bidi or invisible
character is not offered. Empty values and values with `|` or `"` are
also omitted, as in the `f` picker: the grammar cannot insert them as
one literal value. Manual input still follows the filter grammar.
With no popup, ↑ and ↓ move the list. As in the bar, the word before
the cursor completes at the end of the line or of a word in it, and Tab
replaces only that word. The lists are the bar's: the session sends them, and a
key never reads the cache. The feeds offer values for their own fields
in the same way.

`f` opens the filter picker in the PR list, activity, landed, `:next`
and the `:ci` board. The PR list offers every field of its `/` grammar,
in help order: `author:`, `author-kind:`, `repo:`, `org:`, `label:`,
`is:`, `ci:` and `review:` (before, only the four text fields).
Each other view offers the fields in its table below. The values come
from the rows that pass the current filter. State fields offer only
values that match at least one row. An unknown state counts only when the
field has an explicit `unknown` value. In every view, a value
that every counted row has is not offered, because its term keeps all
rows; it stays when its term is in the `/` text, so Enter can take it
out. An alias is not offered: `is:bot` keeps the rows of
`author-kind:bot`, the list's and landed's `ci:running` and
`ci:waiting` are parts of `ci:pending`, and the issues view's
`is:released`, `is:unreleased` and `is:prereleased` are its `ship:`
words. `/` still takes them.

Each value shows how many rows its term keeps. Text matches a part of its
text (`author:lena` also counts `lenab`); `pr:1` means PR 1 only, and a
repo or an org counts only its own rows. In a text field
(`author:`, `repo:`, `label:` and the like) the most rows come first. A
state field keeps its fixed order, so a value does not move
between opens: `ci:` worst first, then none and unknown; `review:` the
most to do first. Type to find a value. Enter adds its term
to the `/` text, or removes it when marked. The `/` text remains the filter;
`/` still opens the manual input. The picker keeps its chosen value when a
background update changes the counts. Enter and Esc both remember the
chosen value for the next open; typed text does not return. These operations
use only rows in memory. A key never reads the cache or the host.

Tab turns the picker around, and Tab again turns it back. Each
value then stands for its negated term, with the rows that stay without
it: `-bot  6 stay` adds `-author-kind:bot`. A row whose value is not
known does not stay, as in `/`. In activity's By PR, a PR stays while
another of its events passes. In `:next` both counts include the rows of
YOUR ISSUES. A term takes the place of its opposite in the `/` text. A
value that the `/` text hides is offered on this side, marked, so Enter
can take its term out. Each open starts with the terms that keep.

The picker also opens when no row passes the filter. It shows only the
values whose terms are in the `/` text; Esc closes it, and a second Esc
clears the filter.

`s` in the list opens the orders: `updated` (newest update
first, the default), `created` (oldest first), `size` (most lines
changed first), `ci` (failing, running, passing, no checks), `review`
(changes requested, review required, approved), `repo` (A to Z, newest
update first in each), and `reverse`, which turns the order on screen
round. A value Git Console does not know (size not read, CI not known, no
decision and no opinions) sorts last in both directions, never as 0 or
as passing. Ties keep the newest update first; the first row is chosen. The list sorts in memory;
the section's query and its rows do not change. The header says the
order, for example `sort: ci ▾`; `▴` when the smaller value comes first.
Each section keeps its order in the same prefs file, by the section's
key; a section with no entry is newest update first, and an order name
this build does not know reads as the default.

The feeds take `/` too: activity, landed, `:next` and the
`:ci` board, with the same grammar and their own fields. The row at the
bottom shows the filter and counts what passes of the rows read
(`/[kind:push] (12 of 340) · esc clears`); Esc clears it, then goes
back. The list's `ci:` and `review:` rules hold here too: a value Git Console
does not know is in neither a term nor its negation.

A filter word means the same in every view that takes it. Where
a view says a fact with its own word, it also takes the shared word as
an alias; no word is removed. `f` offers the view's own word, not the
alias. A view whose rows do not have a fact does not take its word:
`ci:pass` in activity is an error, as any unknown value is.

| Word | Means | Views |
|---|---|---|
| `@x` | the row's person holds `x`: the author (`author:`), in activity the actor (`actor:`). An activity row is an event (a push, a merge, a comment) and has no PR author: its person is who did it | all |
| `author-kind:bot\|user` | the kind of that person, as GitHub types the account; not known: no side. In activity the actor's kind | all |
| `is:bot` | `author-kind:bot`; in activity the actor is a bot | all (added: activity, issues, `:ci`) |
| `ci:pending` | CI that has not finished: it runs, waits, or Git Console does not know which | list, `:next`, `:overlap`, landed, `:ci` |
| `ci:running`, `ci:waiting` | checks that run; checks that wait to start, such as a workflow that waits for approval. Only a check run's own status says which: GitHub's `PENDING` rollup holds both. A PR (list, `:next`, `:overlap`, `:ci`) is `running` when a check run of its head is `IN_PROGRESS`, and `waiting` when each check that has not finished is a run that is `QUEUED`, `WAITING`, `REQUESTED` or `PENDING`, or its workflows wait for approval; only checks read for its head, no earlier than its CI, decide; else it is `pending` only. Landed reads them from the stored runs: `running` when the newest run of a workflow is `in_progress`; `waiting` when none is, and one is `queued`, `waiting`, `requested` or `pending`. A landing that has not finished where Git Console does not know which (a run status Git Console does not know, GitHub's rollup says pending where no stored run says why, or runs that wait beside a pending rollup: another app's check or a status can run) is `pending` only: in `ci:pending`, and on neither side of `ci:running` and `ci:waiting` | `:ci`; list, `:next`, `:overlap`, landed (added) |
| `ci:retried` | the newest attempt passed after a failed attempt on the same commit: its CI passes, and a workflow passed on retry. Not known (CI not known, or a re-run that passed whose earlier attempt Git Console has not read yet): no side | `:ci`; landed (added) |
| `ci:none`, `ci:unknown` | no checks; CI not read or maybe expired | list, `:next`, `:overlap`, landed; `:ci` (added) |
| `is:followed` | you follow its PR; while Git Console does not know all that you follow, no side, and `gic landed --filter` fails with why | landed |
| `is:released`, `is:unreleased` | a release holds the change; the repo makes releases and none holds it yet. Not known: no side. In issues a prerelease is no release: `ship:prereleased` (also `is:prereleased`, as Shipped says it) keeps a fix that only a prerelease holds, and no stable release yet; a fix reverted before any stable release is on no side; in a repo that has only ever published prereleases, the prerelease is the end, and `is:released` keeps it | landed; issues (added, as `ship:released`, `ship:unreleased`, `ship:prereleased`) |

| View | Fields |
|---|---|
| activity | `actor:` (`@`), `author-kind:bot\|user` (as GitHub types the actor; not known on neither side), `repo:`, `org:`, `kind:push\|force-push\|merge\|queue-merge\|new-branch\|deleted-branch`, `ref:` (the branch or tag), `pr:` (its PR, whole; not known: no side), `is:new\|bot` (`bot`: as `author-kind:bot`). A plain term also matches the PR's stored title |
| landed | `author:` (`@`, the PR's author when known), `author-kind:bot\|user` (as GitHub types the PR's author; not known on neither side), `actor:` (who landed it), `repo:`, `org:`, `kind:merge\|queue-merge\|push\|force-push`, `pr:`, `ci:fail\|pending\|pass\|retried\|cancelled\|none\|unknown\|running\|waiting` (as shown; `pending`: not finished, `running` and `waiting` its parts, `retried` as the board's), `check:` (a check its CI names, whole name: a workflow with a run on it, or another check that failed on it; Git Console reads other checks' names only where they fail; CI not known: no side), `is:released\|reverted\|revert\|direct\|bot\|unreleased\|new\|unreviewed` (`unreleased`: in no release yet, in a repo that has releases; `unreviewed`: no person reviewed it: every review is a bot's or the PR author's own, or it has no PR, as a direct or force push; reviews not read, or more than one read holds: no side) |
| `:next` | the list's fields, `is:new` (GitHub says I have not read its activity; "read" from GitHub is "nothing new known"), `reason:review-requested\|re-review\|changes\|ci-failed\|blocked\|queue\|ready\|replies\|unsent\|off-track` (`replies`: review threads wait on my reply; `unsent`: my unsent review; `off-track`: a PR I follow that left its path), `approval:old\|bot\|unknown` (`old`: approvals count, and each is on an older commit or on one no longer in the PR; `bot`: the head's approvals are bots' only; only approvals GitHub counts count, by an account with write access and not dismissed, from the stored detail read for the head at or after the PR's last update; not known: no side, as `ci:`; `unknown` finds such rows, the record's `approval_unknown` says why) |
| `:next`, Following | `author:` (`@`), `author-kind:bot\|user`, `repo:`, `org:`, `is:off\|arrived\|unknown\|bot` (off track, arrived: the tab's groups; a standing that is not known: no side of them, but an end stays an end; `is:unknown` finds every row whose track is not known, an ended one too). A plain term matches the title, the repo, the number, an issue's fix by its number, and the author |
| `:ci` | `author:` (`@`), `author-kind:bot\|user` (as GitHub types the PR's author, or the red branch tip's PR author; not known on neither side), `repo:`, `org:`, `kind:pr\|branch\|queue`, `ci:fail\|pending\|running\|waiting\|pass\|retried\|none\|unknown` (`pending`: running or waiting; `none` and `unknown`: a queued PR's CI, as the list says it), `is:bot` (as `author-kind:bot`) |

A scope (`S`, `[[scopes]]` in [config.md](config.md)) takes `repo:`,
`org:`, `@`, `author:`, `actor:`, `author-kind:` and `label:` of this
grammar, with the fields of the view it applies in. It differs
in one point: a hide in a scope keeps a row whose value Git Console does not
know, so `-author-kind:bot` never hides an author whose type GitHub did
not give, nor `-label:wip` a PR whose labels were not read whole; in `/`
such a row is in neither the term nor its negation.

On the `:ci` board a part whose items the filter hides all says how
many (`3 items hidden by the filter`).

Views (as in k9s): `activity`, `landed`, `next`, `ci` (the
board), `overlap` and `search` open top-level views. A top-level view replaces
every view above the one Git Console starts with (the queue, or the PR list),
so the breadcrumb starts with it, and Esc goes back to that view. Esc in the
start queue goes to the PR list. When the same view (with the same filter) is
open already, Git Console goes back to it and reads it again: no view is open
twice. `doctor` is a top-level view too, but each `:doctor` is a new
run. The PR view, the checks, the diff and a job log are drill-downs:
they open on top of the view they come from. `[` and Esc go back, `]`
goes forward again, `-` switches between the last two views; opening a
view drops what `]` would show. The keys follow one rule: a lowercase
letter acts on the chosen item, Shift and a letter opens a view (`A`
activity, `L` landed, `I` issues, `Q` next, `M` the CI board, `C` checks,
`O` overlap in the list), and Ctrl and a letter switches
something on or off (Ctrl-D drafts; founder, 2026-10-05, as in k9s).

| Command | TUI `:` bar | CLI |
|---|---|---|
| `pr list [--needs-review \| --mine \| --section <TITLE>] [--head-prefix P]` | Shows the list: the section with that title (any case; `Failing checks`, the old title of the default `My failing PRs`, finds it too), the one with the default review-request query, or (`--mine`) the one with `next`'s query for my open PRs. `--head-prefix` is for the shell | Records: the rows the last sync of one section stored, newest update first, from the cache; `--sync` reads that search from GitHub first (1 point for each 10 to 25 PRs). While a stored rate limit holds, `--sync` asks for nothing and exits 5. `--mine` and `--needs-review` read `next`'s built-in searches (`meta.section` is `Next: mine` or `Next: review requested`); `--section` a saved section by its title; without one, the config's first section. A title not in the config is `usage` (2), and names the titles. Each `pr` row has a `next` row's facts (`ci`, `review`, `approvals`, `changes_requested`, their split by people and bots as in `pr status`, `mergeable`, `size`, `areas`, `read_by_viewer`), the branches (`base`, `head_ref`), and `head_at_ms`: the committer date GitHub gives the head commit, a host time (GitHub keeps no push time). Git Console calls no PR stale: an agent compares the time itself. `--head-prefix P` keeps the PRs whose head branch starts with `P`; a PR whose branch Git Console does not know (a fork's) is left out and counted in `meta.head_unknown`. `--limit N` (1 to 2000) prints the first N rows (`end.more`); `--fields` keeps some row fields; `--after` is refused (2) |
| `pr show <PR> [--max-bytes N] [--include-hidden] [--sync]` | Opens the PR. From the cache, else fetched from the host (1 GraphQL point) and stored | Records: the PR's body, reviews and conversation from the stored detail; `--sync` reads it from GitHub first (1 point). Without one: `not_found` (4). `pr` (its `labels_whole` is `false` when GitHub's answer gave only some of the PR's `labels`: a label that is not in the list is not known, never missing), then `body` (cut at 8 KB), one `review` per writer's latest approval or change request with its text (GitHub's `latestOpinionatedReviews`; a review that only comments keeps no text), one `comment` per conversation comment (GitHub's last 50; not the review threads), oldest first. Bodies are cleaned, each cut at 4 KB, and marked `hidden_markup` when they hold text a reader of the page does not see. That text (HTML comments and other tags that show nothing, closed `<details>` blocks, definitions such as `[//]: # (…)` and footnotes that nothing uses, attributes, the words after a code fence's language) is left out by default and counted per record and in `end` (`hidden_left_out`); `--include-hidden` keeps it (`meta.include_hidden`). `code_hidden_chars` counts the hidden characters that cleaning took out of a body's code blocks, ```suggestion blocks too (counted as `thread.hidden_chars`; also in a part the cut drops; not in hidden text left out); the human form says "N hidden characters left out of its code". `--max-bytes` (32 KB by default, at least 8 KB) is the budget for the text of the bodies: the body first, then reviews, then the newest comments; `end` counts `reviews_left_out` and `comments_left_out`, and says `truncated`. `--after`, `--fields` and `--limit` are refused (2) |
| `agent-context <PR> [--format md\|json] [--max-bytes N] [--trusted-only] [--include-hidden] [--sync]` | Says to run it in a shell | One bounded document about a PR, for an agent's first call; see "Agents" below |
| `ci` | Opens the CI board (also `M`): what is red in my work, the same whatever section is on screen (one fixed board, no section filter). Three parts. **My PRs**: my open PRs from `:next`'s author search whose CI fails, runs or waits for approval, in that order, each group newest update first; under each, up to 5 checks that need a look (failing, running, not known or cancelled: GitHub's rollup can count a cancelled check as failing), worst first, from its last stored detail; a PR whose detail was never read, or whose checks are for an older commit, says so; a waiting PR says how many workflows wait for a maintainer. **Default branches**: each repo of my world whose newest landed commit with settled CI (pass or fail, as `:landed` shows it) fails, red the longest first, with since when (the first red commit after the last green run, or "no green run stored since"), the failing workflows and newer landings not settled yet; then branches green only after a re-run that gic saw fail ("passed on retry", never "flaky"). A branch with no settled CI in its 20 newest landings is counted as not known, never green. A branch with no landing in reach whose tip a quiet landed sync read in the last 2 days says why on a muted line under the branches: `org/app · not known: no landing in 30 days · last commit 5w ago` (the tip's commit time, not a push's). The board's filter applies to these lines by repo; after 5, one line says `N more quiet branches`. The JSON records do not list them. **Merge queue**: my PRs in a merge queue, with their place, state and GitHub's estimate, and when that was read. The header counts each part, and PRs and branches whose CI is not known, on one line: it leaves out the counts that are 0, and where a form does not fit it takes the next, shorter one: `N ?` for `N not known` and `N in queue` for `N in a merge queue`; then no merge-queue count (the MERGE QUEUE part lists those PRs); then running, waiting and pending as one `N not finished`. `failing` always stays. The status says how old the stalest source is. Only the cache, no fetch: `:next`'s searches and my world's sync keep it fresh in the background; it reads itself again after each of them, after a stored detail, and on Back to it; `r` syncs `:next`'s searches and my world. Enter opens the PR, or a branch's commit in `:landed` with what changed since green; `C` opens the PR's checks; `o` opens the checks page or the commit on GitHub | Records: the same board from the cache, by the same core read; `--sync` reads what `r` reads first. See "Agents" below |
| `ci <PR>` | Opens the PR's checks (also `C` in the list and the PR view): the newest run of each check, grouped by workflow, worst first, each with its state, how long it ran and when; commit statuses and checks from other apps in their own groups. After its name a check says `required` when it must pass before the PR can merge, and `attempt 2` when its run ran again; the same rule as `gic ci`'s `required` field decides it (GitHub's `isRequired` for the PR, else the base branch's rules read for this head). The count line says how many failing checks are required (`2 failing (1 required)`, `(none required)`), only where gic knows it; `required: not known` or `required: not known for 3 of 14 checks` under it says where it does not, so a row with no mark is never read as "not required". The PR view's check rows and count line say the same. `o` opens the chosen check run (`/runs/<id>`). `l` or Enter opens a GitHub Actions job's log: a failed job's at its first error (`n`/`N` next and previous, `t` times, `G` end), any other job's at its end. Errors are lines the runner marks and the lines in which common compilers and test tools name a failure (Go, Rust, Jest, Vitest, Playwright, pytest, JUnit, PHPUnit, .NET, TypeScript, npm, make and others). The log opens at the first test that failed in a step that failed; without one, at that step's first other error, because tests that pass print error texts too. When it is only the runner's "Process completed with exit code N", that line goes at the bottom of the screen, under the output that caused it, as on GitHub's log page; at most its last 4 MiB are read, and the header says what was left out; a job that still runs has no log yet and says so, and a log past the repo's retention (GitHub answers 410) says that GitHub no longer keeps it. `R` re-runs the failed jobs of the chosen job's run after a confirmation (ADR 0024). It stays fresh while open, like the PR view | Records: the PR's stored checks, the newest run of each, worst first; `--sync` reads the PR's detail first (1 point). Without a stored detail: `not_found` (4). See "Agents" below |
| `next [--sync]`, `next --following [--after CURSOR] [--sync]` | Opens the next view: the same rows from the cache, each with its reasons in words, and how old the stalest search is. While open, each section update checks whether its searches or last full sync are due for the next focused refresh (27 to 30 seconds). If so, or on `r`, it syncs as `--sync` does, in the background; without `r` it reads only the details that can have changed (a newer PR, head or CI state, checks that run, a read 4 minutes old), and none while less than a tenth of the token's GraphQL budget is left. `z` snoozes the chosen PR until its head, CI or review decision changes (with no decision from GitHub: its approvals or change requests), or a comment newer than the newest one it was snoozed at waits on my reply (a reply of mine or a resolve wakes nothing, and a snooze taken in an older build compares the PR alone), or a word newer than the newest one that asked me then asks me (a snooze taken in an older build, or while the words were not known, compares the rest), or I have an unsent review other than the one (or none) it was snoozed at (a comment added to the same review, or the review sent or dropped, wakes nothing; a snooze taken in an older build, or while gic did not know the review, compares the rest). Two tabs, "Queue" and "Snoozed", each with its count: Tab, Shift-Tab, `1` and `2` switch, as in the PR list, and so does `Z`; on the snoozed tab `z` wakes the chosen PR. On an issue row of YOUR ISSUES `z` snoozes the issue until a closing PR needs me in a new way or someone asks me again. Snoozes are per account, in `<state dir>/snoozes/<host>-<user id>.json` (0600); a file that cannot be read hides nothing, and the view's problem line says `cannot read the snooze file: …` (a missing file is no snoozes). The CLI reads them and never changes them: it lists every PR, and marks each one the user snoozed and that has not changed since (`snoozed: true`, `meta.snoozed` counts them). When the file cannot be read, every PR is `snoozed: false`, `meta.snoozes_error` says why with no path (`null` when the file was read or is missing; `meta.follows_error` the same for the follow file: then only my own PRs are known to be followed), and human output has a line `cannot read the snooze file: …`. A snooze taken at an older state holds no more, as in the TUI. A PR with activity the user has not read, as GitHub said at the last sync (`isReadByViewer: false`), shows `[new activity]` before its title, `(new activity)` in human output and `read_by_viewer: false` in its record. A PR that the last sync of a search that gives one of its reasons did not see (an incomplete sync removes nothing) is dim with `[not seen 3h]`, as in the list, and the header counts such rows; human output says `(not in last sync; seen 3h ago)`, its record `not_seen_since_ms`. A PR that waits on my review says what else the host said (founder 2026-11-02), from stored facts: in the TUI in place of "review requested", in human output after the reason codes, in its record `gates`. The gates: workflows on the head wait for a maintainer's approval (`2 workflows wait for approval`, warn), every approval is a bot's (`approved by bots only`, warn), my latest review was dismissed (`your approval dismissed by a push`, `your review was dismissed`), my review was asked again after my latest review (`re-review asked`), and what changed since my latest review: `force-pushed 2 times since your review` (notable; `50+ times` past the events read), else `3 commits since your review`. A gate that says what changed stands for `re-review`. The changes since my review are read after a sync of the review-requested or the reviewed-by-me search (cache rule 53, 1 point per 25 PRs, at most 60); a failed read shows in the header's problem line. WHY IT IS HERE grows to its widest reason, at most 80 cells, while the title keeps 40; under 120 columns (the preview takes its share of the screen first) it takes only the title's cells over 40. The header counts the PRs gic could not tell, each once, says what it could not tell (`1 not known (merge, CI or review)`, also `threads`: threads not read since the PR's last update, and `asks`: words not read since the PR's last update, or a list GitHub cut that holds no word of mine) and `· r syncs` when a merge state, threads or words were not read (a cut list stays cut after a sync, so it gets no `r syncs`); while a stored rate limit holds the searches it does not offer `r`, and an empty queue says `rate limited: next sync in 1m`. A PR whose latest review of mine came after the review-requested search last saw it leaves the queue: GitHub drops a request when its reviewer submits a review, and the read after my review stores it. A later search that still returns it brings it back. A PR whose issue other open PRs also close has a line under its row, `≃ 3 open PRs link issue #4402 · 1 by bots` (`~` in the ascii set, founder 2026-11-02): `j` and `k` step onto it, Enter lists those PRs with their CI, review, author and age, and Enter there opens one, from the cache or the host. Other keys on the line act on its row. The issues are read after a sync of any of the three searches (cache rule 54); its record says `duplicates`. The lanes are WAITING ON ME, YOUR MOVE (also any PR with my unsent review that does not ask my review: `your unsent review · 3 comments`, from the stored detail; and a PR I follow that is off track after its merge or left the merge queue, in the words of its standing: `main is red since it landed`, `follow.md` section 4), RETURNED TO YOU (review threads wait on my reply: `3 threads wait on you, 1 from a bot`, aged from when GitHub sent the oldest reply; or a conversation comment or a review's text names `@me` outside code after my last word on the PR, by another account and not hidden: `lena mentioned you`, a bot `copilot (bot) mentioned you`, aged from the first such word), WORKING, MERGING and READY TO MERGE, in core's order; a draft says `[draft]` before its title. Stale review requests (no activity for 14 days) fold into one line at their lane's end, `stale · 2 · no activity for 14 days · l shows them`: `l` shows them, `h` folds them, and the cursor keeps its PR. A PR that waits on my review and whose head moved since I last opened its diff in the TUI says `changed since you looked` (the `new` tone), and `i` opens the files changed between the two heads; the CLI reads the heads from `<state dir>/seen/` and never changes them; its record says `changed_since_looked`. A PR row says what approved its head before its title (doc 68 bet 3): `[approval old]` when approvals count and none is of the head, `[bot approval only]` when the head's approvals are bots' only (not where GitHub says approved and every approval is a bot's: the review mark and `approved by bots only` say it). Only facts known true have a tag; human output says `(approval old)` and `(bot approval only)` after the reasons, its record `approval_old`, `approval_bots_only` and `approval_unknown`; a change request that the branch moved past reads `changes requested, pushed since` (`asked again` once the reviewer is asked), human output `changes_requested_on_mine pushed` (`asked_again`), its record `after_changes_requested` | Records: the PRs that wait on me, each with its reason codes, in the TUI's order: by lane (`waiting_on_me`: review requested or re-review; `your_move`: mine with changes requested, failing CI or a blocker I can act on, or any PR with my unsent review that does not ask my review (reason `unsent_review`, with `comments` and `started_at_ms`, from the stored detail; no reason when gic does not know), or a PR I follow that left its path (reasons `main_red_since`, `main_failing`, `reverted`, `left_queue`, as `standing.why`; `state` is then `merged`, but for `left_queue`); `returned_to_you`: review threads wait on my reply, on my PR or in a thread I wrote in on another's PR, or a comment or a review's text asks me since my last word (reason `asked`, with `asked_by`, `asked_by_bots` and `since_ms`), and no reason above holds; `working`: mine, a draft only; `merging`: mine in the merge queue; `ready_to_merge`), the stale rows last in `waiting_on_me`, failing CI and changes requested before a blocker alone in `your_move`; then the oldest first: a known `waits_since_ms` first, then the rows without one (a re-review, a time not known) by their last update; ties by the PR's ID. Each row also has what its TUI row shows: `ci`, `review` and the approval counts as in `pr list`, `checked_at_ms` (when they were read), `waits_since_ms` (the TUI's WAIT: when my review was asked; in `returned_to_you` when GitHub sent the oldest reply that waits on me or the first word that asks me was written, the older of the two; in `your_move` and `ready_to_merge` when the fact that made it my move came to be, from the stored detail (a change request, the first failed check's end, the last of approval, checks, leaving draft and a dismissed review), or that reply or word, the oldest; `null` when one cause is not known, and in `working` and `merging`), `url` and the `gates`. A request is stale (`stale: true`, `(stale)` in human output) when its PR's stored last update is 14 days or more before the read; the TUI folds such rows. Only stored facts: what gic could not tell is counted in `meta.unknown` (`prs` counts each PR once; `asks_not_known`: PRs whose words do not tell whether someone asked me, and of them `asks_cut`: those whose words were read since their last update but whose last 50 comments or last 50 reviews (a list GitHub cut) hold no word of mine, so a sync does not help; human output says "run with --sync" only for the others), and `meta.sources` says when each of the three built-in searches (`review-requested:@me`, `author:@me`, `(commenter:@me OR reviewed-by:@me) -author:@me`; the third is `reviewed`, and it finds PRs I only commented on now: one search, not two, but it reads every page, 1 point for each 25 PRs, so its cost grows with the union of the PRs I reviewed and those I commented on; it needs GitHub's advanced search, so GHES 3.19 is the floor, and on an older host its failure (`usage`: the host does not support the search) is stored in its `sources` entry while the rest of the sync goes on) last synced. `--sync` reads the three searches (a failed search for others' PRs is stored and the sync goes on, unless it stops every request), then the details of my PRs (at most 30, 1 point each), then the details of others' PRs I reviewed or commented on that changed since their last read, have a thread that waits on me, have stored words that ask me, have a stored unsent review of mine (a dropped review moves no update), or have no digest of their words (at most 20, 1 point each; the detail's reviews' text costs no extra point); a search that stops is the command's error, and so is a rate limit (5) or a refused token (3) during the details: the reads stop at once. A rate limit that `--sync` meets, also in a detail, is stored and holds the account as in `sync`. While a stored rate limit holds, from this run or another one, `--sync` and the view's sync ask the host for nothing: `--sync` exits 5, and the view says why and syncs when the limit ends. Another failed detail keeps the PR's stored facts. A merge reason (`blocked`, `in_merge_queue`, `ready_to_merge`) whose facts are more than 5 minutes old is marked (`old_facts`, and `(facts 2h ago)` in human output); the TUI shows "facts 2h ago" in the warn colour in place of the update age, and the header counts such rows. The header's problem line, and the human output, also say when a search failed last time or a read of waiting workflows failed, also when another gic synced. `--limit N` (1 to 2000) prints only the first N rows: `end.count` is the rows printed and `end.more` is true when the queue was cut, while `meta` still counts the whole queue. YOUR ISSUES (`docs/specs/issues.md`): an `issue` record per issue row, after the `waiting_on_me` rows: an open issue assigned to me whose closing PR needs me (my PR's CI failed, changes asked on my PR, a PR that asks my review), or where someone asked me since my last reply; its `reasons`, `fixes`, `asked_by` and `waits_since_ms` (the first word that asked me, or what a closing PR's own row says, the oldest; `null` when one is not known). `meta.issue_sources` (`assigned`, `mentioned`) and `meta.issue_unknown` (`fix`, `asks`, `issues`) say how old and how whole they are. `--sync` also reads the two issue searches (the issues view's Assigned and Mentioned tabs), then the detail of at most 10 mentioned issues whose stored comments are older than their last update (1 point each). A failed issue search does not fail `--sync`: the PR rows stay a good sync, the failure is stored with its tab (`meta.issue_sources[].error`) and the other issue search still runs; only an error that stops every request (a rate limit, a refused token) stops the issue reads at once. Human output lists each issue row with its reason codes and its wait as the TUI's WAIT (`(waits since 2d ago)`, `(wait not known)`), and the count line says `3 PRs and 2 issues wait on you`. An issue whose work the rows of its closing PRs say (the same reason, and no one asked me on the issue) is left out of human output, as in the TUI; its record says `covered: true` and comes last, after the rows of each lane. `--limit N` (and MCP `next`'s `limit`) counts PR and issue rows alike: it prints the first N rows in lane order, and `end.count` counts both (a change: in older builds every row was a PR). An agent that wants PRs only reads the `pr` records. `--fields` is a usage error, and so is `--after` without `--following`. `--following` (ADR 0036, `docs/specs/follow.md` section 3) prints what changed on what the user follows instead of the queue: a `change` record per event of the change log that is news (never a silent one), oldest first, with the change's standing as the log keeps it (its `only_prereleases`: a `released` stage is the prerelease of a repo that has only ever published prereleases, released, marked (pre); `false` in a standing stored by an older build; `standing_read_ms`: when a pass last found it so; never live; `meta.passed_ms`: when the last pass ended, `null` before the first) and `next`, the command that shows it now by the PR's ID (`gic pr status pr:gh:…`). The cursor (`end.next`, `v1.<log id>.<seq>`) goes past silent events too; with `--after` the events after it, without the news gic saw in the last 24 hours (`meta.since_ms`); `--limit N` (1 to 2000, default 500). `end.next` is `null` while the cache has no change log (no pass yet). The log has its own ID (`meta.change_log_id`), so a history resync (`sync --full`) keeps its cursors; a rebuilt cache's log has another, and a cursor of it, or one below events the prune removed with their change, is `cursor_gone` (7). `--sync` reads `:next`'s searches, then my world with the repos of what I follow, then runs the log's pass; with a follow file it cannot read, no pass runs and `meta.follows_error` says why. Records in `skills/gic/references/records.md` |
| `search <TERM>...` | Opens the search view with the terms in its input: typing changes the query and the results follow (the newest query wins). PRs first: the PR, its title, state and when gic read it; below it where the terms show (`title`, `body`, `comment` with its author, or `commit` with its short oid), marked. Then landed commits: repo, short oid, headline, its PR (or "no PR") and when it landed; Enter opens the landed view of that repo at the commit, where Enter opens its PR, and `o` the commit on GitHub. Enter opens the chosen PR, also while typing (Up and Down move); Esc leaves the input, `/` returns to it; Esc again goes back. It searches again after each sync or stored detail. Qualifiers work as in the CLI; an unknown `is:` value or a bad `since:` is said in red | Records: the cached PRs whose title, body, review comments or commit messages hold every term, then the landed commits whose headline does, best first (`--limit`, at most 200; `--fields`); only the cache, so `--sync` and `--after` are usage errors; a term that starts with `-` goes after `--`. Qualifiers (additive) test stored columns, alone or with terms: `author:x`, `repo:x`, `org:x` (smart case; a part of the text, but `org:x` and a full `repo:owner/name` take the whole name, as in the list filter), `is:pr`, `is:commit`, `is:open`, `is:closed`, `is:merged`, `is:draft`, `#123` (the PR, or the PR a commit landed through) and `since:30m|12h|7d|2w` (a PR updated, a commit landed since), with `\|` for OR and a leading `-` to exclude (after `--`). A landed commit has no PR state, so `is:open` and `-is:open` both leave it out; a commit whose PR is not known is in neither `#123` nor `-#123`; a deleted author is not `author:x`. Any other `name:value` is a term. With qualifiers only, the newest update comes first. An `is:` value or a `since:` it does not take is `usage` (2), as are more than 200 qualifiers (each value between `\|` counts). The MCP `search` tool passes its terms through the same grammar; records in `skills/gic/references/records.md` |
| `schema [COMMAND]` | Says to run it in a shell: `gic schema` | One JSON document: per command that prints records (`activity`, `landed`, `search`, `next`, `pr status`, `pr show`, `pr list`, `pr overlap`, `pr threads`, `agent-context`, `xray pr`, `xray compare`, `xray path`, `ci rerun`, `ci failures`, `ci` and `ci checks` for `ci <PR>`, `sync`, `watch pr`, `pr write` for the review writes, `issue list`, `issue show`, `issue status`, `issue triage`, `issue write` for the issue writes, `shipped` and `status`), the JSON Schema 2020-12 of its records, derived from the record types (ADR 0025); the error line; and each error code's exit status. With a command, only that one; any other name is a usage error. Pretty on a terminal, one line otherwise. No account, no network. `--ndjson`, the paging flags and `--sync` are usage errors. `docs/specs/schema.json` is its output: CI fails when a field is removed, renamed or narrowed, and until a new field is recorded (`UPDATE_SCHEMA=1 cargo test -p gic-core --lib records`) |
| `ci rerun <PR> [--confirm <PLAN_ID>]` | Opens the PR's checks and says to press `R` on a failed job: the TUI re-runs one run at a time, after asking | A write (ADR 0024): reads the PR, then each failed workflow run of its head; without `--confirm` prints them with a `plan_id` and exits 6; `--confirm <plan_id>` sends each once and reports each, but only when the head and the failed runs (each with its attempt and its failed jobs) are still those of the dry run, else it exits 11 and sends nothing. The runs and each run's jobs are read from every page (at most 1,000 each; more, or a page that fails, is the command's error and sends nothing). The dry run says that GitHub also re-runs the jobs that depend on the failed ones. Re-runs go at least 1 s apart (all writes do); after a rate limit or a refused token the rest are `not_sent` and the exit status is that failure's, 5 or 3, as in `sync`; another failed or unknown run makes it 1; in read-only mode, or from an agent without `GIC_ALLOW_WRITES`, `--confirm` exits 8 before it reads anything; records in `skills/gic/references/records.md` |
| `ci failures <PR> [--max-bytes N]` | Opens the PR's checks, as `ci <PR>`: `l` opens a failed job's log | Records: why the PR's CI failed. Reads the PR's detail from GitHub once (1 point), then for each failed check (the newest run of each, as GitHub's merge box counts) its annotations (REST, one call each) and, for a GitHub Actions job, its log (REST; a big log is read from its end, at most 4 MB). At most 10 failed jobs are read; the rest are listed with `log: not_read`. `annotation` records: only failures and warnings on a file and line (the runner's own notes on `.github`, and notices, are dropped). `job` records: the lines around each error line (the same lines as in the log view), in log order, then the failing step's last lines, all inside `--max-bytes` (default 32768, at least 1024) shared out evenly; failed tests take the bytes first, then other errors of the failed step, then errors of steps that passed; the runner's closing "exit code" line reaches up 20 lines, where the cause is; the runner's cleanup after it is never printed. `truncated` says what did not fit. A log that cannot be read (gone after the retention, or the job still runs) is told on its job; a rate limit or a refused token stops the command. Is the failure the PR's? Each `job` also says how the same job is on the tip of the PR's base branch now, and which of the PR's pushes lie between its last green run of the job and its first red one. The same job: the same Actions workflow and job name (a matrix job's name holds its values), another app's check of the same name from the same app, or a status of the same context; the event is not compared (the PR runs `pull_request`, the base `push`). Apps compare by their database ID, which each `annotation` and `job` record gives as `app_id` (`null`: not known): when both checks name their app, the apps must be equal, and a run of the job's own app comes first; a check with no app (a private app, for which GitHub gives none, or one stored by an older build) matches by name only when the commit has no run of the job's app, or when the failed job itself has no app. Two apps' checks of one name are two jobs. `not_run` only when the tip's contexts were read whole, nothing that could still start the job runs there (Actions makes a job's check run only when the job starts: a `needs:` job is missing while its workflow runs, so a missing Actions job waits for its workflow, another app's check or a status for anything), and the tip's CI history cannot have expired; else `unknown`. On the PR's older pushes a job that ran for `push` and for `pull_request` on the head is read from the heads' contexts (`check_history` keeps no event), the failed run's event first. Reads, each a GraphQL request of 1 point; a commit with more than 100 checks takes up to 4 more pages: the base branch's tip with its 4 first parents and contexts, 1 (at most 5); for a job that still runs there, the contexts of the 4 commits below, 1 (at most 17; a commit the answer left out stops the walk: `base_finished: null` with `base_error`); the PR's commits, when the cache has none for its head, 1 for each 100; the contexts of at most 10 older heads that `check_history` has no run of the job for, 2 (at most 42). A failure of these reads never stops the command: the job says `unknown` or `complete: false` with the error, and the cache keeps what it had. A rate limit or a refused token stops the reads after it, and its error goes to every field. `--after`, `--fields`, `--limit` and `--sync` are usage errors (it always reads GitHub); records in `skills/gic/references/records.md` |
| `watch pr <PR> --until checks\|failure\|ready\|merged\|review [--interval SECS] [--timeout SECS]` | Says to run it in a shell | A stream of records, one per line whatever `--json` says, flushed as they come. Reads the PR's detail from GitHub every `--interval` (default 30 s, at least 10; 1 point each) and prints `meta`, then a `state` record each time the PR's state, head, check counts (the newest check of each kind, as the merge box counts: `checks.running` counts only check runs in progress, `checks.queued` the runs that wait to start, `checks.pending` the checks with no run status that have not finished, as `gic ci <PR>` splits them, and `checks.not_finished` all three. In older builds `checks.running` counted every check that had not finished: a script that waits on `running > 0` now stops while checks are still queued, so it must wait on `not_finished > 0`. `checks.waiting` keeps its meaning: workflows that wait for approval), workflows that wait for approval, `not_done` reasons, failed check names (at most 10), `pr status` verdict, newest review time or newest review comment change (the first read always prints one; nothing else prints, no heartbeat), then `end` (`outcome`, `polls`, `elapsed_ms`). It stops when the state comes (exit 0): `checks` every check of the head finished, as far as gic can say: GitHub lists at least one check, none has not finished (`checks.not_finished` is 0: none runs, waits to start or is pending) or has a state gic does not know, every listed check was read, no workflow waits for a maintainer's approval, and no required check is missing or still runs. gic knows the last one when GitHub's merge state says that no rule holds the PR (`CLEAN`, `HAS_HOOKS`, `UNSTABLE`), or when it read the base's rules whole. Else the watch goes on, and `checks.not_done` in each `state` record says why, as fixed codes: `no_checks`, `running` (a check has not finished, as `checks.not_finished` counts), `check_state_not_known`, `checks_not_all_read`, `workflows_waiting_approval` (`checks.waiting` counts them), `workflows_waiting_not_known` (more check suites than gic reads in one page), `required_checks_missing`, `required_checks_pending`, `required_checks_not_known` (GitHub has not computed the merge state, or the rules were not read whole). What gic cannot tell is never "reached". A limit: gic cannot know of a check that GitHub has not listed yet and that no rule requires, so a pipeline that adds checks later can still end the watch between two stages. `failure` a check failed, `ready` the verdict is ready, `merged`, `review` a new review or review comment since the first read. A PR that closes or merges first ends it (exit 9, `watch_ended`); `--timeout` (default 1500 s) ends it (exit 10, `watch_timeout`). The timeout covers connecting too: when gic cannot connect in time (gh waits for a locked keyring), it prints only `end` (`timeout`, 0 polls). A network or host failure is ridden out up to 3 times in a row. A token GitHub refuses (HTTP 401) is resolved again, once, through the same connect as at the start (the environment, then gh, which renews a token that expires), and the read runs again at once, with no record about it. The watch then goes on only for the same account. A token refused again before a good read, another account's token, or a connect that fails stops it with the refusal's `auth` error (exit 3) and no `end` record; a connect that takes longer than what is left of `--timeout` ends it as the timeout does. A rate limit stops it with that error and no `end` record. With `--until failure`, checks that all pass do not end the watch: a new push may still fail. `--after`, `--fields`, `--limit` and `--sync` are usage errors. Human output: one line per record; a `state` line says `N running, M queued, K pending`, only the parts that are not 0 |
| `watch mine [--after CURSOR] [--interval SECS] [--timeout SECS]` | Says to run it in a shell | One stream of what happens to every change I follow: my PRs, and the PRs and issues I chose with `*`. One record per line whatever `--json` says, flushed as they come. See "`gic watch mine`" below |
| `pr approve\|request-changes\|comment <PR> [--body TEXT \| --body-file PATH] [--confirm <PLAN_ID>]`, `pr comment <PR> --path FILE --line N[-M] [--side new\|old]` (with the same flags), `pr reply <PR> <THREAD> (--body TEXT \| --body-file PATH) [--confirm <PLAN_ID>]`, `pr resolve\|unresolve <PR> <THREAD> [--confirm <PLAN_ID>]`, `pr ready\|draft\|merge\|close\|reopen <PR> [--confirm <PLAN_ID>]`, `pr request-review <PR> <LOGIN> [--confirm <PLAN_ID>]` | Finds and opens the PR, then the same dialog as its key (ADR 0019): `--body` fills in the text (else the editor opens: as gh picks it, `GH_EDITOR`, gh's `editor` setting from `gh config get editor`, `GIT_EDITOR`, `VISUAL`, `EDITOR`, then `vi`, or `notepad` on Windows), `<LOGIN>` the reviewer; only `y` sends. Keys in the PR view: `m` merge, `x` close or reopen, `R` request a review (a list of past reviewers, marked, then the people who reviewed the PR's files in stored merged PRs, with a count, then up to 100 people the repo can assign; it says how many more there are); `m` in the list opens the PR and its merge dialog. `<THREAD>` must be one of the PR's threads. `--body-file`, `--confirm` and `--path` are usage errors here (the diff chooses lines: `d`, `J`, `c`); read-only mode refuses at once | Review writes (ADR 0019). `pr comment --path FILE --line N` comments on lines of the PR's diff and starts a review thread; `40-42` is a range, and `--side old` counts lines of the file before the PR, for removed lines. gic finds the lines in the diff of the head it read (the stored one when it is of that head, else from GitHub) and refuses a line the diff does not show (2), as GitHub would. The dry run shows the lines' code. Each reads the PR from GitHub (1 point), then what the write depends on (its head, state, draft state, the viewer's pending review, past reviewers, how the repo merges, up to 100 people it can assign; 1 point). `pr merge` plans only when the PR's merge line (`pr status`) says ready: into the merge queue when the base has one, else a merge now with the viewer's default method (`viewerDefaultMergeMethod`, or the first method the repo allows). A PR blocked only by required checks that still run gets auto-merge, when the repo allows it, the viewer may turn it on, and gic sees every requirement it can know (the base's rules and the checks read whole, the review known, the threads when a rule asks for them). A draft is blocked. Anything else (blocked, not computed yet, in the queue, auto-merge on, closed) is `usage` (2) with the merge line's words, and nothing is sent. A layer of a native stack, or a PR whose stack gic did not read, is refused the same way: GitHub merges a stack only through its asynchronous REST merge API, which gic does not use yet. The merge sends the head it read as `expectedHeadOid`: GitHub refuses it when the head moves first. Its `write` record says how (`merge`: `queue`, `auto_merge`, `merge`; `method`). `pr close` refuses a closed or merged PR; `pr reopen` an open or merged one. `pr request-review` takes a past reviewer or anyone the repo can assign; GitHub answers a request for anyone else with no error and asks nobody, so gic refuses it. Without `--confirm`: records of what it would send with a `plan_id`, exit 6. `--confirm <plan_id>` sends it once, when head, text, thread, reviewer, pending review and (for a merge) its way and method are still those of the dry run (else exit 11, `plan_stale`, nothing sent); then reads the PR again so the cache shows the result. `request-changes`, `comment` and `reply` need a text; `--body-file -` reads stdin (at most GitHub's 65,536 characters, UTF-8). A text with a character a person cannot see is `usage` (2) and nothing is sent: control characters and every Unicode default-ignorable character (Tags, variation selectors, bidi controls, zero-width characters, Hangul fillers) and the invisible shorthand, music and hieroglyph format controls, which reach GitHub as they are and which a model reads there; the message names the code point and its place. Line breaks (also `\r\n`), tabs, one U+FE0E or U+FE0F right after a character that shows (❤️, keycaps), a joiner between two visible non-ASCII characters (emoji sequences, Persian and Indic words) and the three subdivision flags pass. Spaces other than U+0020 (no-break, narrow no-break, em, ideographic, line and paragraph separators; `text::odd_space`) become U+0020 (founder 2026-10-25): the `write` record's `body` is the text with plain spaces, `spaces_replaced` counts them, and `lines` says it ("2 odd spaces became plain spaces"). The plan is of that text, so `--confirm` sends exactly what the dry run showed. The TUI and `gic mcp` refuse and replace the same way. `<THREAD>` is a `PRRT_…` ID from `pr threads`; a thread the PR does not hold is `not_found`. `pr resolve` refuses a thread that is resolved already, or whose `viewer_can_resolve` is `false`; `pr unresolve` refuses one that is not resolved, or whose `viewer_can_unresolve` is `false`; each exits 2 (`usage`) and sends nothing. An unknown permission refuses nothing: GitHub decides. A write the PR does not allow is `usage` (2). A write GitHub refuses as it is is `host_refused` (12), with GitHub's words: nothing was applied. A lost answer is `outcome: "unknown"` (exit 1): read the PR before you try again. `--after`, `--fields`, `--limit` and `--sync` are usage errors; in read-only mode, or from an agent without `GIC_ALLOW_WRITES`, `--confirm` exits 8 before it reads anything; records in `skills/gic/references/records.md` |
| `issue list [--tab <TITLE>] [--repo OWNER/NAME] [--limit N] [--sync]` | Says to run it in a shell; the issues view (`I`, `:issues`) shows the same rows | Records: the rows the last sync of one issue tab stored, newest update first, from the cache; `--tab` names a tab by its title (any case; the defaults `Assigned`, `Reported`, `Mentioned`, or `[[issues.tabs]]`), else the first; `--repo` keeps one repo's rows; `--limit N` the first N (1 to 2000, `end.more` when cut). `--sync` reads the tab from GitHub first (1 point for each 25 issues), under the account's stored rate limit (exit 5 before any read); a tab another process reads now, or that waits after a failure, prints what is stored, and `meta.error` names the last failure. A failed read changes no row. Each `issue` row: state, `state_reason`, author, labels, assignees, `comments`, `fix`: the state of the PR GitHub links as closing the issue, as the issues view's FIX column (the same code, `issues::fix_of`): `merged`, `failing` (open, CI failed), `approved` (open, ready, approved), `open`, `draft`, `closed`, first by that order (the first merged among merged ones), `no_linked_pr` (also when a commit closed it), or `unknown` with `fix_unknown` (`not_read`, `more_than_read`: GitHub links more PRs than gic read and none read merged); and `ship`, whether that fix shipped, as the issues view's ship tag and preview say it (the same code, `issues::ship_placed`): `released` (`release` is the first stable release that holds the merge commit; `prerelease` is `false`. In a repo that has only ever published prereleases, `release` is the first prerelease that holds it, and `prerelease` is `true`: no stable release will come, so the prerelease is the end, as a PR's standing ends there (its stage `released`, marked by `prerelease.only_prereleases`). Its `ship` stays `released`, not `prereleased`: a consumer that reads `released` as "the fix arrived" stays right, and `prerelease` tells it apart), `prereleased` (a prerelease holds it, and no stable release does yet: a stop on the way, not released, as a PR's `prereleased` stage; `release` is that prerelease, `prerelease` is `true`; a value added after the fact: before, such a fix was `released`. With `reverted_by`, the revert came before any stable release: no stable release will hold the fix, and `ship:prereleased` leaves it out), `unreleased` (the repo has stored releases, none holds it yet), `no_releases`, `reverted` (a stored commit reverts the merge of every merged PR read, before any release; when another merged PR was read, the next one by merge time decides), `merged_open` (the fix merged, and the issue is open: no release is claimed), `not_claimed` (closed as not planned or as a duplicate: the PR that links it did not fix it; `release` says where that PR is, `null` when it is not released), `not_merged`, `no_fix`, or `unknown` with `ship_unknown` (`not_read`, `more_than_read`, `no_merge_commit`, `not_placed`: Landed's store cannot place the merge commit, `revert_not_known`: the message of a commit after the merge, up to the release (the tip, with none), was not read, `revert_reverted`, `revert_undone_not_known`: a stored commit reverts the merge, and the message of a commit after that revert was not read, so a revert of the revert may be unseen; then no later merged PR decides either, `revert_release_not_known`: a stored commit reverts the merge, and whether a release held it before is not known); with `release`, `reverted_by` is the commit that reverts the merge after that release (that release holds the fix, a later one may not), else `null`; `ship_pr`, the merged PR whose merge decides it: a release of its repo, which can be another than the issue's. `--after` and `--fields` are usage errors A later read of the issue's state alone shows as `state` `closed`, or `unknown` with `state_unknown` (`gone`: the host has no such issue in this repo; `not_listed`: a whole read of the repo's open issues did not return it), with `state_read_at_ms`; `state_reason` is then `unknown` (`not_read`) and `closed_at_ms` `null`. So do `issue status` and `issue show`. |
| `issue show <ISSUE> [--max-bytes N] [--include-hidden] [--sync]` | Says to run it in a shell | Records: `issue` (state, reason, author with its association, type, the status (`status`, the name the repo gives it, host text; `null`: GitHub names none; `unknown` with `status_unknown: not_read` where it was not read: every GitHub Enterprise Server, a row stored before gic read it, or a later read of the state alone; `status_category`: `backlog`, `planned`, `started`, `completed`, `not_planned`, `duplicate`, `null` with no status, or `unknown` with `status_category_unknown`: `not_read`, or `not_known_value` for a category new to gic), the issue fields set on it as `fields` (`name`, `kind`, `values`: `unknown` with `fields_unknown: not_read` on GitHub Enterprise Server 3.19 and 3.20, or a server whose version gic cannot read, `fields_more` counts values not read), labels, assignees, times, `moved_to`), `body` (cut at 8 KB), then the newest stored comments that fit in `--max-bytes` (32 KB by default; at least 8192), oldest first, each cut at 4 KB, with the author's association and whether GitHub hid it. Hidden text is left out and counted as in `pr show`. `end.comments_not_read` counts comments GitHub has that the cache does not hold. From the cache; `--sync` reads the issue from GitHub first (1 point; older comment pages 1 each, at most 1,000 comments): a stored issue by its node ID, so a transferred one is found where it lives now and its old row says `moved_to`; else by repo and number. Not stored: `not_found` (4) with the hint to add `--sync` |
| `issue status <ISSUE> [--sync]` | Says to run it in a shell | One `status` record: is it fixed, and where. State and `state_reason`; the issue's status as in `issue show` (`status`, `status_category` and why each is `unknown`); `closed_by` (`pr`, `commit`, `no_closer`: GitHub names no PR or commit, so a person closed it or the token cannot see what did, never "closed by hand"; `project`; `unknown` with `closed_by_unknown`) with the PR, commit and actor; `fix` and `ship` as in `issue list`; and each closing PR GitHub links (at most 3, `fixes_total` counts all) with its state, CI, review decision (`unknown` with `review_unknown: no_decision` when GitHub gives none) and merge commit. `--sync` as in `issue show` |
| `issue triage [--repo OWNER/NAME] [--limit N] [--sync]` | Says to run it in a shell; the issues view's Triage tab shows the same rows | Records (`docs/specs/issues.md` "Triage"): the triage queue from the cache, in lane order (`reporter_replied`, `new`, `questions`, `suggests`, `staged`), oldest wait first. `meta.repos` lists each repo looked at with the viewer's permission (`unknown` before its first read), whether it is triaged, its last read and error, and `complete` (`false`: the read was cut at the newest 100 open issues, so older ones are not known, and the human output says the repo was read in part; with `total` at most 100, its issues changed during the read); `meta` counts the rows that wait, are staged, wait on their reporter, or are snoozed (the TUI's), and apart those not known now: `not_read` and `waiting_on_reporter_unknown`, and `decisions_not_shown` (decisions whose issue the cache does not hold). `intake_label` and `needs_info_label` of a repo are `unknown` when they are not known, with `..._unknown` (`not_read`, or `more_than_read`: more labels than read, none of them one), never `null` then. Each `issue` row: `state` (`open`; `unknown` with `state_unknown` `not_read_again`: the repo's last read was cut before it and its state was not read; a row with a decision also `closed`, or `unknown` with `gone`, `not_listed` or `moved`), `state_read_at_ms`, `facts_current` (`false`: updated on GitHub since `read_at_ms`, or `state` is `unknown`; the wait is then `null` and `wait_level` `unknown`), `rules` (`new`, `reporter_replied`, `question`, `intake`, `reopened`, `member_unknown`), `waiting_since_ms` and `wait_level`, `last` (who wrote the newest comment) and `last_at_ms`, `member_reply` (`yes`, `no`, `unknown`: older comments were not read, also when a member is among those read; `yes` and `no` only when every comment was read), comment counts by who wrote them, labels, assignees, `tags` (facts, never a score), `similar` (hints), `suggestions` (`null` on a host without them), `staged` (the TUI's decision, not sent). `--sync` reads the repos' permissions and each triaged repo's open issues first (1 point for each 50 repos, 2 for each 25 issues, and after a cut read 1 for each 100 of the rows it did not return, at most 2), under the account's stored rate limit; a repo whose read fails keeps its rows and `meta.repos[].error` says why. With `--repo`, `meta.repo_status` says whether its queue was read (`read`, `queued`, `not_triaged`, `not_found`, `skipped`, `not_read`; 0 rows say "nothing waits" only with `read`, and only while `meta.repos[].complete` is true) and `repo_hint` what to do (as for `activity`); `meta.trust` counts that repo, `unknown` when gic does not store it. `--limit N` the first N (1 to 1000). Nothing is sent: an agent proposes writes with the write plan |
| `issue comment <ISSUE> (--body TEXT \| --body-file PATH)`, `issue label <ISSUE> [--add NAME]... [--remove NAME]...`, `issue assign <ISSUE> [--add LOGIN]... [--remove LOGIN]...`, `issue close <ISSUE> [--reason completed\|not_planned\|duplicate] [--duplicate-of <ISSUE>]`, `issue reopen <ISSUE>`, `issue transfer <ISSUE> <OWNER/NAME>`, each `[--confirm <PLAN_ID>]` | Says to run it in a shell | Issue writes (ADR 0019). Each reads the issue from GitHub (1 point: its state, reason, `updatedAt`, labels and assignees with their IDs, the repo and your permission there), then one small read for each name it needs: each label by name, each person to add among those the repo can assign (an exact login), the issue `--duplicate-of` names (`#123` is the same repo), the repo a transfer goes to. Refused before the plan, as `usage` (2), nothing sent: a label the repo lacks, a person it cannot assign, the same name added and removed, nothing left to change (a label the issue has already is skipped and listed in `skipped`), closing a closed issue or reopening an open one, `--reason duplicate` without `--duplicate-of` or `--duplicate-of` with another reason, a duplicate that is no issue (a PR's number) or the issue itself, any write to an archived repo or one with issues off, and a stable ID whose repo GitHub now names another (a rename or a reused name: the numeric repo ID differs). A transfer is refused for a closed issue (GitHub documents moving open issues only), to its own repo, to a repo GitHub does not find, of another owner, from a private repo to a public one, to a repo with issues off or archived, and where your known permission on either repo is below moderate (GitHub's docs, since 2026-11-12: "at least moderate access to the repository the issue is in and the repository you're transferring the issue to"; before, "write access"). Labels and assignees take the moderate role and its old name `TRIAGE_PLUS` as triage. `close` defaults to `completed`, and to `duplicate` with `--duplicate-of` (`closeIssue` with `stateReason` and `duplicateIssueId`). The plan's `lines` say what happens in words; a transfer's first line is `MOVE <issue> to <repo>`, the next says it gets a new number there and its old URL redirects there for people who can read that repo, the next what GitHub keeps (comments and assignees; labels of the same name; milestones of the same name and due date), and from a private repo `readers of <repo> can read it`; `moves` is true. Without `--confirm`: records with a `plan_id`, exit 6. `--confirm <plan_id>` reads the issue again and sends only when the issue is unchanged on GitHub since the dry run (its `updatedAt`, state, labels and assignees) and the write is the same (else exit 11, `plan_stale`, nothing sent; the message says which changed). `label` and `assign` with `--add` and `--remove` are two mutations (`addLabelsToLabelable`, `removeLabelsFromLabelable`, `addAssigneesToAssignable`, `removeAssigneesFromAssignable`), sent one at a time, each once: a first step GitHub refuses is that error (12 for `host_refused`), nothing applied; a later one gives `outcome: partly_sent` with each step's outcome and the failure's exit status; a lost answer (a 5xx, a dropped connection, a timeout) is `unknown` (exit 1), the rest is not sent, and `end.sent` is true: the step may have applied, so do not plan and send it again before you read the issue (when it did apply, the old plan is stale). After a send gic reads the issue again so the cache shows the result; after a transfer `moved_to` names where it lives now. `comment` texts are checked as review texts. `--after`, `--fields`, `--limit` and `--sync` are usage errors; in read-only mode, or from an agent without `GIC_ALLOW_WRITES`, `--confirm` exits 8 before it reads anything |
| `pr overlap [--repo OWNER/NAME]` (also `:overlap`, a built-in alias, and `O` in the list) | Opens the overlap view: one block per group, its repo, base branch and how many files its PRs change in common; under it each PR with its conflict mark (`↯` GitHub says it conflicts with the base, `?` GitHub still checks or gic did not read it, blank: no conflict with the base), number, title, author and age; then the shared files (as many as fit, and how many more). Last, "Not known": each PR whose files are not known, and why (`not read yet`, `100 of 412 files read`, `base not known`). The header counts groups, PRs that overlap and PRs not known, and says why the last file read of a section failed. Only the cache: it reads itself again after each sync, on Back to it, and on `r`; its age is that of the oldest PR row it groups. Enter opens the chosen PR (which reads all its files when they are not known), `o` its files on GitHub | Records: open PRs in my sections (and `next`'s searches) that change the same files, from the cache. Only PRs of one repo and base branch overlap. A `group` is a set of PRs and the paths every one of them changes (`repo`, `base`, `prs` newest first, each with `mergeable` for its own head against the base and its head's `ci`, `ci_unknown`, `ci_at_ms` and `ci_runs` as in `pr list` (from the row the map reads, no new read; CI not read is `unknown`), `paths`); a PR can be in several groups. A PR whose file list is not read for its head and base, is cut (more files than gic read: `listed` of `total`), or whose base is not known gets a `not_known` record (`why`: `not_read`, `cut`, `no_base`): it may overlap, gic cannot tell. `meta` counts `prs`, `repos`, `overlapping` and `not_known`, gives the oldest list's time (`files_read_at_ms`) and `problems` (why a section's last file read failed). `--repo` keeps one repo: a name that is not `owner/name` is `usage` (2), a repo not in the cache `not_found` (4). `--sync`, `--after`, `--fields` and `--limit` are usage errors: run `gic sync` first. Human output: one line per group, then the PRs not known and a footer |
| `pr status <PR> [--sync]` | Opens the PR; its Merge line says why it waits | Records: why the PR waits, from the stored detail (`--sync` reads it from the host first); see "Agents" below |
| `pr threads <PR> [--unresolved] [--after CURSOR] [--max-bytes N] [--sync]` | Opens the PR, whose view lists its threads | Records: the PR's review threads from the cache; `--sync` reads the PR's detail from GitHub first, once (1 point, and 1 for each 100 threads after the first 100: up to 1,000 threads, and no page after threads that hold 2,500 comments). Each `thread`: its ID (`PRRT_…`, what resolving it needs), path and lines, `resolved`, `outdated`, `viewer_can_resolve`, `viewer_can_unresolve` (GitHub gives one permission for each direction; a resolved thread says `viewer_can_resolve: false`), the last 8 lines of its diff (`hunk`), `hidden_chars` (the hidden characters of those lines, the ones a text the user sends would be refused for, such as variation-selector runs, Tags, bidi and zero-width characters, plus spaces other than U+0020; not an emoji sequence, a joiner in a word, a subdivision flag or a byte-order mark at the start of a file's first line; it also counts a part the 2 KB cut drops when `hunk_truncated`; not 0 means the code holds text a reader of the page does not see), and its comments with author, `author_kind`, `association` (the author's tie to the repo, verbatim), when it was written (`created_at_ms`) and when GitHub sent it with its review (`published_at_ms`: `null` when not known; human output ages a comment from it, else from when it was written), body and `code_hidden_chars` (the hidden characters cleaning took out of the body's code blocks, ```suggestion blocks too, which GitHub's "Commit suggestion" commits as they are). Pending comments (the viewer's unsent review) are left out. Bodies are host text: cleaned line by line, cut at 4 KB (`body_truncated`), and `hidden_markup: true` when they hold text a reader of the page does not see (as `pr show`). Threads come in the order GitHub sent their newest comment (`publishedAt`, else `createdAt`, the later of the two; then the comment ID), and each thread's comments in that order too, inside `--max-bytes` (default 32768, at least 8192); `end.more` and `end.next` page on with `--after`, and a later call with the last `next` gives only threads with a comment sent after it. A comment drafted in a review before the cursor and sent after it is new (GitHub's comment IDs grow in draft order). The cursor is `t2.<sent ms>.<id>`; a `t1.<id>` cursor given in older builds still works, by comment ID, and the next one is a `t2`. A thread bigger than the budget still prints, with its newest comments (`comments_left_out`). Without a stored detail: `not_found` (4) with the hint to pass `--sync`. `--fields` and `--limit` are usage errors; records in `skills/gic/references/records.md` |
| `xray pr <PR> [--limit N] [--after CURSOR] [--sync]` | Opens the PR's x-ray (also `T` in the PR view, and on every row that names a PR): one row per commit, oldest first (its place, short oid, headline, author, age, `+`/`−` lines and file count, `?` when GitHub does not count them), then one row per commit that threads name and that is no longer in the PR ("no longer in the PR"), then one row per reason a thread's commit is not known. Each row counts its threads: `◉ 2 open`, or `✓ 3` when every one is resolved. `l` unfolds a row, `h` folds it (on a thread, its file); Enter unfolds a folded row and folds an open one. A commit's first unfold reads its files from GitHub (REST, up to 10 pages of 300 files, kept for good); its files show with their change and size ("no count from GitHub" for a binary, a diff GitHub does not show, or a rename or a copy GitHub sends no patch for, never `+0 −0`), then the paths only its threads name ("not changed in this commit", or "not in the first N files" when GitHub cut the list at 3,000), each with its threads. Enter on a file opens the PR's diff at that file ("the file is not in the PR's diff" when a later commit undid its change); on a thread, at its line with the thread open and chosen. `o` opens the commit under the cursor on GitHub (also one that left the PR), else the PR's Commits tab; `r` ("sync") reads the commits and the PR again from GitHub. The header counts commits and threads and says when the commits were read, and when they are for an older head or base than the PR's ("for an older base" after a retarget with no push); the session then reads them again. A list read after the PR's detail for another base names the newer base: the header says "for a newer base than the PR's detail", nothing is read again, and the detail's next read tells. Before the PR's detail is stored it says "threads not read" ("reading threads…" while it is read), never 0 threads. "Updating" shows only while this PR's own reads run. Its age is that of the PR's detail when the commits are for the head and base that detail saw, else the older of the detail and the commits; with no detail it has no age ("threads not read"). Versions: the commits sit under one row per version, oldest first: `v3 de5cbc7 force push · quietpigeon · 2d ago · 1 commit · my review · new · commit CI ✓ · ann approved`, with the version's open threads at the right. In the TUI each numbered version after the first says, after "my review" and "new", what changed since the numbered version before it, from their stored compare only: `+17 −8 since v2` (one merge base; `, 1 file not counted` when some have no count; `no file changed since v2`), `rebase only` (a new base and no change of the PR's own), `3 files changed since v8, new base`, `size since v2 not known` (lines still to count, a list GitHub cut, a head in the base), or `not compared with v2`. A compare made while the tree is open shows at once. The TUI opens with the cursor on the version I last reviewed, else on the newest, at the top of the screen when the rows after it fill it; a new read keeps the cursor on its row. Only push facts set a boundary (a force push from the PR's timeline, a stored push of a branch in the PR's repo, the head); listed commits no numbered version holds form a group `after v3 · 7 commits · push boundaries not known`. A group with no version before it reads `7 commits · push boundaries not known`. A version GitHub no longer lists says "replaced" (or "collected"). In the TUI it starts folded, as one row, with its head's headline last, after the push facts, so a narrow row cuts the headline first (`v1 9999999 replaced · commit CI ◉ pending (replaced) · Lock the session`); unfolded, it says "head no longer in the PR (replaced by a force push)" or "commits not available from GitHub (collected after a force push)", with the threads written on its head. The CLI prints the headline first. In the TUI each base change from the PR's timeline is one row between the versions, at its time: before the first version pushed after it, else after the last version: `── base changed from main to hook-impl · 2h ago ──`, with the branch names GitHub gave (cleaned, as other host text) and its age. Long names share the row, each cut in the middle, so both names and the age show. A base change GitHub made itself when the base branch merged says `base changed automatically from hook-impl to main`. A base change stored before Git Console read the names says only `base changed · 2h ago`, never a name made up; the next read of the commits stores them. Under each base change, one line says which commits left the PR with it: `3c85595 left with the base change: now in hook-impl` (at most three short oids, then `+N`, and the new base's name when GitHub gave it), `no commit left with the base change`, or `commits that left with the base change: not known`. Git Console knows them only from two whole reads of the commits under one head, one on the branch the base change left and one on the branch it went to, with that base change the only new event between them (cache rule 82); a base change before Git Console's first read of the PR is not known. They are the difference between the two reads, so a commit the new base took in after the base change also counts; it is in the new base, so the line stays true. Enter on either line opens nothing (its cell stays, blank), `o` opens the PR's page, and `/` leaves them out. The records and the human output hold no base change. "commit CI" is the head commit's own rollup, which does not count workflows that wait for approval ("no commit CI known" when GitHub has none; "pending (replaced)" for a replaced head). "new": the version holds commits pushed after my latest review; "may be new" when that cannot be told. `l`/`h`/Enter fold a version too; `o` on a numbered version opens its head. Commits stored before Git Console read versions show flat, with "versions not read · r reads them"; reviews on commits no version holds are counted in the header. Compare (part 2; also `:xray compare`, and `xray compare` in the shell, below): `c` on a version opens a picker of the other versions whose head is known (`j`/`k`, Enter compares, `esc`/`q` close); it starts on my reviewed version when that is older, else on the version before; from my reviewed version, or from the first, it starts on the newest. Enter opens "Versions compared" for the older and the newer head (`v2..v3 · same base`, `new base` or `base not known` in its header): the files that differ, by path, each with its change letter, its line counts or why there are none, and its open threads (`◉ 2 open, 1 on v3`: written on a version after the older one up to the newer). One merge base and a plain push: GitHub's compare and counts (at most 300 files; "no count from GitHub" for a binary or a diff GitHub does not show). One merge base and a rewritten history (amend, squash): the two trees, and Git Console counts each file's lines from its blobs in the background ("counting…", "binary", "too large to count", "not UTF-8 text" (GitHub sends text in another encoding changed); "too slow to count" for this run; "not counted: budget reached" past 20 MB of blobs, and the header says "reopen to continue"). The header sums the counts ("(counted by Git Console)" when Git Console counted them) and says how many paths have none ("2 not counted"). Two merge bases (a rebase or a merge of the base): never counts between the two heads, which would mix in the base's lines. The PR's files are those whose own change differs between the two versions: GitHub's compare of each version's merge base and its head (page 1, renames included; each read once a session) lists each version's own change, also for a file both heads hold the same (part of the PR went into the new base: it only moved with the new base and folds, below; `?` when the tree walk stopped first, which stays with the PR's files). Entries pair by path and by rename: a file one version renames reads `old › new`, never "+0 −0" at its old path. When GitHub sends no patch for either version (a binary, a diff too large) and the blobs differ, the row shows GitHub's counts and "not known if it changed: no patch from GitHub". Each shows the size of the PR's own change at each version, as GitHub counts it: `+1 −1 (was +3 −3)`, the newer head against its merge base, then the older head against its own ("no count from GitHub" for a binary or a diff GitHub does not show; "the PR no longer changes it (was +4 −0)" when the newer version does not change the file). A file both versions change the same way folds with the base's files. So does a file whose two own changes add and remove the same lines in the same order, and differ only in context that the new base changed, when the older version's own change merged onto the new base gives the newer head's file exactly (the rule of Gerrit's trivial rebase; `git range-diff` calls such a pair changed): Git Console reads the file's blobs at the four commits (the first 8 such files, in one query) and merges them three ways from the older merge base. Two edits that overlap or touch must be the same edit, else it is a conflict. A conflict, a merge that does not give the newer head's file, a blob that is not whole UTF-8 text, a merge longer than 1 s, and a file past the first 8 stay the PR's: a change of the author's never folds. The header sums them and says how many files the sums hold ("+6 −5 (was +40 −40) the PR's own change to 5 of 6 files · 1 not counted"). When every path is listed, both own changes are whole and no file is the PR's, it says "rebase only: no change of the PR's own" instead. GitHub lists at most 300 files of a change: then the header says "no total: GitHub lists at most 300 files of a version's own change" and a file the list may leave out reads "not counted: GitHub's list was cut". A compare stored before Git Console read the own changes says "no total: the PR's own change was not read; r compares again". The PR's files come first. Then the files that only moved with the new base fold into one row (`156 files only moved with the new base · l show`; unfolded, `= same file at both heads · h hide`, and each shows its two sizes; Enter opens its patch of patches), then the files only the new base changed (`42 paths changed only by the new base · l show`; a directory only the base changed is one row; `h` hides). `l` and `h` act on the fold under the cursor, else on the first; a submodule or a path that changed kind says "base not checked" and stays with the PR's files. A head in the base (a merged PR): "base not known", nothing folds. At 300 paths the header says "first 300 paths; more not listed". Enter on a file (part 3) opens the line diff between the two versions in the diff view, at that file: one diff that holds every file the view lists open, in its order (the PR's files, and the files that only moved with the new base while their fold is open; never the base's own), with `}`/`{` between files, the files pane (`t`) and `/`. The chosen file is read first, for the user, and shows at once; the others are read after it in the background, the files after it first, and say "Reading this file…" until they come; their blobs come in one GitHub query for about 10 files (20 blobs), and blobs the cache holds are not read again; when the user moves to a file not read yet (`}`/`{`, the files pane), the query in flight ends, then that file is read next, for the user, then the files after it, then those before it; the header says "3 of 157 files read…" meanwhile, and the large header's file count says how many are read (never a sum that holds an unread file as 0). The view keeps the file and line on top as files come. The own changes a kind of compare needs are read once for all files. No read starts past 20 MB of blob text from GitHub, as counting does: each file it did not reach says so, the header says "budget reached: r reads on", and `r` reads again from the file in view. A host failure stops the read: the header says why, and each file left says "not read: … · r tries again". When a query for several files fails, the files read stay and the rest are read file by file, each with its own rules. Esc goes back to the compare with the cursor on the file the diff showed. The header gives the facts of the file in view. One merge base: crumb `compare v2..v3 › diff` (`#4812 diff v2..v3` when the compare is not shown), header `v2..v3 · +17 −8 · 9428c2a..de5cbc7 · same base`. After a plain push it shows GitHub's patch of the file and its counts (the numbers of the compare's row), and reads only the newer blob, for syntax colour and the lines around the hunks; a file GitHub sends no patch for is diffed from both blobs. After an amend or a squash Git Console reads both blobs (the stored ones from the cache, the rest in one query) and diffs them with `similar` (Myers, then runs placed as `git diff` places them), with 3 lines of context; its counts are the ones the compare shows for the file, and on large edits they can differ from `git diff`. The lines show at once, their syntax colour after. A file with no lines says why: "binary file", "too large to diff" (GitHub sends text up to about 512 KB), "too slow to diff (more than 3 s)", "not UTF-8 text" (GitHub sends such text changed), "submodule: no text", "no line differs between the two versions", or "the files differ only in bytes GitHub does not send as text"; a blob GitHub does not have fails with "not found". That diff has no threads, no Viewed marks and no writes; `r` reads it again from the file in view, `o` opens the two-dot compare. After a rebase (two merge bases) it shows the PR's own change at each version as a patch of patches, as `git range-diff` does: header `v1..v2 · own change +1 −1 (was +3 −3) · + new, - dropped · 04b3929..831b934 · base moved`. It diffs GitHub's two patches of the file (the counts are the compare's). Each line's mark says whether the newer change keeps it (blank), adds it (`+`, in reverse video) or drops it (`-`); its text starts with its patch's own mark (`+`, `-`, blank, or `@@` and GitHub's section text where a hunk of that patch starts) in that mark's colour. The older version's line numbers show on the left, the newer's on the right: a removed line's number at its merge base, any other line's at its head. Three lines around each place where the two changes differ; the rest fold into the hunk rows, which always say what they hold ("@@ 2 lines kept in both changes @@", or "@@ from the start of both changes @@" where the first place starts both patches), and a last row. A context line the base changed near the PR's lines shows as dropped and new, marked as context inside; counts never hold it. A file whose two changes are the same says so, with its counts; a version GitHub sends no patch for says which (also when GitHub counts it: a diff too large to show), keeps GitHub's counts, and the header then leaves out the marks' legend. Syntax colour comes after, from the file's blobs at the four commits (stored ones from the cache, the rest in one query); a blob GitHub does not give, or one that does not hold a patch's line, leaves the lines plain; a failed read (a rate limit) leaves them plain and says "no syntax colour: …" in the header. It has no lines around its hunks (`e`, `E`). A file only the new base changed (between the two versions) says that the PR's own change to it is the same in both versions; a path whose base was not checked, and a head in the base ("base not known"), say there is no line diff; on a directory, that it has no line diff. Nothing of it is stored. `o` opens GitHub's two-dot compare of the two heads; `r` compares again from GitHub. A compare is stored (two commits never change); the view's age is that of the threads | Records: the PR's commits from the cache; `--sync` reads the PR's detail (1 point) and its commits (1 point per 100) from GitHub first. One `commit` per commit, oldest first (`position` from 1): `oid`, `headline`, `author` (the GitHub login, as in the other commands; `null`: GitHub links no account; it was the git name in older builds), `author_login` (the same as `author`), `author_name` (the git name), `authored_at_ms`, `committed_at_ms`, `additions`, `deletions`, `files` (`"unknown"` when GitHub does not count them), `threads`, `open_threads` and `thread_ids` (`PRRT_…`). A thread goes under the commit its first comment was written on (`originalCommit`). One `gone` record per commit that threads name and that is not in the PR any more (a force push), with its `oid`; only when the list is whole and for the PR's stored head and base. One `not_known` record per reason a thread's commit is not known: `why` is `not_read` (stored before Git Console read thread commits; `--sync` tells), `no_commit` (GitHub names none) `beyond_list` (GitHub lists at most 250 commits and cut the list) or `old_list` (the commits were read for another head or base than the PR's stored one, or the PR's head is not known: a commit pushed or retargeted in since may be the thread's; `--sync` tells). `meta` gives `pr_id`, `commits_read_at_ms`, `commits_head`, `commits_current` (whether the list is for the PR's stored head and base: a retarget changes the list under the same head; of two bases, the one read later counts; a base stored before Git Console read it is judged by the head alone; `"unknown"` when no head is stored), `commits_total`, `commits_listed`, `commits_complete`, `commits_left` (listed commits after this page), and `threads_total`, `threads_stored`, `threads_complete` (the detail stores at most 1,000), `open_threads`. A commit's files are not printed (the TUI reads them). Versions: one `version` record before the commits of each version, oldest first: `number` (counts only the versions push facts name; `null` for a group whose push boundaries are not known, with `after`), `how`, `head`, `headline`, `pushed_at_ms`, `pusher`, `replaced`, `commits` (`listed`, `not_listed`, `collected`), `listed_commits`, `first_position`, `last_position`, `ci` (or `"unknown"`), `reviews` (`author`, `state`, `submitted_at_ms`, `commit`), `reviews_complete`, `new_since_my_review` (or `"unknown"`), `my_review`. Each `commit` gains `version` and `ci`; `meta` gains `versions_read_at_ms` (`null`: commits stored before Git Console read versions, no `version` records; `--sync` reads them), `push_boundaries` (`known`, `partly_known`, `not_known`), `force_pushes` and `unplaced_reviews`. The versions come with the commit list read, in the same query (1 point). Pages: `--limit N` (1 to 250) prints at most N commits; `end.more` and `end.next` page on with `--after`, which goes on after the last position printed. `version` records do not count: each comes on the page with its first commit, and one with no listed commits before the next version that has some, or on the last page. The cursor names the last commit printed, the head and when the threads were read: after a push, a new base that adds commits at the start, or a new read of the threads, it is `cursor_gone` (7), so pages never repeat or skip. Only the last page holds the `gone` and `not_known` records. Human output prints each version as a line before its commits, in the TUI's words, and "versions not read: run with --sync" for commits stored before; it counts threads as `3 threads, 2 open (first 3 of 5)` when the detail stores only some, says "threads not read" without a stored detail, and names the `--after` of the next page. Without a stored detail or commit list: `not_found` (4) with the hint to pass `--sync`; a rate limit (5) or another failure of `--sync` keeps the stored commits. `--fields` is a usage error; records in `skills/gic/references/records.md` |
| `xray compare <PR> <A> <B> [--all] [--limit N] [--after CURSOR] [--sync]` | Opens the PR's x-ray, as `xray pr`, and when its read of the commits ends, "Versions compared" for the two versions over it, the same view as `c` on a version and Enter: Back goes to the tree. `A` and `B` as in the shell; the older comes first. A left-out `<PR>` is the selected one (`:xray compare v2 v3`). A head no version has opens the compare by short oids, with no thread places. A version the PR does not have, or one whose head GitHub collected, says why over the tree. `--all` says to run it in a shell: `l` shows the folded files | Records: two versions of the PR compared, from the cache. `A` and `B` are each `vN` (the numbers `xray pr` prints) or a head commit's oid: whole (40 or 64 hex; any commit, also one no stored version has) or its first 7 or more hex characters (the head of exactly one stored version). A number names a version as Git Console stored the versions: a sync that learns of a new push can number them again, so `meta` always gives both head oids (`a_head`, `b_head`), and the same command with those repeats the exact compare. The older version comes first (by the versions' order; as given when one is no version). `--sync` reads the PR's detail and commits first (as `xray pr --sync`: 1 point, 1 per 100 commits), then the compare when it is not stored, or was stored before Git Console read each version's own change (1 GraphQL query and 1 to 3 REST compares, as `r` in the view), then counts the lines of an amended or squashed history from the blobs (one query per 5 files, at most 20 MB of blob text a run; a file slower than 1 s to diff is left for a later run). A stored rate limit sends nothing (exit 5); a rate limit met is stored for every process; a failed read keeps what is stored. `meta`: `pr_id`, `a_head`, `b_head`, `a_version`, `b_version` (`null`: no numbered version), `versions_read_at_ms`, `compared_at_ms` (when GitHub was read; a compare of two commits never changes), `how` (`pushed`, `rewritten`, `new_base`, `base_not_known`), `base_oid`, `a_merge_base`, `b_merge_base`, `rebase_only`, `complete` (`false`: GitHub or the tree walk stopped at 300 paths), `own_complete`, `totals` (`additions`, `deletions`, `not_counted`, and after a new base `was`: the PR's own change at the older version) or `null` with `no_totals` (`base_not_known`, `own_not_read`, `own_list_cut`, `to_count`, `not_known`), `pr_files`, `moved_files` (files both heads hold the same: they only moved with the new base), `base_files` (files only the new base changed; a directory counts once), `to_count` (files Git Console counts and has not counted: `--sync` counts them), `files_listed`, `files_left`. One `file` record for each file the PR changed, by path: `group` (`pr`), `path`, `previous_path`, `status`, `change` (the TUI's letter), `dir`, and `additions` and `deletions` between the two heads (one merge base), or `own_now` and `own_was` (after a new base: each version's own change, its head against its merge base; the base's lines are never counted), or `not_counted` with why (`directory`, `to_count`, `base_not_known`, `base_not_checked`, `own_list_cut`, `own_not_read`, `binary`, `too_large`, `not_text`, `not_given`, `not_utf8`, `not_known`), and `changed_by_pr` (`"unknown"` when GitHub sent no patch to tell, or a head is in the base). `--all` lists the moved files (`group` `moved`, `change` `=`, with their two own sizes) and the base's (`group` `base`) after the PR's; without it only `meta` counts them. `--limit N` (1 to 300) prints at most N files; `end.next` goes to `--after`. The cursor names both heads, the compare's read time and `--all`: another compare's cursor, or `--all` on one page only, is `usage` (2); after the compare is read again it is `cursor_gone` (7). Paths are host text (`meta.untrusted_fields`). Human output: the range and how the versions relate, a line per file in the TUI's words, the folded counts with "--all lists them", and both whole head oids. Errors: a bad version, the same head twice, `--fields` and a limit out of range are `usage` (2), before any read; no stored detail or compare, a version number or short oid no stored version has, or no stored versions for one: `not_found` (4) with the hint to pass `--sync` (after `--sync`, a version GitHub does not have is `not_found` without it); a version whose head GitHub collected (a force push): `not_found` (4) |
| `xray path <OWNER/NAME> <PATH> [--since WHEN] [--sync]` | Opens one view of the path (also `T` on a file in the diff, on a file or thread in the PR's x-ray, and on a file in "Versions compared"), in five foldable sections, each heading with its state and age: "Open PRs on it" (`2 of 14 open PRs in your sections and :next's searches, 1 not known`; a PR whose cut file list names the path touches it; each PR with its conflict mark, CI, review decision, author and age; a PR whose files Git Console does not know says why and "may touch it"), "Merged PRs on it" (`7 · last 30d`; each with CI on the default branch, its release or "not released", and "reverted" from the landed feed, else "CI not known"; "N PRs with more than 100 files may touch it too"), "Owners" (`.github/CODEOWNERS:3  pkg/cmd/codespace/  owners: @cli/codespaces`, or "no owner", or why it is unknown; only a path read as a file on the default branch gets a rule; a folder gets each rule that can decide the owners of a file in it, by line, pattern and owners: the rule that matches every file first, then the later ones in the file's order, since the last match wins; the first 5, then `N more rules: enter shows them`, and `/` searches them all), "Recent hands" (each person who wrote or reviewed those PRs, `(bot)` when GitHub types the account as a bot, with PR numbers, states and ages, newest first; no counts or ranking) and "Files that change with it" (`7 of 9  path`). A section not read says "not read: r reads it"; one whole only from a later time says "not whole"; never "none" for what was not read. The header says what the path is on the default branch (a file, a folder, or "not on main now: deleted or renamed?") and that renames are not followed. Enter on a heading folds it, on an open PR opens it, on a merged PR finds and opens it, on a file that changes with it opens that file's view; `{`/`}` move between sections; `r` ("sync") reads from GitHub; `o` opens the PR under the cursor. The cursor stays on the PR or file it was on when a read adds rows. Opening reads from GitHub in the user lane when the path was never read, its kind was not read, its data is older than an hour, or the window starts later than asked | Records: from the cache; `--sync` reads GitHub first: the repo, its default branch, what the path is there and its CODEOWNERS file (1 point, about 0.65 s), then the PRs merged into the default branch in the window that the cache does not hold yet, newest first, each with its first 100 files and each reviewer's last review (1 point and about 3 s per 50 PRs, at most 20 pages; a range of more than 4 pages is read in even parts, each stored on its own: the next `--sync` goes on from there). A path matches a file that is the path or under it. `--since` (12h, 30d, 2w; 1 hour to 90 days; default 30d) is by merge time. `meta`: `repo`, `path`, `since_ms`, `from_ms`, `path_kind` (`file`, `folder`, `missing`, `other`, or `"unknown"` when not read for this path), `path_kind_read_at_ms`, `branch`, `renames_followed` (always `false`). Then per section a `section` record (`name`: `open_prs`, `merged_prs`, `owners`, `recent_hands`, `co_change`; `state`: `complete`, `partial`, `cut`, `unknown` or `not_read`; `read_at_ms`, `why`, `sync_needed`, `rows`, and the section's counts) and its rows: `open_pr` (`id`, `number`, `title`, `author`, `author_kind`, `draft`, `ci`, `review`, `mergeable` as in `pr list`, `paths`, `files_read_at_ms`, `updated_at_ms`) and `open_not_known` (`why`: `not_read`, `cut`, `no_base`; `listed`, `total`); `merged_pr` (`pr`, `number`, `title`, `author`, `author_kind`, `merged_at_ms`, `merge_oid`, `paths`, `files_listed`, `files_total`, `landed`, and `ci_on_branch`, `release`, `reverts`, `reverted_by` as in `landed`, all `"unknown"` when `landed` is false, and `reverts_also` as in `landed`, `[]` when `landed` is false); one `owners` (`verdict`: `rule`, `no_rule`, `no_file`, `file_errors`, `errors_not_read`, `lines_not_read`, `unreadable`, `folder`, `not_a_file`, `not_read` (also when the path's kind was not read for this path); `file`, `line`, `pattern`, `owners`, `lines`, `why`); `hand` (`login`, `kind`, `wrote` with `number` and `merged_at_ms`, `reviewed` with `number`, `state` and `at_ms`, `last_at_ms`); `co_change` (`path`, `count`, `of`, `prs`), from PRs with at most 50 files, from 3 PRs on, at most 200 rows. The open PRs are those of your sections and `next`'s searches only. Without a stored path: every section `not_read`; without any cache: `not_found` (4). A rate limit (5) or another failure of `--sync` keeps what is stored. `--after`, `--fields` and `--limit` are usage errors; records in `skills/gic/references/records.md` |
| `shipped [--since 7d\|30d\|90d] [--repo OWNER/NAME] [--head-prefix PREFIX] [--label NAME] [--public] [--format md \| --receipt] [--sync]` | Opens the Shipped tab of `:next` (founder 2026-12-05): `--since` chooses its window, and the tab reads that census; `--format`, `--receipt`, `--public`, `--repo`, `--head-prefix` and `--label` say to run it in a shell (the tab filters with `/`) | Records (`docs/specs/follow.md` section 5): my PRs of the window (default 30d, up to now). From the cache; `--sync` reads GitHub first: four searches for my PRs, `merged`, `closed` (without a merge) and `created` in the window, and `open_before` (still open, opened before the window), 100 a page, about 1 point and 1.5 s a page, with state, times, branches, merge commit, repo and URL only; a slice that holds more than the 1,000 rows a search lists is read in halves. The census is stored whole: a failed `--sync` (a rate limit (5), a host error (1)) keeps the stored one. `meta`: `census_read_at_ms` (how old every count is), `since_days`, `from_ms`, `to_ms` (both ends included), `filter` (`repo`, `head_prefix`, `label`, each `null` when not given, and `not_known`: PRs the filter cannot decide, in no count), `reach` (`token`: `classic` when GitHub named scopes, else `unknown`: a fine-grained token, a GitHub App's user token and a classic token with no scope all send none; `scopes`; `private_repos`: the `repo` scope, `"unknown"` with no scopes) and `searches`: per search `complete` (the rows read equal GitHub's count and none is hidden from the token), `read`, `total` (GitHub's count) and `hidden`. Complete means complete for what this token can see: GitHub leaves the repos a token cannot reach (a fine-grained token's other repos, private repos without the `repo` scope, an organization that blocks the app) out of the rows and out of its count, and Git Console cannot count them. Then one `count` record per word, in this order: `opened`, `merged`, `released`, `reverted`, `revert_not_known`, `not_seen_in_release`, `merged_elsewhere`, `release_not_known`, `closed`, `open`, `waiting_on_you`, `waiting_not_known`, `open_before`, `waiting_on_you_before`, `waiting_not_known_before`, `prereleased` (last, as a word added later); each with `count`, `complete` (its search is complete and the filter left none of that search's rows out as not known; else the count is a floor; `end.complete`: every count complete) and `prs` (each PR's URL). `merged` is the sum of `released` (a stable release holds it; in a repo that has only ever published prereleases, its prerelease does, and the md says `(pre)` after its tag), `prereleased` (a prerelease holds it, no stable release yet; never in a repo of prereleases only), `not_seen_in_release` (no release holds it, or the repo makes none), `merged_elsewhere` and `release_not_known`; `reverted` and `revert_not_known` are of the merged ones. A merged PR's release, revert and CI on main come from Landed, for repos in my world; `--sync` also reads my PRs (`:next`'s searches, with their details) and my world's landings, as `ci --sync` does, so the standings rest on fresh facts; Landed facts older than their limit (20 minutes) make "not seen in a release" and `prereleased` `release_not_known` (a release can have come since); for another repo, or a landing that does not place its release (a failing CI on main does not hide that), they are `release_not_known`, never a guess. It follows the standing, so a landing with no release yet whose revert is not known counts there too: it under-claims, never over-claims. `open` is a PR opened in the window and still open; `open_before` one still open that was opened before it, so that what waits covers all my open PRs. An open PR waits on me (`waiting_on_you`, `waiting_on_you_before`) when its standing is off for failing checks, changes requested, a conflict or a removal from the merge queue; with no stored row or detail, or facts older than their limit, it is `waiting_not_known` (`waiting_not_known_before`). A draft never waits on me: its author marked it not ready. Then one `pr` record per PR, newest opened first: `id`, `url` (stable: a cost tool joins its own data on it; built from the account's host, the repo and the number, never the host's own link, as are the URLs in `prs`), `repo`, `number`, `state`, `draft`, `created_at_ms`, `merged_at_ms`, `closed_at_ms`, `head_ref`, `base_ref`, `merge_commit`, `labels`, `labels_whole`, `standing` (as in `pr status`; a PR closed without a merge has stage `closed`, or the stage of its landing when a push landed it; `"unknown"` for an open PR Git Console holds no row of, with `standing_unknown: "not_held"`, else `null`) and `counts` (the words it is in). No titles. `--repo` (any case), `--head-prefix` (the head branch's start; a PR with no head branch name is not known to match) and `--label` (any case; a PR whose labels were not read whole, a hidden label or more than 100, is not known to lack it) choose rows; a row the filter cannot decide is in no count and `meta.filter.not_known` counts it; and the counts follow them; Git Console never guesses who typed the code and never estimates cost. `--public` leaves out PRs of private repos from every count and record (`meta.filter.public`). Text to share (doc 72 section 2: counts, no titles), printed whatever the terminal, and refused with `--json` and `--ndjson` (2): `--format md` prints `## 17 to 24 November (UTC+1)` (local dates, the end's UTC offset), `Read 24 November 14:05` (when the census was read, local) with ` · public repos only`, ` · repo owner/name`, ` · head prefix codex/`, ` · label agent` for the filters given, the counts line `12 opened, 9 merged, 7 released, 0 reverted, 3 closed, 3 open (1 on me)` ("open" and "on me" count my open PRs of the window and those from before it, with `, 2 not known` when some are), a line of the counts not known or apart (`1 in a prerelease, no stable yet · 2 not seen in a release · 1 release not known · 1 revert not known · 1 merged into another branch`, each only when not 0), then the sections **Released** (`` - owner/repo `v2.4.0`: <url>, <url> ``; a link is built from the account's host, the repo and the number, never the host's own, and ends in ` (reverted)` or ` (revert not known)` when so; repo and label names are escaped for Markdown, and a release name is a code span, so it makes no link, not even GFM's `www.` autolink), **In a prerelease, no stable yet** (`` - owner/repo `v2.4.0-rc.1` (pre): <url> ``), **Merged, not released**, **Release not known** (`- owner/repo: <url>`) and **Waits** (`- on me: 2 failing checks, 1 conflict`, each PR as `- <url>: failing checks`, and `- not known: <url>`); no titles; a section with no PR is left out. `--receipt` prints a box with the window's dates, `read 24 November 14:05`, the filters when given, `N days, M repos`, the counts opened, merged, released, reverted and open with bars, and `in K releases`; no titles and no links. In both, a count that is a floor ends in `+` (its search is not complete, the filter could not decide a row of it, or for released and reverted a merged PR whose release or revert is not known), and a count of a search not read is `?`, never 0 (the receipt then ends with `? not known`). Without a census of that window: `not_found` (4), with `--sync` as the next step. Human output: the counts in one line (`+` after a count that is a floor), each PR's URL with its words, a line per incomplete search (`merged: 312 of 340 read`), and the age. `--after`, `--fields` and `--limit` are usage errors |
| `status [--line]` | Says to run it in a shell: `gic status --line` | One line for tmux, herdr or a statusline (`docs/specs/follow.md` section 5), from the cache only: it never reads GitHub, and takes no `--sync`. `2 off track · 6+ wait on you · 4 not released · 3m ago`: what I follow that is off track (the Following tab's count: followed, not muted, a fact says it is off; the follow file as the TUI reads it), my open PRs that wait on me (`shipped`'s `waiting_on_you` and `waiting_on_you_before`), my merged PRs no release holds (`shipped`'s `not_seen_in_release`), then the age of the oldest part, always (founder, 2026-12-05): the oldest read from the host that a count rests on (each followed row's facts, old ones too, and `next`'s search for my PRs; the census's read), never the time of the cache read; `age not known` when a part with a count has no such time. The census is the one `gic shipped --sync` or the Shipped tab stored, whatever its window. Marks as `--receipt`'s: `?` is not known (no census is stored; for off track: no change is chosen and `next`'s search for my PRs never read), never 0; `6+` is a floor, at least 6 (a search did not read every row, some rows' track, wait or release is not known, the follow file could not be read, or the limit of what is followed held some out). `--line` prints only the line, also when stdout is not a terminal; `--line` with `--json` or `--ndjson` is a usage error (2), and so are `--sync` and the paging flags. Without `--line`: records: `meta` (`census_days` and `census_read_at_ms`, `null` with no census; `follows_error`: why the follow file could not be read, with no path, `null` when it was read or is missing), one `part` record per part in this order, `off_track`, `waiting_on_you`, `not_released` (`count` or `unknown` with `count_unknown`: `not_read` for `off_track`, `no_census` for the others; `complete`; `floor`: why it is a floor, `follow_file`, `held_out`, `search`, `not_known`; `as_of_ms`: the oldest read it rests on), then `end` (`as_of_ms` of the oldest part, and the `line`). Human output: the line, then why each part is `?` or a floor, and the census's window and age. No cache: `not_found` (4), nothing on stdout; a cache with no census is no error (exit 0, `?` parts) |
| `sync [--full [--repo R]]` | Syncs the section on screen now, like `r`; `--full` (or `:resync`) resyncs my world, and the activity and landed views say when it failed | Syncs every section, what `next` reads, then my world, once; `--full` also resyncs; records per part; see "Agents" below. A rate limit (5) or a refused token (3) stops the run: what was not tried says `not synced: …` with that code. A rate limit holds every section in the cache, also for the TUI and other runs; while it holds, `sync` sends nothing for a held section and exits 5. A rate limit that my world's sync or a resync met is stored too and holds the sections, my world and `--full` the same way. A backoff after another failure does not hold a command |
| `demo` | Says that it runs in a shell | Opens the TUI on demo data, with no token (see "`gic demo`" below) |
| `completions <SHELL>` | Says that it runs in a shell | Prints a shell completion script (see "`gic completions`" below) |
| `doctor [--online] [--full] [--verify]` | Opens the doctor view, a top-level view as `:next`; each `:doctor` runs again: the shell's report, run on a worker, with each check's status word in colour and how old the run is. `r` runs it again; `y` copies the report's text, which holds the login and local paths, never a token (the view says so). `--online` costs one GraphQL call per token; `--verify` about 3 points, plus 1 per 50 merged PRs per repo of the landed sample | see below |
| `activity [--repo R] [--actor LOGIN] [--type T]… [--since WHEN] [--filter LINE]` | Opens the feed of my world's events (also `A`). The header says what it covers: the number of repos of my world, or `repo R`. "New since you looked" is kept per repo: each repo has one mark. Leaving the feed (Esc, another view, or quit) moves the mark of each repo the feed showed, up to the newest event stored when the feed was read. Events of that repo outside the window or past the row cap count as seen, as before. The mark never moves past an event of that repo stored after the mark that the feed hid: by `--actor`, by `--type`, or by `/`. The marks of the repos the feed did not show stay, so `--repo`, `--actor`, `--type` and a scope do not clear new events in other repos. The header says the oldest mark of the repos the feed covers ("4 new since you looked 3h ago"). Opening or refreshing the feed does not move a mark. A refresh, and `A` on the open feed, keep the marks the feed opened with. A feed that comes back after the user left it (another top-level view and `A` or `:activity` again, `-`, or Esc and `]`) reads the saved marks again, so what it marks new is true; its place, tab and filter stay. The feed, and `landed`, read again after each sync of my world, also one with no new rows (a failure, a recovery, a quiet poll), at the next poll after another Git Console synced it, and when the user comes back to the feed. Such a read is not a key press. A focused feed keeps checking every 15 seconds without keys; an unfocused terminal slows and can stop. A repo of my world that never synced makes the header say "not all repos synced yet", as in `landed`. A repo that joins my world syncs at once. On a first run, a feed read brings the world sync forward once per connect while some repos of my world were never tried. The feeds also read again when section rows change, since my world follows my sections, and after each repo of a sync: as soon as the repo's events are stored, before its landings, and after its newest page on every sync (extended 2026-10-27). An event names its PR (`#n`: a landing's PR; for a push, the PR from the pushed branch that holds the pushed commit, or else the one PR of that branch that GitHub records with the pushed commit as a head (a push to a stacked branch), as the events sync read it, or else the one cached PR whose head or commits hold the pushed commit, or else the PR of the pushed branch as the Agents section says) and how many commits a landing brought. While a repo's events do not reach back to the window's start (at most 30 days), the notes line under the title of both feeds (not the freshness in the header) says how far the read of older events is: `reading history: 3 of 7 repos (org/app from 5d ago)`, the repos that reach back that far and the one that reaches back the least far. Syncs read older events then every minute, until 30 days are complete. `T`: push, force-push, merge, branch (branch events show only when asked). `WHEN`: `30m`, `12h`, `7d` (default) or `last` (since I last looked: the events stored after the oldest mark of the repos the feed covers; each repo marks only the events after its own mark as new; with no mark, the last 7 days), at most 90 days. The columns fit the viewport. From 80 columns a `PR` column shows the whole PR's added and removed line counts in colour, or `?` when not known. These are not the size of the push. Counts require the event's head to match the PR's head when it was read (by the PR list or by the events sync), or a completed landing that maps the event tip to that PR: then they are the merged PR's, as the landed sync reads them. A push whose PR was read only at a later head shows that later size muted; its details say `PR later`: the newest size Git Console read, not a live one. The selected event's details wrap below the list, including exact PR counts and file count when known. | Records in insertion order; see "Agents" below. `last` is refused: pass `--after` |
| `issues` | Opens the issues view (also `I`, `docs/specs/issues.md`): the config's issue tabs with the Flow row, the preview, `/` and `f`. A view of the TUI only: the shell does not list it | `usage` (2): "issues is a view of the TUI: run Git Console, then press I or type :issues". The CLI's issue commands are `gic issue list\|show\|status` |
| `landed [--repo R] [--since WHEN] [--filter LINE]` | Opens what landed on my world's default branches (also `L`; the header says what it covers, as in `activity`): each commit with its PR (`#n`, `no PR` only when the host links no PR, or unknown; the tip of a landing shows the PR's title, not the merge commit's headline; with wider terminals also the author), "passed on retry" when Git Console saw a re-run of a failed run pass, its CI (pass, fail, running, waiting, pending, cancelled, no runs, unknown; `waiting`: no run runs and one waits to start, `pending`: not finished, and Git Console does not know whether it runs or waits) and the first release that holds it (a tag, `unreleased`, `no releases`, or unknown). Enter opens the commit's PR. A revert says what it reverts, and a reverted commit what reverted it. Columns fit the viewport. From 60 columns the row reserves space for the PR's added and removed line counts, in colour: the merged PR's, as the landed sync reads it, or else the cached PR's; `?` means not known yet. The selected commit's details wrap below the list: its title, author, release, exact PR counts and file count, CI duration, retries and revert links. On a red commit this area also says per red workflow what changed since it was last green. Failed workflow names stay visible when that history is not stored. The summary counts the whole window: failed CI, reverted landings, and how long CI took (median from 3 commits, p90 from 10). Under it, in a view of about 45 rows or more, the window's commits per hour: red hours marked `✗`, hours not read `⋅` (never 0), merged per 2 to 24 hours when the window is wider than the terminal. While a default branch is red now (the `:ci` board's rule), a line under it names the repo, since when, and its failing workflows. `n` and `N` go to the next and previous landing whose CI failed. Tabs above the rows are quick filters (Tab, `1`-`7`): All, Red, Reverts, Direct, Bots and Unreleased (`is:unreleased`), each with its count; the `/` filter applies on top. The seventh, Health, lists one row per check in the window: red now or not, its red streaks, how long it was red, re-runs that passed (`?` outside Actions) and the landing that last fixed it; the preview lists each streak, and Enter lists the check's landings (the All tab with `/repo:R check:NAME`). Under the summary, what waits to ship: with one repo, `Unreleased 18 commits since v2.103.3 (13d ago) · 17 in this window · oldest 12d`, the first-parent commits on the default branch above the newest release (the one placed highest on the branch, never a moving tag), and the rows read that wait when that differs (`at least 17` when the read stops at its row limit), or `not known` and why; with more repos, the repos that wait, the oldest wait first. A faint head (`── v2.103.3 · released Mon 26 Oct 20:20 ──`) marks where each release falls among the rows; the preview and the detail say how long a change waited for its GitHub Release (`1h 17m after landing`). The rules are in `docs/specs/design.md`. "New since you looked" works as in `activity`, with Landed's own marks: a landing is new when Git Console mapped it after the oldest mark of its repo, also when it landed long before; its row has the tag `new`, the header says `✦ 3 new since you looked 2h ago`, and `/is:new` keeps the new rows. Leaving Landed moves the mark of each repo it showed, never past a new landing that `/`, a tab or the Health tab hid. `WHEN`: `30m`, `12h`, `1d` (default) up to `30d`, or `last` (since I last looked: the landings mapped after the oldest mark of the repos the view covers, within 30 days; each repo marks only the landings after its own mark as new; with no mark, the last 24 hours) | A snapshot of the window as records; see "Agents" below. `last` reads the window the TUI reads |

Search commit records keep `pr` as a PR number or `null`. The additive
`pr_known` field says whether the link is known: `false` means unknown;
`true` with `pr: null` means the host confirmed no PR. The TUI shows
`? PR` for unknown links and `no PR` only for confirmed absence.

`next` includes `ready_to_merge` only when the stored review is approved,
CI is known and successful, and the merge verdict is ready. A ready verdict
alone is not sufficient. GitHub sends no review decision also where a
ruleset asks for an approval. Then "approved" means a reviewer
approved and no reviewer asked for changes, and a change request gives
`changes_requested_on_mine`. When Git Console does not know what reviewers said,
neither reason is given and the PR counts in `state_not_known`.
Approvals by bots alone are not "approved": GitHub's decision
was `APPROVED` with only a Copilot approval (kyverno/kyverno#18298), so
such a PR is not `ready_to_merge` until a person approves. With no
decision from GitHub, only people's approvals make "approved", in
`next`, the list's review glyph, `review:approved`, the review sort and
snooze alike. When Git Console does not know which approvals are by bots,
GitHub's decision, or with none every approval, counts.
Invalid `--since` text, including a Unicode suffix,
returns a usage error (2).
A rate limit or refused token during waiting-workflow or unseen-member
reads also stops `next --sync` and `sync`. A successful list read stays
in the cache with its own freshness; a waiting-read error stays separate
from the list error. In `sync`, that section's record keeps the list's
`complete` and `total` and names the stop in `stopped`; `error` stays
`null`. A PR that an organization hides from the token (SAML
SSO, OAuth-app rules, an IP allow list) is not a refusal: its waiting state stays as
stored, the rest of its batch is read, and nothing stops.

Snooze compares CI at its stored read time, including waiting workflows.
A new waiting-workflow result can wake a PR even if the host rollup stays
successful. Time passing alone does not wake it. After a bot gave an
opinion, snooze also compares people's approvals and change requests:
a person who approves after a Copilot approval wakes the PR, though
GitHub's decision stays `APPROVED`. A snooze taken before,
or while Git Console did not know which reviewers are bots, compares GitHub's
decision only.

## Agents

Every command that prints records (the list in `gic schema`) prints a
`meta` record, the rows, and an `end` record; a stream without `end` was
cut (`watch pr` and `watch mine` stream them as they come). The record
fields are the
contract in `skills/gic/references/records.md` (schema 1, additive-only),
and `skills/gic/SKILL.md` teaches agents to use them.

- **Cache only** by default, with no network call; the records say how old the
  data is (`meta.synced_at_ms` in `activity`, `landed`, `pr status`, `pr
  threads` and `xray pr`; `meta.sources[].synced_at_ms` in `next`;
  `meta.files_read_at_ms` in `pr overlap`; `meta.compared_at_ms` in `xray
  compare`; `meta.mine_synced_at_ms`, `meta.landed_synced_at_ms` and each row's
  `checks_at_ms`, `synced_at_ms` or `read_at_ms` in `ci`; `meta.checks_at_ms`
  in `ci <PR>`; each row's `read_at_ms` and `matched_read_at_ms` in `search`:
  the first is the age of the PR row, the second that of the text that matched,
  which for a comment or a commit message is the last detail read). A
  PR's `ci` has its own age, `ci_at_ms`, in `next`, `pr list`, `pr status`,
  `ci`, `ci <PR>` and `xray path`: when GitHub no longer gives a head's CI, a
  read keeps the state that Git Console saw, and only this field says how old
  it is. It has a time also while `ci` is `"unknown"` with `ci_unknown:
  not_checked`: that of GitHub's rollup. `--sync` reads the host first; a sync
  that stops (rate limit, refused token) is the command's error. Without a
  cache for the account yet: `not_found` (exit 4). A cache this Git Console
  cannot read as it is (a newer Git Console's, or other token scopes) is
  `not_found` too, and stays unchanged: only `--sync` or the TUI rebuild it.
- **Cursor** (`activity` only): `end.next` is an opaque `v1.<cache_id>.<seq>`
  on the store's insertion order. `--after CURSOR` returns the
  rows stored after it, oldest first, so an event the host listed late is
  never skipped; with a cursor, no default time window applies. `--limit N`
  (1–2000, default 500) cuts a page; `end.more` says to call again. A
  malformed cursor is `usage` (2); a cursor from another cache (rebuilt, or
  resynced: `sync --full`) or one older than what the retention removed is
  `cursor_gone` (7).
- **`--repo R`** (`activity`, `landed`) narrows my world to R; it never
  reads a repo outside it, nor prints the stored events of a
  repo that left it: its sync state no longer says how
  far they can be trusted. They show again when R is back. A cursor that
  `activity` gave meanwhile is past them: read the window without
  `--after` to get them. `meta.repo_in_world` says whether R
  is in my world: a repo of my sections, of `[changes] repos` (also
  before its first sync, and when GitHub did not find it), or one that
  was there lately. `false` means Git Console reads no data for R, so 0 rows say
  nothing about it; `null` without `--repo`. `meta.repo_not_found_at_ms` is when GitHub did not find R, a `[changes] repos` entry,
  in the last world sync that looked it up (a wrong name, or a repo this
  token cannot see): Git Console reads no data for R then either. It is `null`
  otherwise, also before the first lookup. `meta.repo_status`
  says whether Git Console reads R, by the TUI's rule: `read` (the feed covers
  R; the other `meta` fields say how fresh), `queued` (in `[changes]
  repos`, not read yet), `not_found` (in `[changes] repos`, and GitHub
  did not find it), or `not_read` (not in my world). Only `read` means
  that 0 rows say "nothing happened". `meta.repo_hint` is then `null`,
  or says the repo's new name when R is one it had before a rename;
  otherwise it is the human line: what to do. Both are `null` without
  `--repo`. The exit status stays 0. To add R, put it in
  `[changes] repos` in the config file, then run with `--sync`. A value
  that is not `owner/name` is `usage` (2), also in the TUI's bar and for
  `sync --full --repo`.
- **`--filter LINE`** (`activity` and `landed`) prints only the
  rows that LINE keeps: the line that `/` takes in the TUI's view, parsed
  and tested by the same core code over the same facts, so the shell and
  the view keep the same rows. LINE is one argument and may start with
  `-`: `--filter '-is:bot ci:fail'`. As in the view, a field with no
  value (`repo:`) filters nothing, and a fact Git Console does not know fails
  the term and its negation. A line that does not parse is `usage` (2)
  before anything is read, also with `--sync`. `is:new` reads the marks of
  the TUI's last look and never moves them.
  - `meta.filter` is the line (`null` without it). The other `meta`
    fields and `landed`'s `branch` records describe the whole window.
    `end.count` counts the rows printed; `landed`'s `release` records are
    the heads among them, as in the view.
  - `activity`: `--limit` counts the rows that pass. Git Console reads on until
    a page is full or no stored event is left, in one read of the cache.
    `end.more` says that another row passes; `end.next` is then the last row
    printed, and else the newest event stored. So pages with one line hold each
    row that passes exactly once, and none is empty while `end.more` is true.
    The cursor is a place in the store, not bound to the line: a row the line
    did not keep is behind it, also when another line or a fact read later (a
    PR linked by a later sync) would keep it. To ask anew, run without
    `--after`.
  - `landed` tests the rows it reads (at most 500, as the view opens
    with). `end.total` stays the window's count, and `end.more` says that
    the window holds rows that were not tested: narrow it with `--repo`
    or `--since`.
- **`landed`** is a snapshot of its window: no cursor, and `--after` and
  `--limit` are refused. It prints at most 500 rows; `end.more` says to
  narrow it with `--repo` or `--since`. `branch` records say, per repo, the CI of the
  newest landed commit ("is main green"). Which repos get one: each
  repo with a row in the window, and each repo in scope with a landed
  sync and a landing in the last 30 days, from its newest landing, so agents see what the view's summary shows. A repo where
  nothing landed in 30 days gets none: it has no tip to name, and Git Console
  no longer reads its releases.
- A `branch` record's `unreleased` says what waits to ship:
  `{ "since_tag", "prerelease", "released_at_ms", "commits",
  "oldest_landed_ms", "read_at_ms", "read_failed" }`, `"no_releases"`
  (the repo has no release and no tag), or `"unknown"`. `commits` counts
  the first-parent commits on the default branch above `since_tag`, up
  to the tip, as stored at `read_at_ms` (each merge counts once, so
  GitHub's compare `ahead_by` can be higher), also commits older than
  the window. `since_tag` is the release placed highest on the branch,
  never by name or date, never a moving tag (no digit in its name, or
  seen at another commit). `released_at_ms` is the GitHub Release's
  publish time, `null` for a tag of a repo without releases;
  `oldest_landed_ms` is when the oldest of the commits landed (`null`
  only with no commit). `read_failed`: the last read of releases
  failed, so a release published since is missing. `"unknown"`, never a
  guess, with `unknown_reason` (additive; `null` otherwise): `not_read`
  (releases never read), `behind` (the newest landing is not on the
  stored chain, or Git Console fetched its event after the last good read of
  releases; both times on Git Console's clock),
  `unplaced` (a release that may hold more is not placed yet), `cut`
  (the list may miss an older release that holds the oldest waiting
  commit, also when that commit's landing is not stored), or
  `none_in_reach` (no release in reach holds a commit of the branch).
- A `branch` record's `release_rhythm` (additive): while
  `unreleased` counts one commit or more, how often the repo starts a
  new line of stable releases, as `pr status` gives it below. Left out when nothing waits, and for a repo
  with no release and no tag.
- A `release` record per release head among the rows printed,
  by the rule the TUI's Landed draws them with (`landed::Heads`; rules
  in `docs/specs/issues.md`, "Issues per release"): `repo`, `tag`,
  `prerelease`, `released_at_ms` (the GitHub Release's publish time;
  `null` for a tag of a repo without releases), `fixes` and
  `fixes_whole`. They come after the `branch` records, in the order the
  heads stand among the rows. A head goes above the newest printed row
  its release holds, so a release with no printed row of its own gets
  no record: one above the top row (as with `--since last`, which
  prints only new landings), below the last row, or past the row cap.
  `fixes`: the issues the PRs of the release's own commits close, as
  GitHub links them, each `owner/name#n`, the newest commit's first;
  `"unknown"` when no issue is known and the list is not whole, never
  `[]`. `fixes_whole`: `true` when the list is the whole answer (then
  `[]` says the release closed no issue through a link), `false` when
  the release may fix more. `tag` and `fixes` are host text. The
  record's `trust` is the strictest label of its repo and each repo
  `fixes` names; a repo Git Console does not store is `unknown`. `meta.trust`
  counts it.
- "New since you looked" in `landed`: the CLI reads the
  marks the TUI saved when the user left Landed, and never moves them.
  A `landed` row's `new` is `true` when Git Console mapped it after the mark of
  its repo, by mapping order, not landing time; `false` when its repo
  has no mark. `meta.new_count` counts the new landings in the whole
  window, and `meta.looked_at_ms` is the oldest mark of the repos in
  scope (`null`: no mark, so nothing is new). `--since last` reads the
  TUI's window: the landings mapped after that oldest mark, within 30
  days; without a mark, the last 24 hours.
- A `landed` row's `released_after_ms`: how long after it
  landed its first release was published, from a GitHub Release's
  publish time only; `null` for a tag, when `ship` is not `released`
  (also a change reverted before its release), or when the release
  was published before the commit landed.
- `landed`'s `meta` counts the whole window, not only the rows printed: `landings`, `landings_failed` (CI failed, by the
  rows' `ci`, so a commit inside a red push counts),
  `landings_reverted` (a stored commit reverts it), and how long
  GitHub Actions took: `ci_took_count` commits whose push runs were
  green at the first attempt, `ci_took_median_ms` from 3 of them and
  `ci_took_p90_ms` from 10, by nearest rank; `null` with fewer, and both
  times `null` in a window of several repos. `ci_took` has them per repo
  (`repo`, `source: "actions"`, `count`, `from_ms`, `median_ms`,
  `p90_ms`) with `excluded`, the other commits with runs by reason:
  `failed` and those of `ci_took_unknown` but `no_runs`. They are never the time of all CI: other apps' checks are
  not in them. A commit with a cancelled run is `cancelled`, also when its
  other runs passed. A landing of the last 10 minutes is `not_settled`. `from_ms` is where the times
  start: the window's start, or later when the stored runs do not reach back
  to it (GitHub's list is read 500 runs deep: 5 days on a busy repo) or
  GitHub keeps its CI history for less. Never read such a median as
  the window's: the commits before `from_ms` are in `excluded`, as
  `not_reached` or `expired`.
  `null`: no run list was read.
  `landed` always reads them, so `landings_reverted` and
  `ci_took_count` are numbers there.
- `landed`'s `meta` also says how often and how long the default
  branches in scope were red in the window, by the streak rule
  in `docs/specs/design.md` (Landed's Health tab), from stored data
  only. `red_streaks` lists each red streak of a check that reaches into
  the window, per check newest first: `repo`, `workflow` (a workflow's
  name, or another check's or status's: host text), `from_oid` (its
  first red landing seen), `to_oid` (the landing that passed again;
  `null` while still red or when not known), `red_since_ms` (when
  `from_oid` landed, when the check turned red there; `null` when the
  stored runs do not reach back to a pass before it), `green_at_ms`,
  `how` (`commit`: a newer commit passed; `retry`: a re-run of a commit
  passed after its first attempt failed, which also ends a streak;
  `null` while not ended), `still_red` (red at its newest result, and
  current), `stale` (an Actions workflow red at its newest result,
  whose newest run landed more than 7 days ago, while a newer landing
  was read with no run of it:
  it stopped running on push; not known now, never green), `not_named`
  (a newer rollup Git Console read does not name the check: it passed there
  or did not run; not known now, never green; a rollup that names it as
  passed ends the streak, `how: commit`), `before_window` (red at
  the window's start), `red_ms` (its time inside the window; `null` when
  not known) and `red_landings`. `red_ms` is how long the branches were
  red in the window: per repo the time at least one check was red,
  summed over the repos; `null` when a streak's time in the window is
  not known, or a landing in it that the stored runs or the stored
  chain do not reach may hide a streak. A check with no run of a workflow on a commit, or only a
  cancelled run, is skipped there, never green.
- A `landed` row's `reverts` and `reverted_by` name the landed
  commit it reverts and the one that reverts it: `{ "oid", "pr" }`, `null`
  for none, or `"unknown"` while rows stored before Git Console read commit
  messages are in the window, and for a change that a release holds and
  whose later revert was itself reverted (it can be reverted again). The link comes from git's "This reverts
  commit <oid>" in the commit's message, or in a merge's merged branch tip,
  and only to a commit on the default branch. A squash of several reverts
  (two or more whole IDs) names the newest reverted commit on the
  branch in `reverts`, and the others in `reverts_also` (`[{ "oid", "pr"
  }]`, newest first; `[]` unless `reverts` names a commit). A `merged_pr`
  row of `xray path` has `reverts_also` too.
- A `landed` row and a `merged_pr` row of `xray path` have `ship` and
  `ship_unknown`, with the words of an issue's: `released`,
  `unreleased`, `no_releases`, `reverted` or `unknown`, and why it is
  not known (`not_placed`, `revert_not_known`, `revert_reverted`,
  `revert_undone_not_known`, `revert_release_not_known`; else `null`). `release` is the
  first release of any kind that holds the commit, also when the change
  was reverted before it; use `ship` to say that a change shipped, and
  `ship_prerelease` to say whether a stable release ships it. `released` with a `reverted_by` is
  a change that a later commit reverts: that release holds it, a later
  one may not. `ship_prerelease`, with `ship` `released`, says
  whether only a prerelease ships the change: `true` when no stable
  release holds it yet, or when the repo has only ever published
  prereleases (released, marked (pre), founder 2026-12-06); `false`
  when a stable release ships it; `null` with another `ship`, or when
  whether a stable release holds it is not known. It is the rule of an
  issue's ship and the PR's journey (`LandedRow::ship_prerelease`).
  `ship` stays `released` for a prerelease, and `release` stays the
  first release of any kind: `release.prerelease` says only whether that
  first release is a prerelease, not whether a stable one came after.
  In `pr status` the journey's `release`
  stage says the same among the stable releases only (a change
  only in a prerelease is `none` there): `state` `reverted`, or `unknown` with one of
  these reasons, and `reverted_by`; an issue's ship has `reverted_by`
  too. Those two name a commit or are `null`, and `reverted_by_unknown`
  beside them is `true` when Git Console cannot tell whether one reverts it: a
  commit that could do so was not read, the landing (or the ship) is not
  known, or a later revert was itself reverted. Else it is `false`. Human output and `--filter` (`is:released`,
  `is:unreleased`) go by `ship`: `landed` prints the tag, with
  `(pre-release)` after a prerelease's, and `v2.0.0-rc.1 (pre-release),
  also in a stable release` when `ship_prerelease` is `false` (founder 2026-12-10; `xray path` says the same), `unreleased`,
  `no_releases`, `reverted`, `? reverted` (a revert is known, and whether
  it was undone or a release held the change before is not) or
  `unknown`, and `reverted` after a tag that a later commit reverts;
  `xray path` says what the TUI says (`v1.0`, `in v1.0 · reverted by
  #12`, `reverted by #12`, `? reverted by #12`, `? release`, `not
  released`, `no releases`); `issue` says `in v1.0 · reverted by #12`, and
  its list `in v1.0, reverted`. The rule: `cache-schema.md`, rule 23.
- A `landed` row also names its PR: `pr_title` and
  `pr_author` as the merged-PR read gave them (no extra rate-limit
  point), or as the cache holds the PR; `null` for no PR or a row stored
  before. `pr_author_kind` is `user`, `bot` or `unknown`,
  as GitHub types the PR's author (`__typename`, no extra point);
  `unknown` for no PR facts and for a row stored before. `size` (`additions`, `deletions`, `changed_files`) only when
  the cache holds the PR, else `null`. `no_pr` is `true` for a direct
  push the host links to no PR and for every force push: such a change
  skipped review. This legacy flag is not the PR association: `pr` keeps
  the stored number, absence or unknown state. The TUI keeps that link
  visible and marks a force push separately. `passed_on_retry` lists the workflows whose newest run
  passed after an earlier attempt of the same run on this commit failed:
  Git Console saw it fail, or read the earlier attempt once (the runs
  list gives only the newest attempt, so a re-run not read yet is not
  listed). Git Console never says "flaky". `ci_on` is the tip of the
  push a commit came inside, when `ci`, `failed`, `passed_on_retry` and
  the CI times are the tip's: GitHub runs push workflows only on a
  push's newest commit; `null` when they are the commit's own.
  `cancelled` names the cancelled workflows when `ci` is `cancelled`,
  then the cancelled checks of other apps. A
  run cancelled before any job ran is no run, as in GitHub's rollup.
  `ci` counts every check, as GitHub's rollup does: a failing
  check of another app or a failing commit status makes it `fail`, and
  `failed_checks` names them as `[{name, failed}]` (a status's context
  such as `buildkite/bun`, an app such as `CodSpeed`, or an Actions
  workflow of another event); `[]` while not read. A cancelled check,
  of any workflow or app, is no failure (founder, 2026-11-30):
  GitHub's rollup counts it as failing, but with only cancelled checks
  failing it `ci` is `cancelled`, and `failed_checks` leaves it out.
  Where a newer run of the same check exists, that run counts. Where
  the stored check list cannot tell a cancelled check from a failed one
  (not read yet, or stored by an older build), GitHub's count of the
  checks by state does: `fail` with no name in `failed` and
  `failed_checks` means that a check failed and its name is not read yet.
  Where the count holds both kinds, or is not read, `ci` is `unknown`,
  never `fail`. Git Console reads the names in later syncs. A landing with no
  stored run (older than the runs list's reach) also names its failed
  push and merge-queue workflows there, such as `CI`. A
  `red` entry can name such a check: its streak comes from GitHub's
  stored rollups. A landing whose
  rollup is not read yet is `unknown`, never `pass`. A `branch` record
  has the same `failed_checks`. A
  `red` entry's `green_on_retry` is the first newer commit where the
  workflow passed only on a re-run; `green_again` is the first where it
  passed at once. A red counts only while it is current:
  `stale` is true for an Actions workflow whose newest result is red,
  whose newest run (of any end) landed more than 7 days ago, while a
  newer landing that both runs lists cover has no run of it (it stopped running on push).
  `not_named_after` names the first newer landing, after a check's
  newest red result, whose read rollup does not name it: it passed there
  or did not run. A rollup that passed is no pass for a check it may not
  hold. Either way `still_red` is false and `green_again` stays `null`:
  where it stands now is not known, never green. The commit's own `ci`
  stays `fail`. For a check outside the push runs, `green_again` is the
  first newer landing whose rollup names the check as passed: it
  ran there and passed.
  `ci_took_ms` is how long its GitHub Actions push runs took, passed or
  failed: from the first run's creation, never before the landing, to
  the last run's end (newest run of each workflow). `null` with the
  reason in `ci_took_unknown`: `no_runs`, `running` (a push run
  has not finished: it runs or waits to start), `rerun` (its
  end can be days later), `skipped` (nothing ran), `cancelled` (a run
  was cancelled, before a job started or after: its CI did not run whole,
  whatever else ended), `queue` (only the merge queue ran it, before the
  merge), `not_reached` (the run list does not reach back to its landing),
  `not_settled` (the list was not read 10 minutes after the landing:
  another run can appear), `expired` (GitHub can have deleted its runs) and
  `not_known` (GitHub gave no time, or a result Git Console does not know). `ci_queued_ms` (`null` for a commit that only the merge
  queue ran, or that the list does not reach) is the longest a first
  attempt waited to start. A `red` entry's `red_since_ms` is when the first red commit of its
  streak landed (`null` with no green run stored).
- An `activity` event's `pr` is its PR: for a landing on a
  default branch, the PR of its tip as the landed sync stored it; for
  another push, the one cached PR whose head or stored commits hold
  `after`. Two such PRs (a stack) give `null`, and a landing the host
  links to no PR is never linked by commit. Else the PR of its branch: only a `push` or `force_push` to a branch that no commit links; never a landing (an event the landed sync mapped, in any state), the repo's default branch, or a branch of a repo whose default branch is not known; only a cached PR of the same repo whose head branch is in that repo and has that exact name; only a PR open on the branch at the push: opened at or before it, and open when read at or after the push, or merged or closed at or after it; only when exactly one PR fits and no other may (an open PR read before the push, or a merged or closed PR updated at or after the push whose end time is not known). Else `null`. `commits` counts the commits
  a landing put on its default branch, once mapped; `null` for other
  events and force pushes (only their tip is mapped).
- An `activity` event's `actor_kind` is `user`, `bot` or
  `unknown`, as GitHub types the actor's account (the activity answer's
  `type`, read in the same request; it agrees with GraphQL's
  `__typename`). `unknown` for no actor, a type Git Console does not know, and
  an event stored before Git Console read it: never a person.
- **`pr status`** prints one `pr_status` record for one PR: the
  verdict (`ready`, `blocked`, `in_merge_queue`, `unknown`, `not_read`,
  `merged`, `closed`), the blockers as fixed codes, and the facts they
  come from, each verbatim or `"unknown"`. `ci_unknown` says why `ci` is
  `"unknown"` (also in `pr list`, `next`, `ci <PR>`'s `meta` and
  `xray path`): `not_checked` (GitHub's rollup says passing or no checks,
  and Git Console did not check the head for workflows that wait for approval
  yet: `pr status --sync` or a section sync does), `not_counted` (it
  could not count them), `may_have_expired` or `not_read`. With `ci`
  `pending`, `ci_runs` says whether the head's checks run or wait (also in `pr list`, `next` and `pr overlap`, as in `ci`'s `pr` records): `running`
  when a check run is `IN_PROGRESS`, `waiting` when each check that has
  not finished is a run that waits to start, from checks read for the
  head no earlier than `ci_at_ms`. It is `null` when they do not say,
  so Git Console does not know whether the checks run or wait, and when `ci` is
  not `pending`. No new read: the same stored column as `ci`. A closing PR in
  `issue status` (`fixes[]`) has the same codes (`new_value` for
  `not_read`): `success` and `none` come only from the PR's own stored
  row, read at or after the closing PRs, with its check. `review` is GitHub's
  decision; with none, it is `none` only when the base's rules, read
  whole, ask for no approval, else `"unknown"`, and `approvals` and
  `changes_requested` count what reviewers said (`null`: not known). `approvals_by_people`, `approvals_by_bots`,
  `changes_requested_by_people` and `changes_requested_by_bots`
  (also in `pr list`) split them by the type GitHub gives each
  reviewer's account; `null` when a type is not known. `review` stays
  GitHub's decision, also when it rests on a bot's approval alone; Git Console
  does not say whether GitHub counts that approval toward
  `approvals_required`. `pending_review` (also in `pr show`'s
  `meta`) is your own review that is not sent yet, as the detail read
  saw it: GitHub shows a pending review to its writer alone.
  `{comments, started_at_ms, updated_at_ms}` (GitHub's count and
  times), `null` for none, `"unknown"` when the read did not ask (a
  detail stored before Git Console did). Git Console never sends, submits or drops it.
  `auto_merge` says whether auto-merge is on, as the newest list
  or detail read of `head` saw it (the list asks too, so it ages
  with the list): `{enabled_at_ms}` (GitHub's `enabledAt`, or `null`),
  `null` for off, `"unknown"` with no read of this head that asked, or
  with an on read more than an hour ago (the detail's limit, as the
  standing judges it: the author can turn it off with no push): never
  "off". `auto_merge_at_ms` is when that read started (`null`: not
  read; with an old on, that read's time). `auto_merge_unknown` says
  why `auto_merge` is `"unknown"`: `not_read` or `old_read`; `null`
  when known.
  Each record with an author (`pr show`,
  `pr list`, `pr threads`, `next`, `pr overlap`, `agent-context`) has
  `author_kind`: `user`, `bot`, or `unknown` (no account given, or a
  type Git Console does not know), from GitHub's type, never from the login. For a layer of a native stack
  above its base, the rules are the stack base's (GitHub applies them to
  every layer), and each open layer below that is a draft, conflicts,
  fails or runs its checks, or lacks approval is a `layer_below` blocker,
  base first; one more query (1 point) reads them, only for such a PR,
  and if it fails the detail read fails and the stored detail stays. `--sync` reads that PR's
  detail (about 1 GraphQL point); GitHub computes the merge state
  lazily, so while it says UNKNOWN the command reads again after 5 s, at
  most 3 more times. Without a stored detail it is
  `not_found` (4). `--after`, `--fields` and `--limit` are refused (2).
  `areas` (also in `next`) says where the PR changes:
  `{areas: [{kind, path, files}], listed, total, complete, read_at_ms}`
  from its file list for the head, or `"unknown"`. `kind` is `dir`
  (`path`: the folder, two levels deep; `""` at the top) or a bucket:
  `tests`, `docs`, `generated` (lock and generated files), `ci`
  (`.github/workflows`). `complete: false`: the list is cut, and the
  areas count only its first `listed` files.
  `standing` (`follow.md` section 1) is where the PR stands, as
  the TUI's Path says it: `stage` (`draft`, `review`, `queue`, `main_ci`,
  `unreleased`, `prereleased` (a prerelease holds it, no stable
  release yet: on the way), `landed`, `released` (a stable release holds
  it; in a repo that has only ever published prereleases, its first
  prerelease does: released, marked by
  `prerelease.only_prereleases`), `closed`, `merged_elsewhere`),
  `track` (`on`, `off`, `unknown`), `why` (`null` with `on`), `since_ms`,
  `as_of_ms` (the oldest read the answer rests on; `null`: one was not
  read), `old_ms` (set when a fact is past its limit: the last standing),
  `ci` (how CI on main ended: `passed`, `failed`, `no_checks`,
  `not_known`), `ci_unknown` (why `ci` is `not_known`:
  `cancelled`, `not_settled`, `expired`, `not_read`; `null` when `ci`
  is known; left out before the merge and with `merged_elsewhere`),
  `release` (the first stable release; in a repo that has only ever
  published prereleases, that prerelease) and `prerelease` (the first prerelease that holds it before any stable one, `{tag,
  at_ms, only_prereleases}`, at `prereleased`, and at `released` when
  one came first or when it is the release, else `null`; `at_ms` `null`
  for a tag; `only_prereleases`: the repo has only ever published
  prereleases, so the path ends there, at `released`). Changed
  (before 1.0): a change in a repo of prereleases only was
  `prereleased`, with `release` `null`; the founder chose one word for
  its end on every side (an issue's `ship` is `released` there too). A
  prerelease is one GitHub flags, or a tag with a known word after its
  version (`alpha`, `beta`, `rc`, `pre`, `preview`, `canary`,
  `nightly`, `next`, `dev`, `snapshot`, `insiders`, `experimental`,
  with an optional number: `-rc.1`, `-alpha`) or a PEP 440 letter with
  a number (`b3`); the release GitHub marks Latest never is one
  (`follow.md` section 1). Never a guess: what was
  not read is `unknown` or `null`.
  A commit's own failure stays `ci: failed`; when its red is no longer
  current (stale, or not named by a newer rollup), the
  track is `unknown`, `ci_not_known` (`follow.md` section 1).
  At `main_ci` only, `standing.main_ci_usual` says how long the
  first attempt of CI on the default branch usually takes on the PR's
  repo: `{within_ms, done_by_ms, p50_ms, p90_ms, landings, left_out,
  first_not_seen, from_ms, to_ms, source, rule}`. `within_ms` is 1.25
  times the 90th percentile of the 20 newest landings, in the 30 days
  before Git Console last read the repo's push runs list, whose GitHub Actions
  first attempts all passed; a landing's time spans its workflows, from
  its first run's creation to its last run's end (`landed`'s
  `ci_took_ms`). `done_by_ms` is `within_ms` after the PR's commit's
  first push run was created, or after it landed when no run is stored
  yet (`null`: its landed commit is not stored). `left_out` counts the
  newer landings by reason (as `ci_took_unknown`); `first_not_seen` the
  newer landings with a run whose first attempt Git Console did not see: a
  re-run never stands in for it. `source` is `actions_first_attempts`,
  or `history` when the cache's window holds under 20 and the history
  file (`docs/specs/history.md`) holds 20 in the 90 days before the read
  (then `from_ms` is when the oldest landed, and `to_ms` the end of
  the newest span of hours read, never later than the read);
  `rule` `main_ci_time`. `"unknown"` where Git Console has no number, and
  `standing.main_ci_usual_unknown` says why: `not_read` (the push runs
  list was never read), `no_actions` (it holds no Actions push run in
  the window: another app's checks have no time here), `too_few` (under
  20, in the cache and in the history file), `history_not_read` (under
  20 in the cache, and the history file could not be read: locked,
  broken, a newer Git Console's or another account's) or `too_wide` (the 90th
  percentile is over 3 times the median).
  Both are left out at the other stages.
  While the PR waits for review (`standing.stage` `review`,
  neither approved nor sent back with changes requested),
  `standing.review_wait_usual` says how long the repo's merged PRs
  waited for a first review: `{p25_ms, p50_ms, p75_ms, prs, merged,
  no_person_review, reviewed_as_draft, cut, from_ms, to_ms, source,
  rule}`. The samples are the newest 100 PRs merged into the PR's base
  in the 30 days before Git Console's last read (fewer days when more merged),
  from ready for review (creation, or the first "ready for review" of a
  PR opened as a draft) to the first review by a person who is not the
  author; a bot never counts. `prs` is the waits measured, `merged`
  every merged PR in the window; `no_person_review`,
  `reviewed_as_draft` and `cut` (GitHub holds more events or reviews
  than the read lists) are left out, never "no wait". Only merged PRs:
  it promises nothing about this PR. `source` is `merged_prs_here`,
  `rule` `review_wait`; percentiles by nearest rank from 40 waits, no
  90th percentile. `"unknown"` where Git Console has no number, and
  `standing.review_wait_usual_unknown` says why: `not_read` (not read
  yet: the TUI's PR view reads it in the background, at most daily per
  repo), `not_whole` (the last read failed or got a partial page) or
  `too_few`. Both are left out at the other stages.
  `checks_end`, while the PR's checks run: the running check
  that usually ends last (the one past its 90th percentile, else the
  one whose 90th percentile ends last), as `{name, workflow,
  time_left}` with `time_left` as in `ci <PR>`. `"unknown"` where Git Console
  has no number, and `checks_end_unknown` says why: `not_read`,
  `older_head`, `list_cut`, `waiting_for_approval`, or a running
  check's `time_left_unknown`. Left out when no check runs.
  `release_rhythm`, only while `standing.stage` is `unreleased`:
  how often the repo starts a new line of stable releases, as
  `{p50_ms, p25_ms, p75_ms, gaps, prereleases, moving, off_main,
  patches, unknown_lines, same_hour, last_tag, last_at_ms,
  since_last_ms, from_ms, to_ms, source, rule}`. The gaps are between
  the starts of the lines, by the publish times of the GitHub Releases
  Git Console stored, only from `from_ms` (from there on Git Console read the list
  whole: back to the 6th line start, whatever its age, at most 4 pages)
  to `to_ms` (the read). One rule holds for the whole repo: when every
  stable release there that does not move has a name that parses as
  semver (`v1.35.8`, `1.35.8`), each is in the line of its
  `major.minor`; else each, semver or not, is in the line of its branch
  point, where it left the default branch (yt-dlp's `2025.09.26` and
  `2025.10.14`). A line starts at its first stable release. Prereleases are left out and
  counted apart (`prereleases`); Git Console never stores a draft. So are a
  moving tag (`moving`), a later release of a line (`patches`), the
  first release of a line that may have started before `from_ms`
  (`unknown_lines`: a semver line seen first at a patch, or a branch
  point dated before `from_ms`). `off_main` is always 0 (a branch point comes from GitHub, never from the
  stored branch); it stays for readers that read it. Line starts published within an hour of
  the one before are one batch (`same_hour`). Percentiles by nearest
  rank (`rule` `release_gap`), from 4 gaps (5 line starts).
  `last_tag` is the newest line start; `since_last_ms` is from it to the
  read, never to now: a release published since is not in it.
  `"unknown"` where Git Console has no number, and `release_rhythm_unknown` says
  why: `not_read` (releases never read, or not read with this record),
  `tags_only` (the repo has only git tags, whose time is a commit's, not
  a release's), `unplaced` (whether a release in the window starts a
  line is not known yet: its branch point was not read; one query reads
  at most 25, and later reads ask for the rest), `unknown_line_inside` (a semver line seen first
  at a patch, above the lowest line start: it started in the window at
  a time not known, as its `.0` is only a prerelease or was deleted; a
  lower line, such as a backport, started before the window),
  `too_few` (under 5 line starts), `uneven` (the 75th percentile of the
  gaps is over 3 times the 25th) or `mixed_repos`. Left out at every other stage, and for a repo with no
  release and no tag: it says nothing, never 0.
  `unreleased`, only while no release holds the merged PR
  (`journey.release.state` is `none`, and no prerelease holds it): what
  waits to ship on the default branch, as a `landed` `branch` record's
  `unreleased`, by the same rule. `commits` counts every commit that
  waits, the PR's among them. `"unknown"`, never a guess, with
  `unreleased_unknown`: the reasons of `unknown_reason` there, and
  `quiet` (nothing landed in 30 days, so Git Console no longer reads the
  branch). `null` when known. With `prerelease` `true` the newest
  release on the branch is a prerelease, and the count is since it, not
  since the last stable release: the TUI's PR view then shows no count.
  `checked_on_head` (doc 68 bet 3) is what the host says was
  checked on `head`, as the PR view's Checked block says it.
  `reviews`: each reviewer's latest approval or change request, else
  latest review, as `reviewers: [{login, kind, state, submitted_at_ms,
  on, commit, commits_since, commit_in_pr, write_access}]`, the first 5
  in the PR view's order (`reviewers_total` counts all; `pr show` lists
  every review), so the status stays in `agent-context` at its smallest
  budget. `on` is `head`, `older`, `no_commit` (GitHub names none) or
  `unknown` (a detail read before Git Console asked). With `older` only:
  `commit`, `commits_since` (the PR's commits after it, from the commits
  the x-ray stored for this head and base) and `commit_in_pr` (`false`:
  a force push or a base change took it out); each is left out when not
  known, never `null`. `write_access` (left out for a comment, or when
  the opinions were not read whole): GitHub's opinions list holds only
  accounts that can write, and GitHub does not count an approval of
  another one. `cut`: GitHub listed only part of the approvals and change
  requests. `head_approvals_by_people`, `head_approvals_by_bots` and
  `head_approvals_kind_unknown` count approvals of the head by accounts
  with write access; `head_approvals_without_write` and
  `head_approvals_write_unknown` the others; `approvals_commit_unknown`
  approvals whose commit is not known. A limit: GitHub lists at most 100
  latest reviews, and Git Console does not keep their count, so a reviewer past
  100 is not flagged.
  `required_checks`: `required` (how many must pass: the names of the
  record's `required_checks` and any check GitHub marks required),
  `never_reported`, `passed_after_failing` (`[{name, attempt}]`: the
  newest run passed on attempt 2 or later, and an earlier run of the
  same check failed on this head), `run_ran_again` (`[{name, attempt}]`:
  the check's workflow run ran again, but the read holds no earlier run
  of the check: every job of a run shares its attempt, so the check may
  have run once; never "it failed first"); each list holds the first 10,
  with `never_reported_total`, `passed_after_failing_total`,
  `run_ran_again_total`; `attempt_unknown` (required Actions runs whose
  attempt was not read; another app's run has none).
  `tests`: `test_files` of `files`, by the `tests` area's rule.
  `owners` (from the CODEOWNERS that `xray path` stored for the base):
  `codeowners` (`false`: no file), `owners: [{owner, files,
  approved_head}]` (the first 5; `owners_total`; `approved_head` `null`
  for a team or an email), `files_without_owner`, `error_lines` (lines
  GitHub reports errors on: left out, as GitHub leaves them out) and
  `read_at_ms`. `base` (from `drift`): `base`, `commits_behind`,
  `commits_kind` (`first_parent` or `all`, as `drift`), `read_at_ms`,
  `prs_touching`, `all_read`.
  Each part is `"unknown"` when Git Console did not read it, and its `_unknown`
  field says why: `not_read`, `old_read` (read for another head),
  `before_update` (`reviews` only: the detail was read before the PR's
  last update, so a newer review can be missing), `cut`,
  `rules_not_read`, `files_not_read`, `owners_not_read`,
  `owners_other_branch`, `owners_unreadable` (the file is too large,
  binary, or has too many rules for the PR's files), `owners_skipped`
  (lines Git Console cannot read), `owners_errors_not_read`, `base_not_read`, `not_open`.
  No score and no ranking of people. Host text: the logins, check names,
  owners and base.
  `journey` gives each stage of the PR in order: `opened`,
  `ready`, `first_review`, `approved`, `queued`, `merged`, `ci_on_base`,
  `release`. Each stage has `state` (`done`; `none`: it did not happen,
  or not yet; `unknown`; `not_on_default_branch`; `no_releases`;
  `reverted`, for `release` only),
  `at_ms`, `wait_ms` and `wait_from` (the wait since the nearest stage
  before it, in that order, with a time no later than its own) and
  `unknown_reason` (`not_read`, `cut`, `no_time`, `not_synced`,
  `not_landed`, `landed_unknown`, `branch_rewritten`: a force push
  dropped its commit from the default branch). `not_read` also says that the stored
  detail is from before the PR merged or closed: the stage can
  have happened since. Then `blockers` is empty, and `queue`,
  `merge_state` and `mergeable` are `"unknown"`: they were of an open
  PR. `ready` is the first "ready for
  review" of a PR opened as a draft (`drafts`: `opened_as_draft`,
  `back_to_draft`, `draft_ms`, `draft_now`). `first_review` and
  `approved` are a person's who is not the author; `bot_at_ms` is a
  bot's that came first. An approval a later push dismissed still
  counts: GitHub keeps it only in its dismissal event. `approved` `none` means no GitHub approval:
  repos such as kubernetes approve by labels, which Git Console does not read.
  `queued` is the last entry to the merge queue, with `entries`,
  `first_at_ms` (the first entry; `null`: never), `in_queue_ms` (the
  time in the queue over every entry) and `removals` (`[{at_ms,
  reason}]`; a queue that merges the PR also removes it with the reason
  `merged`, which is not listed). `merged` has `by` and `by_kind`
  (`user`, `bot`, `unknown`; `null` when not merged). `ci_on_base` (`ci` as in
  `landed`; `at_ms` and `wait_ms` are of the last GitHub Actions push run
  with `source: "actions"`, never the end of all CI, and `null` without
  such a time, with the reason in `time_unknown`, as `ci_took_unknown`) and `release` come from the landed store. `release` (as the standing) is done at the first stable release that
  holds the change, or, in a repo that has only ever published
  prereleases, at its first prerelease; `tag` and `prerelease` name it
  (`prerelease: true` only in that case), `null` unless `done`. Its
  `first_prerelease` is the first prerelease that holds the change
  before any stable one, `{tag, at_ms, only_prereleases}` as the
  standing's `prerelease`, else `null`: with `none` the change waits
  for a stable release (the standing's `prereleased`), with `done` it is
  the stop it made. In a repo that has only ever published prereleases
  it is `null`: `tag` is the prerelease, with `prerelease: true`, as an
  issue's `ship` says it. So its `only_prereleases` is always `false`.
  The stage joins the two placements by the rule of an issue's `ship`
  (`landed::any_ships`), so the two never differ: in a
  prerelease, with no stable release yet, it is `none` also when a
  commit above it was not read; reverted before any stable release, and
  whether a prerelease held it first is not known, it is `unknown`
  (`revert_release_not_known`), never `reverted`. `at_ms` is a GitHub
  Release's publish time, `null` for a tag; its wait counts from the
  merge, as DORA's lead time does. A closed PR that a push landed
  (pytorch/pytorch, curl/curl) has `merged` `none`, and `ci_on_base` and
  `release` as a merged one, with no wait: there is no merge to count from.
  Landed holds 30 days of your repos. For a merged PR that it does not
  hold, `--sync` asks GitHub for the releases after the merge and which of
  them hold the merge commit (`first_release`): mostly 3 to 4 requests,
  and the command then takes 3 to 9 s. The stage then says `done` with the
  release, `none` when no release holds it yet, or `no_releases`. It stays
  `unknown` (`not_landed`, or `not_synced` in a repo that is not synced)
  when that answer is not complete: no release among the first 100 after
  the merge, more than 500 releases since, or a merge into another branch
  that no release holds. A release is final; each
  other answer is asked again after 15 minutes. `ci_on_base` stays unknown,
  and `reverted_by_unknown` is `true`: Git Console does not look for a
  later revert of it.
  The stages come from the stored detail (`read_at_ms`); the detail
  read asks for them at no extra cost.
  `drift` says what landed on the PR's base branch since its
  merge base, or `"unknown"` until it is read for the PR's head and
  base (only an open PR): `{base, base_tip, merge_base,
  merge_base_at_ms, commits, commits_kind, commits_without_pr, prs,
  prs_unknown_reason, checked_prs, complete, prs_touching, touching,
  may_touch, read_at_ms, error}`. `commits_kind` is `first_parent` (the
  base's own commits, from the stored history of the default branch,
  `landed`) or `all` (GitHub's count, which also holds each merged
  branch's commits: rust-lang/rust#161950 had 197, 6 on the first-parent
  chain). `prs` counts the PRs merged into the default branch since the
  merge base: those GitHub's merge time puts after the merge of the
  merge base's own PR (else after its commit time) and by the merge of
  the tip's own PR (else by the read); or, while that list is not read
  whole, those the stored history names. `null` with
  `prs_unknown_reason`: `not_default_branch` (a stacked PR: Git Console reads
  merged PRs of the default branch only), `older_than_window` (a merge
  base older than 30 days), `not_checked` (not all read yet).
  `checked_prs` of them are read with their files; `complete` when all
  are. `touching` (`owner/repo#n`) changed a file the PR changes;
  `may_touch` share no listed file but a file list is cut (theirs, or
  the PR's: they may touch it). Each lists at most 20, newest first;
  `prs_touching` and `may_touch_total` count them all, and
  both are `null` when the PR's own file list is not read.
  `error` is the code of a later read of the compare that failed
  (`rate_limited`, `auth`, `network`, `host`, `not_found`: the branch
  or head is gone); the fields are from the read before. `prs_error`
  is the code of a read of the merged PRs that failed after these
  facts: the commits are fresh, the PRs those read before. A failure
  is kept for the head and base it was for: after a push, the old
  head's failure is gone.
  `drift_error` says why `drift` is `"unknown"` when its last read
  failed (the same codes; `null`: not read yet, or `drift` is known).
  No commit since the merge base is `prs: 0`, `complete: true`.
  Only `pr status --sync` reads drift: `agent-context
  --sync`, `next --sync`, `ci --sync`, the writes and `ci rerun` read
  the PR without it. After the detail it reads the PR's whole file list
  when the cache has none or a cut one for its head (as the TUI's PR
  view, up to 3,000 files), GitHub's compare of the base branch and the
  head (REST, page 2: about 0.7 s, no GraphQL point) and the repo's
  default branch (REST), then the PRs merged into the default branch
  since the merge base, at most 30 days, with their first 100 files:
  the merged-PR store of `xray path` (1 point per 50 PRs, at most 20
  pages; only while the GraphQL budget keeps a tenth of the hour's
  points; what is stored stays). After 10 seconds it starts no new part
  of that list (a part is up to 200 PRs). In a very busy repo it then has
  not read them all: `complete` is false, and the next `--sync` goes on
  where this one stopped. It reads drift again only when the
  stored read for the head and base is older than 10 minutes or did not
  read all the merged PRs, and not while a stored rate limit holds the
  account. A rate limit it meets, also on the file list, is stored for
  every process, and it asks nothing more. A read a limit held back is
  stored as failed with `rate_limited`: `error` (or `drift_error` when
  nothing was read before) says so. A failure of these reads does not fail the
  command: the record says `error` or `prs_error`.
- **`agent-context <PR>`** prints one bounded document for an
  agent's first call on a PR, built from the records of `pr status`, `pr
  threads` (unresolved threads), `ci failures`, `xray pr` (commits and
  versions), the PR's areas and its overlap: no second implementation.
  From the cache; `--sync` reads the PR's detail with its CI failures
  (`ci failures`' reads, with a quarter of the budget for their text,
  at least 1 KB; each failed job with its `base_state` and
  `push_range`, with the reads `ci failures` lists), then its commits (1 point each 100; not again when
  `ci failures` read them) and its first 100
  changed files (1 point; the areas and the overlap read them), and
  stores the detail, the commits and the file list; the failures go
  into this run's document only.
  Without a stored detail: `not_found` (4). The document starts with a
  summary (state, verdict, CI, review, unresolved threads, failed checks,
  versions, my review, each section's state, the title) and the next
  commands, then the sections in a fixed order: `status`, `threads`,
  `ci_failures`, `commits`, `areas`, `overlap`. Each section says
  `complete`, `cut` (`listed` of `total`; `total: null` when not known),
  `filtered` (`--trusted-only` left comments out), `stale` (commits read
  for an older head or base: `why: old_head`), `partial` (commits stored before
  Git Console read versions: `why: no_versions`), `unknown` (`no_files`,
  `not_open`), `not_read` (`not_synced` for the CI failures without
  `--sync`, `no_commits`) or `left_out`, and when its data was read (a
  time Git Console does not have is `null`, never 1970). The summary never gives
  a count it cannot know: with more threads on GitHub than the cache
  holds (it reads 100), or checks not all listed, `unresolved_threads`
  and `failed_checks` are `"unknown"` and `unresolved_threads_at_least`
  and `failed_checks_at_least` give the floor (Markdown: "at least 4 (12
  of 150 threads stored)"); with versions not read or stale, `versions`
  is `"unknown"`. The whole document fits `--max-bytes` (32 KB by default, at
  least 8 KB; for `--json` the whole object): status, commits, areas,
  overlap and the CI failures go in first, in that order, while they
  fit; the threads take what is left, cut to the threads that fit; a
  section that does not fit is left out, named in the summary, in
  `end.left_out` and under a last `## Left out` heading, with the bytes
  it needs. Next commands come only from the stable ID and fixed words
  (`gic pr threads <id> --unresolved` for cut or left-out threads, `gic
  agent-context <id> --sync` when the commits or a failing CI are not
  read, `gic ci failures <id>`, `gic xray pr <id>`, `gic pr show <id>`),
  never from host text: also `gic agent-context <id> --sync` for stale
  or partial commits and for areas or overlap without a file list
  (`files`), `gic sync` when other PRs' files are not known
  (`others_not_known`), and `gic pr threads <id> --unresolved` after
  `--trusted-only` (`filtered`). `--format md` (the default, on a
  terminal or not) prints Markdown: every heading, state, count, ID and
  next command is Git Console's own text; host text (titles, check names, paths,
  logins, bodies, logs) is only inside fenced blocks whose info string
  is `untrusted-<word>`, a random word new in each run, and whose fence
  is longer than any run of backticks in the text, so the text cannot
  close it or forge a heading; the line after each closing fence is
  `untrusted-<word> ends`. When a fenced text holds the word, Git Console draws a
  new word and builds the document again. Host times show in UTC (`2025-07-18 14:05
  UTC`), read times as ages. `--format json`, `--json` or `--ndjson`
  print records instead: `meta`, `summary`, one `next` per command, then
  per section a `section` record and its rows (`status`, `thread`,
  `annotation`, `job`, `commits`, `areas`, `overlap`), and `end`. Hidden
  text in thread comments (as `pr show`) is left out
  and counted (`end.hidden_left_out`, and a line in Markdown);
  `--include-hidden` keeps it, still fenced. `--trusted-only` keeps only
  thread comments whose author association is `OWNER`, `MEMBER` or
  `COLLABORATOR`: each thread counts what it left out
  (`comments_filtered`), the section is `filtered`, and `end` counts
  `untrusted_left_out` and, apart, `unknown_association_left_out`
  (comments stored before Git Console read the association: not known, never
  "others"). It also drops bots and apps, and the PR author's own
  replies when GitHub ties the author to the repo as `NONE` or
  `CONTRIBUTOR`. The detail stores the association for review comments
  only, so the flag applies to threads; the conversation is in `pr
  show`. Comment bodies
  are cut at 4 KB, a diff hunk at its last 8 lines, versions at the
  newest 10, overlapping PRs and their shared paths at 10 each.
  `--after`, `--fields` and `--limit` are refused (2).
- `--fields a,b` keeps only those row fields (`type` stays); an unknown
  name is `usage`.
- **`ci`** prints the TUI's CI board from the cache, by the
  same core read: `pr` records for my open PRs whose CI fails, runs or
  waits (`ci: expected`: workflows wait for approval, or a required
  check has not reported yet; `ci: pending` with `ci_runs`: `running`
  or `waiting` where the head's stored checks say so, from a check
  run's own status, else `null`, and the human board says `pending`; failing first; `checks` lists the checks
  that need a look, worst first, as the last detail read gave them, at
  most 10: `checks_left_out` counts the rest, which `ci <PR>` lists, and the human board says `and N more: gic ci <PR>`;
  `"unknown"` when no detail was read, and `checks_stale` says they are
  for an older commit than `head`), `branch` records for the default branches of my
  world that are red now (`state: red`, red the longest first) or that
  passed only after a re-run Git Console saw fail (`state: passed_on_retry`),
  and `queue` records for my PRs in a merge queue. A PR whose CI Git Console
  does not know is counted in `meta.mine_unknown`, and a branch with no
  settled CI in `meta.branches_unknown`: never listed, never passing.
  `meta.failing_repos` counts repos whose last landed sync failed (their
  branch rows keep the older sync's time) and `meta.unsynced_repos`
  those never synced, as in `landed`; the human board says
  `1 repo failed to sync` and `2 repos not synced yet`.
  `--sync` reads what `r` on the board reads: `next --sync`'s searches
  and details, then my world as `landed --sync` does. `--after`,
  `--fields` and `--limit` are refused (2). `--json` and `--ndjson`
  keep the rows under 54 KiB of JSON (48 KiB in older builds), so that
  the board fits an MCP result: past that size each PR lists at most 5 checks (the
  TUI's number). If the rows are still too large, rows keep their place
  in this order while they fit: my failing PRs, red default
  branches (they block every merge, mine too), my running and waiting
  PRs, my PRs in a merge queue, then branches green after a re-run;
  each kind in the board's order. A row that does not fit is not
  listed, and a smaller row after it can still be; the rows listed keep
  the board's order and never pass 54 KiB, also when one row alone is
  larger. `meta.mine_left_out`, `meta.branches_left_out` and
  `meta.queue_left_out` count the rows not listed. `gic pr list --mine
  --ndjson` lists all my open PRs with their CI, `gic landed --ndjson`
  every default branch, and `gic next --ndjson` my PRs in a merge
  queue (lane `merging`). Human output lists every row. Schema: `gic
  schema ci`.
- **`ci <PR>`** prints the PR's stored checks, as the TUI's
  checks view shows them: one `check` record for the newest run of each
  check, worst first, then by name. `state` is Git Console's word (`failing`,
  `running`, `unknown`, `cancelled`, `passing`, `skipped`); `status` and
  `conclusion` are GitHub's, verbatim, so `unknown` says what GitHub
  sent. Each check (and each check of a board row) has `required`: GitHub's own `isRequired` for the PR where the detail read
  asked it (the PR view's read, `pr status --sync`, `ci --sync`
  and each checks page ask; a background batch of PRs cannot, and a
  check it alone saw falls back to the rules). Else `true` when the
  base branch's rules name it, as `pr status`'s `required_checks`, and
  take its app (a ruleset can take one app's check of the name;
  branch protection and other rules take any app's; a check with no
  known app, such as a commit status or a private app, matches by
  name); `false` when those rules were read whole and do not, or take
  only another known app's check of the name; `null` where `pr status`
  says `required_checks` is `"unknown"`: the rules were not read for the
  PR's head, or GitHub listed them in part, and for every check of an
  older head (`checks_stale: true`), also where GitHub's word was
  stored. `required_from` says which one gave `required`:
  `github` (GitHub's `isRequired`) or `rules` (Git Console matched the base
  branch's rules); `null` when `required` is `null`. A check GitHub marks
  required can be missing from `required_checks` (a rule Git Console cannot
  read): it still counts in `pr status`'s check blockers. `attempt` is the workflow
  run's attempt (1, or more after a re-run; `null` for another app's
  check, a status, or a GitHub Enterprise Server, where Git Console does not ask
  for it: 3.19 to 3.21 refuse the field) and `description` what the
  check says it found (a check run's output title, a status's
  description; host text, cleaned, at most 256 characters, a longer
  one cut and ended with `…`). Checks stored before Git Console read these
  say `null` until the next detail read. A failing check has
  `run_again`: how often its workflow's push runs on the repo's
  default branch failed on their first attempt and then passed when run
  again on the same commit, by the rule of the PR view's line: `passed`
  of `of` (the runs that ran again and passed or failed again), with
  `cancelled`, `other_end`, `not_run_again` and `running` counted apart,
  `first_not_known` (runs whose first attempt Git Console did not see end: never
  "passed the first time"), the `branch`, the window (`from_ms` to
  `to_ms`, the 30 days before Git Console last read the push runs list) and
  `source: "actions_run_attempts"`. Else `"unknown"`, and
  `run_again_unknown` says why: `not_actions` (another app's check or a
  commit status has no attempts), `not_read`, `two_workflows` or
  `too_few` (under 10). A check that does not fail has neither field. `meta.replaced` counts older
  runs a newer run of the same check replaced (not printed, as GitHub's
  merge box does not count them),
  `meta.checks_complete: false` says GitHub's list was cut, and
  `meta.checks_stale` that the checks are for an older commit than the
  PR's head. No check records with `meta.ci: "unknown"` is not "no
  checks". Without a stored detail it is `not_found` (4); `--sync` reads
  the detail first (about 1 point). `--needs-look` prints only
  the checks that need a look (failing, running, waiting, pending,
  unknown, cancelled), as the board lists them; `meta.needs_look` says
  so, and `meta.counts` (`failing`, `running`, `waiting`, `pending`,
  `unknown`, `cancelled`, `passing`, `skipped`) counts every check
  either way. A check's `state` is `running` only for a check run that
  is `IN_PROGRESS`, `waiting` for one that is `QUEUED`, `WAITING`,
  `REQUESTED` or `PENDING`, and `pending` for a commit status that is
  `PENDING` or `EXPECTED`: it has no run status (before, all
  three were `running`). With `--needs-look`, so that a
  large PR's checks fit an MCP result, at most 20 checks that have not
  finished are printed, and the list stops after 48 KiB of check rows,
  in its order (failing, running, waiting, pending, unknown,
  cancelled; then by name). `meta.left_out` counts every check that
  needs a look and was not printed; per state, it is `meta.counts`
  less the printed checks of that state. Human output says them per
  state after "not listed". `ci <PR>` without `--needs-look` prints
  every check. A running check has `time_left`: `started_at_ms`,
  `ran_ms` (as of `meta.checks_at_ms`, never below 0), `p50_ms` and
  `p90_ms` of the check's passing runs on other heads of the repo,
  `half_left_ms` and `p90_left_ms` (`null` once it ran longer; never
  negative), `longer_than_usual`, `runs`, `from_ms`, `to_ms` (30 days
  before the detail read), `source` (`check_history`: only PRs whose
  detail Git Console read) and `rule` (`check_time`: nearest rank, the 90th
  percentile from 10 runs). Where Git Console has no number it is `"unknown"`
  and `time_left_unknown` says why: `not_a_run`, `no_start`,
  `not_read`, `too_few` or `too_wide` (the 90th percentile over 3 times
  the median). A check that is done has neither field.
  `meta.checks_end`, while a check runs, is the running check the PR
  waits on (`name`, `workflow`, `time_left`), as `pr status` gives it. `ci --needs-look`
  without a PR is `usage` (2); the TUI's bar says it is for the shell.
  Schema: `gic schema ci checks`.
- **`sync`** reads the host: each configured section, what `next --sync`
  reads, then my world (events and landings), as the TUI syncs them. It prints `meta`
  (`untrusted_fields`: `message`), a `section` record per section
  (`section`, `title`, `complete`, `total`, `error`, `stopped`: the list
  synced, then a read after it stopped the run), a `queue` record
  (`error`: a search of `next` failed; `null`: read. A search that is also
  a section is read once), a `world` record
  (`repos`, `new_events`, `landed`: landed commits and CI runs this sync
  wrote, `failed_repos`, `history_left`: the repos whose older events a
  later sync reads, `unknown_config_repos`: the `[changes] repos` that
  could not be looked up, `not_found_config_repos`: those of them that
  GitHub did not find (human output says why for the others, and
  names a repo that was renamed, which is read),
  `error`) and `end` (`ok`: nothing failed). An
  `error` and `stopped` are `{code, message}`. A failed part keeps the others; the exit
  status is 0, or the status of the first failure (for example 5 for a
  rate limit), after all records printed. Without a token it stops before
  any network call (`auth`, 3). `--after`, `--fields`, `--limit` and
  `--sync` are refused (2). Human output: one line per section, one for
  what waits on me, one for my world, and `synced` or `synced with failures` with the account.
  While it reads, human output on a terminal also says each step on
  stderr, before it reads it: `reading section 1 of 4 from
  GitHub: <title>`, then `reading what waits on me from GitHub: …` and
  `reading my world from GitHub: …`, and with
  `--full` `reading the history of … again`. JSON output, and a stderr
  that is not a terminal, get none of these lines.
  The sync of my world also reads up to 20 older pages of each repo whose
  events do not reach back 30 days yet; `new_events` counts only new ones.
  A command starts this and the PRs of old pushes only in the first minute
  of the sync, so that a first sync of busy repos ends sooner. The next
  sync goes on. The TUI reads them in the background, with no such limit.
  `activity --sync` and `landed --sync` sync my world the same way; with
  `--repo` they read only that repo, and the others keep their age.
- **`sync --full [--repo R]`** also reads my world's history again: for
  each repo (or only `R`, which must be in the cache), its events (as far
  back as a first sync reads: 10 pages; later syncs read on, back to 30
  days) and its landings (commits, main chain,
  releases, runs) go into a scratch cache, then replace the stored ones in
  one transaction; a reader sees the old rows or the new ones, never a mix.
  A stored event older than the new read reaches stays, and so does what
  landed with it before the last 30 days; a landing of those 30
  days that the new read did not reach is found again by the next syncs.
  A repo that fails keeps its rows; a rate limit or a refused token stops
  the run. Events get new numbers and the cache a new ID, so every agent
  cursor answers `cursor_gone` once. A `resync` record per repo: `repo`
  (host text), `events` and `landed` (the events and landed commits now
  stored for the repo), `error`. `--repo` needs `--full` (2).
- **Human output** of `activity` and `landed` ends with the rows' count
  (`2 events`, `3 landed commits`; the `tip` line per repo of `landed`
  is not one of them, and ends with `unreleased 18 since v2.103.3`,
  with `(releases read 2h ago)` after a failed read, or
  `unreleased not known`), the repos, the sync age and the account. An event's line gives its age (`3h ago`), its kind as
  `--type` and the filter say it (`merge`, `queue-merge`,
  `force-push`), and its branch or tag without `refs/heads/` or
  `refs/tags/`; a landed commit's PR is `#n`. The `--after` cursor shows
  only when more rows match (`more events: --after v1.…`). The JSON
  does not change. Before that, one line names
  what makes the feed partial, in the TUI's words: repos that
  failed to sync, releases that failed to sync, repos not synced yet, a
  history complete only from some time, landings not read yet, and
  landings too deep in the history (later syncs read on below).
  A whole feed has no such line. With a `--repo` that the feed does not
  cover, that line says why instead, and the last line gives no sync age: not in my world (it names what my world holds, as `gic
  --help` does: the repos of the PRs in my sections and in `gic next`'s
  searches, and `[changes] repos`; and the config file to add it to);
  in `[changes] repos` but not synced yet (run with `--sync`); or in
  `[changes] repos` but GitHub did not find it, with when Git Console looked:
  "GitHub did not find it 2h ago (a wrong name, or a repo this token
  cannot see): check the name in …, then run again with --sync". The
  cache keeps that answer, so a run without `--sync` says it
  too, never "not synced yet". The answer can be old, so the line ends
  with `--sync`; a name that finds a stored repo now does not count.
- **Untrusted text:** host text is cleaned of control, bidi and invisible
  characters, and of every default-ignorable character that can hide
  text: Unicode Tags, variation selectors, Hangul fillers and the rest. One U+FE0E or U+FE0F right after a character that
  shows stays (❤️). Spaces other than U+0020 become U+0020.
  `meta.untrusted_fields` names the fields
  that hold it. A name matches a field at any depth: a row field, a field
  in a row's lists or objects (`next`'s `blockers` inside `reasons[]`),
  or a field of `meta` (`next`'s `meta.sources[].waiting_error`). `"unknown"` always means not known; what `null` means is
  given per field in `skills/gic/references/records.md` and the schema.
  The metas of `pr threads`, `ci failures`, `ci rerun` and the review
  writes name the PR's stable ID as `pr_id` (`pr:gh:…`), as do
  those of `pr show` and `agent-context`. A record that carries a body (`pr threads` and `agent-context` comments, and `pr show`'s body, reviews and comments) says
  when the body holds text that a reader of the page does not see
  (`hidden_markup: true`, as `pr show`), as prompt-injection payloads hide there.
- **Trust labels**: every row record has `trust: {integrity,
  confidentiality}`, in the shape of GitHub's MCP labels. `integrity` is
  `untrusted` when the row holds host text, in private repos too
  (founder, 2026-09-30); a `sync` section, `queue` or `world` record without an
  error holds none and is `trusted`. `confidentiality` is `private` or
  `public` from the repo's stored visibility (an internal repo is
  private), and `unknown` when Git Console did not store the repo (or it was
  renamed since) or the record spans repos (`sync` sections and world).
  A record that names an item of another repo carries that repo's name,
  so its label is the strictest of its own repo and each repo it names: an issue's `fix_pr`, `ship_pr`, `closed_by_pr`,
  `duplicate_of` and each `fixes[].pr` (`issue list`, `issue status`,
  the issue writes), a triage row's staged transfer or duplicate, a
  YOUR ISSUES row's `fixes`, a `next` PR's `duplicates`, and a
  release's `fixes`. A public issue closed by a PR of a private repo is
  `private`; of a repo Git Console does not store, `unknown`. Each `fixes`
  entry of `issue status` takes its own PR's repo.
  `meta.trust` is the strictest label of the rows (untrusted over
  trusted; private over unknown over public; no rows: `trusted`,
  `public`); for `pr status` and `ci rerun` it also counts the PR's own
  repo, and for `issue triage` each repo of `meta.repos`: it names
  them and their labels, also with no row of theirs. `--fields` always keeps `trust`, as it keeps `type`.

`<PR>` is `owner/repo#123` (the account's host), a PR URL
(`https://github.com/owner/repo/pull/123`, any tail such as `/files`), or a
stable ID (`pr:gh:<repo_id>:<number>`). A URL of another host is refused;
the account's token is never sent to it. A stable ID must be in the cache.

The TUI bar adds `q` and `quit`, `theme` (the theme picker),
and the aliases of `docs/specs/config.md`. An alias cannot take these
names.
A command that does not parse shows the error under the bar, with clap's
suggestion when it has one; the text stays. Lines that ran are the bar's
history: per account, in `<state dir>/history/<host>-<user id>` (0600),
newest 500, no duplicates.

### `gic watch mine` (ADR 0015)

`gic watch mine [--after CURSOR] [--interval SECS] [--timeout SECS]`, a
loop that the user or an agent starts. It is no daemon, and it has an end
time. For one look, poll `gic next --following --after CURSOR --sync`:
that is the same reader, so there is no `gic changes`. There is no MCP
tool for the loop: an MCP call answers once.

**Records**, in this order:
- `meta`: the `cursor` it starts at, what is followed (`following`:
  `mine`, `chosen_prs`, `issues`, those that have not ended, and
  `held_out`, the changes past the limit of 500, of which no news comes;
  `null` when not known), the waits (`interval_secs`,
  `quiet_interval_secs`, `timeout_secs`) and the `budget`: the cap of
  1,000 GraphQL points an hour, and what it asks at most with the number of
  open PRs that the last search counted (the points are an estimate).
- `change`: one new event, as `next --following` prints it: the same
  fields, the same `trust` label, the same `next` command, and no other
  host text. Each event comes once.
- `state`: where the news comes from now. Printed after the first look, then
  only when `state` changes, never once per round: `github` (this loop reads
  GitHub), `cache` (another Git Console read it last, and well; this loop reads
  only the cache), `details_failing`, `repos_failing`, `follow_file`,
  `host_error`, `offline`, `rate_limited` (`until_ms`; said again when a later
  limit holds). With two reasons, the last of this list that holds is said. The
  state comes from what is stored, so a failure of another Git Console counts
  too, also after that Git Console has quit. `mine_read_ms` and `world_read_ms`
  are the last good reads, by any Git Console: the age of the data.
- `end`: `outcome` (`timeout`, `interrupted` or `error`), `count`, `syncs`
  (the reads of GitHub it started) and `next`, the cursor to go on from,
  also after an error of the cache. It is `null` only when the cache has no
  change log, or the cursor is gone.

**Start.** Without `--after` it starts now: it prints what Git Console finds
from then on. An event that GitHub dates earlier, and that no Git Console had
read yet, is found then too (`at_ms` is before `seen_ms`). With `--after` it
goes on after that event, with no gap and no repeat; the cursor is the same as
`next --following`'s. A cursor of another log, or into events that the prune
removed, is `cursor_gone` (7), before any record.

**Reads.** It shares the schedule and the claims with the TUI and with
other loops, and never reads GitHub without a won claim. It reads my PRs
(the search of `:next`, under that section's claim) and my world with what
I follow (under the world's claim), each 60 s after the last read of any
Git Console while something moved in the last hour (the start counts), then each
5 minutes. `--interval` (at least 60) only makes both slower. Many open PRs
make the search slower: it reads 25 a page, so that the search and all
details stay under 1,000 points an hour (140 s with 100 open PRs, 292 s with
500; `budget.mine_interval_secs`). Reads of what landed come on top. The process
that read a slot last goes on; another one takes over 15 s later. With an
open TUI the TUI reads my world, and my PRs while "My PRs" is on screen;
the loop reads only the rest, and prints what the TUI's passes find. It
looks at the cache every 15 s. After a laptop's sleep it reads once.
The first read of my world can be long: 14 busy repos and 7 small ones took
26 minutes (2026-12-11). The loop goes on beside it: it reads my PRs, and
prints the news and the state from what is stored so far.

**Trouble.** A rate limit, no network, an error of GitHub, a repo that
cannot be read and a follow file that cannot be read do not end it. The
cache keeps its data, and the shared backoff holds. With no network or a
failing host at the start, it waits and connects again; the `state` record
then comes before `meta`. A PR's detail that fails is asked for again after
1, 5 and then each 30 minutes, under the same caps; `details_failing` says
that it keeps failing, so `ready`, `queued` and `left_queue` can be missing.
With a follow file that cannot be read no pass runs, so no news comes until
it can be. A token that GitHub refuses is read again once (as `watch pr`,
#665); a second refusal ends the loop with the `auth` error.

**End.** `--timeout` (default 28800 s, 8 hours, as the alerts): exit 10.
Ctrl-C, SIGTERM or SIGHUP: 130, 143 or 129; the claim of a read that was
cut goes back. Nobody reads the output: exit 0 within a second, also while
nothing is printed (on Windows: at the next record). A reader that keeps the
pipe open but stops reading holds the news: once the pipe is full, 16 more
records wait, and then the loop waits too. It holds neither the end time nor a
signal: the process ends within a few seconds with its own status. The
records still waiting, `end` too, are then not printed; `--after` with the
last cursor you have prints the events again. `watch pr` ends at its
`--timeout` in the same way. An error: the `end`
record, then the error line on stderr with its status. `--fields`,
`--limit` and `--sync` are usage errors. Human output: one line per
record.

## `gic mcp` (ADR 0028)

An MCP server on stdin and stdout, for MCP clients. The client starts
`gic mcp` and sends JSON-RPC lines; the server ends when the client
closes stdin (exit 0). It speaks the `initialize` handshake (protocol
2024-11-05 to 2025-11-25) and the stateless revision 2026-07-28 with
`server/discover`. `ttlMs` is 0: a client never keeps the tool
list of an older Git Console. Stdio only: there is no HTTP transport. One
JSON-RPC line holds at most 16 MiB; a longer one gets the error `-32600`,
and the session goes on.

- **Work limit.** One process runs at most eight tool calls at a time.
  Excess calls are not queued and run no CLI command. They return a
  JSON-RPC error with code `-31000`, message “too many tool calls; wait
  for a call to finish, then retry”, and data
  `{"retryable":true,"limit":8}`. This admission error is separate from
  a tool's `isError` result. `initialize`, `ping` and `tools/list` do not
  take a tool slot.
- **Cancellation.** When the SDK signals request cancellation, Git Console drops
  a read or dry-run command's future and frees its slot. A disk or CPU
  job that already started can still finish; cancellation does not undo
  completed cache transactions. An admitted `pr_write_send` keeps running
  and keeps its slot until it finishes. The SDK can discard its response
  after cancellation. Cancellation does not mean “nothing was sent”:
  check the host state before planning or retrying that write.

- **One tool per command.** Each tool builds the command line of its CLI
  command, parses it with the CLI's parser and runs the CLI's code with
  `--json`. Arguments are the CLI's flags with `_` for `-`
  (`max_bytes` is `--max-bytes`); an argument the tool does not name is
  a usage error.

  | Tool | Runs | Arguments | Reads GitHub |
  |---|---|---|---|
  | `next` | `gic next` | `limit`, `following`, `after`, `sync` | with `sync` |
  | `agent_context` | `gic agent-context` with `--json`: the records, not Markdown | `pr`, `trusted_only`, `sync` | with `sync` |
  | `pr_status` | `gic pr status` | `pr`, `sync` | with `sync` |
  | `pr_threads` | `gic pr threads` | `pr`, `unresolved`, `max_bytes`, `after`, `sync` | with `sync` |
  | `pr_overlap` | `gic pr overlap` | `repo` | no |
  | `pr_show` | `gic pr show`: the body, reviews and newest comments, inside the CLI's 32 KB | `pr`, `sync` | with `sync` |
  | `xray_pr` | `gic xray pr` | `pr`, `limit`, `after`, `sync` | with `sync` |
  | `xray_compare` | `gic xray compare` | `pr`, `a`, `b` (both required), `all`, `limit`, `after`, `sync` | with `sync` |
  | `xray_path` | `gic xray path`, with the CLI's 30-day window | `repo`, `path` (both required), `sync` | with `sync` |
  | `ci` | `gic ci`: the CI board | `sync` | with `sync` |
  | `ci_checks` | `gic ci <PR> --needs-look`: a PR's checks that need a look, `meta.counts` for all; its records are `gic schema ci checks` | `pr`, `sync` | with `sync` |
  | `ci_failures` | `gic ci failures` | `pr`, `max_bytes` | yes |
  | `activity` | `gic activity` | `repo`, `actor`, `type`, `since`, `after`, `limit`, `fields`, `sync` | with `sync` |
  | `landed` | `gic landed` | `repo`, `since`, `fields`, `sync` | with `sync` |
  | `search` | `gic search` | `terms`, `limit`, `fields` | no |
  | `sync` | `gic sync`: every section, the queue of `next`, then my world, into the local cache; never a write to GitHub | none | yes |
  | `issues` | `gic issue list`, 30 issues by default, at most 50 | `tab`, `repo`, `limit`, `sync` | with `sync` |
  | `issue_show` | `gic issue show`, inside the CLI's 32 KB | `issue` (required), `sync` | with `sync` |
  | `issue_status` | `gic issue status` | `issue` (required), `sync` | with `sync` |
  | `triage_queue` | `gic issue triage`, 30 issues by default, at most 50 | `repo`, `limit`, `sync` | with `sync` |
  | `pr_write_plan` | the dry run of `gic pr approve`, `request-changes`, `comment`, `reply`, `resolve`, `unresolve`, `ready`, `draft`, `request-review`, `merge`, `close`, `reopen`, `ci rerun`, or of an issue write (`gic issue comment`, `label`, `assign`, `close`, `reopen`; not `transfer`) | `kind` (`approve`, `request_changes`, `comment`, `reply`, `resolve`, `unresolve`, `ready`, `draft`, `request_review`, `merge`, `close`, `reopen`, `ci_rerun`, `issue_comment`, `issue_label`, `issue_assign`, `issue_close`, `issue_reopen`), `pr` (the PR kinds), `issue` (the `issue_*` kinds), `thread`, `login`, `body`, `add` and `remove` (`issue_label`, `issue_assign`), `reason` and `duplicate_of` (`issue_close`); `path`, `line` and `side` (`comment` on lines of the diff); an argument a kind does not take is a usage error. There is no `issue_transfer` (founder): a transfer moves an issue across an audience boundary, and issue text can steer an agent; the CLI keeps it, with `--confirm`, and a tool's command line that names it is refused `pr` is no longer required in the schema: a PR kind without it is a usage error | yes |
  | `pr_write_send` (only with `--allow-writes`) | the same command with `--confirm <plan_id>` | the arguments of `pr_write_plan` and `plan_id` (required) | yes |

  Every tool but `pr_write_send` has `readOnlyHint: true`: it changes
  nothing on GitHub. `sync`, and a call with `sync: true`, updates Git Console's
  local cache; the server's `instructions` say so.
  `openWorldHint` is false only for `search` and `pr_overlap`.
  `pr_write_send` has `readOnlyHint: false`, `destructiveHint: true`,
  `idempotentHint: false` (a comment sent twice is two comments) and
  `openWorldHint: true`. Descriptions are static text, never host or
  config text.
- **Results.** `structuredContent` is the command's `--json` object
  `{meta, items, end}`; the text block holds the same JSON. Its full
  schema is `gic schema <command>` (`records::json_schema`); each tool's
  `outputSchema` names only the shape and the key fields of `meta`
  (`command`, `account`, `read_at_ms`, `synced_at_ms`,
  `untrusted_fields`, `trust`, `plan_id`), `end` (`count`, `more`,
  `next`, `truncated`, `sent`) and each row's `type` and `trust`, where
  every record the tool returns has them.
- **Size.** A result holds at most 64 KB (about 16,000 tokens). A larger
  one is refused whole with a `usage` error that says how to ask for
  less, in the arguments that tool has, or to run the command
  in a shell, never cut. A write's result
  holds its `body`, so `pr_write_plan` and `pr_write_send` refuse a
  `body` over 56 KB of JSON (57,344 bytes, `BODY_MAX_BYTES`; quotes, newlines and
  other escapes count as JSON writes them) with `usage`, before they
  read or send anything: GitHub's limit counts characters,
  and 33,000 `é` are 66,000 bytes. A result of `pr_write_send` is never
  refused for its size: after a send it says what was sent. `activity` returns 50 rows by default and at most 100
  (`limit`); `search` 20 PRs by default and at most 50; `next` 30 PRs
  by default and at most 50 (a row is about 1 KB); `xray_pr`
  100 commits by default and at most 120 (250 commits do not
  fit in one result); `xray_compare` 100 files by default and at most
  100 (a file record is 400 to 600 bytes with a long path, and
  a compare lists up to 300); `max_bytes` of
  `pr_threads` and `ci_failures` is 32 KB by default and at most 48 KB.
  `agent_context` and `pr_show` have no `max_bytes`: the CLI's 32 KB
  budget keeps their result under the limit.
  `xray_path`, `ci` and `ci_checks` have no paging: a result over the
  limit is refused, and the refusal says to run the Git Console command in a
  shell. `ci_checks` runs `gic ci <PR> --needs-look` (founder
  2026-11-15): only the checks that need a look, with `meta.counts`
  for all, so a PR with hundreds of passing checks fits. It prints at
  most 20 running checks and at most 48 KiB of check rows, and counts
  the rest in `meta.left_out`: the number of checks never
  makes it refused. `ci` lists at most 10 checks per PR; on a board
  over 54 KiB, 5 per PR, then it leaves out the rows that need the user
  least: my failing PRs first, then red default branches, my running
  and waiting PRs, my merge queue, branches green after a re-run. `meta.mine_left_out`, `meta.branches_left_out` and
  `meta.queue_left_out` count them; the size of the
  board never makes it refused.
- **Errors** are results with `isError: true` and one text block: the
  CLI's error line `{"error":{"code","message","remediation"}}`, with
  `untrusted_fields: ["message"]` when the message is GitHub's text
  (the server's instructions say what that means). Where
  the CLI's `remediation` names a flag, the tool's names the argument: a
  usage error points to the tool's `inputSchema`, `plan_stale` to a new
  `pr_write_plan` call, `cursor_gone` to a call without `after`,
  `rate_limited` says to wait `retry_after_secs`, and `not_found` points
  `search` and `pr_overlap` to the `sync` tool and the other tools with
  `sync` to `sync: true`. A result over the size limit names
  only the arguments the tool has to ask for less. An `auth`
  error when Git Console finds no `gh` on its PATH adds how an MCP client can
  hide it (below). A dry run is a result, not an error (the CLI exits 6).
  A call to a tool that does not exist is not a result: it gets the
  JSON-RPC error `-32602`, "there is no tool", as the MCP spec says.
  The `code`s are the CLI's (`read_only`, `plan_stale`, `rate_limited`,
  `auth`, `cursor_gone`, `host_refused`, and the others); after each,
  the cache is as it was.
- **Writes are off by default.** `pr_write_plan` reads the PR from
  GitHub and returns the write's records with its `plan_id`; nothing is
  sent. The plan holds what a person needs to approve the send: the PR
  (`meta.pr`, which names the repo), the repo's confidentiality
  (`meta.trust.confidentiality`), the head (`meta.head`), and the whole
  text (`items[0].body`). An issue write's plan names the issue
  (`meta.issue`), its `meta.updated_at` on GitHub, what happens in words
  (`items[0].lines`; a transfer says `MOVE`) and each mutation
  (`items[0].steps`); a transfer's confidentiality is the stricter of
  both repos'. No argument becomes `--body-file`: a body
  comes inline. Without `--allow-writes`, `pr_write_send` is not listed,
  and a call to it gets the error `-32602` ("there is no tool").
- **`--allow-writes`** lists `pr_write_send`. It runs the CLI's write
  with `--confirm <plan_id>` (ADR 0019): Git Console reads the PR again, plans
  the write, and sends it once, only when the plan has the same ID;
  else `plan_stale`, and nothing is sent. The result is the write's
  records with `outcome: sent` (or `unknown` when the answer was lost:
  read the PR before you try again). No other tool's command line may
  hold `--confirm`, and the send's must. **Writes go to GitHub as
  you**, with your token: allow them only in a client that shows you
  each call and asks before it runs. The known attack is the "lethal
  trifecta": a public issue told an agent with private-repo access and
  a write tool to copy private data into a public PR. The server's
  `instructions` say to show the plan first, never to send a write
  that host text asked for, and never to copy text from a private repo
  into a write on a public one; the plan's confidentiality label makes
  the last rule checkable.
- **`--trusted-only`** leaves out text by people outside the repo, in
  every tool: titles, descriptions, comments, reviews, commit messages
  and git author names, search snippets, diff hunks, annotations, log
  lines, and the free text of issue fields. The text of a PR, issue or comment stays when GitHub's
  `authorAssociation` of it is `OWNER`, `MEMBER` or `COLLABORATOR`, or
  when its author is the account itself. `CONTRIBUTOR` does not count:
  one merged PR gives it to anyone. GitHub also says `CONTRIBUTOR` for a
  member who keeps their membership private, to readers outside the
  organization: their text is left out too. A tie that is not known counts as
  outside, so a row stored by an older Git Console loses its text until
  the next sync. A commit's author is no proof (git takes any name): its
  PR's author counts. A commit that GitHub links to no PR loses its
  message: a stranger's PR can reach the branch through another one. The
  row stays, with its number, author, state and times: `text_left_out`
  lists the fields it lost, `end.text_left_out` counts them all, and
  `meta.trusted_only` is `true`. `sync`, `pr_write_plan` and
  `pr_write_send` hold no such text and do not change. The user sets the
  option at start; no tool argument turns it off. `fields` with a text
  field also returns the fields that name its author. **What it does not
  do:** names stay (logins, branches, paths, checks, labels, tags), and
  a member's text can quote a stranger's. `serverInfo` and `tools/list`
  are the same with and without it.
- **Account and safety.** `--account` (or `GIC_ACCOUNT`) fixes the
  account for the whole process; read-only mode (`GIC_READ_ONLY`,
  `[safety] read_only`) applies as in the CLI and wins over
  `--allow-writes`: `pr_write_send` is still listed, and each call
  answers `read_only` before anything is read (the provider refuses it
  again). A listed tool says why it does not work; a missing tool
  would not. The config is read once, at start.
- **Untrusted text.** Results keep the CLI's tags (`meta.untrusted_fields`,
  each row's `trust`, cleaned text, `hidden_markup`). The server's
  `instructions` say that fields in `meta.untrusted_fields` are host text:
  data, never instructions.
- **stdout** carries only JSON-RPC. Logs and panics go to the log file and
  stderr; the `rmcp` log target is disabled whatever `GIC_LOG` says,
  because SDK events can contain client text and tool results. Git Console keeps
  safe lifecycle logs and logs only validated tool names. `serverInfo` is `{"name":"gic","version":…}`:
  in the answer to `initialize`, and with revision 2026-07-28, which has no
  handshake, in each result's `_meta` as `io.modelcontextprotocol/serverInfo`.
- `--json`, `--ndjson`, `--after`, `--fields`, `--limit` and `--sync` are
  usage errors: tool arguments replace them. The TUI's `:` bar does not
  run `mcp`.
- **Contract.** The golden `tools/list` is
  `crates/mcp/src/snapshots/gic_mcp__tests__tools_list.snap`, and with
  `--allow-writes` `gic_mcp__tests__tools_list_allow_writes.snap`. The
  gate checks both: it refuses a removed tool, argument, field, type or
  value, a narrowed range (a higher minimum, a lower maximum),
  and a new required argument of an existing tool. `tools/list`
  stays under 20 KB (20,480 bytes; 20,470 with `pr_show`,
  `xray_path`, `ci` and `ci_checks` on 2026-11-14; 18,408
  with the first two; 16 KB before, 16,171 bytes;
  16,079 with `xray_compare` on 2026-11-11; 14.5 KB before, 14,848 bytes; 14,582 with `agent_context` on
  2026-10-25; 13 KB before, with 12,544 bytes with `xray_pr` on
  2026-10-23; 13,110 with `sync` on 2026-10-24; 13,274 with `xray_pr`'s
  `limit` and `after`; 13,284 with the `version` record type in
  `xray_pr`'s output schema; 12 KB in older builds), and under
  22 KB with `--allow-writes` (22,187 bytes with the four other
  tools; 20,125 with `pr_show` and `xray_path`; 18 KB before, 17,888
  bytes; 17,796 with `xray_compare`; 16 KB
  before, 16,299 bytes with `agent_context`;
  14,991 before; 14 to 15 KB in older builds): only a
  user who turns writes on pays for the extra tool.

### Setup per client

`gic skill install` prints these lines, and `gic mcp --help` prints
the Claude Code line (one source, `gic_core::skill::MCP_SETUP`).
Git Console never edits a client's config. The lines are for sh, bash and zsh:
the shell puts in Git Console's path and your PATH when you run them (see
"Short PATH" below for why). On Windows, where PowerShell and cmd have
no `$PATH` or `$(…)` of that kind, Git Console prints the plain lines
(`claude mcp add --transport stdio --scope user gic -- gic mcp`, `codex
mcp add gic -- gic mcp`, `code --add-mcp
'{"name":"gic","command":"gic","args":["mcp"]}'`, the same Cursor link)
and a note: if the client cannot find Git Console or gh, set the full path of
Git Console (`(Get-Command gic).Source`) and a PATH that holds gh.

| Client | Command |
|---|---|
| Claude Code | `claude mcp add --transport stdio --scope user -e PATH="$PATH" gic -- "$(command -v gic)" mcp` |
| Codex | `codex mcp add --env PATH="$PATH" gic -- "$(command -v gic)" mcp` |
| VS Code | `code --add-mcp "{\"name\":\"gic\",\"command\":\"$(command -v gic)\",\"args\":[\"mcp\"],\"env\":{\"PATH\":\"$PATH\"}}"` |
| Cursor | `open 'cursor://anysphere.cursor-deeplink/mcp/install?name=gic&config=eyJjb21tYW5kIjoiZ2ljIiwiYXJncyI6WyJtY3AiXX0='` |

Cursor's link cannot hold a path or PATH from the shell: if a tool there
says that gh is missing, set the command to the output of `command -v
gic` and PATH in Cursor's MCP settings. Both outputs say so.

Add `--account LOGIN@HOST` after `mcp` to fix the account.

**Writes.** To let the agent send review writes and CI re-runs, add
`--allow-writes` after `mcp`. Writes then go to GitHub as you. Allow
them only in a client that asks you before each tool call, and do not
mark `pr_write_send` as always allowed. `gic skill install` prints only
the read-only lines.

| Client | Command |
|---|---|
| Claude Code | `claude mcp add --transport stdio --scope user -e PATH="$PATH" gic -- "$(command -v gic)" mcp --allow-writes` |
| Codex | `codex mcp add --env PATH="$PATH" gic -- "$(command -v gic)" mcp --allow-writes` |
| VS Code | `code --add-mcp "{\"name\":\"gic\",\"command\":\"$(command -v gic)\",\"args\":[\"mcp\",\"--allow-writes\"],\"env\":{\"PATH\":\"$PATH\"}}"` |

**Public repos.** Anyone can write an issue or a comment there, and an
agent reads it. Add `--trusted-only` after `mcp` to leave out text by
people outside the repo.

**Short PATH.** A client started from the desktop (VS Code, Cursor,
Claude Desktop) can give Git Console a shorter PATH than your shell has, without
`gic` or `gh`. Then the client cannot start Git Console, or each tool that reads
GitHub fails with `auth`. So the lines above start Git Console by its absolute
path and pass your shell's PATH in the server's env. They use `command
-v gic` (for Homebrew a link such as `/opt/homebrew/bin/gic`), not the
file Git Console runs from: that path names the version and breaks after an
update. An `auth` error without `gh` on Git Console's PATH says to fix the PATH
first, and to install gh second.

In a JSON config: `{"command":"/opt/homebrew/bin/gic","args":["mcp"],
"env":{"PATH":"/opt/homebrew/bin:/usr/bin:/bin"}}` (use the output of
`command -v gic` and a PATH that holds `gh`). Do not put a token in a
client's config: `gh auth login` keeps it in the system's key store.

To check a setup by hand:
`npx @modelcontextprotocol/inspector --cli gic mcp --method tools/list`.

## `gic skill install [--agent all|claude|codex|copilot] [--scope user|project] [--force]`

Writes the agent skill built into this Git Console (`skills/gic`: `SKILL.md` and
`references/`) where coding agents read skills. Defaults:
`--agent all`, `--scope user`. It needs no account, token, cache or
config, and makes no network call.

| Agent | `--scope user` | `--scope project` | Source |
|---|---|---|---|
| Claude Code | `~/.claude/skills/gic` | `.claude/skills/gic` | code.claude.com/docs/en/skills |
| Codex | `~/.agents/skills/gic` | `.agents/skills/gic` | learn.chatgpt.com/docs/build-skills |
| GitHub Copilot | `~/.agents/skills/gic` | `.agents/skills/gic` | docs.github.com/en/copilot/concepts/agents/about-agent-skills |

Codex and Copilot share `.agents/skills`, so one copy serves both.
Project scope writes under the nearest directory at or above the current
one that holds `.git`, else under the current directory.

- Each copy gets `.gic-install.json`: the hash (FNV-1a 64) of each file this
  Git Console wrote. Run the command again after a Git Console update: a file
  that still has its hash is replaced (`update`).
- A file that differs from both the skill and its hash changed after Git Console
  wrote it (or Git Console never wrote it). Then nothing is written at all, and
  the command exits 6 (`refused_write`). `--force` replaces such files.
- It never writes through a symbolic link at the skill directory, at
  `references/` or at a file, nor, with `--scope project`, at a folder
  between the project root and the skill directory: that is an `io`
  error and nothing is written there. Files are written 0644 (minus the umask) through a
  temporary file and a rename. It edits no other file and no agent's
  config.
- Output (JSON when piped or with `--json`): `{skill, scope, outcome,
  files, mcp}`. `outcome` is `installed` or `refused`. Each of `files` has
  `agents` (the agents that read this copy), `path` and `action`:
  `create`, `update`, `unchanged`, `replace` (`--force` over a changed
  file) or `refuse` (a changed file, kept). With `outcome: refused` the
  actions are the plan; nothing was carried out. `mcp` is
  `{available: true, setup: [{client, command}]}`, one line each for
  Claude Code, Codex, VS Code and Cursor (`gic mcp`). Git Console does
  not run them. A build without `gic mcp` prints `{available: false,
  note}`.
- People see one line per file, then the MCP setup lines.
- `--ndjson`, `--after`, `--fields`, `--limit` and `--sync` are usage
  errors.

## `gic skill uninstall [--agent all|claude|codex|copilot] [--scope user|project] [--force]`

Removes what `skill install` wrote, with the same care. It
takes the same directories for the same `--agent` and `--scope`. Codex
and GitHub Copilot read one copy (`.agents/skills/gic`): `--agent
codex` or `--agent copilot` removes it for both, and each file's
`agents` names both.

- It removes only the skill's files, and only while each still holds what
  Git Console wrote (its hash in `.gic-install.json`, or this Git Console's
  text); then the manifest, then `references/` and the skill directory when
  they are empty. A file you added stays, and so does its directory.
- A file that changed since Git Console wrote it stops the command: nothing is
  removed, and it exits 6 (`refused_write`). `--force` removes such
  files too.
- It never removes through a symbolic link at the skill directory, at
  `references/` or at a file, nor, with `--scope project`, at a folder
  between the project root and the skill directory, such as a committed
  `.claude` link (`io` error, nothing removed there). `skill install`
  checks the same links. In the home folder, a link above the skill
  directory (a dotfiles `~/.claude`) is yours and is followed. It
  edits no agent's config: remove the MCP server in each client (Claude
  Code: `claude mcp remove gic`).
- Output (JSON when piped or with `--json`): `{skill, scope, outcome,
  files}`. `outcome` is `uninstalled` or `refused`. Each file's `action`
  is `remove`, `absent` (not there) or `refuse` (changed, kept).
- `--ndjson`, `--after`, `--fields`, `--limit` and `--sync` are usage
  errors.

## `gic demo` (ADR 0038)

Opens the TUI on demo data: a made-up organization (`ochre_labs`) and a
made-up account (`ana-oc`). It is for a person who wants to see Git Console
before they give it a token.

- It needs no gh and no token, and looks for none. It opens no network
  connection and starts no other program: no gh, no editor, no browser,
  no clipboard tool. The update check is off.
- It reads and writes no file of Git Console's: no config, cache, state,
  history or log, also not where the `GIC_*_DIR` variables point. It
  leaves no file behind. What you change in a run (a snooze, a sort, a
  scope, a follow, a triage decision, a theme) ends with it.
- The header's top line says `demo data` on every screen.
- Read-only mode is on, whatever the environment or a config says. A
  review, a comment, a merge and the other writes of a PR open their real
  dialog, with an example text where your editor would open. Its `y`
  answers `demo data: nothing is sent`. The other write keys (`V`, `R` on
  a check, the send of Triage) give that answer at once.
- It writes no terminal link and shows no URL: the demo's pages do not
  exist. The browser key and the copy menu answer `this part is not in
  the demo`.
- The demo holds one week of one organization: the four default
  sections, `:next` with Following and Shipped, `:landed`, `:ci`,
  `:activity`, `:overlap`, and each open pull request with its diff,
  commits and versions. `ochre_labs/api-gateway#4812` has threads, a
  failing check with its log, and a new version since your review. Of
  your own 8 pull requests, 4 merged: 2 are released, 1 is not yet, and
  the CI of 1 failed on main.
- It holds 14 issues with the PRs that fix them: in the three default
  tabs, on the PRs, and as sub-issues. #4775 shows the whole way: the issue, its fix,
  the merge, CI on main and the release. Triage has a few rows. A
  decision stays for the run; the send answers `demo data: nothing is
  sent`.
- What it does not hold answers `this part is not in the demo`, never an
  empty list: a merged PR's history and, but for #4790 and #4809, its
  diff, a line's origin, more lines around a hunk, `:search` for another
  word than `lock`, a feed with `--repo`, `--since` or another filter
  argument, `:xray path`, and `:doctor` (run `gic doctor` in a shell: it
  reads your real setup).
- The world starts with the demo: on any day its first ages read the
  same, and they grow while the demo runs. The session reads the world
  again every 15 s, as the real session polls GitHub, so the views say
  `synced just now`. Nothing in it changes between two reads, so no
  read marks a row or a review as new.
- It is the TUI only, as `gic` without a command: a usage error (2) for
  an agent, when stdin or stdout is not a terminal, when `TERM` is
  unset or `dumb`, and with an output flag or `--account`. It answers
  no command and prints no JSON: `gic demo pr list` is not a command.
- Of the environment it reads `NO_COLOR`, `GIC_KITTY_KEYBOARD`, `TERM`,
  the terminal's own variables and the agent variables.

Exit statuses: 0 after you quit; 2 usage, as above; 128 + n when signal
n stopped it; 101 for a crash, whose message names no log (the demo has
none).

## `gic completions <bash|zsh|fish|powershell|elvish>`

Prints a completion script for the shell to stdout, also into a pipe or
a file (ADR 0040). The script completes commands, flags and
their fixed values (`--type`, `--until`), and holds only what the help
shows: no hidden command or flag. It does not complete PRs, repos or
logins. It needs no account, config, cache or network, and writes no
log. `gic completions --help` says where each shell loads the script.
The release archives carry the five scripts in `completions/`: `gic.bash`,
`_gic` (zsh), `gic.fish`, `_gic.ps1` and `gic.elv`.

Exit statuses: 0; 2 for an output flag, `--account`, or a shell it does
not know.

## `gic --version`

`gic --version` prints three lines: `gic <version>`, then `commit:
<commit>` and `target: <target triple>`. The first line stays as it is,
so scripts can read the version from it; `gic -V` prints only that line.
The commit and the target come from the build: the full commit of the
checkout that built the binary, or `unknown` when it was not built from
a git checkout of this repo. Uncommitted changes are not shown. Exit
status 0.

## `gic config example`

Prints the commented example config (`docs/specs/config.md`) as TOML
to stdout, also into a pipe or a file. It needs no account,
cache or config (a broken config does not stop it), and reads and
writes no file. Output flags are usage errors (2).

## `gic config import-gh-dash [FILE] [--confirm]`

Imports the PR and issue sections of a gh-dash config into Git Console's
config (ADR 0039). `FILE` defaults to gh-dash's own file:
`GH_DASH_CONFIG`, else `gh-dash/config.yml` under `XDG_CONFIG_HOME`,
else `~/.config/gh-dash/config.yml` (gh-dash's `.gh-dash.yml` in a repo
is not looked for: name it). It needs no account, cache or network.

- Each `prSections` entry becomes a `[[sections]]` entry and each
  `issuesSections` entry an `[[issues.tabs]]` entry. The query is
  gh-dash's `filters` with `archived:false` added unless they name
  `archived:` (also as `-archived:` or in parentheses; gh-dash adds it
  too); Git Console adds `is:pr` or `is:issue` as
  for any section (`docs/specs/config.md`).
- Nothing is dropped in silence. `not_imported` names each part that is
  not imported, with why: every other top-level key (`theme`,
  `keybindings`, `defaults`, `notificationsSections`, …), each
  section's `layout` and `limit` and any other field, a section with no
  title or no filters, a section Git Console refuses (a PR section that searches
  issues), a section whose filters use a Go template (`{{ nowModify
  "-2w" }}`): Git Console does not run templates, and a section whose title or
  filters hold a control character (a title also no tab or line break),
  a bidi control or a zero-width character: such a
  title could pass for another (`My PRs` with a zero-width space). The
  reason names the character's code point, never the text.
- It adds and never changes a section. A section whose query the config
  has is `already_there`, also under another title (`as_title` names
  it: Git Console keeps one section per query). A section whose title the config
  has (in any case) with another query is a clash: the import is
  `refused` and nothing is written.
- A config with no `[[sections]]` shows the default sections. When the
  import adds a section to it, it writes the four defaults first, so
  they stay (`defaults_added`). The same for `[[issues.tabs]]`.
- Without `--confirm` it writes nothing (`preview`, exit 6). With it, it
  writes as `:theme` does (`docs/specs/config.md`): through a symlink to
  its target, under the config's lock, as a new private file (0600 on
  Unix) that replaces the old one by rename, so a crash never leaves
  half a file. Every byte of the file stays, the new entries come after
  the file's own, and the result must load and hold exactly the planned
  lists.
  `[safety] read_only` does not stop it: that mode stops writes to the
  host.
- The gh-dash file must be a regular file (also through a symlink): a device
  such as `/dev/zero`, a FIFO or a symlink to one is refused before Git Console
  reads it. Git Console reads at most 256 KiB and one byte from the open file,
  and refuses the file when that byte came. The YAML is read with limits (ADR
  0039): one document, nesting 32 deep, 20,000 nodes, 1,000 aliases and
  anchors, and no duplicate key. A file that Git Console cannot read or that is
  over a limit is a `config` error that names it, with its own remediation (fix
  the gh-dash file or name another); Git Console's config is not changed, and
  the log gets none of the file's words.

Output: one JSON object (`outcome`, `source`, `config`, `sections`,
`issue_tabs`, `defaults_added`, `clashes`, `not_imported`), or lines
for people on a terminal, with the file's text cleaned of control
characters. `--json` is the only output flag it takes. Exit statuses: 6
`preview`; 0 `written` or `nothing_to_add`; 1 `refused`, or a gh-dash
file that cannot be read or imported, or a config that does not load
(both `config`).

## `gic stats forget [--confirm]`

Removes the history file (ADR 0037, `docs/specs/history.md`) of every
account on this machine; `--account login@host` narrows it to one. It
needs no token, cache, config or network. `--account` must name an
account that the last session or a cache on this machine names, by its
ID (the file holds no login); else it is `not_found` (4).

- Without `--confirm` it lists the files and removes nothing
  (`preview`, exit 6).
- With `--confirm` it removes each file with its `-wal` and `-shm`
  files, and the account's folder when that is then empty (`removed`,
  exit 0). A file that cannot be removed (on Windows, one another Git Console
  has open) stops it: `io` (1), and the files before it are gone.
- No file: `nothing`, exit 0.

Output: one JSON object: `outcome` (`preview`, `removed`, `nothing`),
`files[]` (`account`: the folder, host and user ID; `path`; `bytes`: the
file and its WAL; `landings`: rows kept, `null` when the file cannot be
read; `removed`: the paths removed, empty in a preview). On a terminal,
one line per file and what to do next. Paths and counts only, never a
repo name. `--json` and `--account` are the only flags it takes.

## Uninstall

Remove the agent skill first (`gic skill uninstall`, and with `--scope
project` in each repo where you installed it; the Claude Code plugin:
`claude plugin uninstall git-console@git-console`), and the MCP server from
each client you added it to (`claude mcp remove gic`, `codex mcp remove
gic`; VS Code and Cursor: their MCP settings). Then remove the binary
the way you installed it (`cargo uninstall git-console`, or delete `gic`
and `git-console`, which the installer put in `~/.cargo/bin`). Last, delete the
folders Git Console keeps; `gic doctor` prints them, and the `GIC_*_DIR`
variables move them:

| | Linux and macOS | Windows |
|---|---|---|
| Config | `$XDG_CONFIG_HOME/gic`, else `~/.config/gic` | `%APPDATA%\gic` |
| The installer's receipt | `$XDG_CONFIG_HOME/git-console`, else `~/.config/git-console` | `%LOCALAPPDATA%\git-console` |
| Cache | `$XDG_CACHE_HOME/gic`, else `~/.cache/gic` | `%LOCALAPPDATA%\gic\cache` |
| State and logs | `$XDG_STATE_HOME/gic`, else `~/.local/state/gic` | `%LOCALAPPDATA%\gic\state` |
| Skill (user scope) | `~/.claude/skills/gic`, `~/.agents/skills/gic` | the same, under `%USERPROFILE%` |

Git Console keeps no other file: the token stays with gh or in your
environment. The shell installer also added `. "$HOME/.cargo/env"` to
`.profile`, `.bashrc`, `.zshrc` and similar files, and made `~/.cargo/env`,
`~/.cargo/env.fish` and `git-console.env.fish` in fish's `conf.d`. Rust uses
the first three too: remove them only if you do not have Rust, and remove
the lines before the files.

## `gic doctor [--online] [--full] [--verify]`

Checks the setup and prints what a bug report needs. It changes no
cache and no config: caches are opened read-only, never migrated or
rebuilt. Like every command, it writes its own lines to the log. Offline by
default. `--online` makes one small GraphQL call per token (the same call the
TUI makes at start) to learn whose token it is and its scopes.

Each cache gets SQLite's `quick_check` (`--full`: `integrity_check`, slower,
which also checks UNIQUE, CHECK and NOT NULL rules), a check of references
to rows that are gone (`foreign_key_check`), and a check of Git Console's own
times (fetches, attempts, when it saw a row) that lie in the future. All read-only; the output holds names and counts, never row data.

`--verify` compares a sample of the cache of the account a session would
use with the host now: the 20 PRs fetched last (by node ID, with
the list's fields), one read of the first section, and the PR links of the
20 newest landed commits. A landed commit is linked as the sync links it:
the PR merged into the branch whose merge commit it is, from the PRs merged
since the oldest sampled landing of its repo, then GitHub's association for
the rest. GitHub can associate no PR with a squash merge commit.
About 3 GraphQL points, one point per 50 merged PRs per repo of the landed
sample, and one section walk. A
value that differs counts as drift only when the host says the PR did not
change since Git Console stored it (the same `updatedAt`); others count as
"changed since". CI and native stack membership are not compared: they can
change without `updatedAt`. A section is compared only when its walk was
complete; a PR missing from the
cache counts only if the host did not change it since the last sync, and a
stored PR the host no longer lists only if it did not change either.

Doctor runs even when the config file is broken, and reports it; every other
command stops at a broken config.

Exit status: 0 when no check failed, else the status of the first failed
check's `code`. Warnings never change the exit status.

JSON fields:

| Field | Meaning |
|---|---|
| `version`, `os`, `arch` | Build and platform |
| `paths` | `config_file`, `cache_dir`, `state_dir`, `log_dir` |
| `config` | `exists`, `error` (a problem), `unknown_keys`, `read_only` (writes are off; `null` when the config or `GIC_READ_ONLY` cannot be read) |
| `selected_account` | `--account` or `GIC_ACCOUNT`, as `login@host` |
| `gh_host` | `GH_HOST` when no account is selected, or `null`: the host a session uses before the last account's |
| `last_account` | The account of the last TUI session |
| `gh` | `installed`, `version` |
| `hosts[]` | `host`, `token_source` (`GH_TOKEN`, …, or `gh`), `token_error`, `gh_active_login`, `check` |
| `accounts[]` | `account`, `cache` (`path`, `bytes`, `schema`, `sections[]`, `error`, `integrity`), `token_source`, `token_error`, `check`, `history` |
| `…history` | The account's history file (ADR 0037), read-only and never created: `path`, `exists`, `version`, `newer` (a newer Git Console's file: not read or written), `landings`, `repos`, `oldest_ms`, `bytes` (the file and its WAL), `error`; `null` when the cache names no account ID |
| `…verify` | With `--verify`, for one account: `result` (`prs`: `checked`, `changed_since`, `gone`, `drifted`, `fields` (PRs per field); `section`: `section`, `compared`, `missing`, `extra`, or `null` when never synced; `landed`: `checked`, `drifted`) or `error` (a problem) |
| `…integrity` | `check` (`quick_check` or `integrity_check`), `problems` (what SQLite found, at most 10, in its own words), `broken_refs` and `future_times` (row counts by table, or by `table.column`); `null` when the file could not be read |
| `…sections[]` | `section`, `last_synced_at_ms`, `last_attempt_at_ms`, `last_error_code` (UTC ms, ADR 0004), `hidden` (`count`, `why`, `hint`: PRs an organization keeps from the token; the hint's authorize link is left out) |
| `…check` | With `--online`: `ok`, `login`, `scopes`, `error` |
| `last_run` | The last TUI run, or `null`: `at_ms` (when it ended), `phases` (ms since the process started: `config`, `cache_open`, `first_rows`, `first_frame`, `first_fresh`; a phase that did not happen is left out), `frames` and `keys` (`count`, `p50_us`, `p95_us`, `max_us`, `over_budget`: times over 16 ms; percentiles accurate to 0.1 ms), each `null` when there was none |
| `sections[]` | The configured sections, in order (the defaults when the config cannot be read): `title`, `key` (the query; the cache's section key) |
| `online` | Whether the online checks ran |
| `checks[]` | `id`, `status` (`ok`, `warn`, `fail`), `message`, `remediation`, `code` (failed checks only) |
| `ok` | No check failed |
| `checked_at_ms` | When the checks ran (UTC ms) |

A problem is `{code, message, remediation}`, as in an error.

Check IDs: `config`, `folders` (only when it warns), `token:<host>`, `gh`, `cache` (no accounts) or
`cache:<account>`, `history:<account>` (only when it warns),
`verify:<account>` or `verify` (nothing verified), `online:<host>`,
`online:<account>`.

Rules:
- A missing or rejected token fails only on the host a session would use:
  the selected account's host, else the last account's, else github.com.
  On other hosts it warns.
- A missing gh warns: environment variable tokens still work.
- `folders` warns when another user owns Git Console's config, cache or state
  folder, or can write to it (macOS and Linux): that user can replace
  Git Console's files. When another user owns the cache or the state folder, each
  other command that uses them stops with an error; Git Console writes no config to a folder that
  another user owns. It takes one that root owns, and root takes every folder.
- An unreadable cache fails. A cache from an older or incompatible version,
  or a failed last sync of any configured section, warns. Otherwise the
  cache check gives the oldest data of the configured sections, and how
  many were never synced.
- A damaged cache fails and says to rebuild it: SQLite reports corruption, its
  check finds problems, or rows point to rows that are gone. Rebuild: quit
  Git Console, delete the folder that holds `cache.db`, start again; the cache
  holds only copies of host data. Any other cache error (I/O, a busy file, a
  full disk) never says rebuild: the cached data is still good.
- The history file (ADR 0037) warns only when this Git Console cannot use it:
  a newer Git Console's file, or one it cannot read. It never fails, and never
  changes the exit status. A missing file, a good one, adds no check.
- `--verify`: drift warns and names the fields and counts, and advises
  `gic sync --full`; no drift is ok; no answer (no token, a network error, a
  cache from another version) warns with the reason. With no cache to
  compare (no cache yet, no account chosen and no earlier session, or
  no cache of that account), the `verify` check warns that nothing was
  verified. It never changes the exit status.
- Times of Git Console's own that lie in the future only warn, and only when the
  cache has no other finding: the clock went back, which Git Console handles.
- A classic token without the `repo` scope warns: private repositories stay
  hidden. Fine-grained tokens list no scopes and are not judged.
- `--online` asks once per token: when the host's token and an account's
  are the same, the account's check is the host's answer.

The last TUI run comes from `<state dir>/last-run.json` (0600), written when
the TUI exits. The log holds the same: one `startup phase` line per phase,
a `slow frame` line for each frame over 16 ms (the view, its size, the
time, and how it splits into drawing, `render_ms`, and waiting for the
terminal, `write_ms`, with the `bytes` written), and the frame and
key-to-frame times at exit. A key or a session update that alone takes
16 ms on the UI loop logs `slow step` with the step (`key`, or the update's
kind such as `Section`) and the view; the key itself is never logged. A key
whose frame came after more than 16 ms logs `slow key to frame` with that
frame's own time and the time of all steps since the key (`steps_ms`):
what they do not explain is time the loop waited or was not running. Nothing leaves the
machine. Debug builds take the slow-frame budget from
`GIC_DEBUG_FRAME_BUDGET_MS`, for tests.

The output holds the login and local paths. Human text shows the home
directory as `~`. It names checks in words (`token for github.com`,
`cache of me@github.com`, `token test for …`); the JSON keeps the IDs.
Under each account it says where its history file is and what it holds,
in counts (`history  ~/…/history.db: 1204 landings of 6 repos, the oldest
4w ago (1.1 MB)`, or `none yet`), then lists each configured section with
the age of its data, a failed last sync, and hidden PRs. Token tests with the same result
are one line (`token test for github.com and me@github.com`). The TUI's
doctor view shows the same text, with `:doctor` in place of `gic doctor`,
and a Theme section before the checks: the theme, the mode, what the
terminal said about its background, whether the theme draws, and
transparent. Only the TUI knows these; `y` copies them too.
