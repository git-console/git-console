# Changelog

All notable changes are listed here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Each PR that changes behaviour adds a line under "Unreleased". The release
tool copies the matching section into the GitHub release notes.

## Unreleased

### Added
- `gic` opens on the queue: what needs you, with the reasons (NEX-453).
  Esc goes to the PR list, and `q` quits at both. A view that you open
  from the queue goes back to it. `[ui] start = "prs"` opens the PR list
  first, as before.
- Tab in the `f` picker hides a value in place of keeping it: `-bot  6
  stay` adds `-author-kind:bot` (NEX-455).
- The first three starts of an account say where to begin: `Q shows what
  needs you, with reasons · ? lists all keys`. The line goes when you open
  either. An empty queue names `gic demo` when GitHub has no PR for you
  (NEX-452).
- A Claude Code plugin: `claude plugin marketplace add
  git-console/git-console`, then `claude plugin install gic@gic`, adds the
  skill and the read-only MCP server. The skill is the one of the release,
  not of `main` (NEX-227).
- `gic demo` has issues (NEX-448): rows in the Assigned, Reported and
  Mentioned tabs, each with its preview and its view, the issue that a PR
  fixes, and a Triage tab whose decisions stay for the run. One issue shows
  the whole way from the report to the release.
- `gic demo` has the diff, the commits, the versions and the overlap of each
  open PR, and the log of #4812's failing check (NEX-448).
