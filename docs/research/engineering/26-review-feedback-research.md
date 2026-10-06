# Founder review (NEX-87): findings and research

Date: 2026-10-04. Code at `624519c`. The founder's review NEX-87 lists
about 50 points: thoughts, bugs, speed, improvements, direction and UI.
Each point was checked in the code and, where it shows on screen, in a
live run (release build, tmux, scratch directories, public repos only).
Research covers what is new since docs 15 to 25; it does not repeat them.
Evidence: **H** source, docs, issue or live run; **M** secondary source;
**L** not checked. The issues that act on this doc are listed at the end.

## 1. Speed: what the user waits for

- **Drawing is fast.** In a live run, 119 keys and 202 frames all took
  under 16 ms (p50 2.1 ms, p95 8.6 ms). **H**
- **Data waits on one lock.** Every GitHub request holds one client lock
  for its whole run, in arrival order, with 250 ms between starts
  (`github/src/client.rs:503-510`). `d` after 6 s idle: 2.0-2.3 s to the
  diff; 50 ms after opening a PR: 4.2-6.4 s; on a busy run up to 10.6 s.
  The read behind `v` takes 0.27-0.38 s itself; the dialog draws nothing
  while it waits (`app.rs:1606`). **H** (NEX-154)
- **Cold start.** First frame 54 ms; 76 PRs were in the cache at 7.4 s
  but shown at 14.9 s, after the waiting-workflow reads. **H** (NEX-154)
- **Landed history.** 10 pages of 100 events per repo per sync, repos in
  a row, older pages never read later (`core/src/events.rs:29, 145-176`).
  A cold start with 7 repos took about 6 minutes for one day; 7 and 30
  days stayed incomplete. **H** (NEX-162)
- **A public-only config still reads private repos.** The built-in
  `:next` searches (author, review-requested, reviewed-by `@me`) run on
  the alerts timer and add their repos to "my world"
  (`cache/read.rs:1143-1161`). Live checks must expect this. **H**

## 2. Data accuracy

