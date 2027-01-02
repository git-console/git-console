# Changelog

All notable changes are listed here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Each PR that changes behaviour adds a line under "Unreleased". The release
tool copies the matching section into the GitHub release notes.

## Unreleased

### Added
- The view of a folder (`:xray path`, `gic xray path`) lists the CODEOWNERS rules
  that can decide who owns a file in it. It said only that rules apply to files.
  JSON: `rules` and `rules_total` in the `owners` record, whose section now says
  `complete` for a folder (#6).
- Comment on lines of a diff. In the diff, `J` puts a cursor on a line, `j` and
  `k` move it, `J` and `K` choose more lines, and `c` writes the comment. The
  question shows the file, the lines and their code before anything is sent.
- `gic pr comment --path FILE --line N` (or `N-M`, and `--side old` for removed
  lines) does the same in a shell, with the dry run of every write, and
  `pr_write_plan` over MCP takes `path`, `line` and `side`.
- A pull request that merged long ago says which release had it first. Open it,
  or run `gic pr status <PR> --sync`. Before, only the last 30 days had one.
- `:landed --repo owner/name` and `:activity --repo owner/name` read any
  repository: press `r`. It needs no config and no restart, and the repository
  stays for 14 days.

### Changed
- `s` in the diff changes the layout at the first press. On a wide screen with
  one column it only changed the word in the header.
- Landed shows the first rows of a repository that is new to gic in seconds:
  3 s in place of 10 s for `cli/cli`, about 10 s in place of 26 s for
  `pandas-dev/pandas`.
- Group names (`WAITING ON ME`, `CHECKS`, `Today`) have more contrast: 4.5:1 or
  better on every theme. Column heads stay as they were (#29).

### Fixed
- Commands that start at the same time on a new computer no longer fail with
  "database is locked", as the first commands of an agent did.
- `:xray path` and `gic xray path` find a renamed repository by its old name. They
  read it from GitHub and then said "not read". Two reads of one repository at the
  same time, as agents do, no longer lose what one of the two paths is.
- An account with no pull request sees what it can do. Landed and the CI board
  said "not read yet", although there was no repository to read.
- A debug build (`cargo run`) no longer ends with "overflowed its stack" at the
  first read of a repository. The released builds had room and did not crash.
- Landed links a commit to its pull request also where the project closes the
  pull request and does not merge it, as curl, PyTorch, Apache Spark, Node.js,
  OpenSSL, PHP and Go do. Every such change read as a direct push that skipped
  review. Where the pull request is not certain, `pr` says `unknown`.
- A renamed repository is found by its old name, as in `--repo facebook/react`,
  `:pr show facebook/react#1`, `[changes] repos` or the query of a section. They
  said "has not synced yet" or "not found", and a section listed 0 pull requests.
- A section or an issue tab that names only repositories GitHub does not know
  says so. It listed 0 rows.
- A pull request that a push landed and GitHub calls closed goes on to its CI on
  main and its release, in Follow, Shipped and its own view. It read as "closed
  without a merge", and following it ended there.
- A section you open is read at once, also while `gic` still reads a long list
  of another section. It waited for that whole list: more than a minute for 450
  pull requests. The long read goes on, and its rows are kept (#63).
- An issue tab you open is read at once too. It waited a minute for a tab of 800
  issues (#70).

## 0.1.2 - 2027-01-02

`gic sync` now also fills the queue, and a first sync of busy repos ends minutes
sooner. The queue, a pull request and its log say more often why something waits
or failed. CI, reverts and merges on main are known in many more cases.

### Added
- `C` in the checks of a merged pull request opens the checks after the merge.
  When CI failed there, the view says so: its own checks can all have passed.
- `gic next`: `after_changes_requested` says what came after a change request
  that stands: `pushed` or `asked_again`.
- `D` in a pull request opens the diff since your review, in one key. The head
  of SINCE YOUR REVIEW names it.

### Changed
- The queue and the pull request say `changes requested, pushed since` once the
  branch moved after the review, and `asked again` once you asked the reviewer.
- The queue at 80 columns says `main red since` and `main CI fails` whole.
- The MCP tools `activity`, `landed` and `search` name the fields most questions
  need, so an agent can ask for less. A month of cli/cli is 53 KB whole and 16 KB
  with five fields.
- A pull request with a failed check says `C opens the log` on its CHECKS line.
- A comparison that starts at the version you reviewed, or at the first one,
  goes to the newest version: `T`, then `c`.
- The CI board says how many more default branches pass.
- `gic landed --repo R --sync` and `gic activity --repo R --sync`, and the MCP
  tools `landed` and `activity` with `repo`, read only that repo from GitHub.
  Before, they read every repo of your world first: minutes with a few busy ones.
- Your own pull request no longer offers approve or request changes, which
  GitHub refuses. Once GitHub can merge it, the footer offers `m merge`.
- The tab key's hint names the tabs there are (`tab/1-4`), and `z` in the
  Snoozed tab says `wake`.
- A filter that hides every row names the command that looks everywhere, such as
  `:search lock`. The command box says when nothing matches.
- `gic demo`: approve, comment, merge and the other writes of a pull request
  open their real dialog, so you can learn them. `y` sends nothing, and says so.
- `o` in the diff opens GitHub at the line on screen, not at the top of the
  page. `y` there also copies a link to that line.
- `gic sync` also reads what `gic next` shows, so one command fills the cache for
  a script or an agent. Its records have a new one, `queue`.
- The first `gic sync` of very busy repos ends minutes sooner: the next sync
  reads the older events, and the output says for how many repos.
- The older landings of a busy repo are read in less than half the time: 53 s
  instead of 137 s for 500 landings of microsoft/vscode.

### Fixed
- `:search #4772` and `:pr show #4772` keep the number. The command box read
  `#` as the start of a comment.
- `*` on a row whose pull request is not stored says where to follow it. It did
  nothing.
- Following and Shipped say `ready to merge` and since when, as the queue does.
  They said `approved, not merged yet` with `?` for the time.
- The log shows the whole error when it is wider than the screen. At 80 columns
  the file and the line were cut off.
- The queue at 80 columns says why a pull request waits, such as `3 commits
  since`. It said `re-review asked · ⋯`.
- SINCE YOUR REVIEW counts the files of the pull request apart from the others
  that differ, so the count agrees with the diff.
- Landed says `the only change after green 1a2b3c4`, not `1 change since green`,
  which read as another change.
- A failed job's log opens at its cause more often. Git Console now knows the
  failure lines of Jest, Vitest, Playwright, pytest, JUnit, PHPUnit, .NET,
  TypeScript, npm, make and others, and puts a failed test before error texts
  that passing tests and passing steps print. `gic ci failures` gives its bytes
  to those lines first.
- Issues marks a fix whose reviewer asked for changes with `✗`, as every other
  list does, not with the `◉` of one in review.
- The command box no longer matches letters from the middle of other words:
  `:range` ran "wrap or cut long lines".
- A diff title cut at the edge of the screen ends in `⋯`.
- `gic demo`: the x-ray of a pull request opened from the queue knows its
  threads.
- `gic demo`: Enter on a red branch of the CI board leads to the failing log, and
  `:landed` and `:activity` take their filters.
- A change that was taken back reads as reverted also when the revert names only
  the pull request ("Reverts #12"), or nothing but its title. Before, the first
  was not known, and the second showed the change as released.
- In a public repo that is not yours, a commit with no CI says so for as long as
  GitHub provably keeps the repo's CI history. Before, it said "unknown" after one
  day: 126 of 139 changes of ghostty in a month.
- A list of several hundred pull requests or issues no longer takes twice as long
  after GitHub stopped one slow page: later pages get their full size back.
- Landed shows a merge that GitHub's activity feed leaves out (1 in several
  hundred on busy repos), and Follow goes on to its CI on main and its release.
  Who merged it, and when, comes from the pull request.
- CI on the default branch says failed or cancelled for far more commits of a
  busy repo. It was `unknown` until the failed checks were read by name, a few
  per sync: 391 of the 502 landings of home-assistant/core.

## 0.1.1 - 2027-01-02

A section that names several repos is no longer empty. A list that was never
read says so. An agent can be kept away from text by people outside a repo.

### Added
- `gic mcp --trusted-only`: the agent gets no titles, descriptions, comments,
  commit messages or logs by people outside a repo. Each answer says what was
  left out. Rows also carry GitHub's `author_association`.

### Changed
- `gic mcp`: a call to a tool that does not exist is now a JSON-RPC error
  (`-32602`), not a tool result. For clients of MCP revision 2026-07-28, each
  result names its server.
- New data for a full CI board takes about half as long to draw (3 ms, not 6,
  on Apple silicon): the old board is freed on its own thread.
- `Shipped` shows SINCE, the time that Following shows: a released change counts
  from its release. Before, its AGE was the time of the merge or of the opening.
- A change whose CI fails on main says since when: the end of the first GitHub
  Actions run that failed. It stays `?` after a re-run.
- With no token that works, the first screen also names `gic demo`, which needs
  none. The title of the x-ray keeps its margin when it wraps.

### Fixed
- `gic next`, `gic pr list`, `gic issue list` and `gic issue triage` exit with 4
  and say what to run when GitHub was never read for that list. Before, they
  printed no rows with exit 0, which a script or an agent reads as "nothing
  waits".
- A section or an issue tab that names several repos, organizations or authors
  (`repo:cli/cli repo:astral-sh/uv`) lists the items of all of them. Before, it
  was empty, also after `gic config import-gh-dash`.
- A change that landed more than 30 days ago keeps the release that holds it.
  Before, Git Console said that the release was not known.
- `gic next --following` and `gic watch mine`: a merged pull request shows its
  last review decision, not the one Git Console saw before the merge.
- Following says since when changes are requested, as the queue does.
- The header no longer says `opening #…` after the pull request is open.

## 0.1.0 - 2027-01-01

The first public release. Git Console follows every change on GitHub, from
review to release, for you and your agents.

### What you can do
- **See what waits on you.** `gic` opens on every pull request that needs you,
  across all your repos, with the reason.
- **Follow a change after the merge.** Its path is review, merge, CI on main
  and release. Git Console says when a change leaves that path, and `Shipped`
  shows what reached a release.
- **Find what turned main red.** `:landed` names the first landing that failed
  after the last green run. Two keys open the failed job's log at its first error.
- **Review.** The diff has word changes, syntax colour and each thread under its
  line. The x-ray shows every version of a pull request, also after a force push.
- **Work on issues.** Lists, a triage queue, and the release that holds the fix.
- **Search** pull requests, comments and commits in the local cache, offline.
- **Script it.** Every view is a command that prints JSON. `gic mcp` serves the
  same data to coding agents, read-only unless you allow writes.

### Good to know
- Git Console takes its token from the GitHub CLI, or from `GH_TOKEN`. It needs
  no config file.
- Each write is shown and confirmed first. Reads change nothing.
- No telemetry.

### Known limits
- GitHub only. GitHub Enterprise Server is not yet tested on a live server.
- On Windows the tests run each week, not on each change.
- Names, keys and JSON output can change before 1.0. The changelog says so.

Try it without a token: `gic demo`.