- A change you follow tells you when it leaves its path (#670). While you
  are away, gic alerts: main is red since it landed, it left the merge
  queue, it was reverted, it was released. `[alerts] on` has the names
  `main_failed`, `left_queue`, `reverted` and `released`, on by default; a
  list of your own stays as it is. A restart neither repeats nor loses
  one. Two gic share them: with different scopes, an alert can be lost.
- A followed PR that is off track after its merge, or that left the merge
  queue, is a row of `:next` in YOUR MOVE and of `gic next` (reasons
  `main_red_since`, `main_failing`, `reverted`, `left_queue`; new fields
  `state` and `meta.follows_error`). `/` takes `reason:off-track`. A
  reverted one stays 7 days, and now says when it was reverted (#670).
- The top line says `2 off track` beside the red badge, with `+` where
  some are not known, and its age once the facts are old (#670).
- Landed takes `is:followed`, also `gic landed --filter`, and its red line
  says when the first red landing is one you follow (#670).
- `gic watch mine` prints what happens to every change you follow, as it
  comes (#670): your PRs, and the PRs and issues you chose with `*`. Each
  event is one JSON line with the command that shows it now, once, as
  `gic next --following` prints it. It starts now, or goes on after
  `--after CURSOR`. It never reads again what an open TUI just read; else
  it reads GitHub once a minute, and every 5 minutes after a quiet hour;
  with many open PRs less often, under 1,000 API points an hour. A rate
  limit and a lost network are said once and do not end it. It ends after
  8 hours (`--timeout`), at Ctrl-C, and when nobody reads its output.
- `?` explains the four path cells of a list: `PATH`, review, merge, CI on
  main, release (NEX-418).
- The CI board counts each PR's checks beside its state, worst first:
  `failing  ✗ 2 ◉ 1 ✓ 41` (NEX-418). They are the numbers of `gic ci
  <PR>`, with no new read. A PR whose checks are for an older commit or
  another CI state, are not read or not whole, shows none. Counts read
  more than a minute ago say so, `(1h ago)`, or do not show. A narrow
  board drops them first.
- The checks view names a check that the head no longer has (NEX-418):
  `1 check gone` on the CHECKS line and `gone since you opened this:
  deploy-preview` under the list, for the rest of the visit. A push, a
  cut list and a failed read make no check gone.
- Without colour and in the ascii set, a static mark (`✦`, ascii `$`)
  stands beside each fact of the PR view and each check that a read
  changed, for the rest of the visit, where colour shows a tint
  (NEX-418).
- A scope takes labels (NEX-320): `label:bug`, `-label:wip`,
  `label:bug|ui` and `label:"good first issue"`, as in the `/` filter; two
  `label:` words must both hold. They hide rows in the PR lists, `:next`,
  issues, Following, `:search`'s PRs, my PRs on `:ci` and PR alerts; tab
  counts and the `S` picker count them, and each view says how many rows
  are outside. A PR whose labels gic did not read whole is not hidden by
  a hide. In Activity, Landed, `:overlap`, the default branches of `:ci`
  and search's landed commits a label hides nothing, and the view says
  that it does not apply; a label never hides a red main. A PR that only
  a label keeps out alerts when that label goes. `S` and `:scope`
  complete the labels gic knows. A scope names 20 labels at most.
- The PR view says how many commits wait for a release (NEX-407): a
  merged PR that no release holds reads `not released (3 commits since
  v2.101.4)`, by the count of Landed's "Unreleased" line. After a failed
  read of releases it adds how old the count is. Where the count is not
  known, the words stay as before. `pr status` gives the same facts in
  `unreleased` and `unreleased_unknown`.
- `gic pr show` says when a PR's label list is not whole (#976):
  `labels_whole` beside `labels`, also in the MCP tool `pr_show`.
  `false`: a label that is not in the list is not known, never missing.
- Release archives carry the licences and copyright notices of the work
  by others in gic (NEX-225, ADR 0042). `THIRD-PARTY-NOTICES.md`, made
  by cargo-about from `Cargo.lock`, now lists the about 260 Rust crates
  used to build gic, with each licence text, after the theme palettes'
  notices. The new `THIRD-PARTY-NOTICES-SYNTAXES.md` gives the notices
  of bat's syntax definitions and themes, which colour code in diffs.
- The Following tab says how long a review usually takes (#903): the
  preview of a PR that waits for review shows how long the repo's merged
  PRs waited for a first review, in the PR view's words (`merged PRs
  here: half within 6h, 1 in 4 over 9h (93 of 101)`). It reads only what
  is stored, once per repo and base, and again as soon as the PR view's
  read of the review wait is stored. Too few, not read, not whole, or
  another stage: no line.
- `pr status` says when it read `auto_merge` (#928):
  `auto_merge_at_ms`, and `auto_merge_unknown` (`not_read`, or
  `old_read`: on, read more than an hour ago). An on that old is now
  `"unknown"`, as the standing judges it.
- The Shipped tab of `:next` (NEX-440), tab 4 beside Following: my PRs
  of the window, counted (`41 opened → 29 merged → 24 released · 1
  reverted · 3 closed · 9 open, 6 wait on you`), how much of the census
  was read, then each PR in the group of its outcome with its path cells,
  words and age. `r` reads the census again; `:shipped --since 7d` opens
  the tab on that window; `f` keeps one count's rows; `y`'s menu ends
  with `shipped as text` (the md of `gic shipped --format md`).
- `gic status --line` (NEX-440): one line for tmux, herdr or a
  statusline, from the cache only: `2 off track · 6+ wait on you · 4 not
  released · 3m ago`. Off track is the Following tab's count; wait on
  you and not released come from the stored Shipped census. `?` is not
  known (no census stored, or my PRs never read), never 0; `6+` is at
  least 6. The age of the oldest host read a count rests on is always
  there, never the time of the cache read. Without `--line`: records (`meta`, a
  `part` per count with why it is a floor, `end` with the line).
- `gic completions <bash|zsh|fish|powershell|elvish>` (NEX-225) prints
  a shell completion script: commands, flags and their fixed values.
  The release archives carry the five scripts in `completions/`.
- `gic --version` also names the commit and the target it was built
  from (NEX-225). The first line stays `gic <version>`; `-V` prints
  only it.
- Releases also build a Homebrew formula, `git-console.rb` (NEX-225). It is
  not published to a tap yet.
- `history.db`, the history file (ADR 0037, NEX-440): one row of numbers
  and IDs per landed commit (repo ID, commit, PR number, author kind, CI,
  attempt 1's time, attempts, release and revert times), kept 400 days
  in the state directory, and which hours were read. No titles, logins,
  branch or tag names. gic writes it after each landed sync and before
  the daily prune, on its own thread; a failure never stops a view or a
  sync. `gic stats forget` lists every account's file, and `--confirm`
  removes them (`--account` narrows it to one). `gic doctor` shows each
  account's file in counts, and warns when it is from a newer gic or
  cannot be read. When the cache's 30 days hold too few green first
  attempts for "CI on main usually done by", that line reads the file's
  last 90 days by the same rule (only the newest span of hours read
  whole, only this build's rule) and says `history` as its source; `pr status` says
  `source: "history"`, or `main_ci_usual_unknown: "history_not_read"`
  when the file cannot be read.
- A prerelease is a stop on the way (#904, founder 2026-11-30): a
  change that only a prerelease holds stays on the way, with the
  release cell at "now" and the words `in v4.2.0-rc.1 (pre) · no stable
  yet` (short `in rc.1 (pre)`). Only a stable release makes it arrive:
  `released in v4.2.0 · first in rc.1, 6d before`. A prerelease is one
  GitHub flags, or a tag with a known word after its version (`alpha`,
  `beta`, `rc`, `pre`, `preview`, `canary`, `nightly`, `next`, `dev`,
  `snapshot`, `insiders`, `experimental`, with an optional number:
  `-rc.1`, `-canary.4`, `-alpha`) or a PEP 440 letter with a number
  (`b3`, `rc1`): ratatui and tauri name theirs so without the flag, and
  a repo of tags only has none. Other names stay stable (founder
  2026-12-05): ImageMagick's `7.1.2-36`, tmux's `3.7a`, `v5.4.0-lts`,
  `v8.0.0-1`. The release GitHub marks Latest is stable, whatever its
  name. A repo that has only ever published prereleases ends at its
  prerelease: "this repo publishes only prereleases". Additive JSON:
  the stage `prereleased`, `standing.prerelease` (`{tag, at_ms,
  only_prereleases}`), the change log's event `prereleased` (not
  alerted by default) and `standing.prerelease`, and Shipped's count
  `prereleased` (last in the count order). A change log from before
  this release told a prerelease that held a change as `released`: it
  does not tell that prerelease again as `prereleased`, nor a stable
  release out before the update as a second `released`.
- `gic shipped --format md` and `--receipt` (NEX-440): text to share
  from the census. The md has local dates, the counts and each PR's
  link by outcome (released by repo and release, not released, release
  not known, what waits on me and why); the receipt has counts and bars
  only. No titles in either. Both say when the census was read and the
  filters given. `--public` leaves private repos out, also of the JSON.
  Links are built from the repo and number, names are escaped for
  Markdown, and a reverted PR or one whose revert is not known is marked.
- `pr status`'s `standing.ci_unknown` says why `standing.ci` is
  `not_known` (#900, #907): `cancelled`, `not_settled`, `expired` or
  `not_read`; `null` when known; left out before the merge. Red
  streaks in `gic landed` say `stale` (#907: the workflow stopped
  running on push) and `not_named` (#905: a newer rollup does not name
  the check); a row's `red` entries say `stale` and `not_named_after`.
- The PR view says how long the repo's merged PRs usually waited for a
  first review (#891 item 5), on a muted row under the Path while the
  PR waits for review: `merged PRs here: half within 6h, 1 in 4 over
  9h (93 of 101, 8 had no person review, 30 d, merged PRs here)`. The wait runs from ready for review to the first review by a
  person who is not the author; bots never count. PRs with no person
  review, reviewed while a draft, or cut are left out and counted
  apart. A background read per repo, at most once a day, takes the
  newest 100 PRs merged in 30 days (1 point a page of 50). Under 40
  waits, or a read that failed or was partial: no line. `pr status`
  says it as `standing.review_wait_usual` (additive).
- `gic shipped --sync --json` (NEX-440): my PRs of the last 7, 30 or 90
  days, with counts in this order: opened, merged, released, reverted,
  closed, open, and how many wait on me. Each count names its PRs by
  URL. "Release not known", "not seen in a release" and "waits on me not
  known" are counts of their own. My PRs still open from before the
  window have their own count and their own split of what waits on me;
  a draft never waits on me. Four GitHub searches read it; a search says
  "312 of 340 read" when it is not complete, and `meta.reach` says what
  the token can see. `--repo`, `--head-prefix` and `--label` choose
  rows. No TUI view yet.
- The Following tab says when the thing a change waits on usually comes
  (#669 items 1 and 2), in the preview of its row, under the Path, in
  the PR view's words: at main CI, `CI on main usually done by 10:23
  (20 landings, 10 days, Actions first attempts)`, a clock time in the
  local zone; while not released, `new release lines about every 7d ·
  last one 2d before the read (4 gaps, 31 days, GitHub Releases)`. In a
  narrow preview the source goes first, then the window; the count
  stays. Too few, not known, or another stage: no line. The read of
  what is followed measures each repo once for all its rows.
- The PR view says when the thing that waits usually comes (#669 items
  1 and 2), on a muted row under the Path: at main CI, `CI on main
  usually done by 12:23 (20 landings, 10 days, Actions first
  attempts)`, a clock time in the local zone; while not released,
  `new release lines about every 7d · last one 2d before the read (4
  gaps, 31 days, GitHub Releases)`. At 80 columns the source goes
  first, then the window; the count stays. Too few, not known, or
  another stage: no row. From the PR's read: no new read.
- `pr overlap`'s PRs give `ci`, `ci_unknown`, `ci_at_ms` and `ci_runs`
  (#881), with the same values and rule as `pr list`. CI not read is
  `unknown`. From the row the map reads: no new read.
- `pr list`, `pr status` and `next` give `ci_runs` (#881), as `gic ci`'s
  `pr` records do: with `ci` `pending`, `running` when a check run of
  the head is `IN_PROGRESS`, `waiting` when each check that has not
  finished is a run that waits to start, else `null` (gic does not know
  which). From the same stored column as the board: no new read.
- Expected main CI time (#669 item 1, doc 72 §3): for a merged PR whose
  CI on the default branch has not settled, `pr status` gives
  `standing.main_ci_usual`: when the first attempt of main CI is usually
  done (1.25 times the 90th percentile of the repo's 20 newest landings
  whose GitHub Actions first attempts all passed, in 30 days), with the
  count, the window and the source. Only first attempts that gic saw
  count; a re-run never does. Under 20, a spread over 3 times the
  median, no Actions push run, or a runs list never read: `"unknown"`
  with `main_ci_usual_unknown`. No schema step. The views follow.
- Release rhythm beside "not released" (#669 item 2, #879): `pr status`
  gives a merged change that waits for a release its repo's
  `release_rhythm`: the median gap between the starts of its release
  lines, by the publish times of its stable GitHub Releases, with the
  count, window and source; `gic landed`'s `branch` records give it
  while commits wait. When every stable name is semver (`v1.35.8`), a
  line is a `major.minor`; else every release goes by its branch point
  on the default branch (yt-dlp's `2025.09.26` and `2025.10.14`). A
  line starts at its first stable release: kubernetes and fzf count
  their minors, neovim v0.12.0 and not v0.12.1. The read of releases
  goes on past the 31 days until it holds 6 line starts, at most 4
  pages; a repo with a name that is not semver costs one branch-point
  query (1 point) for its stable releases, in the 31 days too, kept per
  commit. Prereleases, moving
  tags, patches (`patches`) and lines that may have started before the
  part of the list read whole (`unknown_lines`) are left out and
  counted apart. Under 5 line starts, uneven gaps, a semver line that
  started inside the window at a time not known, a list never read, or
  a repo with only git tags: `"unknown"` and why, never a number. A
  repo with no releases says nothing.
- Landed takes the `:ci` board's `ci:retried` (#870): the commit passes,
  and a workflow's newest attempt passed after a failed attempt on the
  same commit. A commit whose CI is not known, or whose re-run passed
  before gic read the attempt before it, is on neither side.
- Time left for a PR's checks (#669): while checks run, the checks view
  and the PR view say which running check the PR waits on and when its
  passing runs usually end: `ends last: e2e, 4m so far · half end by
  7m, 9 of 10 by 10m (23 runs, 30 days, PRs you opened in gic)`. A check
  that runs longer says so; never a negative time left. No line under
  10 runs, for a spread too wide, for a check gic cannot time, or while
  a workflow waits for approval. `gic ci <PR>` gives each running
  check's `time_left`, and `gic ci <PR>` and `pr status` give
  `checks_end`. The checks view's medians now use the same rule
  (`stats::Measure`, nearest rank): with an even count of runs the
  median is the lower middle run, not the mean of the two.
- Filter words mean the same in every view (#671): each view also takes
  the shared word where it says a fact with its own word, and no word is
  removed. Activity, issues and the `:ci` board take `is:bot` (as
  `author-kind:bot`); landed and the board take `ci:pending`; the PR
  list, `:next` and `:overlap` take the board's `ci:running` and
  `ci:waiting`; the board takes `ci:none` and `ci:unknown`; issues take
  `is:released` and `is:unreleased` (as `ship:`). `f` offers the view's
  own word. The table is in `docs/specs/cli.md`.
- "Passed when run again" at a failing check (#669 item 3, doc 72 §3):
  under a failing Actions check, the PR view and the checks view say how
  often its workflow's runs on the repo's default branch failed on their
  first attempt and then passed when run again on the same commit:
  `CI on main: failed, then passed on the same commit 46 of 65 (30 days,
  Actions run attempts)`. Only runs whose first attempt gic saw count; a
  cancelled re-run is counted apart. Under 10 runs, two workflows of the
  name, a runs list not read, or a check of another app: no line.
  `gic ci <PR>` gives the same as `run_again` on each failing check, or
  `"unknown"` with `run_again_unknown`. No schema step.
- What was checked on a PR's head (#672): the PR view shows a Checked
  block under the Path. It says each reviewer's latest review and the
  commit it was on (the head, or an older commit and how many commits
  came since, or that a force push took it out), whether a person or
  only bots approved the head (an approval by an account without write
  access is counted apart, as GitHub does not count it), which required
  checks never reported or failed and then passed when run again (only
  when gic read the failed run; else it says only that the run ran
  again), the test files, the owners from a stored CODEOWNERS, and the
  base. `gic pr status` gives the same facts as
  `checked_on_head`. gic now asks GitHub for each review's commit in the
  same read. Facts only, no score: what gic did not read says not known.
- What approved the head, in `:next` (#672, doc 68 bet 3): the `/`
  terms `approval:old` (approvals count, and each is on an older commit
  or on one no longer in the PR) and `approval:bot` (the head's
  approvals are bots' only), and `approval:unknown` for the rows where
  gic does not know. As with `ci:`, a row not known is in neither a
  term nor its negation. The row says `[approval old]` or
  `[bot approval only]` before its title (`?` lists both), and
  `gic next` gives `approval_old`, `approval_bots_only` and
  `approval_unknown`. From the stored detail `:next` reads already: no
  new request. Only approvals GitHub counts count (an account with
  write access, not dismissed), and only a detail read for the head at
  or after the PR's last update.
- A herdr plugin (NEX-195, #673, `integrations/herdr`): on each agent
  pane, the PR of the agent's branch with its CI, the PRs in that repo
  that wait for your review, and how old gic's data is. Counts and fixed
  words only: no title, no host text, no token. It reads gic's cache
  (no `--sync`), so it spends no API point. When gic cannot read its
  cache it says "no data from gic", never 0; a list gic never synced
  shows `?`.
- `gic config import-gh-dash [FILE] [--confirm]` (#673): imports the PR
  and issue sections of a gh-dash config as `[[sections]]` and
  `[[issues.tabs]]`. It shows what it would add and writes only with
  `--confirm`. It names every part it does not import, with why (other
  keys, a section's layout and limit, a Go template in the filters). It
  never changes a section: a title the config has with another query
  refuses the import. A config with no sections gets the defaults
  written first, so they stay. It reads only a regular file of at most
  256 KiB, with limits against hostile YAML (ADR 0039), and imports no
  title or filters with a control, bidi or zero-width character. `gic
  sync` now cleans section titles in its terminal summary too.
- An agent benchmark (#673, `docs/agent-bench.md`): 11 fixed questions
  that an agent answers with `gic` on the demo world, with no token and
  no network. `scripts/agent_bench.py` writes the world into a new
  cache, prints the questions and scores the answers. It reports
  correct answers and API points (0: gic reads its cache), never tokens.
- `R` in the PR view proposes people who reviewed the PR's files before
  (#676): after the PR's past reviewers, the people who reviewed merged
  PRs that touched its files, each with a count (`reviewed 3 of its
  files`). The list comes from the merged PRs the cache holds (the path
  x-ray stores them), so `R` opens as fast as before. It counts people,
  not bots, never the PR's author nor you; it orders by files, then the
  latest review, then the login, never by speed. It says the window it
  read and how many it left out because the repo cannot assign them.
  With no stored merged PRs it says who reviewed the files is not known.
- Landed filters by `is:unreviewed` (#676): no person reviewed the
  change. Its PR's reviews are each a bot's or the PR author's own, or
  it has no PR (a direct push or a force push). It is a filter only, and
  no row shows a mark: in some repos every change merges this way. gic
  reads the reviews with the PR's other facts, in the same query. A row
  stored before, or a PR with more reviews than one read holds and no
  person among them, is not known and on neither side of the filter.
- Where a PR stands (NEX-438): `gic pr status` gives `standing` (stage,
  on or off its path and why, CI on main, release, and how old its facts
  are), and the PR view's Path shows it. `gic demo` follows its PRs: the
  Following tab shows where each stands. A repo that makes no releases ends
  at `landed`.
- `gic next --following` says what changed on what you follow (NEX-438):
  one record per news event of the change log (CI failed or passed,
  approved, changes requested, merged, released, reverted, main red),
  oldest first, with where the change stands as of the last pass and the
  command that shows it now. `--after` goes on from the last call; MCP
  `next` takes `following` and `after`. `--sync` reads first and runs
  the log's pass.
- Following works outside `gic demo` (NEX-438): your own PRs are followed
  by themselves, open or ended in the last 30 days, and `*` follows the PR
  or issue under the cursor, or mutes one of yours. The choices are kept
  per account in the state directory (`follows/`), so a cache rebuild
  keeps them.
- What you follow has a star (NEX-438): `✶` (ascii `&`) and the four cells
  of its path (review, merge, main CI, release) before the title in the PR
  list, `:next`, landed, search and the issues view, after the time in
  Activity, and the PR view says `✶ following`
  (`(yours)` for your own). A muted PR of yours has none. The star shows
  once gic has read the whole set; before that the list has no cells for
  it. `*` says what it will do: follow, unfollow, mute or unmute. In
  Activity, landed and a commit in search, `*` acts on the row's PR when
  what you follow holds it (muted too); else it is not offered there.
- What you follow keeps its repo in my world until it ends (NEX-438):
  the repo of a PR or issue you follow, and of an issue's fix, is read by
  every sync (`gic sync`, the TUI's, and `--sync` of `activity`,
  `landed` and the CI board) as your sections' repos are, until it ends:
  released (or landed, in a repo without releases), closed, or 30 days
  after its merge. A muted PR keeps none.
- `gic pr status` says whether auto-merge is on (#758, `auto_merge`), and
  a standing with auto-merge on is at `queue`; when GitHub holds it for a
  reason someone must act on, it is off its path: "waits: <blocker>".
- `:next` says when you have an unsent review on a PR (#676):
  `your unsent review · 3 comments`, from the PR's stored detail, in
  YOUR MOVE (a PR that asks your review stays in WAITING ON ME), and
  `unsent_review` in `gic next`. With no stored detail gic does not
  know and says nothing. A snooze wakes when you start a new review,
  not when you add a comment to the same one. gic never sends or drops
  the review.
- The issues preview and the issue view show an issue's status (#676),
  such as `Status  In review`: GitHub's new issue statuses (a preview),
  on github.com and GHE.com. `issue show` and `issue status` give
  `status` and `status_category`, and `/` takes `status:`. No GitHub
  Enterprise Server has statuses: there gic shows no line, and the
  records say `unknown`, never a guess. If GitHub refuses the status (it
  is a preview), gic reads issues without it, and it is not known.
- The log names GitHub's notices of API changes (NEX-277): the
  `Deprecation`, `Sunset` and `Warning` headers and GraphQL warnings,
  each once a run, at warn level. A change GitHub announces then shows
  in the log before it breaks a read.
- The PR view says when you have an unsent review on the PR (#676):
  GitHub shows a pending review to its writer alone, and it is easy to
  forget. A line under Review gives its comment count and when you
  started it. `pr status` and `pr show` give it as `pending_review`
  (`null` for none, `unknown` when not read). gic never sends it.
- `gic demo` opens the TUI on demo data, with no token (#673): a
  made-up organization and account, so you can try gic before you give
  it a token. It needs no gh, opens no network connection, starts no
  other program, and reads and writes no config, cache, state, history
  or log. The header says `demo data` on every screen, every write key
  answers `demo data: nothing is sent`, and what the demo does not hold
  says so. It is the TUI only: an agent or a pipe gets a usage error.
- A scope takes people and bots (NEX-320): `@login`, `author:`, `actor:`
  and `author-kind:bot|user`, with `-` to hide and `|` for OR, as in the
  `/` filter. `acme -author-kind:bot` is acme without its bots. They hide
  rows in the lists, `:next`, issues, Activity, Landed, `:search` and my
  PRs on `:ci`; the tab counts, Activity's heatmap and Landed's counts,
  hours and CI times follow them, and each view counts what they hide
  (`1 repo, 12 events outside scope work`). What gic does not know is
  not hidden by a hide and not shown by a show. A view with no such
  field says that the term does not apply there. A people term never
  hides a red main: the badge, its alerts and the branches of `:ci`
  follow the repos. `S` and `:scope` complete the people gic knows.
  `@acme` is now a person; write `acme` for the org. Alerts about PRs
  under a scope also work on GitHub Enterprise Server: their refs start
  with the host, so a scope of repos dropped all of them.
- `p` in a PR's diff says why a line is there (NEX-234): a card under the
  line with the merged PR it came with, that PR's threads on the file,
  the commit, its release, and the commit the blame is of (the PR's merge
  base). Enter opens the PR, `y` copies it, `.` lists the PRs when
  several hold the commit, and any key closes the card. It reads from
  GitHub only when you press the key, and once per file. What is not
  known (a binary file, a commit GitHub links to no PR, a release older
  than the stored history, a failed read) says so.
- The PR list shows `⇡` or `⇣` after a comment count (CMT) that a sync
  moved, until you choose the row (NEX-268). Its cell is tinted for a
  moment, as `[ui] motion` says. The column keeps a cell for the arrow, so
  no column moves.
- A landing's runs show the failing jobs of each failing run as rows
  under it, and Enter on one opens its log (NEX-304). In that log `}` and
  `{` go to the run's next failing job and the one before, and the head
  says which one it is (`failing job 2 of 3`). The jobs of an attempt that
  ended are read once and kept in the cache; jobs not read yet say so.
- `Q` opens `:next` and `M` the CI board, from every view where `I`, `L`
  and `A` open theirs (NEX-441).
- The palette's GO TO lists the places first: pull requests, next,
  issues, landed, CI board, activity (NEX-441). Each shows its key and,
  when its view is open or kept, what it holds and how old that is. A
  count is shown only when it is whole and of the scope in use.
- The copy menu (`y`) of a PR has `agent context` (NEX-441): the command
  `gic agent-context '<the PR's URL>'` to paste to an agent, never host
  text. With two accounts of a host it names the account.
- The main red badge on the top line pulses twice in 1.2 s when a default
  branch turns red, then it is static (NEX-268). Not from the cache at the
  start (the first sync after a start compares with the stored read), not
  when the same commit fails again on a re-run, and not with `[ui] motion =
  "reduced"` or `"none"` or with fewer colours.
- The checks view (`C`) and the PR view's check rows say which checks are
  `required` before the merge and which runs ran again (`attempt 2`)
  (#676). The count line says how many failing checks block the merge:
  `2 failing (1 required)` or `(none required)`. gic says this only where
  it knows it, by the same rule as `gic ci`'s `required` field; where it
  does not, the checks view says `required: not known`.
- `.` opens go to (NEX-441): a picker of where the thing under the
  cursor leads, in every view whose row leads somewhere. The landed row,
  its CI runs, the PR's checks, the PR it reverts or that reverted it,
  the issues it fixes or the PRs that fix it, the parent, blockers and
  sub-issues, the stack's other layers, the author's PRs in the cache and
  the path view. It lists only what gic knows and reads nothing to build
  the list; a fact older than five minutes says its age, and a state whose
  read time is not stored (a landing's CI) is not said. Type to find (an
  entry's letter puts it first), Enter opens, and Esc comes back to the
  same row. It opens again on the kind last chosen. The palette has it
  under THIS ROW. A kind shows 20 entries and says how many more.
- `d`, `C` and `T` work on every row that names a PR (NEX-441): `T`
  (x-ray) also in landed, activity, search, overlap, the CI board and
  the path view; all three on an issue row of the issues view, Triage
  and `:next`, for the closing PR its row shows, and on a landed commit
  among search's hits, for the PR it names. A row with no known PR
  offers none of them.
- gic is licensed under MIT OR Apache-2.0 (NEX-8, ADR 0035). Release
  archives carry both texts.
- `V` in the diff marks the file on top Viewed on GitHub and goes to the
  next file not viewed (NEX-297). The marks wait in gic (`2 to send`);
  when you leave the diff, one dialog sends them all or keeps them local.
  They are bound to the commit you read: new commits send nothing. A file that could not be marked
  keeps its old mark and says why. Not in read-only mode.
- The diff links to GitHub in terminals that show links (NEX-301): a
  hunk's `lines 82-86` to those lines at the diff's head, and a comment's
  author to the comment. Enter on a gap of 40 hidden lines or fewer shows
  all of it (`e` keeps its 20). `b` shows the text of every thread, or
  folds it.
- The diff marks code that moved (NEX-300): the sign of its lines is
  `⇄` (ascii `>`), and a head says where it came from or went, also in
  another file: `⇄ moved from src/session.rs 135-139 · indent +4 · 1
  line changed in it`. A line that changed keeps `+` or `-`, also one
  edited in place whose new text was removed elsewhere. Above
  20,000 changed lines the header says `moves not checked (too large)`.
- `gic activity` and `gic landed` take `--filter LINE` (NEX-414): the
  line that `/` takes in the TUI's views, so an agent gets the rows the
  view keeps (`--filter 'ci:fail -is:bot'`). A line that does not parse
  exits 2 before anything is read. `meta.filter` holds the line; the
  rest of `meta` and the `branch` records describe the whole window, and
  `end.count` counts the rows printed. `activity` fills each page with
  rows that pass, so paging with one line loses and repeats none. The MCP
  tools `activity` and `landed` take `filter`.
- `T` on a row of the PR list and of `:next` opens that PR's x-ray
  (NEX-415), as it does in the PR view. An issue row has none.
- `:next` returns a PR when someone asks you on it (NEX-372): a
  conversation comment or a review's text that names `@you` outside
  code, written by another account after your last comment or review
  on the PR, and not hidden. The row goes in RETURNED TO YOU (or, with
  a stronger reason, keeps its lane) and says who asked: `lena
  mentioned you`, a bot `(copilot) mentioned you`. Words read before
  the PR's last update are "not known" (`asks`), never "no". `gic next
  --json` gives the reason `asked` (with `asked_by`, `asked_by_bots`
  and `since_ms`) and `meta.unknown.asks_not_known`. The built-in
  search for others' PRs now also finds PRs you only commented on
  (`(commenter:@me OR reviewed-by:@me) -author:@me`): one search, not
  two, but it reads every page (1 point for each 25 PRs), so its cost
  grows with the union. It needs GitHub's advanced search (GHES 3.19
  and later); on an older host its failure is stored and the rest of
  `:next` still syncs. A PR whose last 50 comments or reviews hold no
  word of yours is "not known" (`asks_cut`), and no sync is offered for
  it. The PR detail reads the last 50 reviews with their text, at no
  extra rate-limit point, and keeps a digest of the rule, so `:next`
  never parses whole conversations. A newer word that asks you wakes a
  snooze; snoozes taken before this change hold.
- `gic landed` and MCP `landed` print a `release` record for each
  release head among the rows (#614), with the issues the release fixed
  by the TUI's rule: `fixes` (`owner/name#n` each, or `"unknown"` when
  none is known and the list is not whole) and `fixes_whole`.
- Issue fields on GitHub Enterprise Server 3.21 and later (#614): gic
  reads the server's version once (`GET /meta`) and asks for the
  fields that version has (3.21 has no multi select). On 3.19 and 3.20,
  or when the version is not known, the fields stay "not known". A read
  that did not ask for the fields keeps the stored ones.
- The x-ray says which commits left a PR at a base change (NEX-427):
  one line under the base change, such as `3c85595 left with the base
  change: now in hook-impl`, or `no commit left with the base change`.
  gic knows this only from two whole reads of the PR's commits under
  one head, one before and one after the base change; else the line
  says `not known`, never none. A base change before gic's first read of
  the PR is not known.
- Landed's release heads and `closes #n` tags now know the issues of
  PRs that no list or PR view read: the landed sync reads the closing
  links of landed PRs, released ones first, at most 100 a repo per sync.
  A release's list is whole also when the stored chain starts at its
  oldest landing, and a commit with no stored landing under an older
  release no longer keeps it "not known" (#613).
- The update notice gives installer users their update command
  (NEX-432): the shell installer's `curl … | sh` line on macOS and
  Linux, the PowerShell line on Windows. gic knows the installer only
  from the receipt it wrote for this binary, version and folder, and
  only when the installer would install to that folder again now; any
  other install, such as a `cargo install` or an archive copy of
  another version over the same path, still gets the release page.
- The header says when gic rebuilt the cache as it started (NEX-431):
  after a downgrade, `cache rebuilt for this version; reading GitHub`;
  after a change of token scopes, `cache rebuilt for new scopes; reading
  GitHub`. The lists are empty until the first sync, and now the user
  knows why.
- YOUR ISSUES in `:next` (NEX-426): open issues assigned to you whose
  closing PR needs you (your PR's CI failed, changes were asked on it,
  or a PR asks your review), and issues where someone asked you since
  your last reply. From stored facts only; what gic could not tell is
  counted, never a guess. `z` snoozes an issue row; Enter opens the
  issue. `gic next` and MCP `next` print them as `issue` records,
  labelled with the strictest trust of the issue's repo and each repo
  in `fixes` (#621).
- Landed's release heads name the issues each release fixed, from the
  stored closing links, or say "not known" (NEX-426).
- Issue types and issue fields (NEX-426): the issue row's tags end with
  the type and single select values; the preview and the issue view
  list every field. GitHub Enterprise Server has no issue fields in
  3.19 and 3.20, so gic does not read them there: "not known".
- The issue view (NEX-423): Enter on a row of the issues view, `i` on
  the PR view's Fixes line or on a Landed row that closes issues, or
  `:issue owner/repo#n`. Facts first: how it stands and who closed it,
  each closing PR with its title and state, whether the fix shipped,
  the Journey from the report to the release (first member reply,
  triage, PR, merge, CI on main, release, each with its wait; "not
  known" with the reason, never a guess), the issues that block it, its
  parent and its sub-issues (`s`), labels, people and the data's age;
  then the description and the conversation, with comments new since
  your last visit (`n`/`N`), each author's role, bot comments and hidden
  ones folded, and the timeline's events between them. Two columns from
  160. Enter, `d`, `C` and `T` open the fix PR, its diff, checks or
  x-ray. The fix and the ship are the issues view's and the CLI's, so
  they never disagree. It reads the issue from GitHub when it opens and
  while it is on screen; a read that fails keeps what is stored, with
  its age. On an issue the Triage tab lists, the triage keys decide here
  too, and the confirm shows at once.
- The issues view's Triage tab (NEX-424): open issues in the repos you
  can triage that wait on a member, built from who spoke last: REPORTER
  REPLIED, NEW (no member spoke or acted, the intake label, a reopen by
  someone else), QUESTIONS (someone wrote after the last member) and
  GITHUB SUGGESTS, oldest wait first, with WAITING ON REPORTER and
  SNOOZED folded below. WAIT warns from 3 days and alerts from 7. A key
  decides at once (`a` accept, `l` labels, `@` assign, `i` needs info,
  `=` duplicate, `x` close, `c` comment, `t` transfer, `!` spam, `z`
  snooze; Space marks; `u` undoes): the decision is staged in the cache,
  and `w` reads every staged issue again and sends the batch after one
  confirm, each write once; an issue that changed since you decided is
  held. A member reply gic did not read says "not known", never "none".
  Each repo's newest 100 open issues are read, at any age (and the
  newest 100 with the intake label); a repo read in part says so.
  `gic issue triage` and the MCP tool `triage_queue` print the queue as
  records; a row whose staged write names another repo (a transfer or
  a duplicate) takes that repo's trust label when it is stricter (#621).
  Config: `[issues.triage]`.
- A bare issue number works in the shell too, as in gh (NEX-425):
  `gic issue status 12`, `gic issue show 12` and the issue writes take
  the repo as a bare PR number does (`GH_REPO`, else the git remote of
  the current folder's checkout on the account's host), and
  `meta.repo_from` says where it came from. `gic issue list` keeps its
  whole tab: the folder never narrows it.
- `gic issue list`, `gic issue show` and `gic issue status` print
  issues as records (NEX-425): a tab's issues with their fix and ship,
  an issue's description and newest comments, and its fix chain: how
  it closed, each PR GitHub links as closing it with CI and review,
  and whether the fix shipped. The fix and the ship come from the same
  code as the issues view, so the two never disagree: `reverted`, a
  merged fix on an open issue (`merged_open`), no ship claim for an
  issue closed as not planned or as a duplicate (`not_claimed`), and a
  fix in another repo with that repo's release. A fact gic does not
  know is `"unknown"` with a reason field. A record that names a PR or
  issue of another repo (`fix_pr`, `ship_pr`, `closed_by_pr`,
  `duplicate_of`, `fixes[].pr`, a write's duplicate) takes the strictest
  trust label of the issue's repo and each repo it names: a public issue
  closed by a PR of a private repo is `private`, and one of a repo gic
  does not store is `unknown` (#621). The writes `gic issue comment`,
  `label`, `assign`, `close` (with `--reason` and `--duplicate-of`),
  `reopen` and `transfer` print a plan and send only with
  `--confirm <plan_id>`, once, and only when the issue did not change
  on GitHub since the dry run. `gic mcp` has the tools `issues`,
  `issue_show` and `issue_status`, and the issue writes but transfer
  as kinds of `pr_write_plan` and `pr_write_send`.
- The issues view (NEX-422), on `I` and `:issues`: the config's issue
  tabs (Assigned, Reported, Mentioned by default), each with its count,
  `?` before its first read. Each row is the fix chain: how the issue
  stands, the PR that closes it with that PR's own state (merged, CI
  failing, approved, open, draft; `+N` for more, `?` when not known),
  `in v3.8.0` when a release Landed stored holds the fix (`in
  cli/go-gh v2.11.0` for a fix in another repo), `not released` when
  none does yet, `reverted` when a stored landing reverts it and no
  other merged PR landed it again, and the age of the last update. An open issue, or one closed as not planned
  or as a duplicate, shows no release. The
  preview shows each fix PR's review and CI, the ship, labels,
  assignees, the first member reply and the description. `/`, `f` and
  the scope work on the rows; `r` syncs the tab, its rows show page by
  page as they come, and a failed sync keeps the rows with their age. Enter and `o` open the issue in the browser
  until the issue view comes. The PR view gets a Fixes line, first in
  its facts, and Landed a `closes #n` tag, from the stored closing
  links.
- `gic ci` and `gic ci <PR>` give each check `required` (`true` when the
  base branch's rules name it, as `pr status` reads them; `null` where
  `pr status` says `required_checks` is unknown: the rules were not read
  for the PR's head, or came in part), `attempt` (a re-run's
  workflow attempt; not asked of GitHub Enterprise Server, whose 3.19
  to 3.21 refuse it) and `description` (a check run's output title or a
  status's description, host text in `untrusted_fields`, at most 256
  characters) (NEX-406).
  The board's `meta` counts `failing_repos` and `unsynced_repos` as
  `landed` does, and the human board says them: a repo whose landed
  sync failed is not shown as fresh. The GitHub page of checks asks for
  three more fields: no more rate-limit points, 7 to 10% more bytes
  (uv, grafana). The board's `--json` budget rises from 48 to 52 KiB:
  the new fields made 20 red pytorch-like PRs with 5 checks each 50,102
  bytes without descriptions; long descriptions can still push the
  last PRs out, counted in `meta.mine_left_out`.
- Every command's `--help` ends with 1 to 3 examples, as gh's does
  (NEX-245): a review write and `ci rerun` show the dry run, then the
  send with `--confirm`. `gic --help` also lists `GH_HOST`, `GH_REPO`,
  the editor variables, `GIC_NO_UPDATE_NOTIFIER` and
  `GIC_KITTY_KEYBOARD`.
- `gic config example` prints a commented config with every key, its
  default and the default sections (NEX-245). It writes nothing; as
  printed it changes nothing. The first load of custom `[[sections]]`
  says once that they replace the defaults.
- `gic skill uninstall` removes the skill that `skill install` wrote
  (NEX-245), with the same care: only gic's files that did not change
  (else exit 6, nothing removed, unless `--force`), never through a
  link (in a project, also not through a committed `.claude` link,
  for install too); a file you added stays. Codex and Copilot read one
  copy: removing it for one names both. The CLI spec has uninstall
  steps per system.
- An unknown config key (`ui.icon`) now shows where you look (NEX-245):
  one line on a terminal's stderr for a command, and the TUI's header
  at start. Agents and pipes get no such line.
- A bare PR number works in the shell, as in gh (NEX-245): `gic pr show
  123` takes the repo from `GH_REPO`, else from the git remote of the
  current folder's checkout (gh's choice of remote, `gh repo
  set-default` included; only remotes on the account's host count).
  gic reads the files and runs no git; as git, it skips a `.git` that
  another user owns. The records' `meta.repo_from` says where the repo
  came from.
- `GH_HOST` picks the host when no account is named, as in gh
  (NEX-245): the token lookup, the hints and `gic doctor` use it, before
  the last session's host. A value that is not a host is a usage error.
- The x-ray says when a PR's base changed (NEX-401): one line between
  the versions, at its time, with the branch names GitHub gave and its
  age (`── base changed from main to hook-impl · 2h ago ──`). A base
  change GitHub made itself when the base branch merged says
  "automatically" (NEX-428). Long names are cut in the middle, so both
  names and the age show. A base change stored before gic read the
  names says only "base changed"; the next read of the commits stores
  them.
- The config takes issue tabs, `[[issues.tabs]]` with a `title` and a
  `query` (NEX-421), for the issues view to come (NEX-420). A tab
  that searches pull requests, an empty list, or two tabs with one
  title or one query are config errors, each with its line.
  `@today-30d` in a tab's query is sent as a UTC date: GitHub's issue
  search finds nothing for it. The cache keeps issues, their closing
  PRs and how each closed, ready for the view.
- `/` in the job log shows only the lines that hold a text (NEX-413),
  as the diff's `/` shows only the hunks with a match: one literal text
  with smart case, the matches marked, and a row at the bottom that
  counts the lines shown (`/panic (4 of 2913)`). A new text puts its
  first match on top, as in the diff. `n`/`N` still go to
  the next and previous error, among the lines shown. Esc shows the
  whole log again, with the same line on top. A log of 110,000 lines
  filters within the frame budget.
- `gic mcp` has the tools `pr_show` (a PR's description, reviews and
  newest comments), `xray_path` (a path's open PRs, merged PRs, owners
  and who knows it), `ci` (the CI board) and `ci_checks` (a PR's
  checks) (NEX-404). They return what `gic pr show`, `gic xray path`,
  `gic ci` and `gic ci <PR> --needs-look` print. `gic ci <PR>
  --needs-look` prints only the checks that need a look, and
  `meta.counts` counts every check by state: a pytorch PR's checks did
  not fit one MCP result. The board lists at most 10 checks per PR and
  counts the rest in `checks_left_out`. A result too large for MCP no longer
  tells `xray_path` to ask for "one `repo`": a required argument asks
  for nothing less.
- The PR view and the checks view tint what a read changed while they
  are open (NEX-409), as the lists do (NEX-255). The PR view tints the
  fact that changed: the PR's line after a push, the CI line when CI
  turns red, the Review line when changes are requested, the Base line
  on a new conflict, the Merge line when the PR is newly blocked or
  queued, the Journey when a known stage comes or moves, the threads'
  counts, and a review or a comment new to the view, which also says
  `new` for the rest of the visit (so without colour too). The checks
  view tints and marks (`✦`, ascii `$`) a check that failed since, or
  that it never showed before; the mark stays until the cursor reaches
  the check. More than 8 changed checks give a `✦ N new` count instead
  of tints. The view's first read tints nothing. When CI turns green or
  GitHub's decision becomes approved, the CI and Review lines change
  only their glyph; a new approval still tints its reviewer's row, as
  any new review does.
- The PR view's Base line says what landed on the base since the PR's
  merge base (NEX-387): `moved 12 PRs · 2 touch your files · B`
  (NEX-411). `B` lists those PRs, the ones that
  changed the PR's files first; Enter opens one, `d` its diff. The PR
  view reads it in the background after the PR's detail, on open and
  `r`; a failed read keeps what was read before and says so, and a rate
  limit it meets holds the account's reads, as other reads do. "Touch"
  means the same files, not a conflict check.
- `gic pr status` records add `drift` (NEX-387): what landed on the
  PR's base branch since its merge base. The commits (the base's own,
  from the stored history of the default branch, or GitHub's count,
  which also holds each merged branch's commits, and says so), the PRs
  merged since the merge base, and those that changed the PR's files
  (`touching`) or may have (`may_touch`: a file list is cut). The PRs
  come from the merged-PR store of `xray path`, up to 30 days back; a
  stacked PR's base, or an older merge base, says why they are not
  known. `--sync` reads it after the PR's detail: one REST compare and
  the repo (no GraphQL point), then the merged PRs (1 point per 50,
  only while the hour's budget allows background reads). A failed read
  keeps what was read before and says `error`; when nothing was read
  before, `drift_error` says why `drift` is `"unknown"`.
- Every section tab of the PR list shows its count (NEX-405), as the
  tabs of Activity, `:next` and Landed do: `2 My PRs 3`. The count comes
  from the cache and follows the scope; a section that never synced
  shows `?`, never 0, and one whose last read stopped short shows
  `(2 of 5)` in warn (under a scope, `(0+)`: the PRs in the scope). A
  sync of a section that is not on screen updates its tab. On a narrow
  terminal the other tabs lose their names, then all their counts
  together, then whole tabs (`⋯`); a count is never cut, and the
  filter's count stays.
  Without colour the tab on screen reads `[1 Needs my review 7]`, as
  the other views' tabs do.
- `gic pr status` records add `journey` (NEX-384): each stage of the PR
  from opened to its first release (ready, first review, approved,
  queued, merged, CI on the default branch, release), with its time and
  the wait from the stage before, or `unknown` with a reason. A bot's
  earlier review or approval is a note; an approval a later push
  dismissed still counts; a repo that approves by labels shows no
  GitHub approval, never "not approved"; a merge by the queue is not a
  removal from it, and the queue time counts every entry. The release's
  wait counts from the merge. The PR's detail read asks for the new facts
  at no extra cost (still 1 point). `agent-context` and the MCP
  `pr_status` tool carry the same field.
- `gic ci` and `gic ci <PR>` run in the shell (NEX-403). `gic ci`
  prints the TUI's CI board as records: my open PRs whose CI fails, runs
  or waits for approval, each with the checks that need a look; the
  default branches of my world that are red now, or that passed only on
  a re-run; my PRs in a merge queue. CI gic does not know is counted in
  `meta`, never listed as passing. `gic ci <PR>` prints the PR's checks:
  the newest run of each, worst first, with gic's state word and
  GitHub's status and conclusion. Both read the cache, take `--sync`,
  `--json` and `--ndjson`, and say how old each part is. `gic schema
  ci` and `gic schema ci checks` print their records.
- `f` in the PR list offers every field of its `/` filter (NEX-399):
  `author-kind:`, `is:`, `ci:` and `review:` join the authors, repos,
  orgs and labels, in the order the help gives them, as in `:next`.
  CI or a review that gic has not read shows as `unknown`, its own
  value. Each count is the rows its term keeps. The help calls the key
  "filter by value", as in the feeds.
- `gic ci failures` says whether each failed job is the PR's (NEX-386).
  Each `job` record adds `base_state`: the same job (workflow and name)
  on the tip of the PR's base branch now is `red`, `green`, `running`,
  `not_run` (the base runs no such job: no comparison, never green) or
  `unknown`; with `base_oid`, `base_read_at_ms`, `base_finished` (for a
  job still running there: its newest finished run in the 4 commits
  below) and `base_error`. `push_range` names the PR's pushes from its
  last green run of the job to its first red one, with the pushes in
  between that had no result and `complete`. It reads the base tip (1
  point, more for a tip with over 100 checks), the PR's commits when the
  cache has none for its head, and the runs of at most 10 older heads;
  `gic ci failures --help` gives the bounds. `agent-context --sync` and the MCP
  `ci_failures` tool carry the same fields. Another app's check is the
  same job only from the same app (NEX-396): gic reads each check run's
  app by its database ID, which a rename keeps (no extra rate-limit
  point; schema step 85). Each `annotation` and `job` record names it
  as `app_id` (#637; `null`: not known, as for a commit status or a
  private app). A run of the job's own app counts when the
  commit has one; a check with no app (a private app, for which GitHub
  gives none, or a check stored before this change) matches by name
  only when the commit has no run of that app. Two apps' checks of one
  name are also two checks in the PR view, `ci` and the checks view, so
  another app's newer pass no longer hides a failure. A ruleset that
  takes a required check from one app (#631) never counts another
  known app's check of the name, in the merge blockers and in `ci`'s
  `required`: it neither fails nor passes the rule. A check with no
  known app (a commit status, a private app) still counts by name. A
  rule with any source, and branch protection (whose app GitHub shows
  only to admins), count every app's check of the name, so a failure
  of either fails it. Where the read asks it, GitHub's own `isRequired`
  decides each check first (#634; no extra rate-limit point; schema
  step 86): a status or another app's check GitHub marks not required
  never counts, and one it marks required counts even when no rule gic
  can read names it. The PR view's read, `pr status --sync`, `ci
  --sync` and every checks page ask; a background batch of PRs cannot,
  keeps a stored answer of the same check while the base branch and its
  rules stay the same, and else falls back to the rules. Each check of
  `ci` says which one decided: `required_from` is `github` or `rules`
  (#637; `null` when `required` is).
- `/` filters the checks view, overlap, the path view and the x-ray
  tree (NEX-389), with the keys of the lists' `/`: Esc puts back a
  filter you refine, then clears it, and the cursor stays on its item.
  Overlap takes the PR list's fields (`@`, `repo:`, `is:`, `ci:`, …),
  and a plain word also finds a file a group shares. The other three
  read the line as one literal text, as the diff's `/` does: the checks
  view finds a check's name, workflow and state; the path view the
  numbers, titles, people and paths of every section, a folded one too;
  the x-ray tree each version, commit, file and thread that matches,
  with the nodes above it and all below it. A section with no match
  says how many rows it hides, and the tree counts the commits whose
  files are not read or whose file list GitHub cut, which `/` cannot
  search whole. Overlap counts PRs, not rows: a PR in two groups
  counts once.
- `:xray path` completes the path (NEX-352): after `:xray path
  owner/name `, the bar lists the folders and files the cache knows
  from that repo's PR and commit file lists, one folder at a time,
  folders first. Tab on a folder adds no space, so the next list shows
  what it holds. The `<repo>` argument completes from the cache's repos.
  A repo with more than 20,000 stored paths says that the list is cut.
  Dim rows say why no path shows: `reading paths`, `org/x is not in
  the cache`, `no stored paths` (the path view reads the merged PRs on
  `r`), or `paths not read`; and a folder with more than 200 children
  says `N more` (NEX-393).
- Landed marks what is new since you looked (NEX-380), with Activity's
  rules: one mark per repo, moved when you leave the view, never past a
  landing that `/`, a tab or Health hid. New means gic mapped the
  landing after your last look, so a merge that gic mapped late is new
  too. The row has the tag `new`, and the header says `◉ 3 new since
  you looked 2h ago`. `:landed --since last` and `/is:new` work.
  `gic landed` and the MCP `landed` tool read the same marks and never
  move them: rows add `new`, and `meta` adds `new_count` and
  `looked_at_ms`; `--since last` reads the TUI's window. Schema step
  69 numbers each landed commit when gic maps it; rows stored before
  are never new.
- Landed has a Health tab (NEX-316, `7`): one row per check of the
  default branches in the window, with red now or not, its red streaks,
  how long it was red, re-runs that passed and the landing that last
  fixed it. The preview lists each streak: where it started, how it
  ended (`fixed by #16729`, `passed on retry at #16727`, `still red`),
  and the landings inside it that settled nothing. A pass on a re-run
  ends a streak. A commit with no run of a workflow, or only a
  cancelled run, is skipped, never green; a streak across landings the
  stored runs do not reach says "not known". Enter lists the check's
  landings through a new `/` term, `check:`. `gic landed` and the MCP
  `landed` tool add `meta.red_streaks` and `meta.red_ms`. No new
  GitHub reads.
- Activity, the `:ci` board and search show bot or person (NEX-376).
  Activity reads each actor's account type from the answer it already
  reads (no new request) and marks a bot `(dependabot)`, faint and
  italic, as the PR list does. An event stored before stays not known,
  never a person. A red branch on the board and a landed commit in
  search name their PR's author with `(bot)` in the preview. In
  Activity and on the board, `/author-kind:bot|user` filters by it.
  `gic activity` events add `actor_kind` (`user`, `bot`, `unknown`).
- Search follows the scope (NEX-325). `:search` shows only the PRs and
  landed commits of the repos in the scope, and a line under the hits
  counts the matches it hides (`1 PR, 2 landed commits outside scope
  work · S changes the scope`). A new scope searches again. A full
  `repo:owner/name` outside the scope searches that repo, and the top
  line says `outside scope`.
- `gic xray compare <PR> <A> <B>` and the MCP tool `xray_compare`
  compare two versions of a PR for agents (NEX-345): `vN` or a head oid
  names each version, and the output always gives both head oids. One
  `file` record per file the PR changed, with its counts between the
  heads, or after a new base the PR's own change at each version, or
  why it has none; the merge bases, the totals, `rebase_only` and how
  old the compare is in `meta`. Files that only moved with the new base
  and the base's own files are counted, and listed with `--all`.
  `--limit` and `--after` page; `--sync` reads the compare when it is
  not stored and counts an amended history's lines. In the TUI,
  `:xray compare <PR> v2 v3` opens "Versions compared" over the PR's
  x-ray.
- `gic next --json` gives each row what its TUI row shows (NEX-345):
  `ci`, `review` and the approval counts as in `gic pr list`,
  `checked_at_ms`, `waits_since_ms` (the TUI's `waits`) and `url`. The
  MCP tool `next` gives the same fields. Before, an agent had to call
  `pr status` for each PR to know its CI and review.
- Each version in the x-ray tree says what changed since the version
  before it (NEX-346): `+17 −8 since v2`, `rebase only`, `3 files
  changed since v8, new base`, or `not compared with v2`. It comes
  only from stored compares, never a guess.
- `gic activity` and `gic landed` with `--repo` say in `meta` whether
  gic reads the repo (NEX-362): `repo_status` is `read`, `queued`,
  `not_found` or `not_read`, by the same rule as the TUI's feeds, and
  `repo_hint` says what to do, such as how to add the repo to
  `[changes] repos`. The MCP tools `activity` and `landed` give the
  same fields. Before, an agent had to read 0 rows together with
  `repo_in_world` and `repo_not_found_at_ms`.
- `:next` has a RETURNED TO YOU lane (NEX-343): my PR with review
  threads that wait on my reply, or another's PR where someone
  answered in a thread I wrote in. A thread waits on me when it is
  open and another account, also a bot, wrote last. The row says how
  many threads wait (`3 threads wait on you, 1 from a bot`) and how
  long the oldest reply waits. A full sync also reads the PRs I
  reviewed that changed, at most 20, 1 point each. `gic next --json`
  adds the lane `returned_to_you`, the reason `threads_wait_on_me` and
  `unknown.threads_not_read`. A snoozed PR wakes when a new reply
  waits.
- Activity's `m` reads up to 90 days, as long as the cache keeps
  events (NEX-340); it stopped at 30 days with no word.
- Activity finds and shows PR titles (NEX-339). `/` matches the PR's
  stored title, and the `f` picker shows each PR's title beside its
  number and finds it by a word of the title. The Events tab has a
  TITLE column from 100 columns; narrower, a merge row says its PR's
  title where the ref was.
- The path view's `m` reads a longer window of merged PRs (NEX-349):
  twice the window, up to 90 days, as `m` reads older data in activity
  and landed. `T` in "Versions compared" opens the path view of the
  file under the cursor, as in the x-ray and the diff.
- Activity has two tabs (NEX-314): `Events` and `By PR`, switched with
  Tab or `1` `2`, as in landed. By PR has one row per PR, newest first:
  its stored title, who acted, its pushes and force pushes, its merge,
  and its size (`#14437 Fix lock · sam-k · 4 pushes (1 force) · merged
  11:51 · +120 −30`). Events whose PR is not known group by repo and
  ref and say `PR not known`. The counts say the window they cover, and
  `history not whole` while a repo's history is still being read.
  Enter and `o` open the PR, and `i` compares the first and last heads
  of its branch in the window. `/` and `f` work in both tabs; in By PR a value counts the
  PRs it keeps.
- The PR view marks what came since you last looked at it (NEX-315).
  The `Looked` fact counts it (`4 new since you looked 40m ago · the
  head changed`), and each new comment, review, thread, reply and
  commit says `· new`. New is what GitHub dates after the data the view
  showed when you last left it; the first visit marks nothing. The
  visit is kept per account in the seen file.
- PR list rows say `[new activity]` when GitHub says you have not read
  the PR's activity, as `:next` does (NEX-315).
- Landed says what waits to ship (NEX-313): under the summary,
  `Unreleased 18 commits since v2.103.3 (13d ago) · 17 in this window ·
  oldest 12d`, the first-parent commits on the default branch above the
  release placed highest on it, from the releases gic already reads; `in
  this window` counts the rows that wait, when that differs (`at least`
  when the read stops at its row limit). A moving tag (`nightly`,
  `latest`) never counts. A cut or unread list, a release not placed
  yet, a branch read short of its tip, a branch where nothing landed in
  30 days, and a repo whose releases hold no commit of the last 30 days
  say `not known` and why, never a number. A faint head marks where each
  release falls among the rows, and the preview says how long a change
  waited for its GitHub Release (`1h 17m after landing`). A new
  Unreleased tab (`6`, `is:unreleased`) comes last. `gic landed` gives
  `branch` records an `unreleased` field with an `unknown_reason`, also
  for a repo with no row in the window, and rows a `released_after_ms`
  field.
- `activity` and `landed` give `meta.repo_not_found_at_ms` with
  `--repo` (NEX-312): when GitHub did not find that `[changes] repos`
  entry (a wrong name, or a repo this token cannot see) in the last
  sync that looked it up. `null` otherwise.
- Scopes (NEX-321): show only the repos you care about in every TUI
  view, wherever you go. Name them in `[[scopes]]` in the config
  (`filter = "acme -acme/dotfiles"`), then choose one with `S` or
  `:scope work`; `:scope acme/api` types one, `:scope off` ends it.
  Words are repos (`owner/name`, a pasted link) and orgs (`acme`,
  `acme/*`); `-` (or `!`) hides one. Shown words add up, and a hide
  always wins. `S` and `:scope` complete the repos and orgs gic knows
  (the nearest names for a typo), count what a typed scope shows as you
  type it, and Tab puts a completion or a scope's words in the line to
  change. `S` also lists the last scopes you typed, and offers to hide,
  or show only, the repo of the PR under the cursor. The list and `:next` hide
  the rest and count it (`12 outside scope work`), and the top line
  shows the scope. Activity, landed, `:ci` and `:overlap` read only the
  repos in the scope, so their counts, heatmap and summary lines follow
  it, and they say how many repos it hides; an empty feed says the
  scope emptied it. The red-main badge and the alerts count only what
  the scope holds. `--repo` still reads its repo, marked `outside
  scope`. A full `repo:` in `/` or a PR opened by number still
  shows, marked `outside scope`. The scope is kept per account; it
  changes no sync, and the CLI and MCP ignore it.
- `i` on a push or force push in activity shows what it changed
  (NEX-314): the versions compare of its PR, from the head before the
  push to the head after it, with the base's changes folded and
  GitHub's counts. It needs the push's PR; on other rows `o` still
  opens the change on GitHub. The preview says `Compare  i shows what
  changed`. It reads GitHub only on the key: the PR when gic has not
  stored it, then for a plain push 1 GraphQL and 4 REST reads; a force
  push reads more (up to 10 tree queries, and the blobs whose lines gic
  counts). Only a push to the PR's own branch offers `i`: a landing on
  main does not. When GitHub no longer has the old head, the compare
  says so and stores nothing.
- `gic sync` on a terminal says each step on stderr before it reads it:
  each section, then my world (NEX-224). A sync can take a minute.
  JSON output and pipes get none of these lines.
- Landed and activity show a preview beside the rows from 120x30, as
  the PR list does (founder, 2026-11-05). On top, the landing or the
  event from the row: the title, a ref line, and labelled facts (CI on
  the landing against the median, the wait, a retry, the release, the
  reverts, red workflows; or the event, before and after, the commits
  and who pushed). Below, the row's PR as the list's preview shows it,
  from the cache. A PR the cache does not hold is read from GitHub only
  after the row stayed selected for 300 ms, one read at a time; moving
  through the rows reads nothing. Until the PR is read, the top block
  gives the PR's size the row holds. A row with no PR shows its commit's
  stored runs. The preview takes the place of the detail lines under
  the rows; `p` hides it, for every view with a preview, and `J` `K`
  scroll it.
- `:next`, search, overlap and the CI board show the same preview
  (founder, 2026-11-05). On top, the row's own facts: in `:next`, why
  the PR is next (its reasons, the wait, the snooze, a sync that did
  not see it, old facts); in search, the whole match with the terms
  marked; in overlap, GitHub's conflict state, the other PRs and the
  files they share; on the CI board, the failing and running checks
  with since when, or a branch's red streak and a retry. Below, the
  PR as the list's preview shows it, from the cache. Typing in search
  reads nothing: the selected hit is read once it stayed 300 ms. A
  landed commit in search and a branch on the CI board show their PR
  as landed does, or their commit's runs. On the CI board `p` still
  opens the PR; `P` shows or hides the preview there, the same choice
  as `p` in the other views.
- `:theme` sets the mode and the background too (NEX-306). `b` cycles
  the mode, auto, dark and light (`[ui] background`), and `t` gives the
  background to the theme or the terminal (`[ui] transparent`); each
  shows at once. The mode row says what auto takes now. Enter writes
  what changed in one write; Esc or `q` puts all three back. When the
  config set the mode, auto asks the terminal then.
- `:theme dark`, `:theme light` and `:theme auto` set the mode, and
  `:theme <name>` the theme (`cendre-soft`), at once, and save it
  (NEX-306). Completion lists them; a wrong word says what is allowed.
- `:doctor` shows the theme, the mode, what the terminal said about its
  background, whether the theme draws (and why not: 24-bit colour,
  `NO_COLOR`) and transparent (NEX-306).
- `i` in the diff narrows it to what changed since your last review
  (NEX-299), as `i` in `:next`. The range runs from the commit of your
  latest review on GitHub to the diff's head; with no review, from the
  head you last opened the diff at. After a plain push it shows GitHub's
  patches of the push; after a rebase or a rewrite, the PR's own change
  at each head as a patch of patches, so the base's changes stay out.
  The header says where the range starts, the two heads, the commits or
  force pushes GitHub counted, the files and lines, and `i whole PR`.
  `i` again, or Esc, shows the whole PR. When GitHub no longer has the
  older head (a force push), the header says `since your review: not
  known (force push)` and the whole PR stays. With no review and no
  earlier look, `i` is not offered and says why when pressed. `i` and
  `C` show one scope at a time: each leaves the other.
- The Cendre theme (NEX-306): `theme = "cendre"`, `"cendre-medium"` or
  `"cendre-soft"`, upstream's three dark depths, in `:theme` too. Its
  light variant is gic's own: the same hues on warm paper.
- The top line of every view says when main is red in a repo with a PR
  in your sections or `:next`, or in `[changes] repos` (NEX-292):
  `✗ main red · org/api-gateway 2h`, or `✗ main red · 3 repos` for more
  than one. It uses what `:ci` shows, from the cache. CI that runs or is
  not known settles nothing: an older red stays until a newer commit
  passes, and a repo with no settled CI shows no badge. When the data
  is old it says `✗ main was red · org/api-gateway 14h ago` in yellow,
  with when gic last saw it red. On a narrow terminal it drops to
  `✗ main red`, then goes; the freshness stays whole.
- Tab gives the diff's files pane the keys (NEX-298). The title goes
  bold, a `›` cursor shows, and the header offers the pane's own keys:
  `j` `k` move, Enter jumps the diff to the file and gives the keys
  back, `z` shows or folds the generated files, `/` filters the names.
  Tab or Esc goes back to the diff. A hidden pane shows while it has the
  keys. The cursor comes back to the row it last had in the PR.
- `/` in the diff filters to the hunks with a match, as `/` filters the
  list (NEX-296). It searches code, hunk sections, file paths and thread
  text, with the list's smart case. Hunks without a match fold to their
  heads, and files without one fold to one row, which counts files with
  no lines to search apart. Threads stay. The header counts the matches,
  and they are underlined. Esc shows every file again, with the same
  line on top.
- A red landing no longer ends in the browser (NEX-290). Enter or `C`
  on a landed commit with no PR number shows its workflow runs from the
  cache, worst first, with `o` per run. `C` does the same on a red
  landing with a PR; Enter there still opens the PR. Enter on a run that
  did not pass reads its jobs and opens the failing job's log in gic.
  From `:ci`: Enter on the red branch, Enter or `C` on the landing, Enter
  on the run. A commit whose runs are not read yet, or that has none,
  says which, and a failed sync shows there.
- `d` and `C` open the diff and the checks of the chosen row's PR in
  `:next`, landed, activity, search, overlap and the path view, as in
  the list (NEX-289). `:ci` gets `d`; its `C` stays as it was. Esc comes
  back to the same row. A row with no known PR does not offer the keys.
- The diff shows the hunk you read (NEX-295). The lines of the current
  hunk have `▌` beside them in the line's colour; other hunks have a
  faint `╎` (ascii `|` and `:`). When its head scrolls off, the head
  stays under the file header and says how many of its lines are above.
  `n` and `N` keep a thread's line in view below it, and a page skips
  no row under it.
- A diff with some hunks seen opens at the first hunk not seen and says
  `resumed at hunk 2/9 · g top` (NEX-295). A thread's line wins.
- A hunk counts as seen only when its lines stayed on screen for about
  300 ms (NEX-295). Paging fast through a diff no longer marks it seen.
- Every view fills the large header's context block with its own facts,
  as landed does (NEX-291): the PR view its state, CI and age; the diff
  its files and how much was seen and viewed; activity, `:next`, the CI
  board, checks, the job log, x-ray, path, search, overlap and doctor
  what they show. A fact gic does not know says "not known".
- With `[ui] background = "auto"`, gic follows a terminal that switches
  between dark and light with the OS (NEX-284). It asks the terminal for
  its colours again when the window gains focus, and redraws with the
  answer. A late answer at start now sets the colours too.
- Commit steps in the diff (NEX-258): `C` shows one commit of the PR at
  a time, `(` and `)` go to the previous and next commit, and `C` or Esc
  goes back to the whole PR. Merge commits are skipped. A thread shows
  in the commit it was written on. gic keeps each commit's patches in the
  cache: a commit never changes, so they never go stale.
- `W` in the diff hides changes that only touch whitespace (NEX-258):
  such hunks fold to one line, and re-spaced lines in other hunks are
  faint. Threads on folded lines stay. gic keeps the choice for the
  account.
- The diff shows its files pane beside the lines from 140 columns
  (NEX-258). Each file shows its status letter, one seen mark (✓ seen,
  ◒ partly, ◦ not yet), its counts and threads, and `V` when GitHub says
  it was viewed. Lock and generated files fold into one group at the
  end. `t` hides the pane, and gic keeps that choice for the account.
  The header line says how many files and lines you have seen.
- `:next` says what else GitHub said about a PR that waits on your
  review (NEX-261): workflows that wait for approval, approved by bots
  only, and a re-review asked after your last review. Warnings show in
  the warn colour. `gic next --json` has them in a new `gates` field.
- `:next` says what changed since your review of a PR that waits on
  you (NEX-261): "3 commits since your review", "force-pushed 2 times
  since your review", or "your approval dismissed by a push". gic reads
  it after a sync, 1 point per 25 PRs, and shows it only for the PR's
  current head.
- `:next` says "changed since you looked" when a PR that waits on your
  review has a new head since you last opened its diff (NEX-261). `i`
  shows the files that changed between the two heads. gic keeps the
  head locally, next to the seen hunks. `gic next --json` has it in a
  new `changed_since_looked` field.
- `:next` shows other open PRs that close the same issue as a row
  (NEX-261): a line under the row, `≃ 3 open PRs link issue #4402 · 1
  by bots`. Enter on it lists them with their CI, review, author and
  age; Enter opens one. gic reads the issues after a sync, 1 point per
  25 PRs, and again every 30 minutes. `gic next --json` has them in a
  new `duplicates` field. A duplicate from another repo makes the row's
  trust label that repo's when it is stricter (`private`, or `unknown`
  for a repo gic does not store), and `meta.trust` counts it (#621).
- The PR view shows the PR's life under its facts (NEX-263): a time
  line from when it opened to its merge, close or now, with a mark for
  the first review, the latest change request and approval, and the
  last commit. The words under it say when; a bot's review says so.
- `:next` knows the teams you are in, so a review asked of two teams
  gets its wait time too (NEX-273). On the founder's account every open
  review request has one now.
- `:next` says how long each review asked of you has waited (NEX-261):
  `waits 17h` in WAITING ON YOU, and the oldest wait in the lane's
  head. gic reads the time of each request after a sync of the
  review-requested search; a time it cannot tell stays blank.
- `O` in the diff changes the file order (NEX-258): path, largest
  first, or tests last, with generated files last. The file tree's head
  names the order, and the order is kept per account.
- The diff marks each hunk seen once it has been on screen, keeps the
  marks per PR on this machine, and `U` goes to the next unseen hunk
  (NEX-258). File headers and the header line say how much is seen.
- The checks view shows each run's time as a bar against its median,
  from the repo's passing runs of the last 30 days, on wide screens
  (NEX-263). The cache keeps finished check runs for 30 days.
- Activity shows a heatmap by weekday and hour over the last four
  weeks on tall screens (NEX-263). Hours that were not read show as
  `⋅`, never as no events.
- The diff has an overview rail (NEX-258): while the rows do not fit
  on one screen, its last column maps the whole diff, with where you
  are, threads, and lines added, removed or both. `?` explains the
  marks.
- The palette's merge action says why a PR waits (NEX-257): the same
  verdict as the PR's Merge line, such as `✗ blocked: 1 required check
  failing`, and nothing when it is not read for the PR's head.
- The `:` palette finds PRs and repos (NEX-257): `#48` lists the PRs
  among the 200 newest cached whose number starts with 48 and Enter
  opens one; `@bil` filters the PR list with `repo:`; an empty line
  also lists the PRs you opened last.
- `:` is a command palette (NEX-257): a box near the top lists this
  view's actions with their keys, the views, the commands and recent
  lines. Type to narrow them; Enter runs the chosen action as if you
  pressed its key. Commands such as `:pr list --mine` work as before,
  in the same box.
- `:theme` picks the colours with a live preview (NEX-256): `j` and `k`
  show each theme at once, Enter keeps it and writes `[ui] theme` to
  `config.toml` (comments and the rest of the file stay), and Esc puts
  the old one back.
- Built-in themes (NEX-256): `[ui] theme = "primer"`, `"kanagawa"`,
  `"everforest"` or `"catppuccin"`, each with a dark and a light
  variant that follows `[ui] background`. A theme paints the whole
  screen in its own colours; `[ui] transparent = true` keeps the
  terminal's background. Colours that would be hard to read are made
  stronger. Needs 24-bit colour; the default stays your terminal's own
  colours.
- A wait shows its label only when it is slow (NEX-255): nothing for
  300 ms, then "Reading …" with the seconds so far, so fast cache reads
  never flash a label. A write or a copy that went through tints its
  `✓` message briefly.
- Landed marks what a new read brought (NEX-255): a new landing and CI
  that failed since get a `✦` and a fading tint, and the red-main line
  tints when a branch newly turns red.
- The PR list does not reorder under you while it marks changed rows
  (NEX-255): rows keep their place after a sync, new rows go first, and
  the usual order returns once you have seen every change.
- The PR list shows what a sync changed (NEX-255). A changed row gets a
  `✦` mark until you select it, and a tint that fades: red for CI turned
  red, changes requested or a new conflict; the accent for a new push,
  comment or row. `[ui] motion = "full" | "reduced" | "none"` sets how
  it moves. More than 8 changes at once give a chip instead of tints.
- Landed's quick filters (NEX-262): tabs All, Red, Reverts, Direct and
  Bots above the rows, each with its count; Tab and `1`-`5` switch, and
  the `/` filter applies on top.
- Landed knows when a bot wrote a landed PR (NEX-262): the row shows
  `(renovate)` as the PR list does, `/is:bot` and `author-kind:` filter
  on it, and `landed` records add `pr_author_kind`. GitHub's own type of
  the account decides, at no extra API cost; rows stored before stay
  unknown.
- Landed shows the window's commits per hour under its summary
  (NEX-262, part 2): red hours marked, hours not read shown as `⋅`
  (never as 0), merged per 2 to 24 hours on narrow terminals.
- Landed in the new design (NEX-262, part 1). The summary counts the
  whole window: failed CI, reverted landings, and how long CI took
  (median and p90). A line says when a default branch is red now, for
  how long and what fails; nothing shows while all are green. Rows have
  the cursor, column heads, tags in their own tone and `-` for a change
  without a PR. `n` and `N` jump between failed landings. `landed`
  records add `landings`, `landings_failed`, `landings_reverted` and the
  CI time fields to `meta`.
- The PR list shows the selected PR beside it from 120x30 (NEX-254):
  CI with the failing checks, review, merge state, size, open threads
  and the description, all from the cache. `p` hides or shows it (kept
  per account); `J` and `K` scroll it.
- A path as a view of its own (NEX-234, part 1): `:xray path
  OWNER/NAME PATH` (and `T` on a file in the diff or the PR tree) shows
  the open PRs that touch it, the PRs merged on the default branch in
  the last 30 days (`--since`) with CI, release and reverts, its
  CODEOWNERS rule (file and line; unknown when GitHub reports errors),
  who wrote and reviewed those PRs, and the files that change with it
  as counts ("7 of 9"). Each section says how whole and how old it is.
  `gic xray path` prints the same as records.
- `m` in Activity and Landed reads older cached rows, then extends the
  time window up to 30 days. Opening budgets stay at 2,000 events and
  500 commits; explicit older reads reach 5,000 and 2,000. Selection and
  local filters stay in place. Selected rows show their full local date.
- PR command completion finds cached PRs by title and inserts their refs,
  including in `:xray pr`. Ref matches come first.
- `f` opens the same filter picker in activity, landed, `:next` and the
  CI board. Values and counts follow each view's filter rules. A background
  update keeps the chosen value.
- Activity and landed columns fit the terminal width. Stored PR line counts
  have coloured columns; unknown counts show `?`. The selected row's details
  wrap below the list, and long feed notes wrap inside the view. Activity
  labels whole PR counts as `PR` and shows them only for a matching head
  or a completed mapped landing.
- The PR's own change across a rebase (NEX-247). After a force push that
  moved the base, "Versions compared" shows for each file the PR changed
  the size of the PR's own change at each version, never counts that mix
  in the base's lines: `+1 −1 (was +3 −3)`, each version's head against
  its own merge base, as GitHub's compare of the two counts it (renames
  included). A file both heads hold the same is listed too when the PR's
  own change to it differs (`=`); the header says how many files its
  sums hold, and gives no total when GitHub cut a list at 300 files.
  Enter opens that file's patch of patches of GitHub's two patches, as
  `git range-diff` shows it: each line kept in both changes, new in the
  newer change (`+`) or dropped from the older one (`-`), with its
  patch's own mark first. Lines show at once, their syntax colour after.
  A file only the new base changed, or a path whose base was not
  checked, says why there is no line diff. Renames pair across the
  versions. A file GitHub sends no patch for keeps GitHub's counts and
  says so; without patches, a change it cannot compare reads "not
  known". Each version's own change is read once a session. A rename or
  a copy GitHub sends with no patch and 0/0 now has no count (commit
  files and pushes too): a renamed binary that changed reads the same.
  The cache gets schema step 47.
- The line diff of a file between two versions of a PR (NEX-233, part 3
  of 3): Enter on a file in "Versions compared" opens it in the diff
  view (`diff v2..v3`), when both versions share a merge base. After a
  plain push it shows GitHub's patch and counts, as the compare does;
  after an amend or a squash gic diffs the two blobs, with the counts
  the compare shows (on large edits they can differ from `git diff`).
  The lines show at once, their syntax colour after. A binary, too
  large, too slow, not UTF-8 or submodule file says so. The view has no
  threads, no Viewed marks and
  no writes; `o` opens GitHub's compare. After a rebase it shows the
  PR's own change (NEX-247, above). The CLI has no compare yet.
- Who acted, from GitHub's own account types (NEX-237). Each PR, review
  and comment author is a user or a bot as GitHub types the account,
  never from the login; `unknown` when GitHub gives no type. Approvals
  and change requests by bots count apart from people's: GitHub said
  "approved" with only a Copilot approval (kyverno/kyverno#18298). The
  PR view's review line says so ("approvals: 0 people, 1 bot") and marks
  bot reviewers; GitHub's decision stays as GitHub gave it. `:next` does
  not call a PR ready to merge when only bots approved. Where GitHub
  gives no decision, a bot's approval alone no longer reads as approved
  in the list, `review:approved`, the review sort or snooze. An author
  GitHub gave no account for reads "unknown author", not "a deleted
  user": GitHub gives a deleted account as the user `ghost`. `pr status` and
  `pr list` add `approvals_by_people`, `approvals_by_bots`,
  `changes_requested_by_people` and `changes_requested_by_bots`; `next`,
  `pr overlap` and `agent-context` add `author_kind`. The `/` filter
  takes `author-kind:bot|user`; an unknown type matches neither it nor
  its negation, and `is:bot` now works the same way. Cache schema step
  45 keeps the kinds already stored.
- Three commands for agents (NEX-236). `gic agent-context <PR>` prints
  one document of at most 32 KB for an agent's first call on a PR: a
  summary with the next commands, then its status, unresolved threads,
  CI failures (with `--sync`), commits and versions, areas and overlap.
  Each section says whether it is complete, cut, unknown, not read or
  left out, and when its data was read; a count it cannot know whole
  reads "at least N". In Markdown (the default) host text is only inside
  fenced blocks marked at both ends with a word that is new in each run;
  hidden text in comments is left out and counted (`--include-hidden`
  keeps it), and `--trusted-only` keeps only the comments of the repo's
  members. `--format json` prints records. `gic pr show <PR>` prints the
  body, each reviewer's latest approval or change request with its text,
  and the conversation, with hidden text left out and counted unless
  `--include-hidden`. `gic pr list
  --mine` (or `--needs-review`, `--section`) prints a section's PRs with
  their CI, review, size and the head commit's date; `--head-prefix`
  keeps one agent's branches. The TUI's `:pr list` takes `--mine` too.
  `gic mcp` adds one tool, `agent_context`.
- Compare two versions of a PR, files first (NEX-233, part 2 of 3): `c`
  on a version in `:xray pr` picks the other one, and the new view
  lists the files that differ between the two heads, with line counts
  and open threads ("1 on v3": written between the two). After a plain
  push the counts are GitHub's ("no count from GitHub" for a binary);
  after an amend or a squash gic counts them from the two blobs in the
  background. The header says how many paths have no count. After a
  rebase or a merge of the base the files show no counts between the
  two heads (NEX-247 counts the PR's own change, above), and the files
  only the new base changed fold into one row (`l` unfolds). `o` opens GitHub's
  two-dot compare. A compare is stored (cache schema step 44). The CLI
  has no compare yet.
- The diff says where code hides characters (NEX-242), as GitHub's
  hidden-Unicode banner does. A file's header says `3 hidden
  characters`, and each line that holds some has `◌` (ascii `%`) in
  its gutter. The PR view marks a thread's code lines the same way, and
  `pr threads` records have `hidden_chars`. The count is of the
  characters a sent text would be refused for (variation-selector runs,
  Tags, bidi and zero-width characters) and of spaces other than
  U+0020; emoji sequences, joiners in words, subdivision flags and a
  file's byte-order mark do not count. The header also counts the
  file's lines shown around its hunks.
- PR versions in `:xray pr` and `gic xray pr` (NEX-233, part 1 of 3):
  the tree groups a PR's commits by push. Each version shows who
  pushed and when, "force push", its head commit's CI, the reviews given on
  it, "my review" and "new" since my last review. Only push facts set a
  boundary: a force push from the PR's timeline, a stored push of a
  branch in the PR's repo, and the head. Commits whose push boundaries
  are not known form an unnumbered group ("after v3 · 7 commits · push
  boundaries not known"); a version GitHub no longer lists says
  "replaced by a force push" or "collected after a force push", never
  "no change". `xray pr` records gain `version` records, `commit.version`
  and `commit.ci`, and meta fields. Commits stored before this read
  show flat ("versions not read · r reads them"). The commit list read
  asks for this in the same 1-point query (cache schema step 43).
- The diff takes review writes (NEX-231): `v` approves and `c`
  comments, as in the PR view, with the same dialog. On a thread, `a`
  opens a menu: reply, and resolve or unresolve when GitHub lets you.
  A merged or closed PR offers no approve. `e` and `s` stay "more
  lines" and "split".
- A key glossary, `docs/specs/keys.md` (NEX-231): what each key does
  in each view.
- Page keys (NEX-231): PgDn/PgUp and Space in the PR list, `:next`,
  `:search`, overlap and the `:ci` board; PgDn/PgUp, Space, Ctrl-d/u
  and `g`/`G`/Home/End in the PR view. Ctrl-D stays the drafts switch
  in the list.
- Enter in the activity feed opens the event's PR, as in landed
  (NEX-231); an event whose PR is not known says so.
- While the `:search` input has the keys, the header offers `esc`
  to leave it (NEX-231).
- `gic mcp` has a `sync` tool (NEX-230): it runs `gic sync`, so a
  client without a shell can refresh the cache that `search` and
  `pr_overlap` read. It writes only the local cache. `next` takes
  `limit` (30 by default, at most 50), and `gic next --limit N` prints
  the first N rows with `end.more`.
- A rate-limit error has `retry_after_secs` in its JSON (NEX-230).
- The metas of `pr threads`, `xray pr`, `ci failures`, `ci rerun` and
  the review writes have `pr_id`, the PR's stable `pr:gh:…` ID; `watch pr`'s
  `state` record has `trust` (NEX-230).
- The diff tints changed lines when the terminal draws 24-bit colour
  and its background is known (NEX-61): an added or removed line's
  code sits on a dim tint to the row's end, and its changed words on a
  stronger one, in GitHub's diff colours. Changed words keep their
  syntax colour. With `palette = "colorblind"` added lines are blue.
  Without a tint the diff looks as before.
- `gic mcp` has an `xray_pr` tool (NEX-207). It runs `gic xray pr`
  (arguments `pr`, `limit`, `after` and `sync`) and returns its `--json`
  object. It returns 100 commits by default and at most 120, so a PR
  with up to 250 commits fits in pages (NEX-228).
- The TUI learns whether the terminal's background is dark or light
  (NEX-61, for diff tints that follow): it asks with OSC 11 at start,
  only with 24-bit colour (`COLORTERM`) and outside GNU screen, and
  takes the answer only if it came in order. A late answer is not
  read as keys. `[ui] background = "dark"` or `"light"` sets it and
  asks nothing; unknown means no tint.
- `:xray pr <PR>` and `T` in the PR view show the PR as a tree
  (NEX-33): its commits, oldest first, each commit's files and the
  review threads written on it, each node with its open threads. The
  first unfold of a commit reads its files. A thread whose commit a
  force push took out of the PR shows under that commit's own node; one
  whose commit is not known says why. Enter on a file opens the diff
  there; on a thread, the diff at its line with the thread open. `o`
  opens the commit on GitHub, else the PR's Commits tab. `gic xray pr <PR> [--sync]` prints the
  same as records: one per commit with its thread IDs, and the gone and
  unknown ones. `--limit N` and `--after CURSOR` page the commits; the
  cursor is gone after a push, a new base or a new read of the threads
  (NEX-228). A commit's `author` is the GitHub login, as in the other
  commands; `author_name` is the git name. The PR's detail read now asks for each thread's commit
  (schema step 42).
- The diff says how many unchanged lines come before each hunk, with
  GitHub's section (often the function around it): `⋯ 39 unchanged
  lines · fn render` (NEX-206). `e`, or Enter on such a row, shows 20
  more of them; `E` shows the whole file, or only its hunks again. The
  lines come from the file's text at the diff's head, read once and
  checked against the diff's own lines; after the last hunk a row says
  how many lines follow.
- The diff wraps long lines and shows split from 160 columns (NEX-177).
  A wrapped line's further rows have no numbers and `↪` in place of the
  sign; a line wraps to at most 100 rows, then ends in the cut mark. `w`
  cuts long lines instead (h/l scroll) and remembers it per account. In
  split view a hunk's removed and added lines pair up side by side; a
  file that only adds or only removes stays unified. `s` cycles by
  width, unified and split; the header says which. The line on top
  stays on top when the width changes.
- The diff shows each review thread under its line (NEX-205): one row
  with who started it, when, its first words, its replies, and whether
  it is open, resolved or outdated. Enter opens the chosen thread with
  every comment, and Enter again folds it. `n`/`N` go to the next or
  previous open thread, across files, as in the PR view; "next unviewed
  file" moves from `n` to `u`. A thread whose line is not in the diff
  shows under its file's header, and a folded generated file's threads
  under its fold. The file header counts threads, not lines with
  threads.
- The `/` filter in the list and the feeds completes values after a
  token (NEX-179): `repo:`, `org:`, `author:`, `actor:`, `@`, `label:`
  and the values of `is:`, `ci:`, `review:`, `kind:` and `reason:`. A
  popup above the input lists them and the best one shows as ghost
  text, as in the `:` bar: ↑ and ↓ choose, Tab or → accepts. A token
  with no value yet (`repo:`) keeps every row, and an unknown name
  with no value (`nope:`) is an error. In the filter and the `:` bar,
  the word before the cursor completes also in the middle of the line,
  when the cursor is at its end; Tab replaces only that word.
- The TUI says when a newer gic was released (NEX-191): once a day it
  asks GitHub for the latest release (one GET, no token). A newer one
  shows in the header and as a line after you quit, with `brew upgrade
  gic` for Homebrew installs. Off with `GIC_NO_UPDATE_NOTIFIER` or
  `DO_NOT_TRACK`; never in the CLI, agent mode or CI.
- `y` offers the PR's head branch (NEX-170), when the branch is in the
  PR's own repo (not a fork) and its name holds only ASCII letters,
  digits and `/ . _ -`. gic now stores each such PR's head branch name.
- Merge, close and reopen, and a review request from anyone (NEX-167,
  ADR 0019). `m` in the PR view and the list merges the PR the repo's
  way, only when its merge line says ready: into the merge queue when
  the base has one, else now with your default method; a PR that waits
  only for required checks that still run gets auto-merge, if the repo
  allows it. Anything else is refused with the merge line's words, and
  nothing is sent. The merge names the head you saw: GitHub refuses it
  if the head moves first. `x` in the PR view closes an open PR and
  reopens a closed one. `R` now offers anyone the repo can assign, past
  reviewers first. CLI: `gic pr merge|close|reopen <PR> [--confirm
  <plan_id>]`; `gic pr request-review` takes any such login. MCP:
  `pr_write_plan` and `pr_write_send` take the kinds `merge`, `close`
  and `reopen`. Each asks first; read-only mode refuses them.
- `gic mcp --allow-writes` adds the tool `pr_write_send` (NEX-174). It
  sends the review write or CI re-run that `pr_write_plan` planned,
  once, as you, and only with that plan's `plan_id`: a changed text or
  head answers `plan_stale` and sends nothing. Without the flag the
  tool does not exist. Read-only mode still wins: the tool then refuses
  every call before it reads anything. Errors through MCP name the
  tool's arguments (`after`, `pr_write_plan`), not CLI flags.
- `:ci` is one board, whatever section is on screen (NEX-162): my open
  PRs whose CI fails, runs or waits for approval (failing first); the
  default branches of my world that are red now, with since when; and my
  PRs in a merge queue, with their place. A branch that is green only
  after a re-run gic saw fail says "passed on retry". CI that is not
  known is counted, never shown as green. `r` reads the cache again;
  Enter on a branch opens its red commit in `:landed`.
- Landed rows show the PR's title instead of "Merge pull request #n
  from …", and from 120 columns the author, the PR's size (when cached)
  and how long CI took. A direct push and a force push say "no PR": such
  a change skipped review. Activity rows name a push's PR and how many
  commits a landing brought. `gic landed` records gain `pr_title`,
  `pr_author`, `size`, `no_pr`, `passed_on_retry`, `ci_took_ms` and
  `ci_queued_ms`; `red[]` gains `red_since_ms`; `gic activity` events
  gain `pr` and `commits` (NEX-162).
- Change areas and the overlap map (NEX-173). gic stores each open PR's
  changed files for its head and base: a sync reads them for PRs with a
  new head (1 point for 50 PRs), and opening a PR reads all its files.
  The PR view says where the PR changes (`Areas  src/api/ 3 · tests 2 ·
  generated 1`) and which open PRs on its base change the same files
  (`Shared`). From 220 columns the list shows the area with the most
  files. `:overlap` (or `O` in the list) groups the open PRs in my
  sections by the files they share, with GitHub's conflict mark; PRs
  whose files are not known (not read, or more than 100) are listed
  apart, never as "no overlap". `gic pr overlap [--repo] --json`, the
  MCP tool `pr_overlap`, and `areas` in `next` and `pr status` records
  give the same to agents.
- Landed and activity history fills sooner (NEX-162). A busy repo whose
  first sync stopped at 10 pages reads its older events in later syncs,
  20 pages at a time, a minute apart, until 30 days are complete. A
  repo that joins my world syncs at once, not at the next 5-minute
  sync, and open feeds read again after each repo. The feeds say how
  far it is: "reading history: 3 of 7 repos (org/app from 5d ago)".
- `gic mcp`: an MCP server on stdin and stdout. Its tools `next`,
  `pr_status`, `pr_threads`, `ci_failures`, `activity`, `landed` and
  `search` run the CLI commands and return their `--json` object;
  `pr_write_plan` shows what a review write or a CI re-run would send,
  and sends nothing. `--account` fixes the account; read-only mode
  holds. `gic skill install` now prints the setup line for Claude Code,
  Codex, VS Code and Cursor (NEX-174, ADR 0028).
- `gic skill install [--agent all|claude|codex|copilot] [--scope
  user|project] [--force]` writes the agent skill where Claude Code
  (`.claude/skills/gic`), Codex and GitHub Copilot (`.agents/skills/gic`)
  read it, and prints each file. Run it again after an update. A file
  you changed stays: nothing is written and it exits 6, unless
  `--force`. It never writes through a symbolic link, and edits no
  agent's config (NEX-164).
- Agent mode also sees `AGENT=<name>`, `COPILOT_AGENT_SESSION_ID` and
  `CLAUDE_CODE_CHILD_SESSION=1` (NEX-164).
- Every JSON error has a `remediation` with the next step; `io`, `host`,
  `not_found` and `internal` errors had none (NEX-164).
- The list filter (`/`) takes `org:`, `ci:fail|pass|pending|none|unknown`,
  `review:approved|changes|required|unknown` and `is:conflict`, and `|`
  for OR inside a term (`repo:api|web`). A value gic does not know
  matches neither a term nor its negation (NEX-159).
- Ctrl-D in the PR list hides drafts; the header counts them. The choice is
  saved per account (NEX-159).
- The `:` bar completes values: clap's values (`--type`), `--since`
  presets, repos, logins, and PRs (the selected one first, with titles).
  A flag that was given is not offered again (NEX-159).
- `f` in the PR list lists the repos, orgs, authors and labels of the rows
  on screen with counts; a choice writes its term into the `/` text, and
  the header shows field terms as chips. Quotes keep spaces in a value
  (`label:"good first issue"`) (NEX-159).
- `s` in the PR list sorts by update, creation, size, CI, review or repo,
  and turns the order round. Unknown values sort last. Each section keeps
  its order across restarts; the header says the order (NEX-159).
- `/` in activity, landed, `:next` and the `:ci` board, with each view's
  own fields (`kind:`, `ref:`, `pr:`, `reason:`, `is:new`,
  `is:released`, …). A row at the bottom counts what passes (NEX-159).
- `:search` and `gic search` take qualifiers: `author:`, `repo:`,
  `org:`, `is:pr|commit|open|closed|merged|draft`, `#123` and
  `since:7d`, alone or with terms (NEX-159).
- Diff navigation (NEX-156). The file in view keeps its header on the
  first line, with its place ("file 3/8"). `]` and `[` go to the next and
  the previous hunk; `}` and `{` go to the next and the previous file,
  also from inside a file. At the last or the first one nothing moves and
  the header says so. In the diff, `[` and `]` no longer go back and
  forward; `esc` still goes back.
- `t` in the diff shows the file tree: folders first, with line and
  thread counts, and GitHub's Viewed marks (✓ viewed, ↻ changed since
  viewed, ? not known). The diff header says "12/40 viewed"; `n` goes to
  the next file not viewed. gic reads the marks and never sets them.
- Generated files (lock files and other names GitHub Linguist marks
  generated) are folded in the diff, with a line that counts them. `z`
  shows or folds them.
- `d` in the PR list opens the chosen PR's diff. Thread marks show when
  the PR's detail arrives, also after the diff (NEX-158).
- Size and conflicts (NEX-160). The PR view shows "+120 −30 in 8 files"
  and a Base line: "conflicts with main", "no conflicts with main", or
  "GitHub is still checking for conflicts". From 140 columns the list
  has a SIZE column (`+1.2k −340`) and a conflict column (`↯`, ascii
  `X`; `?` while GitHub still checks or gic has not read it; nothing for
  "no conflicts"); from 200 columns also FILES, and the title stops at
  80 cells. Narrower lists tag a conflict `[conflict]`, and leave the
  repo column out when every row on screen is in one repo. `gic next`
  and `gic pr status` records have `size` and `mergeable`. A list page
  takes about 0.45 s longer to read.
- `scripts/run-gic` builds and runs a checkout with normal files (`cached`),
  an empty cache and state (`cold`), or no saved gic setup (`fresh`). Test
  folders stay separate from normal files and remain available after exit.
- `:next` marks a PR with activity you have not read, as GitHub says
  at the last sync: `[new activity]` before its title, `(new activity)`
  in `gic next`, and `read_by_viewer` in its record. GitHub's flag
  follows the notification thread, so gic claims nothing when it says
  read (NEX-119).
- Accessibility: `[ui] palette = "colorblind"` draws passing CI and added
  diff lines in blue, not green. `[ui] cursor = "selection"` puts the
  terminal's cursor on the selected row, so screen readers and magnifiers
  follow it (NEX-85).
- Alerts: while you are away, gic tells the terminal when a PR newly
  asks for your review, CI newly fails on one of your PRs, or a default
  branch in your world turns red. OSC 9 desktop notifications in
  Ghostty, iTerm2, kitty and WezTerm; a bell elsewhere and in tmux. On
  by default; `[alerts] on = []` turns them off. To see new review
  requests, gic reads `:next`'s searches every 10 minutes (three search
  points) and keeps syncing for up to 8 idle hours (NEX-132).
- Refs are links in terminals that show them (OSC 8): a PR's number in
  the list, its ref in the PR view and in `:next`, a commit's short ID in
  `:landed`. The URL is the one `o` opens (NEX-84).
- `y` copies the URL of what `o` opens, `Y` its ref (`owner/name#123`,
  or `owner/name@` and a short commit ID), in every view with `o`. On this
  machine a clipboard tool takes it; in tmux, tmux's buffer; over SSH the
  terminal, by OSC 52. The status line says which (NEX-84).
- Native stacked PRs (a GitHub public preview), read-only. The list tags
  a stacked PR `[stack 3/7]`. The PR view says its layer, the stack and
  its base, and counts the layers below by state ("1 merged, 1 draft
  below"), or says what it does not know (NEX-39).
- Review writes in the grammar: `gic pr approve`, `request-changes`,
  `comment`, `reply <PR> <THREAD>`, `resolve`, `unresolve`, `ready`,
  `draft` and `request-review <PR> <LOGIN>`. In a shell, each prints a
  dry run with a `plan_id` and exits 6; `--confirm <plan_id>` sends it
  once, and a changed PR or text sends nothing (exit 11). Text comes from
  `--body` or `--body-file` (`-` reads stdin). In the TUI's `:` bar they
  open the PR and the same confirmation dialog as the keys (NEX-45).
- `gic next` marks each PR the user snoozed in the TUI and that has not
  changed since (`snoozed: true`, and a count in `meta`). It hides
  nothing and never changes the snoozes (NEX-120).
- The agent skill has a recipe to take a PR to green or to merge
  (`skills/gic/references/babysit.md`): status, CI failures, review
  threads, fix, then wait with `gic watch pr`; with permission rules
  that let an agent read and ask before it writes (NEX-81).
- `gic watch pr <PR> --until checks|failure|ready|merged|review` waits
  for a PR's state and prints one record per change, for agents'
  background monitors: no heartbeat, every end printed, exit 0 when the
  state came, 9 when the PR closed or merged first, 10 at the timeout
  (NEX-81).
- `gic pr threads <PR>` lists a PR's review threads for agents: each
  with the ID to resolve it, its file, line and diff end, and its
  comments with each author's tie to the repo. Pending comments are left
  out; bodies are cut at 4 KB and marked when they hide markup; the
  output fits `--max-bytes` and pages with `--after` (NEX-81).
- `gic ci failures <PR>` says why a PR's CI failed: each failed check,
  its annotations on code, and the log lines around each error, then the
  failing step's end, inside `--max-bytes` (32 KB by default). At most
  10 failed jobs are read (NEX-81).
- Trust labels: every agent record row has `trust: {integrity,
  confidentiality}`, and `meta.trust` is the strictest of the result.
  Host text is always `untrusted`; confidentiality comes from the repo's
  stored visibility, or `unknown` (NEX-82).
- `gic schema [COMMAND]` prints the JSON Schema of the records each
  command prints, the error line and each error code's exit status, with
  no account and no network. The records are now built from types the
  schema comes from, and CI fails when a field is removed or renamed
  (NEX-82).
- Agent mode: when a variable that only AI coding agents set is present
  (`CLAUDECODE`, `CODEX_SANDBOX`, `GEMINI_CLI`, `AI_AGENT`, …), gic prints
  JSON also on a terminal, refuses to start the TUI, and puts the
  command's full help in a usage error. Nothing is recorded or sent
  (NEX-82).
- Read-only mode: `GIC_READ_ONLY=1` or `[safety] read_only = true`
  refuses every write (review actions and CI re-runs) before it is sent,
  in the CLI (exit 8, `read_only`) and the TUI. The variable cannot turn
  off a lock the config sets. `gic doctor` shows it (NEX-82).
- `:next` shows the same queue in the TUI, with each PR's reasons in
  words and how old the data is. It syncs in the background when the data
  is older than 5 minutes, and on `r`. `z` snoozes a PR until its head,
  CI or review decision changes; `Z` shows the snoozed PRs (NEX-64).
- `gic next --json|--ndjson [--sync]` lists the PRs that wait on you,
  each with its reasons: review requested, new commits since your
  review, your PRs with changes requested or failing CI, your PRs blocked
  by something you can act on, and your PRs ready to merge or in the
  merge queue. Others' PRs come first. Only stored facts: what gic could
  not tell is counted, never guessed (NEX-64).
- `:search <terms>` finds cached PRs by the words in their title, body,
  review comments or commit messages, and landed commits by their
  headline, as you type: words, word starts, parts of names such as
  `refresh_token`, and text inside words. Enter opens a PR, or the landed
  view at a commit.
  `gic search <terms> --json` prints the same for scripts and agents
  (NEX-32).
- `:ci` alone opens the CI board: the PRs of the section on screen whose
  CI fails or runs, failing first, each with the checks that fail or run.
  It reads only the cache, again after each sync, and says how old it
  is; Enter opens a PR's checks (NEX-31).
- `gic ci rerun <pr>` lists the failed workflow runs of a PR's head and
  re-runs their failed jobs with `--confirm`, one run at a time, each
  sent once; without it nothing is sent and it exits 6 (NEX-31).
- `R` in the CI view re-runs the failed jobs of the chosen job's workflow
  run. gic shows the run, its attempt and the jobs, asks (default No),
  sends once, and says when the new attempt started (NEX-31, ADR 0024).
- `l` in the CI view opens a GitHub Actions job's log: a failed job's at
  its first error, with `n`/`N` between errors and `t` for times. A big
  log is read from its end; the token never goes to the log's storage
  (NEX-31).
- `:ci owner/repo#123`, or `C` in the list and the PR view, shows a PR's
  checks grouped by workflow, worst first, with state, run time and age.
  `o` opens the chosen check run on GitHub (NEX-31).
- The log says where a slow frame spent its time: drawing or waiting for
  the terminal, with the bytes written. Slow key handling, slow session
  updates and slow keys to frame get their own lines (NEX-116).
- `gic sync --full [--repo owner/name]`, and `:resync` (or `:sync --full`)
  in the TUI, read my world's events and landings again and replace them,
  one repo at a time, in one transaction each. Use it when `gic doctor
  --verify` finds drift. Agent cursors answer `cursor_gone` once after it.
- `gic sync` syncs every section and my world once, for scripts and
  agents: a record per section and one for my world, with any error. A
  failed part keeps the others; the exit status names the first failure.
- `gic doctor --verify` compares a sample of the cache with GitHub now:
  20 recent PRs, the first section and 20 landed commits. It reports which
  fields differ on PRs GitHub says did not change, and how many rows, in
  counts and field names only. About 3 GraphQL points.
- `gic doctor` checks each cache file: SQLite's quick check (`--full`:
  the full integrity check), references to rows that are gone, and stored
  times in the future. A damaged cache says how to rebuild it; other cache
  errors no longer suggest deleting the cache.
- Opening a PR shows fresh detail at once more often: gic fetches in the
  background the detail of the PRs you are likely to open next (the
  selected row, the 5 below it and the top 5 of the section) when they
  changed since their stored detail. At most 300 such fetches an hour
  (about 6% of the GraphQL budget), paused while you are away. Opening a
  PR no longer waits behind the fetch of the PR opened before.
- gic measures its own speed, locally: the log gets each startup phase
  (config, cache open, cached rows, first frame, fresh data), each frame
  over 16 ms with its view and size, and the run's frame and key-to-frame
  times at exit. `gic doctor` shows the last TUI run. Nothing leaves the
  machine.
- The mouse wheel scrolls inside tmux with `mouse on`, the default from
  tmux 3.8. gic asks the terminal for mouse buttons and the wheel (no
  motion); the wheel moves as the up and down keys do, and clicks do
  nothing. To select text, hold Shift (Option in iTerm2).
  `[ui] mouse = false` leaves the mouse to the terminal.
- `gic pr status <PR> [--sync] [--json|--ndjson]` says why a PR waits,
  for agents and scripts: a `pr_status` record with the verdict (ready,
  blocked, in the merge queue, unknown), the blockers as fixed codes in
  the order to act on them, and the facts they come from. It reads the
  cache; `--sync` reads the PR from GitHub first. In the TUI, `:pr status`
  opens the PR.
- The PR view says why a PR waits, on a "Merge" line: "ready to merge",
  "in merge queue: 3rd, awaiting checks, about 43 min", or "blocked:" with
  what blocks it in the order to act on it (draft, conflicts, behind the
  base branch, required checks failing, not reported yet or running,
  workflows waiting for approval, changes requested, review required
  with the approvals the rules ask for, unresolved threads when the rules
  require resolving them). GitHub names no reason for a blocked PR; what
  gic cannot explain says "reason unknown", and a state GitHub has not
  computed yet says "unknown" and is read again after 5 s.
- `[ui] kitty_keyboard = false` and `GIC_KITTY_KEYBOARD=0` turn off the
  kitty keyboard protocol. It is off by default in VS Code's terminal on
  WSL, where it breaks dead keys. `docs/specs/terminals.md` says what gic
  needs from a terminal and what it sends.
- When SAML single sign-on or an organization's OAuth-app restrictions
  hide PRs from a section, the list keeps the other PRs and says how many
  are hidden, why, and what to do (the authorize link, or "ask an org
  owner"). Before, the whole section stopped updating. `gic doctor` shows
  the same for the review queue. A request refused for either reason says
  so instead of "HTTP 403".
- REST calls ask for API version `2022-11-28`, the shapes gic reads.
- `:landed` links a revert to the change it reverts: the revert row says
  "reverts #14437", the reverted row "reverted by #14462", and the PR view
  of a reverted PR says so on its "Landed into" line. The link comes from
  git's "This reverts commit <oid>" in the commit, or in a merge's merged
  branch tip, and only to a commit on the default branch. `gic landed`
  rows gain `reverts` and `reverted_by`.
- `o` opens the item in the browser: the PR in the list and the PR view,
  the PR's Files tab in the diff, the commit's PR (or the commit) in
  `:landed`. In `:activity`, a push opens what it changed (a compare), a
  merge or new branch the commit; `:activity` now has a cursor (`j/k`
  move). The browser starts as `gh` starts it: `GH_BROWSER`, then
  `BROWSER`, then the system's opener, without a shell. On Linux with no
  display (SSH), nothing starts and the view shows the URL. URLs are built
  only from stored IDs, never from host text.
- The diff shows syntax colour in the terminal's own 16 colours. Each file
  is coloured from its first line, so a hunk that starts inside a comment
  or a string is right. The `+` and `-` signs keep green and red; changed
  words stay in reverse video. Only files that come on screen are read,
  one GraphQL query for up to 10 files, and the text is kept in the cache
  while a stored diff needs it. No syntax colour with `NO_COLOR` or the
  ascii icon set. A failed read leaves the diff plain and says so in its
  header.
- The diff marks the words that changed in a line in reverse video, when a
  run of removed lines is followed by as many added lines. It works
  without colour and in ascii.
- For agents and scripts: `gic activity` and `gic landed` print records
  (`--json`, or `--ndjson`, one per line): `meta`, the rows, and `end`.
  They read the cache only, fast and with no network call; `--sync` reads
  GitHub first. `activity` pages follow the store's insertion order, and
  `--after <cursor>` resumes without losing an event GitHub listed late.
  `landed` adds a `branch` record per repo ("is main green"). A stale
  cursor exits with the new status 7 (`cursor_gone`). An agent skill
  (`skills/gic/SKILL.md`) says how to use them; host text is named as
  untrusted.
- `?` help has a Symbols section: what each glyph means, and that `-`
  (none) is not `?` (unknown).
- `:landed` (or `L`): what landed on your repos' default branches, newest
  first, by local day. Each commit shows its PR (or "direct") and the CI
  that ran on it after the merge: pass, fail with the failing workflows,
  running, no runs, or unknown. `--repo`, `--since 12h|7d` (up to 30 days).
  The header says how far to trust it: sync age, failed repos, landings
  not read yet or removed by a force push.
- `:landed` explains a red commit: a footer under the list says, per red
  workflow, whether it first failed on this commit or was red since an
  earlier one, the changes since it was last green (with their PRs), and
  whether it was green again. It names changes, never people, and makes no
  flake claim. Cancelled and skipped runs are not results; those commits
  join the range.
- `:landed` has a cursor: Enter opens the commit's PR on top, and `esc`
  comes back. A direct push or an unknown PR says why nothing opens.
- The PR view of a merged PR says where it landed: the branch, when, as
  which commit (and how many more for a rebase merge), the CI on that
  commit and the first release that holds it. If the landing is not in
  gic's 30 days of history, it says why.
- `:landed` shows the first release that holds each commit: its tag
  (`ᵖ` marks a pre-release), `unreleased`, `no releases`, or `? release`
  when it is not known. A release is a published GitHub Release, or a tag
  in a repo without releases. Tags that move, such as `nightly` or
  `stable`, never count. A cherry-picked backport does not count either.
- `:activity` (or `a`): what happened in your repos, newest first, grouped
  by local day. Events stored since you last looked are marked, and the
  header counts them. Pushes, force pushes
  and merges; branch events with `--type branch`. Filters `--repo`,
  `--actor`, `--type`, `--since 12h|7d|last`. The header says how far to
  trust it: sync age, failed repos, incomplete history, hidden events.
- The event store behind the change flow: gic keeps the pushes, force
  pushes, merges and branch events of the repos in your sections (and
  `[changes] repos`) for 90 days, read every few minutes at no rate-limit
  cost when nothing changed. Views on it follow (`:activity`, `:landed`).
- The diff: `d` in the PR view shows every file in one scroll, with line
  numbers, `+`/`-` colour and a mark on lines with a review thread. `}` and
  `{` jump between files, `f` picks a file by name. Renames, binary files
  and files too large to show say so. A diff is fetched once per head and
  kept; after a push, the old one shows until the new one arrives.
- Changes since your last review: the PR view shows the new commits, the
  force pushes since, the exact files that differ (also after a force
  push), and the threads and replies others wrote. The list marks PRs
  whose head moved since your review with `[re-review]`, never your own.
- Review writes in the PR view: `v` approve, `X` request changes, `c`
  comment, `W` ready for review or back to draft, `R` re-request a review;
  `n`/`N` choose a thread, `e` replies, `s` resolves or unresolves it.
  Each write shows the exact action, PR and head commit and sends only on
  `y`. Texts are written in `$VISUAL`, `$EDITOR` or `vi` and kept if the
  write fails. Writes are never retried; the PR is fetched again after
  each one. A pending review from the web is submitted, not duplicated.
- Back and forward: `[` and Esc go back, `]` goes forward, `-` toggles the
  last two views. Back keeps the list's filter and selection; forward shows
  the PR as it was (scroll too) and fetches it again. The header shows where
  you are (`Needs my review › owner/repo#123`), cut in the middle when
  narrow. If the selected PR leaves the list in a sync, the nearest row is
  selected and the status line says so.
- `:` opens the command bar: the CLI's grammar in the TUI. `:pr show
  owner/repo#123` (or a PR URL) opens any PR, fetching it if it is not
  cached; `:pr list --section <title>` switches sections; `:sync` syncs.
  Completion from the grammar (ghost text, Tab accepts, Ctrl-N/P choose),
  history per account on ↑/↓ with prefix match, `[aliases]` in the config,
  errors inline with the text kept. `gic sync` and `gic pr list --section`
  exist in the CLI grammar, not implemented yet.
- `?` shows every key that works now, grouped by view and global; typing
  filters it and Enter runs the chosen action. The header always shows
  `? help` and `q quit`; other hints give way on narrow terminals.
- `/` filters the list as you type: terms ANDed, smart case, `author:`/`@`,
  `repo:`, `label:`, `is:draft` and more, `-` to exclude. Matches are
  underlined; the selection stays on the same PR; Esc clears. Readline keys
  and bracketed paste in the input.
- Sections: "Needs my review", "My PRs", "Failing checks" and "Involved" by
  default, switched with `1`-`9` and `Tab`. `[[sections]]` in `config.toml`
  replaces them (`docs/specs/config.md`). A section's rows never show under
  another section's title.
- Project skeleton: Cargo workspace, CI, docs and ADRs.
- One `gic` binary: headless commands, or the TUI on a terminal.
- TUI app shell: a placeholder list view, Enter to open, Esc to go back, `q` or
  Ctrl-C to quit. The header shows the active keys. `icons = "ascii"` also
  draws ASCII borders. SIGTERM, SIGHUP and SIGINT quit and restore the terminal.
- JSON errors with stable codes and exit statuses; XDG paths; `config.toml` with
  unknown-key warnings; daily log files; crash handling that points to the log.
- Local cache per account (SQLite): stable PR IDs, section membership, review
  and CI details with their age, full-text index, 30-day retention.
- GitHub client: token from GH_TOKEN or the gh CLI, one GraphQL search per
  section page with review and CI state, strict mapping, rate-limit waits,
  retries on server errors, never follows redirects.
- The review queue: `gic` on a terminal lists the pull requests that request
  your review, with CI and review state, ages and sync freshness. Enter opens
  one, Esc goes back, r syncs. The cached list paints before any network call;
  a failed sync keeps the data on screen, marked stale, with its age.
- `gic doctor [--online]`: checks the config, token source, gh, and every
  cached account with its sync age; runs even with a broken config. JSON when
  piped. Never prints a token and never changes a cache.
- A section larger than the list shows "1000 of 2000", not "1000".
- Speed gates in CI: cold start, keystroke to repaint (instruction caps and
  wall time), sync markers, and a terminal smoke test, also inside tmux.
- The review queue syncs every 60 s while you are here, every 10 min while
  the terminal is unfocused or idle, and not at all after 30 min idle; it
  syncs at once when you come back. `r` syncs now (at most every 5 s) and
  retries a failed connect.
- After a failure the list waits as GitHub says, or backs off up to 15 min,
  and shows when the next try is. The wait survives a restart.
- Several gic processes on one account share one schedule: one sync per
  interval between them.
- Opening a PR no longer waits for a running sync.
- Ctrl-Z suspends the TUI; `fg` brings it back (Unix).
- The PR view shows checks (failed and running first, the rest counted),
  reviews, requested reviewers and review threads with their code. It loads
  on open, refreshes every 15 s while focused, and says when a fetch failed.

### Changed
- The queue's first tab says `Queue 11`, not `Waiting on me 11` (NEX-461).
  It counts every lane, and the lane WAITING ON ME under it has a count of
  its own.
- The product has its name: Git Console. The command is `gic`, and `git console`
  works too when Homebrew or an installer installed it (NEX-7, ADR 0043). The
  folders, the variables, the MCP server and the skill have the command's
  name. The placeholder's folders are not read: move your config and state,
  and delete the old cache.
- The first run is much faster (#1009). With 12 busy repos, every PR is
  there after about 2.5 minutes in place of 11, and what landed shows
  after 1.5 minutes in place of 4.5. gic sends up to three background
  requests at once, one after a busy minute or a rate limit.
- `gic pr status --sync` no longer waits up to 90 s in a very busy repo
  (#1054). After 10 s it starts no new part of the PRs merged since the
  merge base, says that they are not all read, and the next call goes on
  from there. On an llvm PR that took 86 to 90 s, a call takes 21 to 30 s.
  A long read, also of `gic xray path --sync`, now keeps each part it
  read, and a new part never replaces the longer one stored before.
- The queue lists a piece of work once (NEX-458): an issue whose fix has
  its own row takes no second row, and the PR's preview names the issue. An
  issue where someone asked you keeps its row. `gic next` JSON keeps every
  `issue` record and marks such a one `covered: true`.
- A key no longer waits behind the read of the `:` bar's names after each
  sync. A sync of your repos with no new event does not read them (#1019).
- An open `:next` uses far less of your GitHub API budget (#1018): it
  reads a PR's details again when something changed, while checks run, and
  every 4 minutes, not all of them every 30 s. The last tenth of the budget
  stays for what you open yourself. `r` still reads all.
- A large cache reads faster (#1017): Landed, the CI board, `:next` and a
  PR's path no longer walk every stored event, and a sync of a cache older
  than 90 days no longer writes its search indexes again. Old events now go
  once a day.
- `gic schema` no longer names our issue numbers in the field descriptions
  (NEX-226).
- The PR view and the preview say each fact once, and what blocks the
  merge comes first (NEX-449). A fact says its age only when it is not
  the view's age; an older one always does, also while a read runs. `b`
  shows every fact whole: the base, the path's words and times, areas,
  shared files, the Checked block and the head. The path's first stage is
  called "PR"; JSON keeps `review`. An approved PR says "approved, not
  merged yet", not "in review", and "approved by bots only" when no person
  approved it; Following and Shipped say the same. The PR's line names its base when that is not the default
  branch, and the Path says when auto-merge is on.
- The top line lists the places with their keys and marks the one on
  screen: `PRs  Q queue  I issues  L landed  M CI  A activity`. In a view
  above a place it says where you are, as before (NEX-450).
- The place of `Q` is called "queue" on screen. `:next` and `gic next`
  stay (NEX-450).
- One line of keys at every size. Ctrl-E shows the grid of keys by group
  from 120x35; the choice is kept per account (NEX-450).
- `4 off track` on the top line says its key, `F` (NEX-450).
- The hints name a row's diff and checks before the other places
  (NEX-450).
- Landed keeps its hourly bar for tall views, and its Health tab has no
  count beside the counts of commits (NEX-451).
- Activity marks what is new with `✦`, as every other view, and Landed
  says `new` in words. `◉` no longer means "new" (NEX-451).
- The default section "Failing checks" is called "My failing PRs": it
  lists only yours. `gic pr list --section "Failing checks"` still finds
  it (NEX-451).
- Following and Shipped keep the path beside the title on wide screens,
  and Following shows `?` for a time it does not know (NEX-451).
- The CI board names the PR where a branch turned red, when it is the
  only change since the last green run (NEX-451).
- In the ascii icon set the mark of a change is `$`: `*` is also a check
  that runs (NEX-418).
- The large header cuts a value with no `⋯` where the same screen says the
  rest: `10 waiting` in `:next`, as the Snoozed tab has its count
  (NEX-418).
- In the checks view, the checks of a group that passed are one row while
  a check needs a look: `✓ 38 passed · b shows them` (NEX-418). `b` opens
  and folds them, and the choice stays while the view is open; `/` finds a
  check in a fold. When no check needs a look, every check has its row.
- The CHECKS line of the checks view and the PR view leads with what needs
  a look: `2 failed, 1 running · 41 passed · 1 skipped` (NEX-418).
- In the checks view, a check with no median has no bar, and the AGAINST
  THE MEDIAN column goes when no check has one; a skipped check never has
  a bar (NEX-418).
- The cursor's background fills its row in the checks view, the landing
  runs, overlap and the path view, as in the lists (NEX-418).
- The four path cells have the heading `PATH` in every list that draws
  them (NEX-251): the PR list, `:next`, landed, the issues, search and
  Activity, as Following and Shipped had it.
- The diff says how old GitHub's Viewed marks are (#977): `1/5 viewed (as
  of 2h ago)` when they are more than a minute older than the diff, or
  when the last read of them failed. `at least 1/5 viewed` says that
  GitHub sent only a part of them. The files pane says the same.
- `gic landed` for people says `(pre-release)` after a prerelease's tag,
  as `xray path` does, and both say `v2.0.0-rc.1 (pre-release), also in a
  stable release` for a change that a stable release ships too (#973).
  The JSON does not change.
- `gic demo` shows what came of your own pull requests (NEX-440): the
  Shipped tab of `:next` counts 8, where it said `?`. Four of them
  merged: two are released, one is not yet, and the CI of one failed on
  main, so Following shows a merged change off track.
- `:next` draws the four path cells on every row (#962), PR rows and YOUR
  ISSUES' rows alike, once the follow set is read; the star still shows
  on followed rows only. A row that is not followed shows where it
  stands by the stored facts: an open PR needs a stored detail of its
  head, else four `?`; an issue shows its fix's cells, and blanks when
  no PR closes it. A muted row shows no cells. A row that dropped out
  of its search shows its cells dimmed, as the rest of the row.
- A refresh of the open PR reads the cache less (#932). It runs every
  15 s while the PR is focused, and read the whole PR seven times: now
  once, to show it. The six reads after it (changes since my review,
  the diff ahead, the file list, the base drift, the review wait, the
  x-ray's commits) read only the facts they decide on. What they decide
  stays the same.
- `:next` reads the cache faster at large sizes (#963). It reads the
  stored details of all its PRs in one statement per kind of fact
  (states, checks, threads, comments), not about nine statements per
  PR, and only what each search uses: no comment text, and no comments
  for the PRs that only ask your review. Rows, reasons and standings
  stay the same.
- Following and `:next`'s sync read the cache faster (#963). Following
  reads the rows of its PRs in one statement: SQLite no longer prepares
  the read again for each row. A `:next` sync no longer reads all of
  `:next` twice: its detail pass reads only the reviewed PRs' details,
  and its issue pass only the issues.
- A PR in a repo that has only ever published prereleases ends as
  released, marked (pre) (#949, founder 2026-12-06), as an issue's ship
  does (#944). Its standing's `stage` was `prereleased`; it is
  `released` now, with that prerelease as `release` and
  `prerelease.only_prereleases: true` (`pr status`, `next`, `shipped`);
  `next --following` gives the mark as `standing.only_prereleases:
  true`, a new field. The Path says `released in v0.3.0-beta.2 (pre) ·
  this repo publishes only prereleases`; Shipped counts it under
  `released` (`is:released`, not `is:prereleased`), with `(pre)` after
  its tag; the change log tells it as `released`, at the prerelease's
  publish time, and silent when the log told that tag as `prereleased`
  before. A repo with a stable release keeps a prerelease as a
  stop on the way.
- The JSON `ship` value `released` of `issue list` and `issue status`
  now means a stable release (#927), as for PRs (#904). A fix that only
  a prerelease holds was `released` before; it is `prereleased` now, on
  the way. In a repo that has only ever published prereleases, the
  prerelease is the end: `released`, with `prerelease: true`.
- `released` means a stable release (#904): in the standing, the change
  log's `released` event and Shipped's `released` count. A change that a
  prerelease holds was `released` before; it is `prereleased` now, on
  the way. Landed and its release heads still name the first release of
  any kind with `(pre)`, and they now also mark a tag whose name has a
  pre-release part, so the release rhythm leaves those out too.
- A red on the default branch counts only while it is current (#905,
  #907; review of the #905/#907 plan). A commit's own failure stays a
  fact: its `ci` stays `fail` (`standing.ci: failed`). These values
  change:
  - A workflow is stale when its newest result on main is red, its
    newest run (of any end) landed more than 7 days ago, and a newer
    landing that both runs lists cover has no run of it: it stopped
    running on push. gic's own `CI`
    and `Audit` moved to a daily schedule on 11 Nov and read "still
    red" since. A stale red is no longer `still_red` (red streaks in
    `gic landed`'s `meta` and the `red` entries of rows and `branch`
    records); Health says "not known" for it, not "red".
  - A rollup that passed no longer passes a check outside the push runs
    after it failed: the check passed there or did not run. Its red
    ends as not known, never green: `green_again` stays `null` where it
    named that landing, and `still_red` is false.
  - A merged PR whose commit failed only by such a red is not off track
    for good (`main_failing`, `main_red_since`) and not `on` either: its
    track is `unknown`, `ci_not_known`.
  - A default branch whose newest settled landing is red only by such
    reds is not known: no main red badge, no `:ci` red branch, no
    alert, and not green.
- The Following read is faster on a cache with many merged PRs (#897):
  each merged PR's landing read every revert of the cache, and its
  repo's releases and runs, again. On a real cache of 500 followed it
  took 426 ms, and 128 ms now; the world sync's read of their repos
  took 425 ms, and 97 ms now (`main` before #897: 202 ms and 216 ms for
  297 followed).
- The `:ci` board header fits on one line at 80 columns (#881). Where a
  form does not fit, it takes the next, shorter one: `N ?` and `N in
  queue`; then no merge-queue count (the MERGE QUEUE part lists those
  PRs); then running, waiting and pending as one `N not finished`.
  `failing` always stays.
- A cancelled check is no failure (founder, 2026-11-30 (#900)). This
  extends NEX-335 from cancelled Actions runs to every check in
  GitHub's rollup. GitHub's rollup counts a cancelled check run as
  `FAILURE`. gic now counts a landing as failed only when a check
  failed: a failed Actions run, or a failed check of another app,
  workflow or commit status. These values change in `gic landed`, in
  `branch` records and in the Landed tab:
  - `ci` is `cancelled`, not `fail`, when only cancelled checks fail
    GitHub's rollup. The commit counts in no failed count and marks no
    hour red. A merged PR at that commit is not off track: `pr status`
    says `standing.ci: not_known` and stays `on`.
  - `ci` is `unknown`, not `fail`, when the stored facts cannot tell a
    cancelled check from a failed one: the check list is not read yet,
    it was stored before this change, or it names no check that failed.
    A cancelled Actions run with the check list not read is `unknown`
    too, no longer `cancelled`. Not known is better than a wrong
    "fails".
  - `failed_checks` names only checks that failed. Checks that were
    only cancelled leave the list.
  - `cancelled` also names the cancelled checks of other apps, after
    the cancelled workflows, when `ci` is `cancelled`.
  - A red streak of a check outside Actions skips a commit where the
    check was only cancelled.
  gic reads each check list stored before this change once more, in the
  existing read of failed checks (20 commits a sync), to tell the two
  apart. A sync reads the checks of a newly failed rollup in the same
  sync. Only past those 20 commits, or when that read fails, is `ci`
  `unknown` until the next sync, where it was `fail` before.
- `gic watch pr`: `checks.running` now counts only check runs in
  progress (#881). Before, it counted every check that had not
  finished. A script that waits while `running > 0` now stops while
  checks are still queued: wait on the new `checks.not_finished`
  instead. New fields: `checks.queued` (check runs that wait to start:
  `QUEUED`, `WAITING`, `REQUESTED` or `PENDING`), `checks.pending`
  (checks with no run status that have not finished: a pending or
  expected commit status) and `checks.not_finished` (`running + queued
  + pending`). `checks.waiting` keeps its meaning: workflows that wait
  for approval. `--until checks` still waits until no check is
  unfinished, also when only queued checks are left. The line for
  people says `N running, M queued, K pending`, only the parts that
  are not 0.
- The `:ci` board header leaves out the counts that are 0 (`0
  running`), and says `N ?` for `N not known` where the long form does
  not fit on one line (#881). At 120 columns it is one line again.
- `running` and `waiting` come only from a check run's own status
  (#876). GitHub's `PENDING` rollup holds checks that run and checks
  that are queued, so it no longer reads as `running`:
  - The PR list, `:next`, `:overlap` and the `:ci` board say `running`
    when a check run of the PR's head is `IN_PROGRESS`, and `waiting`
    when each check that has not finished is a run that is `QUEUED`,
    `WAITING`, `REQUESTED` or `PENDING`, or its workflows wait for
    approval. Only checks read for the head, no earlier than its CI,
    decide. Else the PR is `pending`: in `ci:pending`, and on neither
    side of `ci:running` and `ci:waiting`. The board's `ci:pending` is
    no longer `ci:running|waiting`, and its `f` picker can offer
    `pending`.
  - Words: the board's PR rows and their pane, the PR view's CI line,
    the preview and the `:overlap` facts say `pending` where they said
    `running` for a rollup (the board marks `waiting` with the expected
    glyph). An issue's fix PR says `CI pending`, not `CI running`. The
    human `gic ci` board says `pending`, `running` or `waiting` the
    same way.
  - The checks view, the runs view, the preview's counts, the CI
    board's check rows and `gic ci <PR>` give a queued check run
    `waiting` and a pending commit status `pending`, not `running`. A
    check's JSON `state` can be `waiting` or `pending`; `meta.counts`
    adds `waiting` and `pending`, and `running` counts only check runs
    in progress. `--needs-look`'s cap of 20 holds for every check that
    has not finished. A waiting run says no start time and has no
    `time_left` ("so far"); the PR's `checks_end` stays unknown
    (`no_start`) while a run waits.
  - Landed: runs that wait beside a pending rollup read `pending`, not
    `waiting`: another app's check or a commit status in the rollup has
    no stored status and can run.
  - `gic ci`'s `pr` records add `ci_runs` (`running`, `waiting` or
    `null`).
  - `gic watch pr`'s `checks.running` now splits the same way: see the
    #881 line above.
- `ci:running` means one thing in every view (#870). Landed now tells
  CI that runs from CI that waits, from the run status gic already
  stores: `running` when a workflow's newest run is in progress,
  `waiting` when none is and one is queued, waits for an approval, or is
  requested or pending. CI that has not finished where gic does not know
  which of the two (a run status gic does not know, or GitHub's rollup
  says pending where no stored run says why) shows `pending`. Landed's
  `ci:running` and `ci:waiting` now mean the same as on the `:ci` board,
  and `ci:pending` is any CI that has not finished; `f` offers
  `pending`. A queued run on a default branch shows "waiting" in Landed,
  not "running". New JSON values for agents: `gic landed`'s `ci` can be
  `waiting` or `pending`, and so can each field that gives a landing's
  CI as `gic landed` does (`gic landed`'s `branch` records, `journey.ci_on_base.ci`,
  `xray path`'s `ci_on_branch`). The `ci_took_unknown` reason `running` still means that a
  push run has not finished.
- The filter word table in `docs/specs/cli.md` says that `@x`, `is:bot`
  and `author-kind:` in Activity are the actor: an event's person (#870).
- A merged PR's landing is read by index (#865, schema step 99): the
  Following read asks for it once per merged PR it holds, and each read
  walked every landed row of the repo. On a real cache, 200 landings
  took about 110 ms before and under 10 ms after.
- What is followed is read once for a burst of syncs (#865): a read
  still waiting behind a newer one reads nothing, and the newer one
  reads later data. Before, each section sync and `:next` sync queued
  its own read and log pass on the cache's one reader.
- The `f` picker counts its values faster in every list (#845), most
  of all where a field has many distinct values. With Activity at its
  limit of 5,000 events and 5,000 branches, the count took 4.8 ms and
  now takes 2.8 ms; with long branch names it took 12 ms and now takes
  4.3 ms. The first `f` after a change of the feed took 5.8 ms to its
  frame and now takes 3.6 ms.
  The values, counts, order and PR titles are the same as before.
- Activity and Landed under a scope with many people read faster (#757):
  from 3 login terms (Landed: 16), gic decides the scope's people once
  per person, not once per row and term. 10,000 events: the counts, rows
  and heatmap of 12 terms take 20 ms, not 43; of 60 terms 22 ms, not
  203. A scope with fewer terms reads as before. What is not known (no
  login, no kind) is still not hidden by a hide nor shown by a show.
- `f` in Activity opens faster (#837): the view counts the values once
  when its rows change, and each `f` after that reuses the count. With
  the feed at its limit of 5,000 events, `f` took 5 to 7 ms to its
  frame and now takes about 1 ms. The first `f` after a new feed, a tab
  or a `/` change still counts every row shown (5 to 7 ms). The counts
  are the same as before.
- rusqlite, the SQLite library, is now 0.43 (#811). The bundled SQLite
  stays 3.54.1, and the cache, its reads and their speed do not change.
  The update fixes three use-after-free bugs in parts of rusqlite that
  gic does not build (sessions, column metadata, virtual tables).
- Update jiff, the time library, to 1.0.1 (#810). Local times, days and
  dates show as before: a comparison of 112 million times in 22 time
  zones found no difference. On Windows the bundled time-zone rules
  move from IANA 2026c to 2026f.
- Large reads of the cache are faster (#722): the reader keeps a 16 MB page
  cache, not SQLite's 2 MB. Activity, CI board and completion reads of a
  48 MB cache took 4 to 17 % less time; gic uses up to 16 MB more memory.
- Landed over many days opens faster (#704): the window's counts, Actions
  times, releases, Health and red streaks come from one read (36% fewer
  instructions for 30 days of 30 repos, 15% for one day).
- `:next` shows WAIT in place of AGE (NEX-441): since when a row waits on
  you, `2d` with no word before it, and `?` when GitHub gave no time. Your
  own PRs count too: in YOUR MOVE from the oldest change request that stands
  with its reviewer, the first check that failed or the oldest reply; in
  READY TO MERGE from what made it ready last. YOUR ISSUES also knows since
  when a fix of yours waits. One cause with no known time gives `?`, never
  a shorter wait. WORKING and MERGING show
  nothing: nobody waits on you there. The queue's order in YOUR MOVE and
  READY TO MERGE follows it, a time not known last.
- JSON: `waits_since_ms` of `gic next` and MCP `next` has a wider meaning
  (NEX-441). It was `null` for my own PRs outside `returned_to_you`; now
  it is set in `your_move` and `ready_to_merge` too, from the fact that
  made it my move. Of an issue it was when someone first asked; now a
  closing PR's wait counts too, and one that is not known gives `null`. The rows of these lanes come in its order.
- You are `you` in every author column and line, and a bot is
  `renovate b` in a column (the `b` is muted and never cut) and
  `renovate (bot)` in text, also in threads and comments (NEX-441). Filter
  terms, copies, JSON and the CLI keep the login. Triage says `(unknown)`
  for an author GitHub gave no account for, not `ghost`.
- Words that say who did something say `you` and `your` (NEX-441): x-ray
  says `your review`, triage's assign picker `you (login)`, and the
  `last` window `since you last looked`. They said `my review`, `me` and
  `I`. Place names keep theirs: `Needs my review`, `Waiting on me`,
  `My PRs`, `my world`.
- `?` says what the muted `b` after a bot's name is (NEX-441): under the
  view's own keys in a view with an author column, in the legend in the
  others. The legend said `(name)`, which no view draws now.
- A long review thread in the diff wraps over several frames, comment by
  comment (#744): Enter or `b` on a thread at GitHub's limit (50
  comments of 65 KB) took 55 ms in one frame. Now the comments that
  wrapped show at once, with the row `Wrapping the rest of this thread…`
  under them, and the next frames add the rest. The rows under the
  thread move down as its text comes; the rows over it stay.
- Text with Latin letters such as `é`, `ß` or `ñ` is measured and
  wrapped nearly as fast as plain ASCII (#744): a 65 KB comment of prose
  with some accents wrapped in 1.8 ms, now 0.7 ms; a review thread at
  GitHub's limit in 111 ms, now 54 ms.
- A PR's stored text shows about 3 ms after Enter, not 12 (#787): the
  cache's answer no longer waits for the frame limit, as a row's preview
  already did not.
- A world sync reads less of a busy repo's Actions runs (#725): a list that
  changed is read down to the first page that stands as it is stored, while a
  run failed, was cancelled or goes on, and whole at least every 15 minutes
  then. A repo with no merge queue is asked for queue runs every 15 minutes
  and after a landing, not in every sync.
- The TUI starts its session before it reads the system time zone
  (#722): the cache opens and the first rows are read while it reads.
  The first read of the time zone takes about 1 ms.
- The checks view's medians read only the passing runs of the PR's
  check names, from an index (#722, cache step 92): on a repo with 24,000
  stored runs a PR view's read took 8.2 ms, now 0.75 ms. A PR detail
  write takes about 0.1 ms more.
- A frame that changes nothing on screen is not written to the terminal.
  An idle session wrote about 29 frames a minute, and now writes about 5.
- The columns of every list fit the rows (#643): a column takes its
  longest value, and the title the rest. The org drops from the repo
  names only when every row has the same one; else each row shows
  `org/repo`, and a narrow row cuts the org before the name. Columns
  drop in a fixed order when space is short, and the title keeps 40
  cells before extra columns show. Scrolling and typing a filter move no
  column. Landed shows the CI glyph alone under 160
  cells, and the author after the title. Activity shows WHO, and `:next`
  links its refs, at every width with room.
- The approve dialog names the Viewed marks that wait for the same commit
  (NEX-441): `y` sends the approve, then the marks, once GitHub has the
  approve. Before, the diff asked a second time when it left.
- The breadcrumb says that an issue is an issue: `issue #4788` (NEX-441).
  It said `#4788`, as it does for a PR.
- `:next` starts on the first row of the first read, also when that is an
  issue (NEX-441). It started on the first PR, below YOUR ISSUES.
- From 120 to 149 columns the preview is below the rows, with one rule
  line between, and takes a third of them (#642): titles keep the whole
  width. Its facts take two columns, then the description. From 150
  columns it stays at the right. One `▾` at the pane's edge says that
  more rows follow. `p`, `J` and `K` work as before, and a
  resize keeps the cursor and the preview's scroll. The issues' Triage
  tab has it too (#735).
- The CI board has the keys of the lists (NEX-441): Enter opens the PR,
  `C` its checks, `p` the preview. Before, Enter opened the checks and
  `p` the PR. The first `p` says so.
- Where the preview cannot show, `p` says `no room for the preview here`
  in every view that has one (NEX-441). It did nothing.
- Enter on a row of Triage that has no staged write opens the issue view
  (NEX-441). It opened the browser; `o` still does.
- `_` hides or shows whitespace-only changes in the diff (NEX-441). `W`
  is ready or draft in the PR view.
- A PR's CI shows as passing, or as no checks, only after gic checked
  its head for workflows that wait for approval (#658). Until then it is
  `?` in the list and in `:next`, `not known (workflows that wait for
  approval not checked yet)` in the preview and the PR view, and
  `ci: "unknown"` with the new `ci_unknown: "not_checked"` in `pr list`,
  `pr status`, `next`, `ci <PR>`, `xray path` and MCP. Before, the rows
  past 60 in a section showed "passing" with no check when its sync
  ended, and so did every row another process read before the checks. A
  sync now checks up to 300 heads (1 point per 10), the rest in the next
  syncs. On 287 PRs the first sync takes a median of 70 s and 40 points
  (before: 44 s and 23); the first syncs of a list of 1,000 PRs take
  minutes longer. A row that a push or its CI changed is `unknown` until
  its check, also in the list for a few seconds. **A script that tests
  `ci == "success"` now sees `unknown` until then**: run `pr status
  --sync`, or a sync, and read `ci_unknown`.
- The diff's chosen thread row has the `›` cursor in the first column, in
  the hunk rail's cell, as every list has (NEX-302).
- `/` is in the bottom row of the PR list and the issues view too, as in
  every other view, and each `/` says what passes while you type
  (NEX-441).
- One form for a view with no rows (NEX-441): what is so, then the keys
  that help, in one line. The words changed in the PR list, issues,
  Triage, the feeds, `:next`, the CI board, overlap, search and the log,
  and in the PR view, the issue view and the checks.
- Search says how old the oldest of what it read is, and what of it was
  never read (NEX-441).
- A sync that changes both a PR's title and its body writes the search
  indexes once for the body, not twice (NEX-309): 13% less work per
  changed PR with 4 KB bodies, 21% with 30 KB bodies. The data does not
  change.
- The PR view's thread rows have the `›` cursor in the first column, as
  every list has (NEX-302). Nothing else in the rows moves.
- Landed reads faster on a busy cache (NEX-378): the window's rows,
  its branches and its Health read each run of the chain once, and
  each landing in reach once. On a cache with 30 busy repos, a 1-day
  read took 47 ms instead of 98 ms, a 30-day read 91 ms instead of
  155 ms. Schema step 84 adds two small indexes; the data shown does
  not change.
- `gic next --limit N` and MCP `next`'s `limit` count issue rows too
  (NEX-426): the first N rows in lane order, PRs and issues, and
  `end.count` counts both. An agent that wants N PRs filters `type: pr`.
- A usage error's hint names the command's own help (`Run \`gic pr
  approve --help\``), not always `gic --help` (NEX-245). A crash says
  where to report it: the bug form, with `gic doctor`'s output.
- The editor for a write's text is chosen as gh chooses it (NEX-245):
  `GH_EDITOR`, gh's `editor` setting, `GIT_EDITOR`, `VISUAL`, `EDITOR`,
  then `vi` (`notepad` on Windows, where `vi` is not there).
- The PR view's Base line holds base drift in the same line (NEX-411,
  founder 2026-11-15): `✓ no conflicts with main · moved 12 PRs · 2
  touch your files · B`, and nothing more when the base did not move.
  The line breaks between parts, as the Journey line. A failed first
  read says when it failed (`read failed 2m ago: rate limited`). The `B` list's
  title puts its counts first, so they show at 80 columns, its last
  row ends with the ellipsis when it is cut, a bot is `(renovate)` as
  in the PR list, and `/` filters it as in the checks view.
- `gic ci` says `waiting` for GitHub's `EXPECTED` CI state, as the
  TUI's CI board does (NEX-411): a required check that has not
  reported yet is expected too, not only a workflow that waits for
  approval.
- The PR view's Life line is now the Journey line (NEX-385, layout A
  of the mockup the founder chose). A track marks each stage of the PR
  at its time, and under it each stage says its wait since the stage
  before: `ready +5h · first review +2d (bot +9h) · approved +1d ·
  queued +20m · merged +42m by alice · CI on main ✓ +18m · v2.102.0
  +3d`. An open PR says what it waits for (`no GitHub approval`, `not
  queued`, `in queue 18m` for its current entry) and ends with its last
  commit (`last commit 2m ago`); a merged PR says CI on the default branch (red in alert) and
  its release, or `not released yet`, and a merge with no GitHub
  approval in warn.
  A stage gic does not know says so, with why. The stages are the ones
  `pr status` prints. As in the mockup, the line no longer marks the
  latest change request (the Review line shows each reviewer's latest
  opinion). The help names the stages.
- `f` in every view offers only values that narrow the rows
  (NEX-399). A value that every row has (`is:open` in a list of open
  PRs, the one actor of a feed) is not offered, unless its term is in
  the `/` text, so Enter can take it out. `is:bot` is not offered:
  `author-kind:bot` keeps the same rows, and `/` still takes it. State
  values keep a fixed order, not the counts' order, so a value does not
  move between opens: `ci:` worst first (`fail`, `pending`, `pass`,
  `none`, `unknown`; landed `fail`, `running`, `pass`, `cancelled`,
  `none`, `unknown`), `review:` the most to do first (`changes`,
  `required`, `approved`, `unknown`). The `/` completion and the error
  for an unknown value list them in the same order.
- Landed and Activity prefetch the PRs of the chosen row and the 5 rows
  ahead (NEX-381), as the PR list, `:next`, search and the CI board do,
  so Enter on a landing or a push opens without a wait. The rules are
  the same: the cursor rests 150 ms first, at most 300 reads an hour,
  never below a tenth of the GraphQL budget, and never while the host
  holds the account. A PR the cache does not hold is read by number,
  in the background lane. A direct push or a PR not known asks for
  nothing. While the preview shows, it reads the chosen PR from GitHub
  itself; the prefetch reads the rows ahead. A PR the prefetch reads
  when the cursor reaches it is read once: the preview waits for it.
- Section syncs skip repeated writes when a stored page and its final
  result have the same values. Changed facts at the same timestamp still
  store, and a later full read still moves freshness. Full reads keep the
  current 30-second target and completion rules.
- After the visible section loads, the TUI can warm one page of each of
  two other empty sections. Cached rows then appear at once on a visit.
  Warm pages stay not synced until a normal full read completes.
- Background PR detail reads keep the selected preview first, then read
  nearby PRs in batches of at most three. Slow batches fall back to single
  reads. The existing rate reserve and hourly PR limit still apply.
- A cut conversation or review thread names the key that opens the
  PR on GitHub, where the rest is (NEX-332). The PR view says `the
  last 50 of 120 comments · o opens the PR on GitHub` under
  CONVERSATION, and `the first 50 of 80 comments · o opens the PR on
  GitHub` under a thread, under its comments (NEX-393): a thread reads
  its first comments. An unfolded thread in the diff says the same.
  On a narrow screen the line wraps between words.
- Find reads only a stored PR summary. A preview fetched from the host
  reads only preview facts after storage. Both skip unused full PR view
  data and keep errors in the facts they use.
- PR previews read only the cache data they use. They reuse wrapped
  descriptions and sorted checks when that content stays the same.
- The whole compare's diff reads the file in view next (NEX-370). When
  you move to a file not read yet (`}`/`{` or the files pane), the
  query in flight ends, then that file is read for you, then the files
  after it, then those before it. On cli/cli#14356 v8..v9 file 120
  showed 1.8 s after the view reached it, with 53 of 157 files read;
  before, it waited for the files before it in the read order.
- The whole compare's diff reads its files' blobs in batches (NEX-365):
  after the chosen file, one GitHub query brings the blobs of about 5
  files (20 blobs), not one query per file. On cli/cli#14356 v8..v9
  (157 files) every file was read in about a minute (55 and 61 s), not
  in 3.5 to 4.5 minutes (204 and 262 s), and the view shows them 5 at
  a time as they come. Blobs
  the cache holds are not read again. A query GitHub stops as too slow
  is sent again in halves. A batch that fails keeps the files read, and
  the rest are read file by file with their own rules.
- Activity links a push to its PR by the branch first (NEX-367). gic
  reads the branch's PRs first, by the NEX-319 rule, and asks GitHub's
  slow commit lookup only for the pushes that rule cannot link. On
  oven-sh/bun each sync now reads 50 pushes' PRs, not 0 to 50 (32 on
  average), at 0.34 s per push, not 0.46 s. On cli/cli the commit
  lookup is needed for 19 of 200 pushes in 30 days. On 2,962 pushes
  where both ways give one PR, they agree on all but one. There, the
  commit lookup was wrong: it named a later PR from a reused branch.
- Enter in "Versions compared" opens one diff of the whole compare at
  the chosen file (NEX-347), not a diff of that file alone: every file
  the compare lists open, in its order, with `}`/`{`, the files pane
  and `/`. Each file keeps its rules (GitHub's patch after a push, the
  blob diff after an amend, the patch of patches after a rebase). The
  chosen file shows at once; the others are read after it and say
  "Reading this file…" until they come, within the 20 MB budget of
  file text. Esc goes back to the compare at the file you were on.
- A new repo in Activity and Landed shows within seconds (NEX-337, GitHub
  #485). The world sync reads the newest events page of every repo
  first, then the rest of each repo's pages and its landings. A repo
  never read goes first, and the repo of the feed on screen goes before
  all. Before, a repo just added to `[changes] repos` waited about 70 s
  behind the landings of every other repo. A feed on screen also starts
  the first sync at once for such a repo.
- Activity and landed polish (NEX-340). With one repo read by name
  (`--repo`), rows leave REPO out and WHO (landed: AUTHOR) takes its
  place; `f` offers no `repo:` or `org:`. Activity's detail names the
  ref as the row does (`trunk`, not `refs/heads/trunk`). `--since last`
  says its window once, and an empty feed says the next step. Landed's
  tab names give way one at a time from the right; the preview labels
  the PR head's checks `PR CI` and says `Release not yet`; an empty
  window says when the last landing was and that `m` reads older ones.
- In `:next`, YOUR MOVE puts failed CI and changes requested before a
  PR that is only blocked again (NEX-355, founder 2026-11-11). Inside
  each part, and in the other lanes, the oldest comes first (NEX-341).
  `gic next --json` keeps the same order.
- "Versions compared" after a rebase answers "did the author change
  anything?" first (NEX-346). The PR's own changes come first. Files the
  same at both heads (part of the PR went into the new base, `=`) fold
  into one row, `156 files only moved with the new base · l show`. A
  file whose two own changes differ only in context the new base
  changed folds with the base's files when the older change, merged
  onto the new base, gives the newer file exactly (Gerrit's trivial
  rebase; gic reads the four blobs of up to 8 such files). The header
  says `rebase only: no change of the PR's own` when no file is the
  PR's. A file the newer version no longer changes says `the PR no
  longer changes it (was +4 −0)`. A patch of patches that differs from
  its first line starts with `@@ from the start of both changes @@`,
  not `@@ 0 lines kept in both changes @@`. The fold rows say `l show`
  and `h hide`.
- The x-ray opens where you review (NEX-348). The cursor starts on the
  version you last reviewed, else on the newest, and the versions after
  it show. A version a force push replaced is one folded row, `v1
  9999999 replaced · commit CI ◉ pending (replaced) · Lock the session`;
  `l` unfolds it. A version row puts who pushed, CI and reviews before
  the head's headline, so a narrow row cuts the headline first.
- `:next` sorts each lane as its AGE column reads, the oldest first
  (NEX-341). In WAITING ON ME a request with a known ask time comes
  first, by when your review was asked; a re-review or a request whose
  ask time is not known follows, by its last update. A request whose PR
  had no activity for 14 days is stale: it goes to the lane's end, and
  the TUI folds such rows into one line, `stale · 2 · no activity for
  14 days`; `l` shows them and `h` folds them again. The lanes have new
  names: WAITING ON ME (the tab says "Waiting on me" too), YOUR MOVE
  (changes requested, CI failing or a blocker you can fix), WORKING (a
  draft only), MERGING (the merge queue, before part of WORKING) and
  READY TO MERGE. A draft says `[draft]` before its title. `gic next
  --json` keeps the TUI's order, and each record says its `lane` and
  whether it is `stale`; human output says `(stale)`.
- The x-ray, the compare and the path view polish (NEX-349). Under 35
  rows the x-ray's footer offers `c compare` and `T path` before `A`
  and `L`, and both keep their cells as the cursor moves. The path
  view's open and merged PRs share one column grid, so titles, facts
  and authors line up. "Files that change with it" says `needs 3 PRs;
  4 read in 30d`. A breadcrumb too long for the top line leaves out
  whole steps from its start (`⋯ › #4812 x-ray › compare v2..v3`),
  never a cut word, and a PR the bar opens no longer starts it with
  the list's section.
- `:next`, search and the CI board read ahead as the PR list does
  (#460). Once the cursor rests, the chosen row and the 5 rows ahead
  in the way it moves get their detail, so opening a PR from them no
  longer waits for its read. Search reads only once a hit stays chosen
  while you type. A view back on top asks for its own rows again.
- Prefetch leaves a tenth of the token's GraphQL budget to the user and
  the token's other tools (#459). Every tool on a token, such as gh, an
  editor and gic, shares its 5,000 points an hour. gic now reads what is
  left from each answer, and below 500 points prefetch waits for the
  hour's reset. Opening a PR and the list on screen do not wait.
- Prefetch reads a PR's detail once the cursor rests on it for 150 ms,
  not for every row a held key passes. A read the cursor left is
  dropped, opening a PR no longer reads it twice, and after a move up
  the rows above are read ahead. On 400 PRs, holding `j` read 252
  details, now 11. Key to preview went from a median of 2.0 to 1.4 ms.
- Help pages show `--ndjson`, `--after`, `--fields`, `--limit` and
  `--sync` only on the commands that take them (NEX-224). Each command
  still accepts the same flags as before. `gic --help` says where to
  start (`gic doctor`, then `gic`), what "sections" and "my world" mean,
  and lists `GIC_ALLOW_WRITES`.
- `gic skill install` and `gic mcp --help` print the same MCP setup
  lines (NEX-224). For sh, bash and zsh they give the client gic's path
  (`command -v gic`) and your shell's PATH, so a client started from the
  desktop finds gic and gh. On Windows they stay the plain lines.
- Moving through the list no longer waits for the prefetch's checks.
  To pick the next PR to read ahead, gic read each nearby PR whole from
  the cache, about 10 a key, with its description parsed and every
  review thread. The preview read the key asked for waited behind
  them. Now one read of three columns picks it. On 400 PRs, the cache
  reader worked 90 % less while idle. Key to correct preview went from
  a p95 of 13.1 to 8.2 ms and a p99 of 22.0 to 11.6 ms.
- The preview of the row a key selected draws as soon as the cache
  answers, not at the next update frame (#412). On 400 PRs, measured
  while syncs and the detail prefetch ran, the wait for the frame
  limit (8.3 ms) was 70 % of the time from a key to that row's
  preview. Key to preview went from a median of 10.6 to 5.5 ms, a p95
  of 13.1 to 10.7 ms and a p99 of 14.1 to 12.4 ms. Other updates, and
  a second answer for the same row, keep the limit.
- A PR with more than 100 review threads shows all of them, up to
  1,000 (#411). GitHub lists threads oldest first, so gic held only the
  oldest 100: on open kubernetes/kubernetes#140629, 54 of 62 unresolved
  threads were past them, and the unresolved count, search and
  `agent-context` saw only a floor. The PR view reads the rest page by
  page (about 1 point each). It reads no page after threads that hold
  2,500 comments, so a detail holds at most 7,500; the view's frame
  budget is measured there. A page that fails fails the read, and the
  stored threads stay.
- A PR view's refresh no longer rewrites its review comments (#418).
  Each refresh deleted every thread and comment and stored them again,
  so both comment search indexes did the work for every comment. Now a
  thread or comment is written only when something in it changed, and
  the search indexes only when its text changed. With 50 threads of 10
  comments of 2 KB (median of 30): a refresh with no change was 76 ms
  and is now 1.5 ms, and writes 7 pages, not 1,221; one edited comment
  or one resolved thread is 1.5 to 1.6 ms. Other cache writes wait that
  much less behind it. Threads and comments the refresh no longer
  returns still go, as before.
- The preview pane says what a release word means: "unreleased: in no
  release yet", "none: the repo has no releases or tags", "? not known
  yet" (founder report 2026-11-06). The PR view reads "· unreleased",
  "· no releases" and "· release ? not known", no longer "release ?
  release".
- `:next`, the lists, the overlap map and search read the cache faster
  when PRs have long descriptions, as agent PRs do. `:next` reads only
  the stored details of your PRs, not each whole PR view. The lists and
  the overlap map do not read the PR descriptions, and the cache keeps
  each description in its own table, so a read of a PR's other facts
  does not read past it. With 1,000 PRs of 30 KB and 50 of yours (median):
  the `:next` read was 113 ms and is now 6 ms; a list of 1,000 PRs was
  14 ms and is now 2.8 ms on a new cache, about 4 ms on an upgraded one
  (3.2 ms with empty descriptions); the overlap map was 26 ms and is now
  11 ms; a search was 32 ms and is now 22 ms. A sync that changes only
  the facts of 1,000 PRs does not write their descriptions again: 78 ms
  and now 28 ms. Other reads wait less on these reads. The first start
  after the update moves the descriptions once, before the first frame
  (1.7 s for 1,000 PRs of 30 KB). Search finds the same PRs.
- The preview pane draws less on each frame. It copies only the rows
  on screen, shares the description's stored rows instead of copying
  them, and sorts a PR's checks once instead of twice. With a PR of
  2,000 description lines and 100 checks, the list's pane alone took
  133 µs (median) per frame and now takes 108 µs.
- `:next` and the lists read the cache faster when PRs have long
  descriptions, as agent PRs do. `:next` reads only the stored details
  of your PRs, not each whole PR view. The lists and the overlap map do
  not read the PR descriptions. With 1,000 PRs of 30 KB and 50 of
  yours, the `:next` read was 113 ms (median) and is now 7 ms; a list
  of 1,000 PRs 14 ms and now 11 ms; the overlap map 26 ms and now 19 ms.
  Other reads wait less on these reads.
- The PR view draws faster when a PR has many reviews or a long
  conversation. With 100 approvals of the longest text, key to frame
  was 5.6 ms (median) and is now 0.6 ms. Each second, the view builds
  again only the rows that show an age; the review texts and the rest of
  each comment stay as they are.
- `:theme` has one row per theme: Cendre is one row, and `h`/`l` pick
  its depth, `‹hard› medium  soft` (NEX-306). The row comes back to the
  depth you chose last. The config names stay.
- Cendre's light variant has the three depths too (NEX-306): hard is the
  brightest paper with the strongest ink; medium and soft are warmer,
  darker paper. Each meets the same contrast targets.
- Built-in themes colour diff code with their own syntax colours
  (NEX-306): keywords, functions, types, values and fields each take
  the colour their upstream gives them, not the terminal's. A colour
  that misses its contrast target now keeps its hue. The colour-blind
  palette draws passes in each theme's blue.
- Wide terminals show more of what matters (NEX-283). From 160 columns
  a title stops at 72 cells, and the columns beside it take its other
  cells: the author, the release, the repo, the PR and WHO show whole
  when the row has room. Rows end sooner, so the values stay near the
  title. Beside the preview, the list's author column has 16 cells. The
  large header's context block shows 28 cells of a value, so a long
  account shows whole. Below 160 columns nothing changes.
- The local soak script clears all supported agent markers before it starts
  the TUI, including markers inherited from a tmux server.
- From 160 columns the PR view has two columns (NEX-294): the facts,
  the checks and the reviews at the left; the description, the threads
  and the conversation at the right, wrapped at 100 cells. The left
  column is at most 72 cells; a wider screen has a right margin. The
  title stays over both. One scroll moves both columns, and each stops
  at its last row. A resize across 160 columns keeps your place.
  Narrower, the view keeps one column.
- The PR view lists checks and reviews as rows (NEX-294). A check row
  has its name, its state in its tone, its workflow and when, in
  columns as the checks view has them. In two columns every check has
  a row, the worst first, at most 12; the rest say `+6 more · C lists
  all`. A name too long for its column is cut in the middle, so matrix
  jobs stay apart. A review row has the reviewer's
  glyph (approved, changes requested, commented), name, state and age,
  with their text under it; a reviewer still asked has a row too.
- Every fact label in the PR view has the same width, so each value
  starts in one column (NEX-294). A long fact wraps under its value.
- The CI board, search and the x-ray line up their rows in columns, as
  landed does (NEX-288). The board and search have faint column heads
  (REPO, REF, TITLE, STATE, WHEN on the board; REF, TITLE, STATE, WHEN
  in search). Each column is as wide as its widest value, and the title
  takes the rest. The board's WHEN says what each time is (`updated`,
  `landed`, `read`); below 120 columns it shows the bare age, the part's
  head says what it is, and REPO takes 12 cells, so the title has more
  room. The checks that passed on a retry are on a line of their own. The x-ray's commits show the author, age, size and
  files in columns. `:next`, the checks view and overlap put the `›`
  cursor in the first column, as the other lists do. Overlap keeps the
  author and age in one column on every row.
- The large header's key grid has a last column, MORE, for keys their
  own group has no room for (NEX-293). Each heading now names only its
  own keys: before, `L landed` and `C checks` could show under
  NAVIGATE. `esc back` now always shows in the grid, also in landed and
  the diff below 192 columns.
- One look in every view, as landed's (NEX-286). Each view's title is
  bold: the PR view, activity, the CI board, checks, the job log,
  overlap, the x-ray, the versions compare, the path view and doctor.
  The PR view's ref line is muted, as the preview's. The rules in the
  PR view, under activity's detail and in a description use the rule
  tone. Activity's detail names the day as landed's does (`Today
  11:51`), in the muted tone. `:next`'s tabs look as landed's: the tab
  on screen underlined with its count in the accent, then a rule. The
  PR view's SINCE YOUR REVIEW head is in faint capitals, as its other
  section heads.
- The breadcrumb names each view with one short noun and the PR's
  number (NEX-282): `gic · next › #4812 › diff`, `gic · ci › #4812
  checks › log Tests`. The checks view says `checks`, not `ci #4812`;
  `:doctor` starts its breadcrumb, as other top-level views do; the
  versions compare says `compare v1..v5`. Below 120 columns the header
  keeps the last two steps (`#4812 › diff`), also in the PR view and
  the diff, which showed only `gic` before.
- Small navigation fixes (NEX-278): the help box keeps its place while
  you type, the versions-compared list shows the `›` cursor, activity
  says "nothing new since you looked" with no "new" mark beside a 0,
  and the breadcrumb says a range once (`v1..after v5 › diff`).
- `r` syncs from GitHub in the CI board and the overlap map (NEX-278).
  On `:ci` it reads your PRs with `:next`'s searches and the default
  branches of your world; in the overlap map it syncs every section,
  the one on screen first. Before, `r` read only the cache there, so
  stale data had no fix in the view.
- The large header shows more keys (NEX-278): a key that its full group
  leaves out takes a free cell of another group, the most used first.
  At 120x35 the list now shows `C checks`, `d diff` and `O overlap`.
- The x-ray has one name everywhere (NEX-278): the PR view's `T x-ray`,
  the crumb and the help say "x-ray", not "tree". The key `T` and
  `:xray` stay.
- Every picker and menu moves by the same keys (NEX-278): `g` `G` and
  Home End go to the first and last row, PgUp PgDn move ten rows, as
  `j` `k` and the arrows move one. Popups with a filter line page with
  PgUp PgDn. Each popup's border names `g/G ends`.
- `q` does what Esc does in every view above the list (back, or first
  clear a filter), and quits only at the list (NEX-278). Ctrl-C still quits from any view, and
  `:quit` quits.
- Empty `:next` tabs, overlap and search say what helps (`z`, `tab`,
  `r`, fewer words), doctor's sections are faint capitals, and the
  x-ray shows the cursor on the chosen row (NEX-259).
- The PR view's section heads and the `f` picker's groups are faint
  capitals, as in the other views (NEX-259). While you type a filter,
  the hint line shows the input's keys (`enter apply · esc undo · tab
  complete`).
- `:next`, the CI board and the overlap map say nothing for the first
  300 ms of a read, then what they read with the seconds so far, as the
  other views do (NEX-259). Texts show commit ranges as `a..b` and no
  longer use `→`, which can take two cells.
- A narrow header keeps where you are in the x-ray (`tree`) and in a
  compare (its range), and a log group starts with `▾`, not the `›`
  that reads as the cursor (NEX-259).
- Popups and dialogs draw over a dimmed view (NEX-259). Their title names them,
  and their keys show on the bottom border as in the hint line. A
  popup's chosen row shows the cursor.
- `:next` and the CI board mark and tint what a new read changed, as
  the PR list does (NEX-259): `✦` until the row is chosen.
- `:next` shows ages as `12m` and tab counts as `Waiting on me 6`, as
  the PR list and landed do (NEX-259).
- The PR view's fact labels are faint, and every fact it does not know
  says "not known" (NEX-259). Bots show as `(name)` there and in the
  path view, and the path view's CI uses the PR view's words.
- Activity, search and overlap show the cursor on the chosen row (NEX-259).
  Activity has column heads like landed, says `-` for an event
  with no PR, and writes commit ranges as `before..after`. Landed says
  passing, failing and not known.
- Every view says passing, failing and running for CI, and "not
  known" when gic cannot tell (NEX-259). The CI view and the CI board
  show the cursor, faint heads and, in the CI view, column heads; Enter
  opens a job's log there, as `l` does.
- `:next` puts a PR that only being a draft blocks under WORKING, not
  YOURS · FAILING (NEX-261): it asks nothing of anyone yet.
- Navigation (NEX-271, founder decisions): Esc while you refine an
  applied `/` filter puts it back, and a second Esc clears it; Enter in
  a PR with no review thread opens the diff; `p` opens the PR from the
  `:ci` board and from its checks, and goes back to the PR's view when
  the checks were opened from it.
- The diff's overview rail marks a stretch with nothing in it `⋅`, not
  `·`, which some terminals draw two cells wide (NEX-258).
- The PR view shows each reviewer's latest opinion as a glyph under
  the Review line, people and bots apart, with the counts in words
  (NEX-263).
- `:next` shows its PRs in lanes by what they ask of you (NEX-261):
  waiting on you, yours failing, working, ready to merge, each with
  its count; an empty lane folds. Rows show CI and review glyphs, and
  who wrote the PR on wide screens, under column heads.
- The diff's heads read as words (NEX-258): a hunk says `lines 82-86`,
  `removed lines 3-9` or `new file · 12 lines`, its place (`hunk 2/5`)
  and its section, after the skipped lines (`⋯ 81 unchanged lines`).
  A file's header shows its status letter, `+N` and `−N` in their
  tones, and the rest muted.
- The `?` help groups each view's keys by purpose and flows into up to
  three columns when the terminal is wide and tall enough, so every key
  shows at once; Esc
  first clears what you typed, then closes it (NEX-257).
- Landed reads as its mockup (NEX-262): the summary says the window
  and scope first, the red-main line says what broke it ("Tests first
  failed at #14437 · 3 changes since green"), the bar names where it
  starts, and the detail has one line per topic with the day as
  "Today". The large header shows each view's own keys first
  (landed's `n/N`, tabs and `/`); `esc back` and `q quit` show there
  only when a row is free, and `? all keys` always. Wrapped notes keep
  their margin.
- The PR list in the new design (NEX-254, part 1). The title is the
  strongest text; repo, number, author and ages are quieter; bots and
  unknown authors are faint and italic; tags such as `draft` or
  `re-review` take their own tone. The active tab is underlined with its
  count, filter terms are chips with "N of M", and the selected row has
  a cursor. A failed sync shows a banner over the rows with their age,
  the reason and the next try, instead of a red line under them. The row
  under the list no longer repeats the count. Without colour, brackets
  mark the tab, the chips and the tags as before.
- A new header (NEX-253). From 120x35 it shows where you are, the
  account and the view's facts (the PR list: how many PRs show, the
  order, the filter), and a grid of keys by what they do: navigate, act,
  view, go to. Smaller terminals get one header line and a footer of
  whole keys joined by `·`; there is no `+N` count any more. `esc back`,
  `q quit` and `? all keys` always show. Ctrl-E switches between the
  small and the large header; gic keeps the choice per account. The `?`
  key is now labelled "all keys".
- A calmer look (NEX-252): titles and keys are no longer bold, and key
  labels in the header are muted. When the terminal reports its
  text and background colours (OSC 10 and 11, with 24-bit colour), labels
  and the selected row take quiet tones from them that meet their
  contrast targets and stay quieter than your text; the selected row
  sits on a tone instead of reverse video. Low-contrast themes keep dim
  text and reverse video. Hues stay the terminal's own, in the variant
  that reads on its background (light red on dark; on light, blue for
  cyan, or with 24-bit colour GitHub's green, yellow and teal). The log
  says whether the tones are on (`tones=` in `terminal background`). The design contract is `docs/specs/design.md`.
- Focused Activity and Landed feeds, plus an open PR detail, refresh every
  15 seconds. Section and search syncs keep their 30-second schedule to
  protect GitHub query budget. A startup capability probe hands the terminal
  back when a key arrives, so a silent terminal cannot delay the first key.
- The list marks an approval by bots alone (NEX-248). When GitHub says
  approved but every approval is a bot's, the review column shows `✓ᵇ`
  (`+b` with `icons = "ascii"`): GitHub said "approved" with only a
  Copilot approval (kyverno/kyverno#18298). The `✓` stays GitHub's
  verdict; with the kinds not known there is no mark. The review column
  is one cell wider, and the `?` help explains the mark. A snoozed PR
  in `:next` comes back when a person approves or asks for changes
  after a bot, though GitHub's decision stays the same. Snoozes taken
  before still hold.
- Pickers and menus open again on the row you last chose (NEX-246): the
  diff's `f` file picker (also in the same PR's diff opened again in the
  same run), the list's `f` facets, the PR view's `t` outline, the
  diff's `a` thread menu (per thread), the x-ray's `c` version picker
  (from the same version), the `?` help and the `y` copy menu (per kind
  of view; only what you copied) and the reviewer picker (per PR). The
  row is found by what it is, never by its place. In the file picker,
  facets, outline and help a row that is gone gives the row in its
  place; a menu that writes or copies then opens on its first row (or
  its usual default), so Enter never runs another action. Typed filter
  text does not come back. `s` still opens on the order on screen.
- `r` says "sync" when it reads from GitHub and "read again" when it
  reads the cache only (NEX-231): the job log's `r` now says "sync",
  the `:ci` board's says "read again".
- The TUI header shows the breadcrumb before the minor keys (NEX-231,
  founder 2026-10-24; amends NEX-55): at 200 columns every view above
  the list says where you are. The freshness room follows the state, not
  the words: one width for every usual line (synced, updating,
  connecting, STALE, not all synced) and a wider one for a failure, so
  only a read that fails or works again can move a key. `A` and `L` are
  not offered inside the view they open. A long message takes the
  breadcrumb's room until the next key, so more of a failure shows. The
  feeds say "not all synced" (was "not all repos synced yet"). The
  x-ray tree's breadcrumb part is "tree" (the ref is on screen).
- Enter in activity and landed is not offered while the `/` input has
  the keys (NEX-231). `:ci`'s page keys move one screen of lines.
- Yellow now marks only data that may be incomplete or untrue
  (NEX-231). Running and waiting CI, the merge queue and open threads
  (PR view, diff and x-ray tree) are cyan, as the pending glyph; a force push (also in the PR view), a
  change with no PR, a check that passed on retry, "reverted by" and a
  blocked PR in `:next` are magenta; "unreleased" is dim.
- One set of words for state (NEX-231): "sync failed" when a read from
  GitHub failed (the diff said "update failed", overlap "file read
  failed"), "read failed" when the cache read failed, and "Reading …"
  for data on its way (was "Loading …"). Line counts use the icon set's
  minus sign everywhere.
- `Ctrl-D` in the list says what it did and how to undo it: "drafts
  hidden · ctrl-d shows them" (NEX-231).
- The PR view offers no approve, request changes, ready/draft, request
  review or merge on a merged or closed PR (NEX-231); comments stay.
- In agent mode, a write with `--confirm` needs a person's opt-in
  (founder, NEX-230): `GIC_ALLOW_WRITES=1` or `[safety] agent_writes =
  true`. Without it, gic stops with `read_only` (exit 8) before it reads
  anything, and says how to opt in. Dry runs, people in a terminal and
  `gic mcp` (which needs `--allow-writes`) are as before.
- `gic mcp`: a result over the size limit names only the arguments the
  tool has, and `not_found` points to the `sync` tool or `sync: true`
  (NEX-230).
- The cache takes its planner statistics again when one of its big
  tables (PRs, events, landed commits) outgrew them, also when the file
  did not double, and counts only used pages after a rebuild (NEX-223).
  Stale statistics made the landed feed and the CI board 2.5 times
  slower for up to a day after a first sync.
- Esc no longer waits 100 ms in the first 10 s inside tmux 3.2 and 3.3a
  (Ubuntu 22.04, Debian 12) with 24-bit colour (NEX-213). tmux never
  passes the background query on, so gic no longer waits for a late
  answer there.
- A world sync no longer counts unchanged Actions runs as written
  (NEX-222). The full re-read of the runs lists every 15 minutes wrote
  every run again: the log said `landed=1515` with nothing new, and the
  open feeds read the cache again for nothing. A changed run still lands.
- Every sync of the section on screen shows each search page as it
  comes, not only the first sync (NEX-220): after `r`, the newest rows
  show after the first page of 10 PRs, not after the whole walk (58 PRs
  on cli/cli: median 2.2 s, was 9.0 s; 5 runs each). A page never prunes and never marks the
  section synced; a walk that fails keeps its pages and the last sync's
  time. A head a page brought reads "checking" until its waiting
  workflows are read. The pages go before a queued prefetch or other
  background read. A sync can cost one GraphQL point more.
- A key reaches the screen without waiting for a timer (NEX-221). A
  frame that was due still fired through a tokio timer, which a worker
  thread had to turn: under CPU load (a build beside gic) keys took 27
  to 139 ms at p95. Now 2 to 4 ms at p95 with two busy threads per core.
- The activity feed, the landed feed and the CI board read faster from a
  busy cache (NEX-219; 108,000 events, 10,000 PRs, medians): activity
  1 day 15 to 1.5 ms, 7 days 35 to 9 ms, 90 days 75 to 43 ms; landed
  1 day 15 to 4.5 ms, 30 days 42 to 28 ms; CI board 32 to 14 ms. The
  activity window is now a range on the time index, and each feed reads
  its links, runs and reverts in one statement each, not one per row. A
  50-PR section write prepares each statement once. The rows, counts and
  links are the same.
- A key, a paste or a resize draws at once (NEX-218). Before, a key
  typed just after a frame waited up to 8 ms for the frame limit (120
  frames a second): a key 1 ms after a frame took 9.4 ms to the screen
  (median), now about 2 ms. Session updates keep the limit.
- Each frame reaches the terminal in one write, the synchronized-output
  markers included (NEX-218). Before, a 9 KB frame went out in about 9
  writes of 1 KB.
- `d` on a PR shows its diff at once when the PR changes at most 100
  files (NEX-217): after the open PR's detail read, or at once when its
  stored detail is fresh, gic fetches its diff in the background. It does not when a rate limit holds; a
  failure there is only logged. A diff fetch now reads the PR's head and
  base with one GraphQL query, not REST: a small diff takes about 1.2 s,
  was 1.8 s (cli/cli, median of 32).
- Opening the cache no longer checks every reference and analyzes the
  search indexes each time (NEX-216). Only a new or changed schema does
  the check; the planner's statistics are taken again once a day or when
  the file has doubled. A busy 44 MB cache opens in 8 ms from a cold
  file (218 ms before); the TUI shows a 2,000-PR list 6 ms sooner (median
  14 ms from start). Every CLI and MCP command gains the same.
- `b` (all text / folded) in a PR view at its limit of 100 threads
  takes under 1 ms after the first time; it built every thread again on
  each press, about 6 ms (NEX-208).
- A write that GitHub refuses as it is (NEX-196) now fails with the new
  error code `host_refused` (exit 12), not `host` with "Run the command
  again later". This covers a GraphQL `UNPROCESSABLE` error on a
  mutation (a moved head, a merge method or merge queue the repo does
  not have, a merged PR) and HTTP 422 on a write. The advice says that
  the same write gets the same answer: read the PR again before another
  try. An outage stays `host`.
- Searches and opening a PR no longer wait for the cache's writes
  (NEX-187, ADR 0029). A second, read-only connection answers them. The
  daily prune had held them about 0.5 s at 10,000 PRs, right after the
  first sync of the day; now they answer in under 16 ms behind any write.
- `:landed` reaches 30 days on busy repos too (NEX-175). A sync read at
  most 1,000 commits from the tip, so older landings stayed "too deep in
  the history" for good. Later syncs now read on below where the last
  walk stopped, within the same 10 pages per repo, and their PRs come
  from one search by merge time: 0.8 s per 50 PRs, against 6 s per 25
  commits before. vscode's 30 days take about 3 syncs.
- On a first run, an open activity or landed feed syncs your world as
  soon as your sections show a repo (NEX-185): the first events came at
  6.6 s, not 26 s (cli/cli, median of 3). Before, the world sync waited for the section's whole
  first sync or 20 s. The feeds also read again when section rows change,
  since your world follows your sections.
- The newest thing you asked for goes first (NEX-169): `d` right after
  opening a PR no longer waits for the PR's next reads, only for the one
  in flight (median 3.6 s, was 4.0 s; measured apart from the line
  below). Syntax colour for the lines on screen no longer waits for
  the colour of the next files, which gic reads ahead in the background.
- What you ask for no longer waits for a background read in flight
  (NEX-169): gic sends one request you wait for next to one background
  request. `d` just after opening a PR showed the diff after 4.5 s, not
  6.9 s (median of 5); a search page in a sync takes up to 6 s.
- The activity and landed feeds show a repo's newest events sooner on
  its first sync (NEX-169): after its first page, not all ten, and
  before its landings are read. On a new cache with cli/cli's activity
  open, the first events came at about 30 s, not 80 to 90 s (medians of
  3, two rounds).
- `R` in the CI view opens its dialog at once, while gic reads the run
  (NEX-169), as review writes do. `y` sends nothing until the run is
  read. Leaving a diff stops its queued syntax colour, so it no longer
  holds up what you do next.
- A section's first sync shows its rows page by page (NEX-169). The
  first page holds 10 PRs, so on a new cache the first rows come in about
  2.7 s, not 9.7 s (cli/cli, median of 4); the whole sync can take one
  page more. Until the first sync ends, the list shows no count, and a
  passing CI whose waiting workflows are not read yet says "checking",
  also when that sync stops early.
- In `:search` and `gic search`, `#123` is now the PR number, not text;
  `author:`, `repo:`, `org:`, `is:` and `since:` words are qualifiers.
  Any other `name:value` is still text. The header no longer offers a
  global key that the view runs itself (Esc clears a feed's filter)
  (NEX-159).
- Messages and freshness live in the header row, so no view loses a
  row and nothing moves (NEX-157). A message (what `y` copied in green
  ✓, what `o` opens in dim, what failed in red ✗) takes the place of
  the key hints; it goes at the next key or after 5 seconds, a failure
  only at the next key. Before, the PR view added a line above the
  title that never went away, activity and landed added a yellow row,
  search and `:ci` showed a copy as a red error, `:next` kept it as a
  problem, and the log view said nothing.
- Every view says how fresh its data is at the right end of the header,
  in a room of fixed width, in the same words: `synced 3m ago`;
  `updating · data from 3m ago` while a read for it runs; `STALE · data
  from 3h ago` (yellow) only when it is past due and no read runs; red
  only when the last read failed (the view says why). Below 120 columns
  the words are short (`updating · 3m ago`, `✗ failed · 3m ago`), and
  one or two view keys give way to it. The session now says which reads
  run (`Update::Reading`), so the PR view and its checks say "updating"
  while their refresh runs, not STALE, and activity and landed say it
  during a world sync.
- Yellow now only means "this data may be incomplete or untrue". New
  activity is cyan; force pushes, reverts and "waiting on you" are
  magenta. Counts of one are singular ("1 repo", "1 event", "1 PR").
- The PR view is easier to read (NEX-161). The description comes first,
  above the threads, read as markdown (pulldown-cmark, ADR 0027):
  headings in bold, task lists as `[x]` and `[ ]` with "2 of 4 tasks
  done", images as `[image: alt]` and their address, code blocks dim
  and not wrapped. HTML comments and `<details>` fold to one line that
  says what they hide; nothing is dropped. After 12 rows the
  description folds with "+N lines"; `b` shows all of it, every fold
  and every comment, and folds it again. `n` and `N` skip resolved
  threads; Ctrl-n and Ctrl-p visit every thread, in the PR view and in
  the diff. `t` opens an outline of the threads (place, author,
  replies, outdated, resolved, hidden, waiting on you); Enter jumps to
  one. Enter on a thread opens the diff at its line. The threads line
  counts open threads, those that wait on your reply, resolved and
  outdated ones. Below the threads, the PR's last 50 conversation
  comments; a comment GitHub hid says why, and shows its text with
  `b`. The detail query stays at 1 point.
- The diff reads syntax colour for the file you land on first, then for
  the next two files in the background, so it is often there before you
  arrive (NEX-156).
- `:doctor` runs in the TUI (NEX-153): a top-level view, as `:next`,
  shows each check, the
  accounts with the age of each section, the paths and the last run. `r`
  runs it again, `y` copies the report. `--online`, `--verify` and
  `--full` work there too. The bar offers `doctor` again.
- `:pr` alone lists its subcommands; writes carry a `write` tag. A `:pr`
  command without a PR acts on the PR the cursor is on, or the view's
  PR (the list, the PR view, the checks, `:next`, search, the CI board,
  the diff), `:pr show 123` finds #123 in the selected row's repo,
  and `:pr 123` opens it. The popup names the argument to type next
  (NEX-153).
- `gic doctor` names checks in words, lists the age of each configured
  section under its account, warns when any configured section's last
  sync failed, and prints one line for a host and an account that share
  a token; `--online` then asks once. The JSON keeps its check IDs and
  adds `sections` and `checked_at_ms` (NEX-153).
- Navigation (NEX-158). Activity, landed, `:next`, `:ci` and search are
  top-level views: opening one replaces every view above the PR list,
  so the breadcrumb starts with it and Esc goes back to the list.
  Opening the view that is open already reads it again; no view is open
  twice. The PR view, checks, diff and log still open on top.
- Activity opens with `A`, no longer `a`: a lowercase key acts on the
  chosen item, Shift and a letter opens a view (`A`, `L`, `C`). No
  release had `a` yet, so it has no deprecation period (NEX-158).
- "New since you looked" in activity moves only when you leave the feed
  (Esc, another view, quit). Before, each opening counted as a look, so
  a second `a` showed "0 new" and the marks were lost (NEX-158).
- The activity and landed headers say what they cover: the number of
  repos of my world, or `repo R`. My world includes the repos of the
  built-in `:next` searches; the docs now say so (NEX-158).
- `:next` has two tabs, "Waiting on me" and "Snoozed", each with its
  count. Tab, Shift-Tab, `1` and `2` switch, as in the PR list; `Z`
  still works (NEX-158).
- `y` opens a copy menu: URL (first, so `y` Enter copies it as `y` did
  before), `#n`, `owner/repo#n`, `gh pr checkout n -R owner/repo` and
  the title. `Y` still copies the ref at once (NEX-158).
- What you ask for no longer waits behind background syncs. Requests to
  GitHub stay one at a time, but a request you wait for (a write step,
  the PR you open or refresh with `r`, its diff, syntax colour, a job
  log, a `:` bar lookup) goes before waiting sync, refresh and prefetch
  requests (NEX-154).
- `v`, `X`, `c`, `W`, `R`, `e` and `s` open their dialog at once, with
  "checking the head on GitHub". `y` sends nothing until that check
  answers. When the PR has new commits since you looked, the dialog says
  so and sends nothing; before, it only warned. A refusal (your own PR,
  already a draft) shows in the dialog (NEX-154).
- A section sync shows its rows as soon as the search is stored. Heads
  whose waiting workflows are still being read show CI as unknown
  ("checking"), never as passing (NEX-154).
- The `:` bar (NEX-153): ↑ and ↓ choose a row of the popup, and Enter
  then runs it. On an empty line the popup lists recent lines first;
  on a typed word, the recent lines that start with it follow the word's
  completions, so Tab still completes the word.
  The popup scrolls, marks the chosen row with the cursor glyph and says
  "n of m". It no longer offers `doctor`, `schema`, `watch`,
  `--confirm` and `--body-file`, which run only in a shell.
- `:<command> --help` shows the short help without shell-only notes;
  wrapped rows start under their option's text, and PgUp and PgDn
  scroll it. `gic <command> --help` wraps at 100 columns (NEX-153).
- Cmd+Backspace, Cmd+Delete, Cmd+Left and Cmd+Right work in text inputs
  in terminals with the kitty keyboard protocol;
  `docs/specs/terminals.md` says what to use in the others (NEX-153).
- A missing argument names the argument and the usage: `missing
  argument: <PR>; usage: pr show <PR>`. It said only "the following
  required arguments were not provided:" (NEX-153).
- `:search` results are links too: a PR's ref and a commit's short ID
  (NEX-136).
- A day's log file stops at 64 MB and says so in a last line, so
  `GIC_LOG=trace` in a long session cannot fill the disk (NEX-58).
- The PR view moves to the next thread (`n`, `N`) in under 1 ms at its
  limit of 100 threads; it took up to 9 ms. Each thread's rows are now
  built again only when that thread changes (NEX-88).
- `gic ci rerun --confirm` takes the `plan_id` its dry run printed, and
  sends only what that dry run showed. When the PR's head or its failed
  runs changed since, it sends nothing and exits 11 (`plan_stale`). A
  bare `--confirm` is now a usage error (NEX-45).

### Deprecated
- `i` on a landing and in the PR view goes in the next release (NEX-441):
  go to (`.`) lists the issue the PR closes. `i` still opens it and says
  so once a session; the footer no longer offers it. `i` keeps "since
  you looked" in `:next`.
- `P` on the CI board goes in the next release (NEX-441): `p` is the
  preview. It says so.
- `W` in the diff goes in the next release (NEX-441): use `_`. It still
  works, and it says so.
- `f` in the diff goes in the next release (NEX-298). It now does what
  Tab and `/` do, and it says so. It opens no popup: the names filter in
  the files pane.

### Fixed
- A PR of a private repo loads with a token that may not read checks, such
  as a fine-grained one (#1067). GitHub's state of the CI shows, and the
  checks say `not known (this token may not read them)`. Before, the whole
  read failed. An error for a missing permission no longer says to try
  again later.
- `gic watch mine` and `gic watch pr` end at `--timeout`, and `watch mine` at
  Ctrl-C, also when the program that reads their output keeps the pipe open
  but stopped reading (#1006).
- `--account me@api.github.com` is github.com, as in `GH_HOST`. A search
  with more than 200 qualifiers is a usage error, not a cache error
  (#1022).
- gic opens in the terminal of an editor that has Claude Code's extension.
  The extension sets `CLAUDECODE` there, so gic took the person for an
  agent and printed an error.
- A comment that is one very long word no longer freezes the TUI:
  65,536 Chinese characters took 3 s to wrap.
- A file built to be slow to colour shows plain after 10 s. A line of
  400 characters could take 0.8 s, so the text of a file in the diff
  could stay away for minutes.
- A patch with thousands of long unlike lines opens in about 1 s more,
  not 10 to 30 s: past that time its lines show no changed words. A
  hunk header with a line number past 4,294,967,295 is refused.
- A CODEOWNERS file built to be slow no longer stops the reads of the
  cache: 512 KB of short patterns took 3.8 s for each file of a PR. Past
  about 2 s for all files, the owners are `unknown`
  (`owners_unreadable`).
- A comment with thousands of hidden blocks (`<details>`, HTML
  comments) no longer stalls `gic pr threads` and `agent-context`: 262 KB
  took 7 s.
- A comment with thousands of nested quotes or lists no longer fills
  memory: 24 KB of text took 260 MB, and 64 KB would take about 2 GB.
  Text deeper than 32 levels shows at level 32.
- A change that landed more than a month ago keeps its release in the PR
  view, `pr status` and the issue path (#1028). When that release got older
  than 31 days, gic could name the next release, or say "not released".
- gic goes on when gh's token expires (#1020). Since gh 2.108 a new
  sign-in's token lasts 8 hours. Every read now asks gh for the new token
  once and goes out again; before, a diff, `:landed`, Activity and the
  issue tabs failed until the next sync. A write is still never sent
  again.
- gic no longer says "ready to merge" when a newer read of the list says
  that the PR conflicts (#1016).
- "Not released" and "N commits wait since v1.2" are not said when a plain
  tag named like the repo's releases may hold the change (#1016): a repo
  can ship by tags and leave its GitHub Releases behind (rust-random/rand
  `0.10.5`). The release is then not known.
- "Merged into another branch" needs a read of the default branch around
  the merge that does not hold the PR (#1016). A layer of a stack, and a PR
  from before the default branch was renamed, are now not known when gic
  did not read that far back.
- An issue that was opened again takes its release from the last PR merged
  before it closed, not from the first one (#1016).
- "No member reply yet" is not said when a person who labelled or assigned
  the issue replied (#1016): GitHub shows a member who hides the
  membership as a contributor.
- Windows: every command ended with "overflowed its stack" in a debug
  build. The main thread there has 1 MiB, and the commands need 2 to
  3 MiB. The Windows binary now has 8 MiB, as macOS and Linux give
  (NEX-225).
- `gic demo` says the same of a PR on every view (NEX-448): #318 is in the
  merge queue everywhere, #4812 and #4815 both name the file they share, a
  PR with commits since your review shows them and does not load for ever,
  and `S` hides the other repos in Landed, Activity, CI and `:search`.
  What the demo does not hold now says `this part is not in the demo`.
  Its numbers, times, ticked tasks and logs are ones that GitHub and git
  could give, and the Triage tab has its count at once.
- After a force push, the PR view no longer says that the reviewed commit
  left the PR: gic reads the last 100 commits, and says that (NEX-451).
- A followed PR that merged into another branch than the default now
  tells `merged`, as a closed one tells `closed` (NEX-438). And CI on
  `main` that ended before you followed the change is no news, also when
  gic read the landing before and its CI after (NEX-438).
- A followed PR that you do not author and that no section holds now
  tells `closed` when it is closed without a merge (NEX-438). gic read
  its detail again only while it was open, and only the detail says when
  it closed, so the event never came.
- Following a change after its merge no longer tells what `main` said
  before: CI on `main` and a revert came as news when gic first read the
  repo, hours after the fact (NEX-438).
- `gic watch mine` prints its state and the news of your PRs while the
  first read of your repos still runs (NEX-438). Before, it printed
  nothing until that read ended: 26 minutes with 21 repos.
- A snoozed change that is off track stays snoozed while its CI on main
  runs again (#1005). Before, the re-run dropped the snooze, and the row
  came back when the run failed again.
- `gic watch mine` and `gic next --following` no longer say `left_queue`
  when the merge queue merged the PR (NEX-438). GitHub removes a PR from
  the queue then too, with the reason `merged`. No alert was wrong.
- `main is red since it landed` needs proof that main was green when the
  change came, and then says so from the first failure (#670). Before, it
  waited for a second red landing, and it took any older green run as
  proof: also when a landing in between had no finished run, or when main
  was red by another check. Without proof it reads `its CI on main fails`.
- A time no longer stands alone on a wrapped row of a preview, the PR
  view, the issue view or triage (NEX-251): the Merge line breaks before
  `threads · just now`.
- In the large header two blank cells at least stand between a value and
  the first key (NEX-251); `1 snoozed enter open` read as one text. Under
  160 columns `:next` says `6 waiting⋯` there; the Snoozed tab has its
  count.
- `gic demo` no longer marks old reviews as `new` (#994): each refresh,
  every 15 s, moved the times of all its events. Now an event keeps its
  time, and its age grows while the demo runs.
- Keys no longer wait for the sync schedule's writes (NEX-188). Before a
  sync, and while one ran, gic stored its claim on the shared schedule
  before it took the next key: up to 30 s while another gic held the
  cache, 0.5 to 2.3 s behind the daily prune. These writes, and the
  store of a rate limit that a PR read met, now run beside the keys.
- Back at the terminal while a world sync for an away user runs, the
  feeds go on at the focused pace (NEX-188). Before, the next sync could
  be 15 minutes away.
- A read that cannot say something no longer erases it or calls it whole
  (#987):
  - `:next` says `+` after a count of open PRs on an issue, and "not
    known" for its bots, when GitHub hides one of them (a private repo).
    Before, the list read as whole.
  - A refused token no longer stores "CI history time not readable" for
    each repo. The stored number stays, and the sync says that GitHub
    refused the token.
  - Approval counts of a PR with over 20 reviewers stay after a list
    read while the PR does not change, where GitHub gives a review
    decision. After a change they are not known until the next read of
    the PR's detail.
  - A refresh of a PR writes only the checks that changed: none for an
    open PR whose checks stand as they were.
- Landed keeps what it knows when a read is cut, partial or fails
  (#987):
  - `gic sync --full` keeps which commits a squash of several reverts
    reverts. Before, the changes read as released or not reverted, for
    good. It keeps stored events older than its new read: Activity from
    day 31 to 90 of a busy repo was gone for good. And it no longer
    fails on a repo with more landings than one walk reads.
  - After over 1,000 commits since the last sync, older landings get
    their release, red line and Health place back: the next syncs read
    the branch on down to the oldest one, at most 10 pages each. Before,
    they read "not known" for good.
  - A red landing stays red, with its failed checks, when GitHub says it
    still fails and the read of its checks does not work. It is asked
    again in the next sync.
  - `history.db` no longer replaces a known CI result, PR, release or
    revert with "not known". Rows already sealed that way stay so.
- Leaving a PR's diff stops the colour job that runs for it, not only
  the queued ones (#980). It sends no colours for a diff that is gone,
  and the next diff's colours do not wait for it.
- The preview of a followed change no longer breaks the line of its
  repo's release rhythm inside `last one 2d before the read` (#983).
- After an update that adds a step to `history.db`, main CI's usual time
  reads the older file at once (#973). Before, it said "not read" until
  the next landed sync wrote the file.
- A list read that does not give a PR's body or its label list no
  longer clears the stored body and labels (#931). Only a body or a list
  that GitHub gives as empty clears them. A label list that is cut (a
  `null` label, or more than 100 labels) stores the labels it gave, and
  a label filter then says "not known" for a label it does not hold. A
  Viewed read with no file list, or a cut one, no longer removes known
  marks of the same head, and the marks and the file list of one read
  are stored in one transaction. After a send of marks, a cut read that
  does not give a sent file leaves its mark unknown.
- A followed issue is read again (#900). Before, an issue followed
  before its fix PR existed said "no PR that GitHub links as closing it
  was read" for good. The world sync now reads the closing PRs of
  followed issues that have not ended and that nothing else read within
  the hour: at most 3 a sync and 20 an hour (1 point each). A failed read
  keeps the stored facts. An issue's row is as old as that read: past 2
  hours its fix's path cells are muted, and its words say the age (`· as
  of 3h ago`), also with no fix. The Following tab's age, its preview's
  "as of" and `gic status`'s off-track age count that read too.
- Landed's records and `history.db` say when only a prerelease ships a
  change (#946). `gic landed` and `xray path` rows get
  `ship_prerelease`: `true` when no stable release holds the change yet,
  or the repo publishes only prereleases; `false` when a stable release
  ships it; `null` when not known. `ship` stays `released`. The history
  file gets the column `prerelease` (schema step 2): rows written before
  it say `NULL`, not known, never stable. Before, a consumer read
  `released` with no way to tell a prerelease from a stable release.
- A followed PR that a section lists with auto-merge on no longer reads
  "not known" an hour after its detail was last read (#948). The list
  keeps it at `queue`, but only a detail of its head under an hour old
  says whether GitHub holds it. The world sync now reads that detail
  again too, in the same caps (3 a sync, 60 an hour): PRs that no list
  reads go first.
- A PR's journey counts only a stable release as its release (#945),
  as its standing does since #904. Before, a PR only in `v2.0.0-rc.1`
  had the release stage done in `pr status` and the PR view, while its
  standing said `prereleased`. Now the stage waits until a stable
  release holds the change, and is done at that release's own time. The
  prerelease is a stop on the way: `pr status` names it in the release
  stage's new `first_prerelease` (`{tag, at_ms, only_prereleases}`), and
  the PR view says `in v2.0.0-rc.1 (pre) · no stable yet` where the
  Path does not say it. A repo that has only ever published prereleases
  still ends at its first one; there `tag` is that prerelease and
  `first_prerelease` is `null`, as for an issue. The stage uses the
  rule of an issue's `ship` (#927), so a PR and the issue it fixes give
  one answer: in a prerelease with an unread commit above it, the stage
  is `none`, not `unknown`; reverted before any stable release, where it
  is not known whether a prerelease held it first, it is `unknown`, not
  `reverted`. Landed and its rows keep the first release of any kind,
  with `(pre)`.
- An issue whose fix is only in a prerelease is no longer shown as
  released (#927). A prerelease is a stop on the way, as for PRs
  (#904): only a stable release ships a fix. The row's tag is
  `in v2.0.0-rc.1ᵖ` in the pending tone, the preview says `in
  v2.0.0-rc.1 (pre-release) · no stable yet`, and the Journey's release
  waits. Once a stable release holds the fix, it is released there, and
  the Journey names the prerelease as the stop it made (`first in
  v2.0.0-rc.1`). Before, the first release of any kind counted, so a
  fix stayed "in v2.0.0-rc.1" after v2.0.0 too. `ship:released` and
  `is:released` keep only fixes in a stable release; `ship:prereleased`
  and `is:prereleased` are new. JSON: `issue list` and `issue status`
  give the new `ship` value `prereleased` (with `release` and
  `prerelease: true`) where they gave `released`. In a repo that has
  only ever published prereleases, the prerelease is the end, as for a
  PR: the fix is released there (`in v0.3.0-beta.2 (pre-release) · this
  repo publishes only prereleases`). A fix reverted after a prerelease
  and before any stable release says the revert, not "no stable yet",
  and `ship:prereleased` leaves it out. A fix reverted before any stable
  release, where gic does not know whether a prerelease held it first,
  is not known; before, it showed as reverted before any release.
- A followed PR with auto-merge on no longer reads "not known" an hour
  after its detail was last read (#928). The PR list now reads
  auto-merge too, at the same GraphQL cost, so it ages with the list;
  the newer of the list's and the detail's reads decides. A followed
  open PR that no list read saw within the hour gets its detail read
  again with the world sync once it is an hour old: at most 3 a sync
  and 60 an hour, and a failed read waits an hour. Auto-merge on is
  `blocked` only by a detail read within the hour.
- A quiet repo's landed sync now stores its default branch (#908).
  Before, a repo with no push in the 30-day reach recorded a successful
  sync that read nothing: no branch, and the CI board counted it "not
  known" with no reason. Now such a sync reads the branch and its tip's
  commit time (one small read a day, no history), so a renamed default
  branch is followed too. The board says why under DEFAULT BRANCHES
  (`org/app · not known: no landing in 30 days · last commit 5w ago`;
  filtered by the board's filter, at most 5 lines), and Landed's empty
  window of that repo says `last commit 5w ago`. A read older than 2
  days, or a failed sync, shows no time. Its CI stays not known, never
  passing. A failed read keeps the stored row and shows the error.
  Schema step 105.
- Follow's cells and words turn old with the clock, also when no new
  read comes (#899). Before, the star's cells and a row's words kept
  fresh colours long after their facts were old: the session sent what
  is followed only after its own section syncs. Now it also sends it
  from the cache at start (also offline), after a world sync, and when
  another process syncs or a hold stops its own sync.
- A check outside the push runs that failed on main no longer leaves a
  merged PR "not known" after main passed again (#905). The landed sync
  now reads the checks that passed on the landings after each red, at
  most 5 per red a sync, within the 20 commits a sync whose checks it
  reads. A later landing whose rollup names the check as passed, with
  each of its checks that failed, outside the push runs, is where it
  passed again: the PR is on track, its own `ci` stays `failed`, and
  the row's `green_again` names that landing (Health ends the streak
  there). A rollup that passed but does not name the check still says
  nothing: not known, as before. New column `landed_commits.rollup_passed`
  (schema step 104).
- A followed PR's standing no longer looks fresh on old facts (#900).
  Auto-merge on from a PR detail older than an hour is not known: the PR
  is no longer "auto-merge on" after the author turned it off with no
  push. Auto-merge off from an older detail still counts, with its age.
  In the merge queue or with auto-merge on, the standing's age includes
  the detail's read. "Not released" and "this repo makes no releases"
  age with the last releases read that ended well, so a releases read
  that keeps failing shows its age. That read is old after 35 minutes:
  a sync reads releases at most every 15 minutes.
- A rewritten default branch no longer leaves its old landings off track
  for good (#902). When a force push drops commits from the default
  branch, a PR whose commit the branch lost reads "its default branch
  was rewritten" (not known), never "its CI on main fails" or "not
  released"; Shipped counts it as release and revert not known. Release
  tags published before the rewrite, which it re-points, are no longer
  marked moving and skipped (#901).
- A PR or issue you follow keeps its title and where it stands when no
  section or tab holds it any more (#867): the daily prune keeps what the
  last pass of the change log found followed (also an issue that waits
  for a fix), and an issue's fix, and their PRs' states are still read.
  Before, 30 days after its last read it showed as "title not read". A
  kept issue's own state and fixes stay as last read until a tab or
  opening it reads them again (#900 will re-read them). A pass runs after
  each sync of the TUI; with `gic sync` alone, none does.
- "Main red since 11 Nov" no longer stays for good when a red workflow
  stops running on push (#907), and a failure of a check outside the
  push runs no longer keeps a merged PR off track for good (#905). See
  `### Changed`. In Health, a check that a newer rollup names only as
  cancelled says "cancelled", not "not named" (#900).
- An old landing whose revert link was never read no longer makes every
  change of its repo "revert not known" (#898). A revert lands after the
  change it reverts, so such a landing now leaves the changes that landed
  after it known. On one account, 53 landings from a repo's first week
  made 433 of 451 landed PRs read "whether it was reverted later is not
  known", in Landed, the PR's path, Following and `gic shipped`.
- Following follows my PRs that no section stored (#897). A PR opened
  and merged between two syncs, or while no TUI ran, was never followed;
  on one account that was 301 of 582 recent PRs. A landing whose PR's
  author is the account (as Landed read it) now counts, with Landed's
  title, its CI on main and its release, for 30 days after it landed.
  `*` on a PR whose author no stored fact names saves nothing and says
  "cannot tell whether it is yours (not read yet)", where it took the PR
  for another's and followed it.
- A landing whose only failing checks were cancelled no longer reads
  "main CI fails" (#900). With cancel-in-progress, 9 of 117 merged PRs
  of one repo read off track, although each check passed, was skipped
  or was cancelled. See `### Changed` for the values that change.
- `?` over the PR view's base-moved list (`B`) opens the list's own help
  (#843): its keys (`j/k`, Enter, `d`, `/`, Esc, `q`, `g/G`, pages) and
  what a bot's mark is. It did nothing before. The header over the open
  list offers its keys too, where it offered the PR view's (approve,
  comment, sync), which do nothing while the list has the keys. The
  keys of every view work over the list too (review of #843): `:`,
  `A`, `-` and the rest act as anywhere, and `[` closes the list, then
  goes back. A letter the list uses (`q`, `/`, `d`) stays the list's.
- `*` on my own PR that ended over 30 days ago now follows it, as the
  Following list counts it no longer mine (#865); before, it saved a mute
  that changed nothing and the header said it was muted. When gic cannot
  read whether the PR is mine, `*` says "cannot tell whether it is yours"
  and saves nothing, where it took the PR for another's and followed it.
- In `:next`, `-is:bot` no longer keeps an issue whose author's kind
  GitHub did not give (#671): such an issue is on neither side of
  `is:bot`, as in every other view.
- The PR view's Checked block and `checked_on_head` in `gic pr status`
  no longer say who approved the head from a stored detail read before
  the PR's last update (#856). A review after that read (same head) was
  missing, and the block could say "no person approved the head". The
  reviews now say `not known (read before the PR's last update)`, and
  `reviews_unknown` is `before_update`, until the next read. The code
  owners' approvals are not known then too. The checks, tests, owners and
  base keep their own reads.
- A squash of several reverts now reverts each commit it names (#831).
  A message with two or more whole IDs (`This reverts commit <oid>.`
  once for each) links every one: each reverted change reads
  "reverted", and the changes below the squash read their release
  again, not "not known". Before, such a commit was not known, and every
  change below it up to its release read "not known". Landed names each
  reverted commit (`reverts #14 · reverts #12`), and `gic landed` and
  `gic xray path` add `reverts_also` beside `reverts`. An abbreviated ID
  or `Reverts owner/repo#12` in the message still makes it not known.
  Commits stored before stay not known until they leave the store.
- A revert that gic cannot read from a commit message no longer makes a
  reverted change read as released or not released (#726). A message
  with an abbreviated ID (`This reverts commit 85d0447.`), with only
  `Reverts owner/repo#12` (GitHub's revert button, squashed), or with
  two or more reverted commits (a squash of several reverts) now makes
  the commit not known: the changes below it up to their release read
  "not known", and their "reverted by" is unknown. A line is read only
  where git and GitHub write a revert: a quote, a list item or a sentence
  that names one is not a revert.
- `gic next` and MCP `next` say when the snooze file cannot be read
  (#822): `meta.snoozes_error` gives the reason, with no path, and human
  output has a line `cannot read the snooze file: …`. Every PR is
  `snoozed: false`, as before. Before, an agent could not tell such a
  file from no snoozes. A missing file is still no snoozes, with no
  error.
- `:next` says when the snooze file cannot be read (#816): its problem
  line says `cannot read the snooze file: …`, and every PR shows. Before,
  such a file looked like no snoozes.
- Snoozing a PR, and `:next`, no longer hold the session while the
  snooze file is read or saved (#815): when another gic holds that file or
  the disk is slow, a PR opened or a search asked for comes at once, and
  `:next` shows when the snoozes are read.
- The preview keeps a time on one row: a long Merge or CI line no
  longer ends in "just" with "now" alone on the next row (NEX-227).
- The search indexes no longer grow to 5 times their size while titles
  change and no pull request or issue leaves: the daily prune merges them a part at
  a time. The text an edit replaced leaves the index on such a day too.
- A command that syncs a big list, and `:next`'s searches, store it in
  pages of 25 PRs (#781). Before, 900 changed PRs kept every other write,
  such as a staged decision or a Viewed mark, waiting for 4 to 8 s on a
  busy machine; now for 0.1 s, at most 0.75 s. A list whose sync stopped
  after some pages shows as incomplete, never as complete with the old
  total.
- An issue read no longer fails when the host refuses the issue fields
  alone (#614): gic reads the issue without them, and shows them as not
  known. Only a lasting refusal counts (no permission, or no such field);
  another error on them fails the read, as before. A read without the
  fields no longer keeps old values under a new age.
- `:next` no longer holds the session while the seen file is saved
  (#806): a PR opened or a search asked for after `:next` comes at once,
  and `:next` shows when the save before it is done.
- A PR that an issue links (an issue's closing PR, `:next`'s "open PRs
  link issue") now shows its CI when gic checked that PR's head before
  (#766). The links store the head (schema step 94), so an older approval
  check of the same head answers. A head that moved, or links stored
  before this, still say "not checked".
- A PR opened right after `p` or Esc shows its stored text at once, also
  while the disk is busy (#788): the session no longer waits for each
  save of the view choices, the history or the visit. A save takes 9 to
  17 ms at the median, and 0.7 s, up to 2.3 s, on a busy disk; the PR
  waited for each (report 75). A save that fails now says so on the
  status line.
- The Triage tab with no repo to triage said that GitHub gives less than
  triage permission in every repo it looked at, also where gic does not
  know the permission (an organization's single sign-on). It now counts
  each as it is (#776). `:next`'s long error lines keep their margin,
  `gic doctor` with no cache names `gic sync` too, an invalid TOML config
  has no blank line before its hint, and `gic ci` says to run again with
  `--sync` while repos are not synced.
- A `[changes] repos` name whose lookup failed (a 502, no network) was
  called "not found or not visible" (#775). gic now says that it was not
  read and why, and that the next sync tries again. `gic sync` says it too:
  in its human output, and in `not_found_config_repos` (the names GitHub
  did not find), a subset of `unknown_config_repos`.
  An organization that denies one such repo no longer stops the sync of
  the others. A repo listed under a name it had before is read, and gic
  says its name now; before, it failed at each sync.
- `gic landed` and `gic activity` before the first sync say once that the
  repos are not synced, and to run again with `--sync` (#776). `gic next`
  says how old its oldest search is.
- Not logged in, or no network: every view says why and what helps, once,
  in one banner over it (#774). `:next` said "Reading the queue" for ever,
  and Activity, Landed, the CI board, overlap and search said `no account
  yet`. `r` connects again in every view, and the view then reads.
- Not logged in, or no network, on a list with no rows: the cause and
  what helps were on screen three times, and cut at 80 columns. Now the
  banner says them once, whole, and the text under it says only
  `Not read yet · r retries` (NEX-224). So in the issues view; its Triage
  tab said neither and claimed to be reading. `r` there connects again,
  as in the list. Over rows the banner takes up to three lines, so what
  helps is on screen at each width. After a rate limit stopped the
  connect, `r` waits for its end, and no view offers it. A failed read of
  the cache no longer reads as a lost connection.
- `:activity --repo` and `:landed --repo` of a repo that gic does not read
  say where to add it (`:doctor` shows the config) and that gic reads the
  config at its start (NEX-224).
- A CLI command no longer fails with "database is locked" while the TUI
  stores a big list (#781), nor the TUI while another gic does. A write
  looks for the lock every 2 ms, not every 100 ms, and waits up to 30 s
  for it, not 5 s; the log says so after 5 s. The checkpoint after a sync
  copies the write-ahead log before it takes the write lock: on a busy disk
  it held the lock for up to 12 s.
- A sync of landed commits that started before the stored one, such as a
  slow one of another gic, changes nothing any more (NEX-277): it replaced
  the times, the error, the runs lists' ETags, the chain and the releases.
  An older failure no longer hides a newer answer.
- After a failed sync the open TUI shows what another gic synced since
  within 15 s, and syncs as usual again (#760). Before, it kept the old
  rows and "sync failed" until its own wait ended, up to 15 minutes. The
  wait of a rate limit stays.
- Landed's CI time says what it is (#663): `Actions 12m`, GitHub Actions'
  push runs, never all CI. Its median is its own repo's, over green first
  attempts; the header shows one only in a feed of one repo. The journeys
  say `CI on main ✓ · Actions +18m`. These are now `null` in JSON:
  `ci_took_ms` (with the reason in `ci_took_unknown`) until the run list was
  read 10 minutes after the landing, after a re-run, with skipped runs only,
  with a cancelled run, when only the merge queue ran the commit, and past
  the CI history that GitHub keeps; `ci_queued_ms` when only the merge queue
  ran it, and below the stored runs;
  `ci_took_median_ms` and `ci_took_p90_ms` in a window of several repos, and
  with too few green first attempts (failed and cancelled runs no longer
  count); `ci_on_base.at_ms` and
  `wait_ms` in the first cases, as the issue view's "CI on main". New: `ci_took` per repo with `excluded`,
  `source: "actions"`, and `ci_on_base.time_unknown`. Landed's preview and
  detail and the journeys say why a time is missing (`Actions time not known:
  re-run`), and the runs view says `No run yet · runs can start for 10
  minutes after the landing`. On a busy repo gic holds only the newest 500 runs: a
  commit below them is `not_reached`, never `no_runs`, and a median names the
  days it covers (`median of 5 days`, `from_ms`). `no_runs`, in `ci` too, is
  said only when both run lists were read 10 minutes after the landing, and
  while GitHub still keeps the commit's CI history.
- While change marks are pending, the pages of one sync stay in the
  list's order: a later page went above the newer rows of the page before
  (#761). A row new to the list goes above the first row that sorts after
  it, in the PR list and the issues view.
- The Triage preview shows another issue from its top: it kept the
  scroll of the issue before (#735). It says when more of a text or of a
  comment is not shown, and a text at GitHub's limit no longer takes
  12 ms in each frame.
- The issues view and its Triage tab list `p` and `J/K` in the header
  from their first frame (#735).
- The triage dialog asks GitHub for no saved replies while a stored rate
  limit holds (#740): it shows the config's replies and says why. After a
  read that failed, its next opening asks again; before, the failure stayed
  until gic ended.
- A PR whose workflows all wait for approval no longer stays at "no
  checks" when gic checked its head seconds after the push, before GitHub
  made the workflows (#713). gic checks such a head once more, 2 minutes
  after the PR's last update.
- A linked PR says "passing" or "no checks" only after its check for
  workflows that wait for approval (#714), as the PR list does: in the
  popup on `:next`'s "open PRs link issue" line, in an issue's Fix, and in
  `issue status` (`ci: "unknown"` with `ci_unknown: "not_checked"`), also
  over MCP. It comes from the PR's own stored row when that is as new as
  the links; else the CI is "not checked". An issue's Fix says "CI
  expected", not "CI running", where workflows wait.
- `y` in the dialog of any write waits for a frame that showed all of what
  it sends (NEX-441), except the end of a long text you wrote or chose,
  which the dialog says is cut: a re-run, Viewed marks and Triage's send
  did not. One pressed between the answer and that frame sent a text nobody
  saw. On a screen too small for the question the dialog says `too small:
  enlarge` and `y` does nothing.
- Triage's send dialog shows each write in full and the first rows of a
  comment (NEX-441). The count of writes and the account stay above its
  list, which scrolls, and `y` comes when all of it was on the screen. Down,
  Up and the wheel scroll it: Down closed it before, as any other key did.
  Only `n`, `q`, Esc, Enter, Ctrl-C and `d` (drop) close it; `Y` is `y`,
  Ctrl-Y nothing. `k` and `d` act on the changed issue on the screen, and
  `d` says which one it dropped.
- The check and the send of a re-run, of Triage and of Viewed marks read an
  expired token again and say so (NEX-441).
- The confirm of a staged undo says what it does not take back also after
  a restart (#747).
- After a send from the issue view, the Triage tab below shows no "Sent"
  dialog of its own (#747).
- The Triage tab no longer says "No repo here that you can triage" for
  one poll after the daily prune, when no issue of the repo is stored
  (#747).
- A power loss no longer loses a staged triage decision, or the sign that
  a send took it (#645): these commits reach the disk before gic goes on.
- A change reverted before its release no longer reads as released
  (#662). The PR's journey, its Landed line, `pr status`, Landed, its
  release heads and `:xray path` give the answer the issue view gives: its
  release, `reverted`, or not known when a commit that could revert it was
  not read. A change reverted after its release stays in that release,
  with the revert beside it (`in v1.0 · reverted by #12`), also in the
  issue view, which said only `reverted`, and also when a nightly with
  both published first. A release cut from a branch after the revert, which
  may hold a backport of it, reads not known. `xray path` prints the TUI's words. The message of every commit on
  the default branch is read, so one that GitHub sent no event for leaves
  no release unknown. `landed` and `merged_pr`
  records have `ship` and `ship_unknown`; `release` stays. `:xray path`
  now says a release it does not know, "no releases" and the pre-release
  mark. `is:released` and `is:unreleased` leave out reverted changes.
- The "main is red" alert reads what the badge reads (#662): a quiet
  repo's red branch alerts however much lands elsewhere. A commit that is
  red, runs again and is red again alerts once. A branch whose newest 20
  commits all still run reads its state from an older commit.
- The check before Viewed marks go out reads an expired token again, as
  the other writes do (NEX-441). It said only that the token was refused.
- `gic issue triage --repo R` says `not_found` when the last sync found no
  such repo for the account, not `queued` (#645). The log no longer names
  the repo of an issue of another host, or of a bad duplicate.
- `u` after a send in the Triage tab stages the inverse of a close and a
  lock (#684): the closed issue is not in the queue any more, and the
  inverse was lost without a word. The dialog after a send takes `u`
  too. The inverse takes back only what was sent, so a label another
  person added stays; what it cannot take back is said. A second `u`, or
  a failure to stage it, keeps it. The empty queue names the first tab of
  the config, not "Assigned".
- Long text wraps faster in every view (#744). gic measured the row it
  built again for each word; it now adds each word's cells. A paragraph
  of 70 KB with non-ASCII text wrapped in 15 ms at 80 columns and in
  33 ms at 190; it now takes 2 ms at both. ASCII text is two to three
  times faster, and it no longer goes through the walk over letters and
  marks that #688 made every text take.
- The diff's `b` (the text of every thread) and a new width no longer
  stop the screen on a PR with thousands of long comments. The text of
  the threads near the screen wraps at once; the rest wraps in the
  frames after, and no row on the screen moves when it comes (#657).
- More reads wait for a rate limit that another gic stored, send nothing
  and say why (#659): a commit's files and diff, a compare of two versions
  (its line counts and its whole diff too), the change since a head,
  `:xray path`, the lines around a hunk, colours, a job's log and a run's
  jobs. What the cache holds still shows. In the shell and MCP, `pr
  status`, `xray pr`, `xray path`, `ci failures` and `agent-context` exit
  5 (`rate_limited`) before they ask GitHub.
- The palette lists the issues view as a place and no longer lists
  "scroll preview", which only moves (#664).
- `gic issue triage --repo R` and MCP `triage_queue` say when the queue
  of R was not read (`repo_status`, `repo_hint`), and no longer call such
  a repo public (#645).
- The issues of a tab you removed from the config, and the triage rows of
  a repo you lost or no longer look at for 30 days, leave the cache
  (#645). A failed read, or one wrong answer, forgets nothing.
- `gic watch pr --until checks` no longer says "reached" while checks
  are still to come (#692). It said so when every check GitHub listed
  had finished, also while workflows waited for a maintainer's approval
  or a required check had not reported: on home-assistant/core#191641
  it ended on its first read with 2 of 2 checks passed, while 4
  workflows waited and 3 required checks were missing. Now it is
  reached only when gic can say that nothing is left to run. What gic
  cannot tell (workflows it could not count, a merge state GitHub has
  not computed, rules not read whole, a check state it does not know)
  is never "reached". Each `state` record says why not yet in the new
  `checks.not_done`, and `checks.waiting` counts the workflows that
  wait. An agent that waits for CI with this command got the wrong
  answer for most PRs of first-time contributors.
- A token that expires no longer leaves the PR view, a write or
  `gic watch pr` with an auth error (#665). gh can use tokens that
  expire after 8 hours, and it renews them. Before, only a section sync
  read the token from gh again. Now a PR's detail read, a job's log and
  a prefetch that GitHub refuses (HTTP 401) ask for the same reconnect
  and run again after it: once, and only for the same account. A
  refused write says that nothing was sent and that gic reads the token
  again; gic never sends a write again by itself. `gic watch pr`
  connects again once and goes on. A token that is refused again, or
  that belongs to another account, still ends it with the auth error
  (exit 3).
- Above the first file of a diff (the row of generated files), `T`, `E`
  and `V` act on the first file on screen; before, they said "no file on
  screen" (#664).
- The overlap map, a running job's log and the x-ray views say "r syncs",
  as `r` reads from GitHub there (#664).
- Landed's preview and detail say that a bot wrote a landing, and the
  x-ray of a bot's PR shows its commits as it shows the bot (#664).
- A search with only qualifiers (`author:lena`) no longer says "each term
  in another place", and no line shows a label alone (#664).
- `:next`'s preview of your own issue says "you" (#664).
- Agent records say how old a PR's `ci` state is. GitHub deletes old CI
  history, and gic then keeps the state it saw for that head. The TUI
  showed that state with its own age (`as of 3 months ago`), but the
  records gave it beside the time of the latest read. `next`, `pr list`,
  `pr status`, `ci`, `ci <PR>` and `xray path` now have `ci_at_ms`: when
  gic last saw the state.
- `:next` no longer reads the CI history of a repo for each of my PRs.
  It showed no check median, and in a repo with much CI the read of one
  PR's medians was 12,000 rows, each time `:next` opened, after each
  snooze and after each of its syncs. The checks view reads them as
  before.
- A search hit says how old the text is that matched (#693). A hit in a
  comment or a commit message showed the age of the PR row, which each
  list sync makes new, while the comments stay from the last detail read.
  The TUI's `read … ago` is now the age of the matched text, and `gic
  search --json` has `matched_read_at_ms` for it. `read_at_ms` stays the
  age of the row.
- Activity and Landed no longer lose events for ever after a sync that
  stopped behind its first page (#691). A sync stores its first page at
  once. When its next page failed, or gic quit, or a rate limit ended
  the round, the next sync took that page as known, read only down to
  it, and still called the history whole. It now reads down to the
  newest event of the last whole sync.
- `gic activity` and the MCP tool `activity` no longer print stored
  events of a repo that left my world (#653), as the TUI's feed does not
  show them, also with `--filter`, `--after` and `--repo`. `--repo R` for
  such a repo prints no rows; `meta.repo_status` is `not_read`.
- Triage's header no longer says `synced` after a failed read (NEX-441).
- The CI board says why a sync failed and how long a rate limit holds the
  next one (NEX-441). A failed sync showed no reason.
- Landed opened at a commit that its rows do not hold (from search, the
  CI board or go to) says so and selects no other commit (NEX-441).
- A PR opened from its issue, or from any view but its checks, opens on
  top: Esc comes back (NEX-441).
- A PR that is found late no longer opens over a dialog, a popup or an
  input: your keys went to it (NEX-441). The header says so; press the
  key again.
- A PR that merged or closed after it left your lists no longer says
  "open" in search, the preview, `pr status` and x-ray (#661). gic reads
  the state of such PRs after a sync: one request (1 point) for up to 100
  PRs, none when there are none. A closed PR is asked for once a day, as
  it can be opened again. A journey from before the merge says "not read"
  for what it cannot know, not "no approval", and `pr status` gives no
  blockers, queue or merge state from before the end.
- A tab keeps its place (NEX-441): Tab away and back shows the same
  rows with the cursor on the same one, in the PR list, issues, `:next`,
  landed and activity. After a filter or a scope change in another tab,
  a row that is gone gives the first one. On a tab's first visit landed
  looks for the landing you last moved to, and activity for the chosen
  event or its group, else the first row.
- A sync that takes the chosen issue keeps the place in the issues view,
  not the top (NEX-441).
- `:next`, search and the CI board never leave blank lines below while
  rows are hidden above (#664, NEX-441), and `g` on the CI board shows
  the part's heading. Search keeps its place when the same query is
  read again. While you type `/`, the first match is chosen when the
  old row does not pass. PgDn in `:next` moves by lines, as in the
  other lists.
- Landed, its Health tab and activity never leave blank lines below
  while rows are hidden above (#664, NEX-441): after `2 Red` or another
  tab, a filter, a sync or a larger window the rows above show, and `G`
  ends on the last line. While you type `/`, and on a tab that does not
  list the chosen row, the first row is chosen.
- Overlap, the path view, the compare, the checks and the runs never
  leave blank lines below while rows are hidden above (#664, NEX-441):
  after a filter, a sync or a larger window the rows above show. The
  compare keeps its file when a read brings others. A sync that takes
  the chosen check or run leaves the cursor in its place, not at the
  top. While you type `/`, the first match is chosen when the old row
  does not pass. The last row's own lines show at the end (overlap's
  shared files), and on the first row the lines before it. A new
  overlap map keeps the cursor in its group when a PR is in two.
- The overlap map no longer ends gic when a sync brings fewer groups,
  and the cursor stays on its PR when groups come or go (NEX-441).
- With `[ui] cursor = "selection"`, the cursor sits on the chosen row in
  Triage too (NEX-441).
- A PR with review threads no longer depends on a field GitHub is
  removing (#666). gic read each review comment's ID from `databaseId`,
  which GitHub deprecated there with the removal date 2024-07-01. A host
  that drops the field refuses the whole query, so every PR with a
  thread would fail to open. gic now reads `fullDatabaseId`, which
  github.com, GHE.com and GitHub Enterprise Server 3.19 to 3.23 have.
  The IDs are the same numbers: the cache, `pr threads` cursors and the
  records' `id` do not change.
- The Triage tab no longer shows a closed issue as open for ever (#645).
  After a read cut at the newest 100 open issues, gic reads the state of
  the rows it did not return (at most 200 a repo, 1 point per 100). A
  closed, deleted or moved issue leaves; a row gic could not read again
  says `open? not read again`, and one updated since says so: both with
  no wait. A closed or gone state also shows in the issue view, the tabs,
  `similar` and `issue list`, `show` and `status` (`state_unknown`,
  `state_read_at_ms`). A decision on an issue that left stays on screen. `gic issue triage` and MCP `triage_queue` add `state`,
  `state_unknown`, `state_read_at_ms` and `facts_current` to each row,
  and `not_read` and `waiting_on_reporter_unknown` to `meta`; `waiting`
  leaves out rows whose state is not known.
- A triage read that missed an issue no longer counts as complete
  (#645): the number of issues it gave must be GitHub's count, which
  must not change between pages.
- A repo with more labels than gic read is no longer said to have no
  intake or "needs info" label (#645): gic looks the known names up, and
  else says the label is not known (`intake_label` and
  `needs_info_label` are `"unknown"`, with a reason).
- A parent or a duplicate that an organization keeps from the token is
  no longer stored as "none" (#645): it is not known.
- CI of list rows is known sooner on a first sync (NEX-310). gic reads
  the workflows that wait for approval while the search still runs, and
  each answer shows at once. On cli/cli (59 PRs) the first rows settle
  after about 5 s and the last after about 17 s, both about 32 s before.
  It sends no query more.
- While a sync still checks for workflows that wait for approval, a row
  says `?` in every update (NEX-310). Before, a read that ended meanwhile
  (a preview, an open PR) showed rows as passing before their check
  answered.
- Unsent triage decisions, issue snoozes and the mark of a send that may
  have gone out stay when gic builds the cache again for new token scopes
  or another version (#645). Before, they were deleted, and a decision
  could be sent a second time.
- Opening a PR no longer asks GitHub while a rate limit that another gic
  met still holds (NEX-371). The stored PR shows, the view says `rate
  limited by github.com; retry in N s`, and gic reads the PR when the
  limit ends. The same holds for `r` in the PR view, its diff and Viewed
  marks, its file list, the commits of `:xray pr`, and a PR you name by
  number.
- A fix whose merge was reverted no longer reads as `reverted` when a
  commit after the revert was not read (NEX-422): that commit could
  revert the revert. The issues view and `gic issue` say "its merge was
  reverted; whether a later commit undid the revert is not known"
  (`ship_unknown: revert_undone_not_known`), and a later merged PR does
  not decide the ship in its place.
- The issues view syncs the tab on screen at once when you switch
  accounts and back within 30 s (NEX-422). The dropped sync of the
  first account now gives back its claim on the tab, as quitting does;
  before, the tab waited for the next poll. Quitting while a tab syncs
  gives its claim back too.
- `gic ci --json` (and the MCP `ci` tool) no longer drops all my PRs
  when red default branches and merge-queue rows alone fill its 52 KiB
  (NEX-419). Past the budget, rows keep their place in this order: my
  failing PRs, red default branches, my running and waiting PRs, my PRs
  in a merge queue, branches green after a re-run. The rows listed keep
  the board's order and never pass the budget, also when one row alone
  is larger. `meta.branches_left_out` and `meta.queue_left_out` count
  the branch and queue rows left out, as `meta.mine_left_out` counts
  PRs.
- A token variable that gic does not read now says so (NEX-245): with
  `--account` or `GIC_ACCOUNT` the token comes from gh only, so `GH_TOKEN`
  is not read, and the message no longer says "set GH_TOKEN" while it is
  set. It names the host the variable is for, also when `GH_TOKEN` is set
  for a GitHub Enterprise Server host.
- A review comment drafted before you last looked at a PR, and sent
  after it, is now marked ` · new` in the PR view and counted in "new
  since you looked" (NEX-318). GitHub shows a review's comments only
  when the review is sent, which can be minutes or hours after they
  were drafted (cli/cli#14796: 6 minutes; cli/cli#14475: 4 h 43 min).
  gic now reads and stores when GitHub sent each review comment
  (`publishedAt`), and uses it for "new", for how long a thread waits
  on you in `:next`, and for the age a thread comment shows in every
  view, in `pr threads` and in `agent-context`: the later of
  `publishedAt` and `createdAt`, as GitHub can date `publishedAt`
  before the comment was written. `pr threads` and `agent-context`
  records add `published_at_ms` (GitHub's value). In `gic next`
  records, `waits_since_ms` and the `threads_wait_on_me` reason's
  `since_ms` now hold the time GitHub sent the reply. Comments stored
  before this change read as before until the next read of their PR.
- `pr threads --after` no longer misses a review comment that was
  drafted before the cursor and sent after it (NEX-318). GitHub's
  comment IDs grow in the order comments are drafted
  (ratatui#1997: a comment sent at 06:57 has a lower ID than one sent
  at 06:51). Threads and their comments now come in the order GitHub
  sent them, and `next` is a new cursor, `t2.<sent ms>.<id>`. A `t1`
  cursor from before still works as before.
- A PR with many outdated review threads opens without a timeout
  (NEX-388). GitHub took 6 to 9 s to compute the start line of 100
  outdated threads on kubernetes/kubernetes#137050, and its detail
  read failed with HTTP 502 in 2 of 10 tries. gic now takes a thread's
  start line from its first comment: that read takes 3.1 s instead of
  8.9 s, at the same cost. `start_line` in `pr threads` is now the
  start in the current diff, and `null` for a comment on one line
  (it was equal to `line` before). GitHub's thread value kept the start
  from before the lines moved.
- A new conflict now tints the PR's row and the PR view's Base line
  (NEX-412). GitHub answers `mergeable: UNKNOWN` while it checks a
  moved base, so a new conflict read MERGEABLE, UNKNOWN, CONFLICTING,
  and neither step counted. A view now compares with the last known
  answer for the same head; a push starts fresh.
- `gic pr status --sync` reads the PR's file list when the TUI stored a
  base drift read without it (NEX-417). Before, the stored read counted
  as fresh, and the record said `prs_touching: null` for up to 10
  minutes. A fresh drift read is kept: only the file list is read.
- The PR view's base drift read waits while a rate limit that another
  gic stored holds the account, as the diff read ahead does (NEX-417).
- The PR view tints the Journey line when GitHub takes the PR out of
  the merge queue and it stays out (NEX-417). The line says `left the
  queue … (reason)` in warn, but it had no tint when the PR became ready
  to merge again.
- `gic ci <PR> --needs-look` and the MCP tool `ci_checks` print at most
  20 running checks and at most 48 KiB of checks, and count the rest in
  `meta.left_out` (NEX-416). While a large PR's CI ran, every running
  check was printed: 400 were 171,754 bytes, and the MCP tool was
  refused for its size; 300 cancelled checks were about 131 KB.
- `gic ci --json` and the MCP tool `ci` keep the board under 48 KiB
  (NEX-416): past that size each PR lists 5 checks, then the last PRs
  are counted in `meta.mine_left_out` (`gic pr list --mine` lists
  them). 20 red PRs were 82 KB, over an
  MCP result's 64 KiB. The human board says `and N more: gic ci <PR>`
  when a PR has more checks than it lists; it dropped them with no sign.
- Without a token, a read whose last account's cache is gone, or is
  from another gic version, now says the token is missing (auth, exit 3)
  with the `gh auth login` hint, as a read with no account does
  (NEX-398). Before, it said to run again with `--sync`, which failed
  too. The check asks for the token a sync would use.
- The header's "reading the jobs of Tests" and "reading merged PRs of
  the last …" notes go when the read fails too, not only when it
  answers (NEX-391).
- Counts of one take the singular: "1 touches your files" on the Base
  line and in the `B` list, and in the CLI's footers "1 PR waits on
  you", "1 group", "1 open PR not known", "1 replaced run not counted"
  and "1 workflow waits for approval" (NEX-394).
- `--help` of `pr threads --after` says it lists the threads with a
  comment since the cursor, as the command does; `search --limit` says
  "up to 200" (NEX-398).
- The Journey line of an open PR that GitHub took out of the merge
  queue no longer says `queued` and `in queue` (NEX-411): it says `left
  the queue 5m ago (reason)` in warn, and its track has no queue mark.
- An unavailable PR no longer blocks automatic preview reads for nearby
  rows (NEX-400). A missing PR, one the host refuses with HTTP 4xx, or
  one its organization keeps from the token (SAML SSO, OAuth app
  restrictions) is read once and not again while the view wants it; it
  was read once a minute. A denied PR in a batch of stored PRs fails
  only its own row: the batch reads the others. A PR whose read failed
  with another host error (an unexpected answer, a stopped query) is
  read again after 1, then 5, then 30 minutes. Account changes discard
  old wanted rows, and prefetch rate limits are stored for other
  processes. A refused token, rate limits, network, server and cache
  failures still pause the queue. The checks view's 80x24 footer shows
  `/ filter`. The skill says that `base_state: green` can also mean the
  base fixed it after the PR branched.
- Base drift is read only by `pr status --sync` and the TUI's PR view
  (NEX-410). `:next`'s sync, `gic next --sync`, `gic ci --sync`, review
  writes and `ci rerun` read it no more: a `:next` refresh cost up to
  600 GraphQL points and 60 REST calls. `pr status --sync` reads it
  again only after 10 minutes, not while a rate limit holds the
  account, and stores a limit it meets. It reads the PR's whole file
  list as the PR view does, so a PR with more than 100 files no longer
  shows nearly every merged PR as `may_touch`. `touching` and
  `may_touch` list at most 20 each; `prs_touching` and the new
  `may_touch_total` count them all (`null` when the PR's own files are
  not read). A failed read of the merged PRs is `prs_error`
  ("PRs: last read failed" in the TUI), not a failed read of the
  commits; an old head's failure no longer shows after a push or holds
  the new head's read.
- Refreshing a large diff takes less work. Syntax colours follow their
  files when the file order changes.
- Automatic selected-preview refresh failures now show a pinned warning.
  Stored data and its age stay visible. A cache reread cannot hide a host
  failure; successful refreshes clear the warning.
- A slow CI-board or landing-run cache read no longer holds other session
  commands. New requests replace waiting reads. Old-account results and
  CI-board results for an old scope are discarded.
- Cached Activity and Landed PR previews refresh after 30 seconds even
  when the PR timestamp, head and CI state stay the same. A changed failed
  check now appears without leaving and reopening the preview.
- The x-ray reads a PR's commits again when the PR's base changes, not
  only its head (NEX-382). After a retarget with no push, the open tree
  kept the old list (j178/prek#3014: 11 commits, one of them no longer
  in the PR) and showed it as fresh as the PR's detail, with no
  warning. The detail now reads the base commit (`baseRefOid`, schema
  step 70). A new base read by a detail, opening the x-ray, and a
  commit step read the commits again. Until the new list comes, the
  tree says "commits read 2h ago · for an older base" and takes the
  list's age. A list read after the detail names the newer base: it is
  not read again. `gic xray pr` says `commits_current: false` for such a
  list, and its `gone` and `old_list` records follow the base too.
- With no cache and no token, `gic next` and other reads exit 3 with
  the auth error and its `gh auth login` hint, as `gic doctor` does.
  Before, they said "no local cache" and suggested `--sync`, which
  failed too. Each command's help now gives its own `--limit` and
  `--after` (NEX-398).
- A landing's runs no longer leave "reading the jobs of Tests" in the
  header after the failed job's log opens: the note ends when the read
  it waited for comes (NEX-391).
- Prefetch cache lookups no longer hold command handling while the cache
  reader is busy. A changed selection drops a waiting lookup. Host reads
  start only after the session checks the current account and limits.
- Selected PR previews refresh after 30 seconds even when the PR's head,
  timestamp and overall CI state stay the same. Nearby rows keep their
  change-based reads. Refreshes respect focus, rate holds, the budget
  reserve and the hourly cap. A failed read keeps the stored detail.
- A stored account rate limit also holds never-visited sections and first-run
  warming. Opening a new section cannot bypass another session's wait.
- The header names a key group only over a column that holds keys:
  `:search` no longer shows ACT, VIEW and GO TO over empty columns.
  The PR view says "1 open PR on main changes the same files"
  (NEX-394).
- The PR view's Life line no longer takes the author's own review as
  the first review (NEX-383). A reply in a review thread is a review by
  its writer, so on rust-lang/rust#163731 the line said "first review"
  almost 10 days early. The first review is now the first review by a
  person who is not the author. A bot's earlier review is a note:
  `first review after 2d (bot after 9h)`. With only a bot's review it
  says `no review by a person yet`, and a merged PR `✓ merged after 3d
  with no review by a person` (NEX-393); when the 50 reviews read hold no
  person's review, it says the first review is not known. A deleted
  author (`ghost`) excludes no review: every deleted account has that
  login.
- A search result whose rows do not reach the host's count stays
  incomplete. A terminal cursor alone no longer lets it remove missing
  cached members. Explicit access-error paths account for hidden rows.
- X-ray no longer keeps commits that left a PR when its base changed
  under the same head (NEX-239): a retarget, or a lower stack layer
  merged into the base, makes GitHub's list shorter. A shorter list for
  the same head and the same base is still refused as an old copy.
- Landed keeps a stored PR number on force-push rows. The force-push
  warning and Direct filter keep their existing meaning.
- Missing PR previews name the global `:sync` command, which works in
  Search and every other view with a preview.
- Landed: a landing that gic maps after the first sync (its event came
  with the older events) now goes on the stored main chain. Before, the
  chain of a busy repo reached back only as far as the first sync's
  events (oven-sh/bun: 1 of 7 days), and the Health tab showed those
  landings as not known (NEX-379).
- Commit search keeps unknown PR links separate from confirmed no PR.
  JSON adds `pr_known` and keeps the existing `pr` field.
- Missing cache reads keep a failed preview fetch's error visible.
  Manual feed sync permits one retry after reading the cache again.
- Back keeps the preview scroll for the same item. Selecting a different
  item still starts at the top.
- Preview refresh warnings stay visible while the content scrolls.
  Shared preview text reports omitted checks, lines and folded content
  without promising unavailable `C` or Enter actions.
- CI-board branch and commit-search previews refresh after new rows
  arrive. Failed preview refreshes keep the last successful content,
  with its age and an error. Commit previews name the push tip when
  their CI facts come from that tip.
- Activity and Landed refresh the selected preview from the cache after
  feed updates. Commit previews show failed external checks, sync
  failures and data age even with no workflow runs. Older-run counts
  no longer offer an unavailable `C` action.
- `gic doctor --verify` no longer counts drift for a landed commit
  whose stored PR is right (NEX-368, #519). It links each sampled
  commit as the sync does: a PR merged into the branch whose merge
  commit it is, then GitHub's association for the rest. GitHub can
  associate no PR with a squash merge commit, even hours after the
  merge; `verify` then said "pushed directly". A wrong stored link
  still counts as drift. `--verify` also reads, per repo in the landed
  sample, the PRs merged since its oldest sampled landing (1 point per
  50 PRs).
- Activity's commit preview shows stored commit headlines and runs even
  without a stored landing. Missing data is marked unknown. The event
  stays visible, with a link hint to open it on GitHub.
- A busy repo's push PRs no longer make every world sync take minutes
  (NEX-358). Each repo's push PR read stops starting queries after
  10 s of a sync, newest pushes first; the rest wait for the next sync
  and show their PR as not known until then. A query that GitHub stops
  as too slow is not sent again: that repo's later queries ask for half
  as many pushes. On oven-sh/bun, 100 pushes took 51 to 72 s in every
  sync, with two timeouts each time.
- `:next` no longer sends its searches again while a stored rate limit
  holds (NEX-350). `r`, a stale view and the alert round ask the host
  for nothing, also when another gic stored the limit. The view says
  why and syncs when the limit ends. `gic next --sync` and `gic pr list
  --sync` exit 5 before they ask the host. A rate limit that `:next`'s
  details meet is now stored for every process too.
- A push to a stacked branch links its own PR in Activity (NEX-319).
  GitHub gives a commit on the default branch only the PR that brought
  it there, so pushes to a stack's upper branches showed no PR (7 of 8
  force pushes on cli/cli on 6 Nov). When the pushed commit gives no
  PR from its branch, gic reads the branch's PRs and links the one
  that GitHub records with the pushed commit as a head: its head, or
  a force push to or from it. A reused branch name, two such PRs, or a
  branch with more than 10 PRs link none. Pushes stored with no PR are
  read again once.
- An empty Activity or Landed says how many repos wait to be read and
  what gic reads first; it named only sections and `:next` as sources
  (NEX-337). A `--repo` that gic does not read says so and how to add
  it to `[changes] repos`, and shows no `reading history: 0 of 0 repos`
  and no heatmap or hour bar of hours never read.
- Landed names a failure older than the runs list's reach (NEX-356):
  a failing push workflow, such as `CI: 1 failed`, from GitHub's
  rollup, where the row named nothing (astral-sh/uv: about 195 rows in
  30 days). Names stored before are read again once.
- A main red only through another check (Buildkite, CodSpeed) says
  since when (NEX-356): the `:ci` board, the badge and landed's red
  line take a red streak from GitHub's stored rollups, as they do for
  Actions workflows. It was "red since: not known".
- The preview of a commit inside a push shows its tip's runs and CI,
  as its row does (NEX-356). It showed the commit's own: none.
- A commit GitHub does not find is no longer asked for in every sync
  (NEX-356). It stays "not known" and is asked again after a quarter
  of its age, at least 15 minutes.
- The freshness words no longer contradict each other (NEX-338, GitHub
  #484). Data under a minute old is never STALE: the header said
  "STALE · data from just now". Activity and Landed count STALE from the
  end of the last world sync, as the PR list counts from the end of its
  sync: a healthy sync of many repos takes longer than the 15-second
  poll, and Landed said STALE for minutes while the sync ran well.
- A quiet world sync is faster (NEX-338): the Actions runs list asks
  GitHub to leave out each run's PRs, which gic does not use. A
  conditional read of 100 runs took 2.1 to 2.9 s even when GitHub
  answered "not modified"; this saves about 0.55 s per repo with
  Actions. The debug log names each repo's reads and their times.
- A feed that comes back after you left it reads the saved "since you
  looked" marks again (NEX-354). It kept the marks of its first open:
  events you saw showed as new again, and a repo marked later showed
  nothing new. The same holds for the PR view brought back with `-` or
  `]`: it marks from the visit its leave kept. `A` on the open feed and
  Back keep the marks, as before.
- Landed counts every check, as GitHub does (NEX-333, GitHub #483). A
  landing's CI came from the Actions push and merge-queue runs only, so
  a failing Buildkite status (oven-sh/bun) or CodSpeed check
  (astral-sh/ruff) showed "passing". The landed sync now reads GitHub's
  rollup of all checks and commit statuses: a failing one makes the
  landing failing and the row names it (`buildkite/bun: 1 failed`), in
  Landed, its preview, the red banner, `:ci`, the badge and alerts. `C`
  shows `OTHER CHECKS` above the runs. A landing whose rollup is not
  read yet says "not known", never "passing". JSON: `failed_checks` on
  `landed` and `branch` records.
- The first world sync of a new cache no longer stops with "mark
  world: FOREIGN KEY constraint failed" (NEX-353). The daily prune ran
  between the lookup of a `[changes] repos` entry and its world mark,
  and took the new repo row. Now the lookup stores the repo already in
  my world. A stopped world sync also leaves the feeds as soon as a
  repo's events are read after it, by the next sync or by another
  process, not only when a whole sync of this process ends.
- Activity keeps "new since you looked" per repo (NEX-336). Leaving a
  feed moved one mark for the whole account, so a feed with `--repo`,
  `--actor`, `--type` or under a scope cleared the new events of every
  other repo. Now leaving moves the mark only for the repos the feed
  showed, and never past an event it hid by `--actor`, `--type` or
  `/`. `--since last` reads from the oldest mark of the repos it
  covers. The old mark stays as the mark of each repo until that repo
  gets its own.
- Landed says the true CI in three common cases (NEX-335). A re-run
  that passed after a failed attempt said plain "passing": gic now reads
  the earlier attempt once and says "passed on retry", and a red line
  says "passed on retry at" such a commit, never "green again". A
  commit inside a push said "not known · CI history may have expired":
  GitHub runs push workflows only on the push's tip, so it now shows the
  tip's CI and says `CI ran on the push's tip`. A helper workflow
  cancelled before it started (a newer push) made a passing landing
  "cancelled": gic now reads a cancelled run's job count once and, as
  GitHub's rollup does, leaves out a run with no job; a cancelled
  landing names its cancelled workflows. `C` opens the runs of any
  landing that did not pass. JSON: `ci_on`, `cancelled` and a red
  entry's `green_on_retry` are new.
- A cut version row in the x-ray ends with `⋯`, never a `·` with
  nothing after it (NEX-349).
- Landed links a stacked PR to its landing (NEX-334). A stacked PR
  merges with the layer below as its base, so its landing showed as a
  direct push with no PR, in the Direct tab. gic now also links the PR
  whose merge commit is the landed commit. The upgrade maps stored
  landings with no PR again at the next sync.
- `:next` (NEX-342): the header counts each PR not known once, says what
  is not known (`1 not known (merge, CI or review)`) and `· r syncs`
  when a sync reads it. It added three counts, so one PR could count
  twice. `gic next` says the same count, and its `meta.unknown` has a
  new `prs` field.
- A PR leaves `:next` once you review it (NEX-342): your review, stored
  by the read after it, answers the request the last search saw. It
  stayed "review requested" until the next sync of the search; a search
  that still returns it brings it back.
- `:next` gives WHY IT IS HERE the title's cells over 40 also under 120
  columns (NEX-342): with the preview on, a screen of 200 columns cut
  the reasons at 22 cells beside blank titles.
- `:next` says `1 more waits on you outside scope`, and an empty queue
  held by a rate limit says how long to wait, not `r syncs them`
  (NEX-342). A compare's wrapped title no longer starts at the screen's
  edge.
- SINCE YOUR REVIEW counts a reply by another person in a thread you
  started since your review (NEX-315). Before, your new thread hid it.
- A `[changes] repos` entry that GitHub did not find says so in later
  runs too, with when gic looked (NEX-312). Only the run that synced
  knew it; a later run said "has not synced yet: run again with
  --sync", which was untrue. The cache now keeps the answer until a
  sync finds the repo or the config drops it, and a repo stored since
  no longer counts as not found.
- `gic mcp`: an auth error without gh on gic's PATH names the client's
  short PATH first, then "if gh is not installed, install it"
  (NEX-312). It said to install gh first, which is wrong for most
  desktop clients.
- The "not in your repos" note of `activity` and `landed` names all of
  my world, as `gic --help` does: also the repos of the PRs in `gic
  next`'s searches (NEX-312).
- An author GitHub gave no account for shows as `(unknown)` in every
  view and in the CLI's text, as in the PR list (NEX-311). Overlap, the
  x-ray and `gic xray` said `ghost`, which is also GitHub's real user
  for a deleted account. `gic pr show` and `gic pr threads` said
  `deleted account`, `gic activity` said `-`, other views said `unknown
  author` or `?`, and landed's details, the CI board and the search
  preview left the author out. The x-ray no longer merges reviews with no account into the real
  `ghost` user's, which could show the wrong review state.
- `repo:org/api` in `/`, in `:search` and from the `f` picker or
  `@repo` no longer keeps `org/api-gateway` too: a full `owner/name`
  and `org:` match the whole name, and the picker counts only that
  repo's or org's rows. `repo:api` and `repo:org/` still match a part
  of a name (NEX-269).
- The preview names a PR's failing and running checks for as long as
  its CI state holds. Each sync moved the row's CI time, also when
  nothing changed, so 30 s after a prefetch the pane showed only
  "✗ failing" again, and the prefetch never read the checks back:
  finished checks do not change a PR's `updatedAt`. A detail now keeps
  the CI state its checks came with, the pane names them while the row
  shows that state, and prefetch reads a detail again when the state or
  the head changed.
- A PR that is not in the local cache yet is still `not_found` (4), but
  the hint now says to run the command again with `--sync` (`gic sync`
  first for `search` and `pr overlap`), not to check the repository and
  number (NEX-224). `gic ci <PR>` names
  `:ci <PR>` in the TUI and `gic ci failures <PR>` in a shell.
- First-run polish (NEX-224). The human output of `gic activity` and
  `gic landed` gives an event's age, the `--type` word (`merge`, not
  `pr_merge`), the branch name without `refs/heads/`, whole words for
  counts (`1 repo`, `1 commit`), and names what it counts (`2 events`,
  `3 landed commits`); the agent cursor shows only when more rows
  match. The JSON does not change. With no gh on `PATH`, the auth hint
  says to install gh first. `gic doctor --verify` with no cache to
  compare warns that nothing was verified (check `verify`). A config
  error found after parsing names its line, and every such error shows.
  The TUI header keeps the age at 40 columns, also after an account
  switch, and says `not synced yet` during a first sync, not
  "no data yet" above rows.
- The CI board names a cancelled check under a PR and in its pane, as
  the PR view does (NEX-308). GitHub's rollup can count a cancelled
  check as failing: the board showed the PR failing, named no check,
  and said its last read showed "none failing". The board now lists the
  checks that need a look (failing, running, not known, cancelled),
  worst first, at most five, as before.
- Activity: Enter on a push or force push whose commit no cached PR
  holds opens the cached PR of its branch in the same repo, when exactly
  one PR was open on that branch at the push (NEX-281). Before, a force
  push said "this event's PR is not known". The default branch and
  landings never link this way. With no such PR, Enter is not offered.
- In one column, the PR view gives a cancelled check a row, as two
  columns do, and the preview names it with the other checks that need
  a look (NEX-303). GitHub's rollup can count a cancelled check as
  failing: `CI ✗ failing` showed with no check that said why. One
  column also shows at most 12 check rows now, as two columns do; the
  rest say `+N more · C lists all`.
- `gic activity --repo R` and `gic landed --repo R` say when R is not
  in my world (NEX-224). Before, they gave 0 rows and said "history not
  complete yet · not all repos synced yet", which was not true. Now the
  `meta` record has `repo_in_world` (`false`: gic reads no data for R;
  `null` without `--repo`), and the human output says how to add R to
  `[changes] repos` in the config file. A repo already in `[changes]
  repos` counts as in my world before its first sync: the output says
  to run with `--sync`, or that GitHub did not find it. A `--repo` that is not
  `owner/name` (`--repo cli`) is a usage error (exit 2) in the shell and
  in the TUI's `:` bar, also for `sync --full --repo`.
- Help text no longer names issue or ADR numbers, such as "(NEX-92)" in
  `gic sync --help` (NEX-224). A test reads every help page of the shell
  and the `:` bar.
- The PR list no longer shows a change mark (`✦`) of one account in
  another account on the same host. A mark on a row that the filter or
  Ctrl-D hides no longer keeps the rows in place or the "N updated"
  chip on screen; the row shows its mark when it shows again (NEX-279).
- A sync no longer stalls behind the screen's reads (#416). After each
  section sync gic empties the cache's write-ahead log, which waits for
  the read that is running. The lock it waited on let the next read in
  first, so while reads came one after another (scrolling, the preview
  pane), the sync, and every cache write queued behind it, waited for
  seconds: 4 to 8 s median and 25 to 36 s at p95 in a benchmark of 200
  and 1,000 PR sections. The lock is now first come, first served: the
  wait is the running read, under 2 ms at p95, and a section sync takes
  as long as with no reader. Reads take as long as before.
- Activity's sync state stays with the newest read (#417). With two gic
  windows on one account, a manual sync in one can finish before an
  older sync in the other; the older one then replaced the newer ETag,
  newest event, history start and cursor, and an older failure marked
  a newer good read as failed. A late sync now adds only the events it
  saw first; it stores its data after a newer failure but keeps that
  error; a late failure changes nothing. A backward clock step still
  makes the sync that runs now the newest, as for sections. A sync that
  stops at the stored history no longer undoes older history read while
  it ran.
- A job's log never shows its first bytes as its end (#415). gic took
  the storage's word that a range read sent the bytes it asked for, so
  storage that sent the head again showed it as the tail, hiding the
  final failure lines. A part is now believed only when its
  `Content-Range` (RFC 9110) says it starts where it was asked, holds
  exactly the bytes sent and ends inside the log; a log that changes
  between its two reads, or a part that does not say where it is, is an
  error. A short part of a small log is read again, and an empty log
  (416, `bytes */0`) reads as empty.
- Landed names the right release on a repo that cuts each release on
  its own line and merges it back, as one private repo does (founder report
  2026-11-06). Such a release is its own merge base with the branch, off
  the first-parent chain, and gic stored it as holding no commit: rows
  showed "unreleased", and from the moment one release was placed on
  the chain, all 1,030 rows in reach named that newest release (988
  wrongly). A release whose merge base is off the chain is now placed
  from its own newest 100 ancestors (1 point, about 5.5 KB) and kept
  only when one compare proves it holds no newer chain commit; else it
  stays not known. One sync
  places at most 20, newest first, and the upgrade places the stored
  ones again. Each merge base is read from page 2 of GitHub's compare,
  which lists no files: 11 to 14 KB, where page 1 took up to 1 MB.
- Back to the checks, an x-ray or a compare keeps the PR fresh. Before,
  Back from the PR view to the checks stopped the 15 s refresh, so
  running checks did not change until `r`. Back to an x-ray also lost
  its head follow-up, so a force push did not show.
- Back out of a PR opened from the path view keeps the PR under the path
  view fresh: its diff, its x-ray or the PR view. Before, Back to the
  path view stopped all refresh, and it stayed stopped back in the diff,
  the x-ray or the PR view. Through an x-ray, its head follow-up comes
  back too.
- Back to the path view reads it again as stored. Before, a PR that the
  view above stored as merged stayed in the path view as open until
  `r`. Back to a compare reads nothing: its count goes on, and the
  "budget reached" note stays.
- Two gic windows on one account no longer lose each other's local
  state. A read, change and write of a state file (seen hunks, snoozes,
  view choices, command history, "since I last looked") or of the config
  holds a lock on a `.lock` file beside it. Each change keeps the other
  window's keys; two windows on one PR keep both's seen hunks. A change
  never writes over a file it could not read: a file that does not
  parse is kept as `<file>.bad-<time>`. Each write uses a temporary file
  of its own and flushes it to the disk before the rename, so a crash
  leaves the old file or the new one, never an empty one. One rule
  names every state file: a host can never put `:`, `/` or `..` into
  the path.
- Landed shows each PR's size (founder report 2026-11-05). Before, the
  SIZE column said `?` for almost every row: it took the size only from
  the PR list's cache, which holds the PRs of your sections, not the
  PRs that others merged. The landed sync now reads each merged PR's
  size once, after the landings (1 point per 50 PRs). Rows stored before
  get their size over the next syncs, at most 100 PRs per repo each.
  `?` stays only until that read is done, or when GitHub gives no size.
- Activity shows each PR's size (founder report 2026-11-06). Before, the
  SIZE column said `?`, and the detail "PR size not known", for most
  rows: as Landed, it took sizes only from the PR list's cache. A merge
  now shows its merged PR's size from the landed sync. For each push to
  a branch, the events sync reads the PR from that branch, with its head
  and size, after every repo has its new events. A push shows the PR's
  size at its own head. When gic read the PR only at a later head, SIZE
  shows that size muted and the detail says `PR later +12 −3`. Landed
  and Activity also show sizes as soon as a repo's sync stores them.
  Before, a sync that stored only sizes told the views at its end, after
  every repo. GitHub cost per repo: 1 point per 50 new pushes to a
  branch (at most 100 each sync). Pushes read with no PR are read again
  together once an hour while they are younger than a day (1 point per
  50), and once more when a PR on their branch is first found. A push
  whose read fails alone is tried again after 1 hour, then after
  6 hours, then not again, until a PR on its branch is first found. A
  push held up by GitHub (down, slow, or another push's failure) is
  tried again after an hour, with no count against it; a GitHub outage
  ends the sync's push reads at once. A repo with none of these costs
  nothing.
- Below 100 columns the file tree in place of the diff takes the keys
  (NEX-298). `j` and `k` scrolled a diff you could not see.
- Replacing a version diff stops its obsolete syntax-colour work between
  lines. Plain diff rows still arrive before colours.
- Preview navigation no longer waits for an earlier preview or a routine
  refresh-schedule read. New selections replace pending preview work.
- Bound MCP to eight active tool calls and reject excess work without a
  queue. Cancelled reads release their slots; admitted writes keep running.
- Fix false cache-drift warnings when a PR changes its native stack.
- The header, the palette and `?` no longer offer keys that cannot act
  now (NEX-280): Enter and `j` `k` on a list with no row or before the
  checks load, `c` with no other version, `R` when every job of the
  workflow passed, `}` `{` and `f` in a diff of one file, `enter log` on a
  commit status, Enter on a commit or event whose PR is not known, and
  `o` on a deleted branch. Pressed anyway, a key still says why. A key
  that only the row under the cursor cannot use keeps its place in the
  header, blank, so no key moves as the cursor moves. The
  activity SIZE column says `?` for an event whose PR is not known; it
  said `-` ("no PR"), which gic cannot know there.
- Words and marks from the design audit (NEX-285). The `?` legend
  names the marks the diff's files pane draws: `V` for viewed on
  GitHub, a `V` in the warning colour for changed since, and `↻` for
  the last commit in the Life line. The path view says merged PRs' CI
  in gic's words (`CI failing`, not `CI fail`). The diff header keeps
  a short seen count (`0/3 seen`) when it is narrow, and never ends in
  a bare ` · `. A running check shows its time up to the last read in
  TIME. The preview says `not known` and heads its text `DESCRIPTION`;
  the Merge line puts why it is not known in brackets.
- The header of activity, `:next` and the CI board now offers `/
  filter`, as the list and landed do (NEX-278).
- A narrow header with no data age no longer says "no data" above rows
  from the cache (NEX-278). It says only "updating", "connecting" or
  "✗ failed"; with no read running, why there is no age.
- Moving between views keeps your place (NEX-278). `A`, `L`, `:next`,
  `:ci` and the other top-level views open as you left them: the row,
  the tab and the filter. Right after one, `-` brings back the views it
  replaced, such as a PR and its diff. `-` after Esc goes forward
  again, so `-` `-` always switches between the last two views. A diff
  opened from the list keeps its PR fresh when `-` brings it back.
- A first sync no longer marks every row as updated or shuffles the
  list (NEX-278). Its pages, and the reads of `:next` and the CI board
  before their searches synced once, are one first load: no marks, and
  the list keeps its own order. The CI board no longer marks a repo as
  newly red when it reads that repo for the first time.
- The diff's wrap choice (`w`) now holds for the next diff you open,
  not only after a restart (review of #368, NEX-258).
- A diff with a very long line opens about 9 ms sooner: its hunks'
  seen hashes are made with the rows, off the UI loop (NEX-275).
- Activity shows only the repos in your world now (NEX-272). A repo
  that left it (no PR in your sections for 14 days) kept showing its
  stored events, while the header's sync state no longer covered it.
- The `f` value picker of activity, landed, `:next` and `:ci` reopens on
  the value chosen before, also when the view opens again; before, a
  new view started on the first value (NEX-270).
- Navigation keeps your place (NEX-257):
  - A fresh copy of a diff keeps the line on top. Before, the view
    jumped to the file's header.
  - When the chosen PR leaves `:next`, the `:ci` board or overlap, the
    cursor stays in its place.
  - Tab to another section of the PR list or of `:next` and back comes
    back to the PR chosen there.
- Back from a search hit, `j` moves through the results again; before,
  it was typed into the query (NEX-257).
- `-` `-` switches between the last two views, as documented; deep in
  the stack it went back twice (NEX-257).
- The x-ray's `c` picker no longer offers keys that do nothing under it.
  The x-ray and the version compare page with PgDn, PgUp and Space
  (NEX-257).
- On the `:ci` board, PgDn then PgUp comes back to the row you started
  from at every height. A page that ended on a heading went on past it,
  and PgUp then stopped one PR short (NEX-264).
- Landed's header counts failed CI over the whole window (NEX-266). It
  counted only the rows loaded (at most 500 at open), so a busy window
  showed too few failures next to its full commit count.
- The checkout runner lets Cargo build and launch the binary. It works
  after `mbx` collects a managed target and respects configured output
  paths. `mbx` remains optional.
- A feed update keeps the pending section timer, so data stored by another
  instance reaches the list before its next host fetch.
- MCP commands use less stack space when they read the host or cache,
  to fit the Windows main thread stack in debug builds.
- Filter completion omits labels with pipes or double quotes, as the `f`
  picker does. Accepting these labels could change the query's meaning.
- Enter keeps an invalid list filter open, with its error visible, so it
  can be corrected. This applies to the PR list and all four feeds.
- The CI board's `f` picker stays available when a filter hides every row,
  as in the other lists. Landed details keep failed workflow names when
  the cache has no streak history for the commit.
- Activity, Landed and open PR details check for updates every 15 seconds
  while focused, also without key presses. The PR list and `:next` keep
  their 30-second schedule. Old feed data
  refreshes on return. New Activity events show before the rest of the
  sync ends, and the cursor stays on the same event when new rows arrive.
  Failed pages keep known events and the last good sync time. Open cache
  searches also include commits as event updates arrive.
- Small truths (NEX-244). `o` on a push in `:activity` opens the change
  from its old head to its new one (`compare/a..b`). Three dots diffed
  from the merge base: after a force push they showed the base's work
  as the push's. A binary file in the x-ray tree's commit files says
  "no count from GitHub", never "+0 −0", and stored rows upgrade the
  same way (since NEX-247 also a rename or a copy GitHub sends no patch
  for: a renamed binary that changed reads the same).
  "Versions compared" says "not UTF-8 text" for a file in another
  encoding: GitHub sends its text changed, so its lines were counted
  wrong.
- The event store no longer says its history is whole from before the
  90-day retention (NEX-233): the prune moves `complete_since_ms` up to
  the limit with the events it removes.
- `:next` no longer claims 0 PRs while a built-in search never synced
  (NEX-231): the count reads `?`, and the view says how many searches
  were not read yet instead of "Nothing waits on you". The activity and
  landed feeds say "Nothing stored for this window yet" while repos are
  not synced or failed, not "Nothing happened".
- The PR view says "checking for workflows that wait for approval"
  only while its read runs (NEX-231). After the PR's read failed it
  says they were not read, and why.
- The diff's folded thread row cleans and measures only the part of its
  first comment line that it shows (NEX-231, as NEX-146): a 4 MiB line
  took 35 ms a frame.
- The PR tree (`:xray pr`, NEX-228) says "updating" only while its own
  PR's commits are read; a read of another PR's commits left it on
  "updating" for good. Before the PR's detail is read it says "threads
  not read", never "0 threads, 0 open", and has no age; with the
  detail, its age is the detail's (or the older of the two when the
  commits are for another head). A path beyond GitHub's 3,000-file cut
  says "not in the first N files", not "not changed in this commit".
  Enter on a file says the PR's diff opens, and a file a later commit
  undid says "the file is not in the PR's diff". Leaving the tree drops
  its queued file reads; long comment lines no longer cost a frame.
- A `gic mcp` result over the size limit is refused with a way to ask
  for less that names only the called tool's own arguments (NEX-228).
- `gic ci rerun --confirm` exits 5 or 3 when a rate limit or a refused
  token stopped the re-runs, as `sync` does, not 1 (NEX-230).
- The rate-limit hint no longer says that gic retries on its own: only
  the TUI does; a command stops (NEX-230).
- Opening the cache no longer takes the planner statistics again on
  every start after a big table grew two to ten times, or after PRs
  came and went while one stayed open (NEX-229). Each TUI start, CLI
  command and MCP call wrote to the cache and paid about 8 ms at 6,000
  PRs. Now one open analyzes the grown table, and the next opens write
  nothing. A table that grows a little each day is analyzed too, once
  it took in more rows than its statistics count. A fetch of the diff
  ahead no longer waits for a stored rate limit from before a backward
  clock step.
- More failures reach the log as well as the screen (NEX-212): cache
  reads for the PR lookup, the section, the activity and landed feeds,
  the stored diff, the tree and viewed marks; a write's preparation; a
  re-run's PR read; a failed connect; a sync that could not be stored;
  a failed resync. A failed read after a PR's detail, which skips the
  quick retry of a merge state GitHub still computes, was silent
  before. A worker task that panics is logged in fixed words, and a
  stored row gic cannot read is named by its part, so neither can bring
  host text into the log.
- `gic mcp` no longer reports a sent write as "too large" (NEX-210).
  A body under GitHub's 65,536 characters could exceed the 64 KB tool
  result; the write went out, the tool said it failed, and an agent that
  tried again sent it twice. `pr_write_plan` and `pr_write_send` now
  refuse such a body before they read or send anything, and a send's
  result always comes whole. A session whose first message is not
  `initialize` no longer writes that message to the log. rmcp is now
  3.7.0: an input line over 16 MiB is dropped instead of held.
- Authentication errors for GHE.com tenancies recommend `GH_TOKEN`,
  matching the token resolver (NEX-209).
- A clipboard helper that does not read input is stopped at its timeout
  (NEX-209).
- Cache read failures while an open xray tree refreshes reach the view
  and the sanitized log instead of stopping the refresh silently
  (NEX-209).
- MCP client text in cancellation notifications and refused tool names
  stays out of logs (NEX-209).
- The dry run of `pr reply`, `pr resolve` and `pr unresolve` names the
  thread's file and line ("thread at src/lib.rs:9"), as the TUI's
  dialog does (NEX-203). Before, it named only the PR.
- A PR body that starts with its own "Description" heading shows the word
  once, under the view's label (NEX-194).
- A PR that leaves the list while its view is open is reported after
  Back ("… is no longer in this list"), not dropped (NEX-202).
- After a write in the TUI (NEX-200), the list shows the PR as read
  again at once (closed, ready, draft), not only after the next sync.
  Each detail read of the open PR does the same. A thread you chose
  (`n`, `p`, the outline or a thread write) stays chosen when a resolve
  or unresolve changes the order; the dialog of a thread write names
  the thread by file and line. Write messages name the PR again ("done:
  comment on org/app#12", not "done: comment on"), and so do the
  failures of writes and re-runs, after the reason.
- `gic ci rerun --confirm` says `sent: false` when no request went out: no
  failed run, or every run held back after a rate limit (NEX-201). The PR
  view says "1 comment", not "1 comments".
- `gic pr unresolve` (and MCP `pr_write_plan` with `unresolve`) works on
  a resolved thread again (NEX-199). It refused every one with "GitHub
  does not let you resolve this thread": GitHub says
  `viewerCanResolve: false` on a resolved thread, and gic read that
  field for both directions. gic now also reads `viewerCanUnresolve`
  and checks the field of the write's own direction. `s` in the PR view
  now keeps the same rule. `gic pr threads` gives `viewer_can_unresolve`
  for each thread.
- GitHub Enterprise Server: sections, `:next` and the PR view load again
  (NEX-193). GitHub Enterprise Server has no native stacks, and it
  refused every list and PR query because they asked for them. gic now
  leaves the stack out of its queries there; the stack of a PR shows as
  unknown. Each week CI checks every query gic sends against the
  schemas of github.com, GHE.com and each supported GitHub Enterprise
  Server.
- `m` and `gic pr merge` refuse a PR in a native stack before the dialog
  (NEX-192). GitHub merges a stack only through its new asynchronous merge
  API and refused gic's merge after you confirmed. Merge it in the browser.
- The PR view's header says how old the summary on screen is while the
  checks and threads load, not "no data yet" (NEX-194).
- `:search` snippets show text, not HTML tags (`<details>`, `<a href=…>`),
  and a term with punctuation such as `release?` still shows where it
  matched (NEX-194).
- Windows (NEX-165): `gic doctor` and `:doctor` show each path with
  `\` only; the part below the home folder read `~/AppData\Local\…`.
  Usage and help say `gic`, not `gic.exe`.
- A rate limit stops the world sync in every gic (NEX-183). Before,
  only the process that met it waited; another gic, or `r` in a feed
  after a section's limit, sent a request GitHub refused again. `r` in
  a feed now syncs at most once per 5 s, as `r` in a list does.
- The list says "connecting" while gic reads the token and the account
  (NEX-182). gh can wait up to a minute for a locked keyring, and the
  list showed no sign of it; it could also say STALE meanwhile.
- `r` in the activity or landed feed reads the host now, also within 5
  minutes of the last world sync (NEX-172). Before, it read only the
  cache, so it looked as if it had synced. A rate limit still holds it.
- `GIC_LOG=info,rmcp::service=debug` no longer writes whole MCP tool
  results (host text) to the log: every rmcp target is turned off
  (NEX-181; off, not capped at `info`, since NEX-209). The `f` facet counts follow a sync while the popup is open.
  The schema and MCP gates refuse a narrowed number range.
- gic no longer waits for ever for `gh auth token` (NEX-148). A gh that
  waits on a locked keyring is stopped after 65 s, and when gic exits;
  `watch pr --timeout` covers connecting too. A gh failure now says
  that a locked keyring may be the cause: gh reports one as "not logged
  in".
- A long line no longer slows the log and diff views (NEX-146). A 4 MiB
  log line that starts with `✓` took 19 ms per key, over the 16 ms
  budget: any char outside ASCII made the view measure the whole line.
  Now both views measure only what the screen shows, in any script. The
  diff's file picker builds only the rows it shows.
- A draft PR no longer counts as ready to merge (NEX-180). GitHub says
  CLEAN or UNSTABLE for a draft that no rule blocks; the merge line now
  says "draft", `pr status` says `blocked` (was `ready`), `:next` lists
  such drafts of mine as blocked, and `m` and `gic pr merge` refuse
  them. Auto-merge is
  offered only when gic sees every requirement it can know, so a review
  it cannot see no longer makes "merges when its checks pass" untrue.
  `gic pr merge --confirm` no longer waits 15 s after the merge: a
  merged PR's merge state stays UNKNOWN, and gic no longer reads it
  again and again.
- A busy session no longer loses what a key asked for (NEX-145). While
  a long sync write held the cache, a PR opened then could stay on
  "Loading…", a search on "Searching…", and `r`, a copy or a sort was
  lost. Now gic asks again for the view on top, and sends what the user
  did in order. The cache skips a read whose caller has gone: the last
  search key during a 50-PR sync answers in about 0.26 s, not 0.75 s.
- A search, activity or landed view that replaced another no longer
  shows the late answer to the other view's request, or its error: each
  answer carries its request (NEX-149).
- Leaving a PR drops its queued diff colours, so the next PR's colours
  do not wait behind them or read blobs nobody looks at (NEX-149).
- A section or world sync that takes longer than its claim (about a
  minute for a section) keeps it, so a second gic on the same account
  does not walk it again (NEX-149).
- Activity and landed show each sync of my world, also one with no new
  rows: a repo that starts to fail, a recovery, and a quiet poll's newer
  "synced" time. At its next poll they also show what another gic synced
  on the same cache, and they read again when you come back to them.
  Activity says "not all repos synced yet" while a repo of my world has
  never synced, as landed does; `gic activity` adds `unsynced_repos`
  (NEX-144).
- One PR that an SSO organization hides no longer stops a sync. Its
  waiting-workflow read failed as a refused token: the section showed
  as blocked, and `gic sync` stopped every later section. Now the hidden
  PR keeps its stored state and the rest is read. When a real rate limit
  or a refused token stops `gic sync` after a list synced, that section's record keeps
  `complete` and `total` and says why in `stopped` (NEX-143).
- A review with no decision from GitHub (NEX-168). GitHub sends no
  decision also where a ruleset asks for an approval. Three places still
  read that as "no review required". Now `:next` says "ready to merge"
  for an approved, green PR with no decision, and "changes requested"
  for a change request with no decision; when it cannot tell what
  reviewers said, it counts the PR in `meta.unknown.state_not_known`.
  An approval or a change request with no decision wakes a snoozed PR;
  snoozes taken before this change still hold. The `pr status` record
  says `review: "unknown"` in place of `"none"`, unless the base's rules
  ask for no approval, and has the new fields `approvals` and
  `changes_requested` (`null`: not known).
- Landed CI (NEX-152). GitHub's Actions runs list sometimes answers from
  a copy days or weeks old. gic stored it: a finished run could show as
  running again, or with an old result. Now a finished run changes only
  for a re-run. An answer older than the stored runs changes nothing:
  `:landed` counts the repo as failed to sync, and the next sync reads
  the list again.
- Review state (NEX-151). An approval followed by a comment showed as
  "commented" in the PR view; it now shows as "approved", with the text
  of each approval or change request (up to 5 lines). When GitHub gives
  no review decision, the list and the PR view now show what reviewers
  said: `☑` (ascii `a`) "approved by X", or `✗` for a change request.
  The PR view says "not required" or "no review required" only when it
  read the open PR's base rules and they ask for no approval; else "no
  decision from GitHub". Until the next sync reads it, such a row is
  `?` (unknown).
- Diff colours are easier to read (NEX-155). Code never takes the colours
  of the diff: strings are yellow and comments bright black, not green;
  JSX tags are blue, not red; cyan stays for the hunk header. In the
  colour-blind palette, where blue marks added lines, blue code takes the
  terminal's own colour. A changed
  line shows its line numbers and sign in red or green, so a removed line
  never looks like an unchanged one. Changed words are reversed in the
  line's own red or green. A removed line now pairs with a like added
  line when the blocks differ in size (one line against two), so their
  changed words show. A file has syntax colour on every line or on none:
  until its colour arrives, and when a line is too long to colour, the
  whole file keeps the plain red and green.
- Long ASCII job-log lines render only their visible prefix, so a 4 MiB
  line stays within the frame budget. Stored log text is unchanged.
- A rate limit or refused token during secondary section reads stops
  later requests too, while keeping the successful list and its age.
- Unknown host enum values stay out of logs; warnings still name the
  field whose value was not understood.
- When an SSO organization hides some PRs from the token, a section
  that read every page now drops the PRs that left it. Before, closed
  and merged PRs stayed in it as long as the organization was not
  authorized, and a review asked again never alerted. `:next` and
  `gic next` now mark a PR that the last sync of its search did not see
  (`[not seen 3h]`, `not_seen_since_ms`), as the list does (NEX-140).
- Alerts: a PR that wakes from a snooze no longer alerts as a new
  review request, and a renamed repo no longer makes its PRs alert
  again. Alerts now know a PR by its stable ID (NEX-139).
- A paste in the first 250 ms after start no longer runs as keys
  (NEX-139).
- A crash is logged also after the day's log reached its 64 MB cap
  (NEX-139).
- A write dialog that opens while the help or the `:` bar is open takes
  the keys and pastes; before, they went to the help or the bar below
  it. A long login in the reviewer picker is cut to one row (NEX-138).
- The help, the file picker and the reviewer picker share one popup
  (NEX-135). With it, a paste while the help is open filters the help
  instead of the view below it; a file filter that matches nothing says
  "No file matches."; and the chosen reviewer stays in view when the list
  is longer than the box.
- A key typed right after gic starts, before the terminal answers its
  keyboard question, is no longer lost. Over SSH it was lost every time
  (NEX-114).
- Alerts: a search that is never whole (an SSO org hides some PRs) no
  longer silences review and CI alerts; `r` in `:next` during an alert
  round is no longer lost, and `:next` still reads PR details; a quiet
  repo's first red alerts; a rate-limit hold waits the alert rounds;
  two alerts before one frame both go out (NEX-134).
- Choosing "copy URL / ref" in the `?` help copies, as `y` does; it did
  nothing. A ref inside a longer one (`cli/cli#1234` in
  `cli/cli#12345`) is no longer made a link to the shorter one. A
  clipboard tool that hangs is stopped and reaped (NEX-133).
- The confirmation of a write shows the text it sends, wrapped inside its
  box, and says how many lines it leaves out. A long one-line text no
  longer runs out of the box unsaid or hides the `y send` key; a small
  screen gives up text rows first (NEX-123).
- A PR above the base of its native stack no longer says "no required
  checks": its Merge line and `gic pr status` take the stack base's
  rules, and name each open layer below that holds it back ("layer 1
  below (#14450): conflicts") (NEX-131).
- An older gic left open while a newer one migrates the cache no longer
  rebuilds it back, which deleted every row each time: it stops and says
  why, and `r` rebuilds the cache for it. A PR opened just after another
  gic rebuilt the cache now shows (NEX-129).
- `gic sync` sends nothing while any section holds a rate limit, and the
  TUI list says "rate limited: next sync in …" when another section's
  rate limit holds it (NEX-129).
- `:next` drops a cache read error at the next good read, never shows the
  last account's problems, and its header wraps between parts only
  (NEX-129).
- `gic sync` stops at a rate limit or a refused token instead of calling
  GitHub for every other section and my world, and sends nothing while
  a stored rate limit holds. A rate-limited search now holds every
  section, as the other reads already did (NEX-128).
- `gic ci rerun` and `R` read every page of a run's jobs and a commit's
  runs: a failure on page two no longer reads as "no job of this run
  failed". After a rate limit or a refused token, `--confirm` sends no
  more re-runs (`not_sent`). The plan id covers the failed jobs, the dry
  run names dependent jobs, and writes go at least 1 s apart (NEX-127).
- `:next` and `gic next` say when a merge reason (blocked, in the merge
  queue, ready to merge) rests on facts more than 5 minutes old: a failed
  refresh, or a PR past the 30 details a sync reads. They also show a
  failed read of waiting workflows and a failed search from the cache,
  and `meta.sources` gains `total`, `hidden` and `waiting_error`. A rate
  limit or a refused token stops the detail reads at once; `gic next
  --sync` then fails with it. A cache read error reaches the view
  (NEX-126).
- A gic that opened the cache before another gic rebuilt it for other
  token scopes no longer reads or writes the rebuilt cache. Rows read with
  the old token cannot come back under the new one. The TUI opens the new
  cache by itself; a CLI command fails with a `cache` error (NEX-125).
- A snoozed PR wakes when a waiting workflow changes its CI state, even
  when GitHub's rollup stays successful (NEX-124).
- `next` requires known successful CI and an approved review before it
  lists a PR as ready to merge (NEX-124).
- Invalid Unicode time filters return a usage error instead of a panic
  (NEX-124).
- Partial commit lists keep cached messages. Only a complete list can
  remove commits after a force push (NEX-124).
- Daily cache pruning clears deleted text from the search indexes, as
  manual pruning already did (NEX-124).
- A new cache wrote its first session's syncs up to 5 times slower, and
  slower as it grew: planner statistics taken while the search index was
  nearly empty. A sync that changes 50 PRs in a 10,000-PR cache now
  takes about 90 ms, not 0.5 to 2 s (NEX-32).
- A job's log opens where it says why it failed, also for Rust tests: a
  panic counts as an error. When the only error is the runner's "exit
  code" line, the log opens with that line at the bottom, under the
  output that caused it. An expired log says that GitHub no longer keeps
  it, not "HTTP 410: Server Error" (NEX-31).
- After the clock stepped back more than 15 minutes, a repo rename, a new
  "since your review" result and a re-run's state waited for the clock
  to catch up. They now follow the same clock-step rule (NEX-112).
- After the clock stepped back more than 15 minutes, a failed sync was
  not shown, and a good sync did not clear an old error. Both now follow
  the clock-step rule that fetches already used (NEX-117).
- The last log lines before a normal exit (the TUI's run times) are no
  longer lost at times: gic waits for the log to reach the disk.
- Closed and merged PRs leave big sections of open PRs at once. On busy
  repos most syncs of a big section are incomplete (PRs open and close
  while gic reads the pages), and an incomplete sync removes nothing; gic
  now reads the PRs that sync did not see and removes those that closed.
- The first frame no longer shows an empty list for a moment before the
  cached rows: it waits for them, up to 50 ms, as meant.
- A section removed from the config, or whose query changed, no longer
  keeps its PRs in the cache and its repos in "my world" for ever: the
  daily clean-up forgets it, and its PRs leave after 30 days as any other.
- A cache rebuild (after `gh auth refresh` changed the token's scopes, or
  another gic version) deleted the file while another gic process had it
  open; that process kept working on the deleted file until it restarted.
  The cache is now emptied in place, so every process sees one cache
  (NEX-108).
- `gic activity`, `gic landed` and `gic pr status` without `--sync`
  rebuilt a cache from a newer gic and printed an empty feed. They now
  leave it unchanged and answer `not_found` with the way out (`--sync`
  or the TUI). They also no longer create an empty cache.
- Cache rules that some paths skipped (NEX-107):
  - The PR list could show one sync's status with another sync's rows
    while a second gic process synced. A section is now read as one
    snapshot.
  - After the system clock stepped back, a new diff was dropped, and the
    old one was shown as current. A diff is now current only when the
    cache kept it.
  - Pruned PRs left their files' text (used for syntax colour) in the
    cache until another diff was stored. Pruning now removes it.
- After a write (approve, resolve, draft, …) gic said "the PR below is
  fresh" also when fetching the PR again had failed; the PR shown was
  from before the write. It now says that the fetch failed, and why
  (NEX-105). A write that the busy session never took could leave every
  later write refused; now the write ends with "nothing was sent, try
  again".
- CI read as known when gic could not know it (NEX-104):
  - A public repo whose CI retention gic cannot read (you are not a
    member) showed "no checks" as a fact for 90 days. Public repos can
    keep CI history for only 1 day, and from 2026-10-01 GitHub deletes
    old checks too. After 1 day, "no checks" now reads "unknown (CI
    history may have expired)".
  - When the read of workflows that wait for approval failed, a PR
    still read "passing" with no word why. The section's status line
    now says "waiting workflows not read: <reason>" until a read works,
    and a rate limit there holds the next sync.
- A very large diff (20,000 lines) no longer delays the next key when it
  arrives: its rows are built in the background, not on the screen's
  loop (about 25 ms before, under 2 ms now).
- A failed command no longer writes GitHub's error message to the log
  file; the log gets the HTTP status only. The message can name private
  repos, and logs are shared in bug reports. The terminal still shows it.
- `gic activity` and `gic landed` in human output now say when the feed
  is partial: repos that failed to sync or are not synced yet, a history
  complete only from some time, and landings not read yet or too deep in
  the history. The JSON output already said so.
- A repo now leaves "my world" 14 days after its last PR leaves your
  sections. Before, each activity sync renewed its stay, so gic polled
  every repo you ever reviewed, for ever.
- The cache's `-wal` file no longer stays at its largest size (it grew
  to twice the cache after a few big syncs); it shrinks back after each
  sync. Pruned PRs are now really deleted: their titles and bodies leave
  the file, the WAL and the search index, not only the rows.
- A section with hundreds of PRs showed "STALE" between healthy syncs:
  its sync takes about 90 s, and the rule counted from when the sync
  started. It now counts from when the last successful sync ended.
- Rows that looked current but were not:
  - In a section whose last sync was incomplete, a PR that sync did not
    see now shows dim with `[not seen 3h]`, and the status line counts
    such rows. Before, it looked as fresh as the rest, though it may be
    closed.
  - After the system clock stepped back (a VM resumed, a wrong clock was
    corrected), every sync counted as old news until the clock caught up,
    so the list froze. A fetch that runs now is now always stored.
  - A re-run of an older failed workflow run could stay unseen in
    `:landed` ("is main green"): gic now reads the runs lists in full every
    15 minutes while a run in reach failed or has not finished.
  - The PR view now says `STALE: checks and reviews from 45m ago` when its
    data is older than two missed polls, or its last fetch failed.
- Quitting while a section synced made the next start wait up to a minute
  before its first sync: the quitting process kept its claim on the
  shared schedule. It now gives the claim back when it quits.
- A section on a big repo (zephyr, a few hundred open PRs) never loaded:
  GitHub stopped the list query after 10 s. gic now reads 25 PRs per page
  instead of 100, and reads a page that still times out again with fewer
  PRs. A query GitHub stopped for taking too long is no longer sent again
  unchanged; each such try cost 10 s and extra rate-limit points.
- A PR whose workflows wait for a maintainer's approval no longer shows
  "passing": its tests never ran. The list and the PR view say
  "expected", and the PR view says how many workflows wait. GitHub's
  rollup leaves them out (cli/cli#14474).
- Opening a PR no longer turns its CI "failing" when a newer run replaced
  a cancelled one: the PR view read GitHub's rollup in a form that counts
  replaced runs. The PR view's Checks line counts only the newest run of
  each check, says how many replaced runs it left out, and reads every
  page of checks, so a failure past the first 100 counts.
- The first frame no longer waits for the terminal's keyboard answer. A
  terminal that never answers held the start for 2 s; now gic draws at
  once and reads keys after at most 250 ms. After the editor and after
  `fg`, gic no longer asks again.
- `gic` with `TERM=dumb` or no `TERM` exits 2 with a clear message instead
  of drawing a broken TUI. CLI commands still work.
- A section query with `OR` or parentheses showed 0 PRs with no error: gic
  now uses GitHub's advanced search, which reads them. The default
  sections give the same rows as before.
- A refused token is read from gh again once, before the sync stops: a
  token that `gh auth refresh` renewed works without `r`.
- A query GitHub stops for its resource limits says so, instead of the
  host's raw message.
- Text hidden in Unicode Tag characters or the Variation Selectors
  Supplement is removed from host text: people cannot see it, but models
  read it.
- gic now runs gh with its telemetry off (`GH_TELEMETRY=0`,
  `DO_NOT_TRACK=1`): `gic doctor` made gh send a usage event.
- A review decision gic cannot read (a value new to it) shows as unknown
  (`?`), not as "no review required".
- CI history expires: from 2026-10-01 GitHub deletes checks and runs
  older than a repo's retention (90 days by default). A PR whose head is
  older than that, with no checks, now reads "unknown (CI history may have
  expired)" in the list and the PR view, not "no checks"; so does a
  landed commit with no runs. A CI state or checks gic saw before are
  kept, with the time they were seen, when a later answer for the same
  head is empty. Each repo's retention is read once a day.
- CI reads "unknown" where the host's answer did not say (its last commit
  was not the head, or a rollup value gic does not know). Before, it read
  "no checks".
- The header's hidden-key count (`help +10`) no longer pushes `q quit`
  off a narrow terminal, and a breadcrumb cut to a letter or two is left
  out.
- While you type (a filter, the `:` bar, the file picker) or a dialog is
  open, the header no longer offers keys that go to the input instead
  (`q`, `j/k`, `?`). The reviewer choice and the confirmation name every
  key they take (`j/k`, `q`).
- The PR view with many threads repaints within the frame budget: it
  sorts the threads once per update and wraps its text once per width.
- An emoji with a skin tone or a variation selector (👋🏽, ❤️) in a title
  no longer shifts the list columns on tmux, Terminal.app, Alacritty or
  xterm. The TUI shows it without the modifier (👋, ❤), so it takes the
  same cells on every terminal. JSON output keeps the host text as it is.
- `gic --help` lists the exit statuses and the environment variables.
  Commands that only the TUI has say so in `--help`, and their error says
  to run `gic` on a terminal.
- `gic pr show foo` is a usage error (exit 2), not "not implemented".
- `gic --json` (or another output flag) without a command is a usage error;
  on a terminal it opened the TUI and ignored the flag.
- REST paths with `...` (a compare of two commits) are no longer refused.
- The PR view shows every comment of the chosen thread in full; other
  threads say how many lines more there are.
- The end of a long PR description is always reachable with `j`.
- The PR view shows its head commit, as the write confirmation names it;
  the confirmation also names the account.
- At 80–120 columns the header keeps the view's keys: the breadcrumb and
  the account make room (the account moves to the list's status line),
  and `<?> help +N` counts the keys still hidden.
- Default glyphs no longer shift columns in CJK terminals (◉ ◦ - ▾ ⋯ ›).
- Diff lines wider than the screen end in ⋯; `h`/`l` scroll them.
- Tabs in a PR description keep their indentation.
- The cache now drops PRs that left every section and were not opened for
  30 days, once a day, as documented.
- An old `owner/repo` name still finds a renamed repo (`:pr show`,
  `[changes] repos`).
- The PR view says when its checks belong to an older head commit.
- A list fetch no longer resets a known "my review" to unknown.
- After a cache rebuild, `:activity --since last` no longer hides new
  events; it says the last look was lost. An event stored after a repo
  was removed is still marked new.
- A section query with a word such as `größe` no longer stops the sync.
- A write whose answer was a server error or could not be read says it
  may have gone through, so it is not sent twice.
- A wrong rate-limit reset time from the host holds syncing for at most an
  hour. A rate limit on a PR's detail now also holds other gic processes.
- A new review or CI value from GitHub no longer hides "changed since my
  review".
- `[changes] repos` that cannot be found, and an event sync that stopped,
  are said at the top of `:activity` and `:landed`.
- Completing a section title with an apostrophe (`Lena's PRs`) works.
- Error text from the host is cleaned of bidi and invisible characters on
  the list, and host text no longer reaches the log file.
- `:activity`: an event that GitHub lists late is no longer lost or shown
  as old. "New" means stored since you last looked; `r` syncs now; a
  refresh keeps the view's "new" marks; a failed read does not move your
  last look. A repo stays in the feed 14 days after its PRs leave your
  sections.
- A retargeted PR fetches its diff again.
- Approve and request changes say when the PR has new commits since you
  looked, and, when they submit a pending review, which commit it reviews.
- "Since your review" marks files that are not in the PR's own diff (from
  the base branch, or reverted).
- Closing the terminal window while gic runs no longer logs a crash: gic
  exits quietly.
- Two sections with the same title are a config error.
- Repeated rate limits now wait longer each time; unexplained host errors wait
  at least a minute; a bare 429 counts as a rate limit.
- A section query for issues is a config error instead of an empty section.
- Searches use a stable sort, so multi-page results do not shift.
- A PR that is no longer open says `[merged]` or `[closed]` in any section.
- One `r` while offline or without a token no longer starts a reconnect loop.
- After an account switch, a PR opened from the old account is no longer
  fetched with the new account's token.
- A PR that is gone on GitHub is reported as not found and not fetched again.
- Host text can no longer hide code with bidi or invisible characters
  ("Trojan Source"); tabs in diff lines keep their indentation.
- `r` in the PR view syncs and fetches the PR's detail now; scrolling stops at
  the end of the content.

### Security
- An event kind that is new to gic is cleaned like all other GitHub text
  in `gic activity` and `gic landed` (#1025). A test now puts hostile
  text into each text column of the cache and reads the output of the
  read commands and of the main views.
- A confirmed plan goes out once (#1021). The same `--confirm <plan_id>`
  again, also after a lost answer, sends nothing (exit 11): a retry could
  post a comment twice. A new dry run of a write that gic sent before
  says so, in `lines` and in `meta.sent_before`.
- The update notice asks for gic's repo by its ID, not by its name, so
  nobody who takes an old name can offer an update.
- gic writes nothing to a config, cache or state folder that another
  user owns, and `gic doctor` warns when others can write to one (check
  `folders`, #1022).
- An answer with a commit ID that is no object ID fails the read, and the
  stored rows stay. A file path with thousands of folders no longer ends
  gic (#1027).
- No command prints a control character or a bidi control, also not in
  JSON and in errors: JSON has them as `\uXXXX`.
- Agent mode knows Grok, OpenClaw, Pi, Kiro, Junie, Amp, Amazon Q, Warp's
  cloud agents, the Roo CLI and VS Code's Copilot (#1023), and any name in
  `AI_AGENT`, such as `devin@1`.
- `gic mcp` says that a read-only tool can update the local cache. A call
  refused because eight run has the error code `-31000`: `-32000` belongs
  to the protocol (#1024).
- A description or comment with thousands of nested quotes or lists shows
  as plain text. Reading its markdown held up gic for most of a second.
- All dependencies are up to date. A new version of a crate now waits 7
  days before gic's builds take it, so a hijacked release has time to be
  found.
- A character of GitHub's text keeps at most 8 combining marks, and a text
  never starts with one. A tall stack of marks draws over the rows above
  and below it, so a title could cover gic's own words. Code counts the
  marks that were left out as hidden characters.
- Text from your config or from an argument no longer reaches the terminal
  with escape sequences or hidden characters in it: errors, `gic doctor`,
  and the titles of sections and issue tabs.
- A host that sends a commit as its own parent no longer makes gic take
  all memory.
- `GH_ENTERPRISE_TOKEN` and `GITHUB_ENTERPRISE_TOKEN` go only to the host
  that `GH_HOST` names. gic could send the token of one GitHub Enterprise
  server to another one that it knew from its cache or its last session.
  If you use one of them, set `GH_HOST` too.
- gic never starts `gh`, an editor, a browser opener or a clipboard tool
  from the current folder. An empty or relative entry in `PATH` made the
  current folder a place to look.
- A proxy that gic cannot use (SOCKS, or a value it cannot read) is now an
  error. gic connected directly, without a word.
- The log no longer holds a line of a config file with an error, or the
  name of a repo or branch that cannot be searched.
- `gic skill install --scope project` does not trust a `.git` folder that
  another user owns.
- On Windows, the path of your editor or browser keeps its backslashes,
  and a `.git` file cannot send gic to a network path.
- A merge names its base branch, in the dialog and in the dry run. If the
  branch changes before you confirm, gic sends nothing: the plan ID is
  stale, and the TUI reads the branch again after `y`.
- `pr show`, `agent-context` and `issue show` find much more of the text
  that GitHub does not show to a reader, such as unused definitions and
  footnotes, attributes, a tag that never ends, table cells with no
  column and a text in a `<video>`. They leave it out and count it. Visible text after a `<!--` in
  code now stays.
- `agent-context`, `shipped`, `xray path`, `next --following` and `watch
  mine` name all their fields with host text in `meta.untrusted_fields`.
- Agent mode knows Cline, Roo Code, Qwen Code, Goose and Devin.
- Text from the host is harder to take for gic's own words: a
  description and a title's later rows start deeper than the heads and
  labels, a title's `[approved]` differs from the tag also without
  colour, and the login `you` is `@you` (NEX-456).
- `gic shipped` builds each PR's link from the account's host, the
  repo and the number, also in its JSON and human output; a host's own
  URL never reaches the terminal. In `--format md` a release name is a
  code span, so a tag such as `www.example.com/x` makes no link when
  pasted into GitHub. A census search stops after 11 pages, when a
  host keeps sending a next page (#925).
- Release archives get a signed build provenance (#718): dist's
  `github-attestations` is on, so `gh attestation verify` shows which
  workflow run built an archive. The new `actions/attest` step is pinned
  by commit. The musl build job passes its target to the shell through
  the environment, not a template expansion (zizmor).
- Host text with halfwidth sound marks or lam-alef no longer loses its
  last cells in a single row (#732): the header, titles, column heads,
  the status line and detail lines are placed as ratatui draws them, and
  a popup's title shows whole.
- An error that holds GitHub's text says so (#690). The JSON error of
  the CLI and of `gic mcp` has `"untrusted_fields": ["message"]` for
  `host`, `host_refused` and a `not_found` in GitHub's words: a
  required check's name or a pre-receive hook's output can stand in
  that message, and an agent must read it as data. The MCP
  instructions and the skill say so. The hints of `host_refused` and
  `not_found` no longer say to do what the message names. A release
  build no longer reads any `GIC_DEBUG_*` variable, and holds none of
  their names.
- A diff line or a file path can no longer hide its end behind
  halfwidth Japanese sound marks (#688). gic counted 0 cells for U+FF9E
  and U+FF9F and 1 cell for an Arabic lam-alef pair; the screen draws 1
  and 2. So a line that looked whole lost its end at the screen's edge
  with no cut mark: `check(user); /* ｶﾞ… */ grant_admin(user);` showed
  no `grant_admin`, a path could push `(outdated) resolved` off a
  thread's row in the PR view, and one char under a long run of marks
  (`if (!ﾞﾞﾞ…`) did not show at all. gic now measures text in the cells
  the screen draws: such a line wraps, or ends in the cut mark, and `l`
  scrolls to its end.
- A plan ID now names the account: the host and the user (#645). A dry
  run as one account never confirms a write as another. Plan IDs from
  an earlier version no longer match: run the dry run again.
- rmcp, the MCP library, is now 3.9.0 for RUSTSEC-2026-0462 (NEX-323).
  The advisory is about rmcp's HTTP client transports, which gic does
  not build. gic builds only its server and stdio parts.
- The auth hint no longer tells you to run `gh auth token`, which prints
  your token into the terminal, its scrollback and shared screens
  (NEX-224). It names `gh auth status` instead: it also asks for a
  locked keyring's password, and prints no token. When gh does not
  answer in time, that comes first. When gh says it is not logged in
  (gh says so for a locked keyring too), `gh auth login` comes first.
- Update the Markdown parser to 0.13.6 for RUSTSEC-2026-0433 (quadratic
  parsing of nested image wikilinks). gic keeps the wikilink option off,
  so it was not exposed.
- Update the Markdown parser to 0.13.5 and require that patch version.
  It fixes RUSTSEC-2026-0414 and malformed Markdown panics. The wikilink
  option affected by the advisory is off in gic.
- TLS uses rustls's aws-lc-rs provider instead of ring and offers the
  post-quantum hybrid key exchange X25519MLKEM768 first (ADR 0008). A
  host that takes it keeps recorded traffic safe from a future quantum
  computer. GitHub does not take it yet and still agrees on X25519. The
  binary grows by about 1.4 MB.
- Code blocks in PR descriptions and comments say where they hide
  characters (NEX-243), as the diff does (NEX-242). A block that holds
  some starts with a row that counts them, and each such line has `◌`
  (ascii `%`). A ```suggestion block says `suggestion holds 3 hidden
  characters`: GitHub's "Commit suggestion" commits them as they are.
  This shows in the PR view (description, thread comments, review
  text, the conversation with `b`) and in threads unfolded in the diff. `pr show`
  bodies, reviews and comments and `pr threads` and `agent-context`
  thread comments add `code_hidden_chars`. Before, cleaning removed
  them with no mark.
- Spaces other than U+0020 (no-break, em, ideographic, narrow no-break,
  the line and paragraph separators) show as plain spaces in host text
  (NEX-242). In a review body, comment or reply, gic makes them plain
  spaces and the confirmation and the dry run say how many ("2 odd
  spaces became plain spaces"; `write.spaces_replaced`). The plan is of
  the text with plain spaces. A mix of them hid about 3.5 bits a
  character from a reader.
- A failed cache write no longer puts repo names, file paths, check
  keys or release tags in the log; it names the repo by its ID (NEX-238).
- Host text that gic shows or prints (TUI, JSON, `gic mcp`) loses every
  character a person cannot see that can hide text (NEX-240): runs of
  variation selectors ("emoji smuggling"), Hangul fillers, the combining
  grapheme joiner and the other default-ignorable characters. Before,
  only Unicode Tags went, so a title could hide text that a model read.
  One emoji selector after a character that shows stays (❤️).
- A review body, comment or reply with characters a person cannot see
  (Unicode Tags, runs of variation selectors, bidi controls, zero-width
  characters, Hangul fillers and the other default-ignorable or control
  characters) is refused before anything is sent, in the CLI, the TUI
  and `gic mcp` (NEX-230). Such text reached GitHub as it was, and a
  model reads it there. Line breaks, tabs and emoji sequences pass.
- rustls-webpki 0.103.16 and webpki-root-certs 1.0.10 (NEX-198): fix
  RUSTSEC-2026-0382 (certificate verification could accept distrusted
  intermediates) and RUSTSEC-2026-0383 (bundled roots trusted distrusted
  emSign intermediates).
- A crash log keeps the panic's place and only a message written in the
  code (NEX-190). A formatted message can quote a private title, so it
  stays out of the log and the crash line.
- rustls 0.23.46 (NEX-189): fixes RUSTSEC-2026-0346 to 0349. gic does
  not use ECH or Brotli certificate compression, and it never logs TLS
  session values; the update removes the advisories all the same.