- **Review state.** `reviewDecision` is `null` when the base requires no
  approval, even after an approval (hashgraph-online/hol-guard#3537).
  `latestReviews` keeps each person's last review, comment-only too: an
  approval followed by a reply shows "commented" (cli/cli#14475);
  `latestOpinionatedReviews` is the right field. Thread resolution does
  not change `reviewDecision` (deepmodeling/abacus-develop#8074). **H**
  (NEX-151)
- **Old snapshots from the runs list.** Since about 2026-09-01,
  `actions/runs` sometimes answers with a list weeks old
  (github.com/orgs/community/discussions/206725, /209383). ngt's upsert
  takes the later fetch, so a run can go back from `completed` to
  `in_progress` (`cache/write.rs:1840`). **H** code, **M** GitHub
  (NEX-152)
- **Sync state.** Activity counts world repos that never synced as
  synced (inner join, `cache/read.rs:1349-1366`). **H** (NEX-144)

## 3. Command bar and input

- Up/Down walk the history; only Ctrl-N/P move in the list. **H**
- Cmd+Backspace: Ghostty sends Ctrl-U; iTerm2 has no default; kitty and
  WezTerm send SUPER+Backspace with the kitty protocol, which ngt does not
  map; Terminal.app sends nothing. Option+Backspace arrives as
  ALT+Backspace. Windows Terminal sends 0x08 for Ctrl+Backspace, read as
  Ctrl-H over SSH and WSL. **H** (ghostty.org/docs/config/keybind,
  sw.kovidgoyal.net/kitty/keyboard-protocol, iterm2.com/3.5 docs)
- Missing-argument errors lose the argument's name (`grammar.rs:690`).
  Help is wrapped twice and not scrolled; clap lacks `wrap_help`. **H**
- Value completion exists only for `--section` (`complete.rs:118-125`).
  fish and nushell attach a value completer per argument; Claude Code
  shows each command's argument hint. **H** (NEX-153, NEX-159)

## 4. Navigation and filters

- **k9s:** every `:` command clears the stack and pushes one view; only
  drill-downs push; `[`, `]`, `-` re-run history entries
  (github.com/derailed/k9s `internal/view/app.go`). Helix's jumplist skips
  an entry equal to the newest. gitui and gh-dash use tabs for top-level
  views. **H**
- **Inboxes:** Linear hides snoozed items with a display toggle and a
  count (linear.app/docs/inbox); Superhuman's "remind if no reply" is
  ngt's "wakes when the PR changes". **H**
- **Filters:** k9s `/` regex and `/!`, one-key toggles (Ctrl-Z faults);
  fzf `|` for OR; Linear `F` writes chips and saves display options per
  view; GitHub's filter menus write qualifiers into the text box; gh-dash
  `t` toggles "this repo only". GitHub search drops rows for OR and
  parentheses (gh-dash #955); a local filter avoids it. **H**
  (NEX-158, NEX-159)

## 5. PR view

- Gerrit `N`/`P` threads, `e`/`E` expand all; GitLab `n`/`p` go to the
  next *open* thread; octo.nvim `]t`/`[t` and folds from `isCollapsed`;
  gh-dash PR #891 shows the last lines of `diffHunk` above a thread.
  Schema fields: `isCollapsed`, `isOutdated`, `IssueComment.isMinimized`,
  `minimizedReason`. **H**
- Markdown: gh renders with glamour and strips HTML; tui-markdown is a
  proof of concept; pulldown-cmark 0.13 has GFM task lists and alerts. **H**
  (NEX-161)
- Size and conflicts: `additions`, `deletions`, `changedFiles` and
  `mergeable` in the search query keep its cost at 1 point; on 50 open
  cli/cli PRs, 13 were CONFLICTING. **H** (NEX-160)

## 6. Diff view

- **Colour defects:** syntax colour replaces the add/remove colour on the
  whole line; the `ansi` theme draws strings and comments green and JSX
  red; changed words take the token colour; unequal blocks get no word
  changes. **H** live captures (NEX-155)
- **Navigation in other tools:** hunk and tuicr `[`/`]` hunks, tuicr
  `{`/`}` files, delta `n`/`N`, Gerrit Shift+M "reviewed, next".
  hunk picks split view at 120 columns. **H** (github.com/modem-dev/hunk,
  github.com/agavra/tuicr)
- **What users ask:** GitHub's "Files changed" feedback thread (3,258
  comments, github.com/orgs/community/discussions/163932): "viewed" 360
  comments / 883 upvotes, expand/collapse 228 / 565, speed 192 / 493,
  file tree 106 / 291. delta #359 and gitui #1294: split by width. **H**
- `PullRequestChangedFile.viewerViewedState` (VIEWED, UNVIEWED,
  DISMISSED) costs 1 point. GitHub and Reviewable fold generated files
  (Linguist names and `linguist-generated`). **H** (NEX-156)

## 7. CI and change flow

- Users want CI on their own PRs, the default branch red, and the merge
  queue (lazygit 0.64 PR checks, gh-enhance, GitHub's merge panel). Top
  ask: re-run failed jobs while the run goes on (community #73156, 373
  upvotes). **H**
- Datadog and Trunk call a test flaky when it fails and passes on the
  same commit. ngt can show "passed on retry" from `run_attempt`. **H**
- A supply-chain incident was found only because a direct push to the
  default branch had no PR (community #197873): mark such pushes. **H**
  (NEX-162)

## 8. Correlation in the agentic era

- Agents open PRs in parallel: in 33,596 agent PRs, 40% of repos had
  several open at once; 20% of same-agent and 42% of cross-agent pairs
  conflicted in a simulated merge (arXiv 2607.04697). **M**
- Provenance is in trailers: `Agent-Logs-Url` (Copilot, 2026-03),
  `Entire-Checkpoint` (Entire), `Co-Authored-By`, `Assisted-by` (Linux
  kernel rule, 2025-12), `Made-with`. Swarmia detects AI work by such
  rules. **H**
- LLM scores (CodeRabbit effort, Qodo blast radius, LinearB review time)
  do not publish their inputs; rule-based scopes (Mergify, CODEOWNERS)
  are reproducible. **M**
- `files(first:100)` on 50 PRs in one search costs 1 point;
  `codeowners.errors` and deployments cost 1 point each. **H** (NEX-166)
- Measured for NEX-173 (2026-10-06, 8 runs each, interleaved, median):
  `files(first: 100) { totalCount nodes { path additions deletions
  changeType } }` in the 25-PR section search took cli/cli 3.52 s
  against 3.48 s without, zephyr 4.20 s against 4.07 s: within noise
  (one run without it hit HTTP 502). Read apart in `nodes(ids:)`: 100
  zephyr PRs, 761 files, 1 point, 2.5 s (median of 4); `totalCount`
  equalled `changedFiles` on all 100. ngt reads it apart, only for new
  heads, 50 PRs per query. **H**

## 9. Agents

- Playwright ships `playwright-cli install --skills` and calls a CLI the
  best fit for coding agents (github.com/microsoft/playwright-cli).
  Claude Code loads MCP tools on demand since 2026; Checkly (2026-07)
  found CLI and MCP now use about the same tokens. **H**
- Agent Skills became an open standard on 2025-12-18 (agentskills.io).
  Paths: `.claude/skills` (Claude Code), `.agents/skills` (Codex),
  `.github/skills`, `.claude/skills`, `.agents/skills` (Copilot).
  `gh skill` (gh 2.90) and `npx skills add` install for many agents. **H**
- `AI_AGENT=<name>` is Vercel's proposed shared variable; Claude Code
  sets `CLAUDECODE=1`. Vercel CVE-2026-44479 leaked `--token` values into
  JSON hints. **H** (NEX-164)

## 10. Platforms, updates and other hosts

- Targets: macOS arm64/x86_64, Linux musl arm64/x86_64, Windows x86_64.
  Tests run on Ubuntu only; Windows gets a weekly `cargo check`. **H**
- Updates: gh, Codex CLI, k9s and atuin show a notice (one GET at most
  every 1-24 h, not in CI, not without a TTY); lazygit and rustup
  self-update their own binaries only; helix, starship, ripgrep do
  nothing. gh 2.91 turned on telemetry by default (2026-04) and was
  criticised. dist `github-attestations` and GitHub immutable releases
  give signed, fixed releases. **H** (NEX-165)
- Hosts: Entire is a layer on GitHub, not a host (entire.io). GitLab
  second, then GitHub Enterprise Server, Gitea/Forgejo, Azure DevOps,
  Bitbucket. The protocol must model thread status as an enum, approvals
  apart from reviews, iterations, and HTTP 200 throttling. **H** (NEX-9)

## Conclusions

| Issue | What |
| --- | --- |
| NEX-151 | Review state: `null` decision with approvals; `latestOpinionatedReviews` |
| NEX-152 | Old runs-list snapshots must not overwrite newer run states |
| NEX-153 | Command bar: arrows, Cmd+Backspace, errors, help, `:pr`, `:doctor` |
| NEX-154 | User requests before background reads; dialogs open at once; rows sooner |
| NEX-155 | Diff colours |
| NEX-156 | Diff navigation, file tree, Viewed state, generated files |
| NEX-157 | One status line and one freshness model |
| NEX-158 | Navigation model, `:next` tabs, key rule, `d` in the list, copy menu |
| NEX-159 | `/` everywhere, drafts, facets, sort, value completion, search qualifiers |
| NEX-160 | Size and conflicts in the list and PR view; wide terminals |
| NEX-161 | PR description and thread outline |
| NEX-162 | `:ci` board, richer flow rows, landed history sooner |
| NEX-163 | Decide: merge, close and other writes |
| NEX-164 | Agents: CLI first, skill install, agent detection |
| NEX-165 | Platforms, updates, signing, channels |
| NEX-166 | Direction: overlap map, change areas, owners, provenance |
| NEX-9, NEX-144 | Comments with the host research and the sync-count bug |
