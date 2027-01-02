# Keys

This is the key glossary: what each key does in each view. The key
tables in the code (`Component::keymap` and `GLOBAL` in `app.rs`) are the
source; the `?` help and the header read them. Update this page in the
same change as a key.

## Rules

- A lowercase letter acts on the chosen item. Shift and a letter opens a
  view (`A`, `L`, `I`, `Q`, `M`, `F`, `C`, `T`, `O`). Ctrl and a letter switches something on
  or off (Ctrl-D drafts).
- Exceptions to the Shift rule: `R`, `X`, `W`, `E`, `N`, `G`, `Y`, `Z`,
  `J`, `K`, `P`, `S` and the diff's `V` act and open no view. `N` and `G` go the other way of `n`
  and `g`; `J` and `K` scroll the preview while `j` and `k` move the
  list (landed and activity too, founder 2026-11-05; `:next`,
  search, overlap and the CI board too), and in the diff they choose lines
  (founder 2027-01-02); `P` is the CI board's old key
  of the preview, for one release; `V` marks a file Viewed, as the pane's `V` mark
  says it (founder 2026-11-03, D3); `S` opens the scope picker, which acts on every
  view (founder 2026-11-08); the others came before the rule
  and stay, as keys are additive.
- Keys are additive. A key that moves or goes keeps working for one
  release, and its old use prints a deprecation hint.
- Every write asks first: the dialog shows what goes to GitHub, and only
  `y` sends it (ADR 0019).
- A key that cannot act now is not offered: the header, the palette and
  `?` leave it out. Examples: Enter and `j` `k` with no row, `c` with
  no other version, `R` when every job of the workflow passed, `}` `{` and
  Tab and `f` in a diff of one file, Enter on an event whose PR is not
  known, `o` on a deleted branch. A key that says why it cannot act
  still says it when you press it.
- A key that cannot act on the row under the cursor, but can on other
  rows, keeps its place in the header's grid and footer, blank, so no
  key moves as the cursor moves: Enter on an event whose PR is not
  known, `o` on a deleted branch, `enter log` on a check with no
  log, `enter log` on a run that passed, `R` on a job whose workflow
  passed, `d`, `C` and `T` on a row with no known PR, `o` on a heading or a file in the path view, `c` on a row of
  the x-ray that is not a version, `T` on a row of the x-ray with no
  file, Enter on a base change in the x-ray and on its line of
  commits that left, and on a folded row of files in "Versions
  compared". A key that cannot
  act
  anywhere in the view drops out. The palette and `?` leave out both
  (founder, 2026-11-03).
- A picker or menu opened again starts on the row you last chose: the
  same file, value, thread, version or action, not the same place. In a
  list you move through, a row that is gone gives the row in its place.
  A menu that writes or copies opens on its first row instead, and the
  `a` menu keeps a choice per thread. Typed filter text does not come
  back. `s` opens on the order on screen.
- Every picker and menu moves by the same keys: `j` `k` and
  the arrows a row, `g` `G` and Home End to the first and last row,
  PgUp PgDn ten rows. A popup with a filter line keeps letters, Home
  and End for its text; the arrows and PgUp PgDn move there.
- `r` has one word per meaning:
  - "sync": `r` reads from GitHub.
  - "read again": `r` reads the cache only. No request goes to GitHub.
  - "run again": `r` runs the doctor's checks again.

## The header and the footer

The top line says where you are and how fresh the data is. On a place
(the PR list, the queue, issues, landed, the CI board, activity) it
lists the places with their keys and marks the one on screen:

```
gic  PRs  Q queue  I issues  L landed  M CI  A activity       synced 3m ago
```

Git Console opens on the queue, or on the PR list with `[ui] start = "prs"`
(NEX-453). The PR list is under the queue: `esc PR list` in the hints. A
place that you open from the start queue lies over it, so `esc` goes back
to the queue; one that you open from the list goes back to the list.

On a narrow terminal, or beside alerts, the last places go first; their
keys are then in the hints when there is room, and always in `?`. The
queue stays the longest. A view above a place shows the breadcrumb
instead. The hints do not repeat the key of a place that the line shows.
While you type, the line keeps the names and leaves out the keys. The
other keys are in a footer line, joined by `·`.

Ctrl-E, from 120x35, shows a context block (the account and the view's
facts) and a grid of keys in four groups in place of the footer:
navigate, act, view, go to. Each group shows up to four keys by
priority, eight from 192 columns (two sub-columns); the `?` overlay
lists the rest. The choice is kept per account.

A hint is never cut. The footer shows every key with its long label
when all fit; else short labels, the view's mode keys (`esc clear
filter`, in the accent colour) first, then keys by priority up to the
first that does not fit. `esc back` (above the list), `q quit` (at the
list and the start queue) and `? all keys` always show; below
about 30 columns back gives way first, then help, and quit stays. The
large header's grid shows the view's own keys first and always `? all
keys`; `esc back` and `q quit` take a row there only when one is free
(founder, 2026-11-01). A key that its full group leaves out takes a
free cell of another group. The `?` overlay lists every key. While you
type, letter keys and Ctrl-E go to the input and are not offered. The
bar, the help, the copy menu, the theme and scope pickers and the write dialogs
show their own keys:
the header offers none under them. Each key has its group
and short label in its table (`Entry::group`, `Entry::short`).

## Every view

| Key | Meaning |
| --- | --- |
| `esc` | back; at the start queue, the PR list (in a view with a filter: clear the filter first; in search, while you type: leave the input) |
| `?` | all keys: every key that works now, grouped by purpose (as the header's grid), in up to three columns when the width and height allow; type to filter, Enter runs the chosen key, Esc clears the text and then closes |
| `q` | above the list, what `esc` does there (back, or first clear a filter); at the list, and at the queue that Git Console started with, quit (founder, 2026-11-02 and 2026-12-30). The header shows only the `esc` hint for it, and the palette's "quit" runs Ctrl-C |
| Ctrl-C | quit from any view; also cancels what you type |
| Ctrl-Z | suspend (`fg` returns) |
| Ctrl-E | the grid of keys by group, on or off (from 120x35); kept per account |
| `:` | command bar and palette: an empty line lists this view's actions with their keys, the places (pull requests, queue, issues, landed, CI board, activity) with what each holds and how old that is when its view is open or kept (only a whole count, read under the scope in use), the PRs opened last, the commands and recent lines; type to narrow them, Enter runs the chosen one; `#48` finds a PR among the 200 newest cached by number, `@bil` filters the list with `repo:`; `:xray path owner/name ` completes the path one folder at a time from the paths of the repo's stored PR and commit file lists, folders first; Tab on a folder adds no space, so the list shows what it holds (`docs/specs/cli.md`); `:theme` picks the colours: `j` `k` preview each theme at once, `h` `l` (`←` `→`) pick Cendre's depth on its row only, `b` cycles the mode (auto, dark, light), `t` gives the background to the theme or the terminal; Enter keeps them and writes what changed to `[ui]` in `config.toml`, Esc or `q` puts all three back; `:theme dark` or `:theme cendre-soft` sets and saves one at once |
| `[` `]` | back, forward (the diff uses them for hunks) |
| `-` | last view: `-` `-` switches between the last two views. Esc counts as a move, so `-` after Esc goes forward again. Right after a top-level view (`A`, `L`, `I`, `Q`, `M`, search, overlap, doctor, the x-ray of a path), `-` brings back the views it replaced, for example a PR and its diff. They lie over the queue when the queue is under the view you leave, else over the PR list |
| `S` | scope: show only some repos, people and labels in every view. The picker lists `none` first, then the config's `[[scopes]]` and the last scopes you typed, each with what it shows and hides in the view under it, then `hide` and `only` the repo of the PR under the cursor. It opens on the scope in use, so off and back on is one move each way. Type to narrow them, or type a scope with no name: `owner/name` or a link for a repo, `acme` or `acme/*` for an org, `@login`, `author:`, `actor:` or `author-kind:bot` for people and bots, `label:bug` for a label (`config.md`), `-` (or `!`) before one to hide it. As you type, it completes the repos, orgs, people and labels Git Console knows (for a typo, the nearest names) and counts what the line shows; a word still being typed lists its completions first, so Enter never takes a repo that does not exist, and a word that names no repo you know says so. Tab puts the chosen completion, or the chosen scope's words, in the line to change. Enter uses it and keeps it per account, Esc closes. Turning a scope off says how to bring it back. `:scope work`, `:scope acme/api` and `:scope off` do the same from the bar, with the same completion. The top line shows `scope work`, or `outside scope work` while a full `repo:` filter or a PR opened by number asks outside it |
| `A` | activity (as you left it: the row, the filter; it reads again) |
| `L` | landed (as you left it: the tab, the row, the filter; it reads again) |
| `I` | issues (`docs/specs/issues.md`; as you left it: the tab, the row, the filter; it reads again). Last among the keys of the header's grid and footer, so no view's key gives way to it; `?` and the palette list it |
| `.` | go to: a picker of where the thing under the cursor leads, in every view whose row leads somewhere: the landed row, its CI runs, the PR's checks, the PR it reverts or that reverted it, the issues it fixes or the PRs that fix it, the parent, blockers and sub-issues (issue view), the stack's other layers, the author's PRs in the cache, the path view, and from the diff's line card the merged PRs that hold the line's commit. It lists only what Git Console knows and reads nothing to build the list; a fact older than 5 minutes says its age, and a state with no stored read time (a landing's CI) is not said. A kind shows 20 entries and says how many more. The palette lists it under THIS ROW. Typing finds: a letter alone puts its entry first, and only Enter opens, so a letter never jumps. Esc closes, and Esc from the view it opened comes back to the same row. It opens again on the kind last chosen in that view |
| `Q` | the queue, `:next` (as you left it; it reads again). The first of the places in the grid and the footer: it says what to do next |
| `M` | the CI board, `:ci` (as you left it; it reads again). The last of the places in the grid and the footer |
| `F` | Following, tab 3 of `:next`, on the row of the issue or the PR under the cursor, or the issue's fix, when it is followed. A place of its own, as `L` and `M`: `Q` still opens the tab that you chose last by a digit or Tab. Only once the session sent what is followed (then the tabs' hint is `tab/1-4`: Shipped is tab 4); after `M` the last key in the grid and footer |
| `*` | follow or mute the change of the row; once the whole set is read, its label says what it will do there: `follow`, `unfollow`, `mute` or `unmute`, by core's rule (`follows::after_toggle`), each in the same cells: on a Following row its own change, also when it is not stored; elsewhere the issue under the cursor, else its stored PR, in every view. Mine are followed by themselves: `*` mutes one, and again follows it again. Another's: `*` follows it, and again no longer. The session decides it against the follow file, so a second press always undoes the first, and the header says what it did (`#4812 muted`). Kept per account in the follow file (`docs/specs/follow.md`, section 2); `gic demo` keeps it for the run. Only once the session sent what is followed; while the follow file cannot be read, `*` says so and changes nothing. In the grid's act column, after the view's own keys. On a row that names its PR by number only, and that is not followed, `*` says to open the PR first. |
| `y` `Y` | copy menu, copy the ref (views with `o`). On a PR the menu's last row is `agent context`: the command `gic agent-context '<the PR's URL>'`, never host text; with `--account login@host` when a second account of the host has a cache on this machine. In the diff, `this line` after it is the link that `o` opens |
| `o` | open in the browser (views with a page on GitHub). In the diff: GitHub's page of that diff at the place on screen: the line cursor's line, else the line of the chosen thread, else the first line on screen, else the file. In activity's By PR: the PR's page; on a ref whose PR is not known, its newest event's page |
| `j` `k`, arrows | move or scroll |
| PgDn PgUp, Space | page |
| `g` `G`, Home End | first, last |

## The issues view

| Key | Meaning |
| --- | --- |
| Enter | the issue view |
| `o` | open the issue in the browser |
| `y` `Y` | copy menu, copy the ref |
| `r` | sync the tab on screen (it reads from GitHub) |
| Tab, Shift-Tab, `1`-`9` | the next, the last, or that tab |
| `/` | filter: text, `author:`, `author-kind:`, `repo:`, `org:`, `label:`, `assignee:`, `type:`, `status:` (the issue's status by its name), `is:` (`open`, `closed`, `done`, `not-planned`, `duplicate`, `blocked`, `moved`; and as other views say them: `bot` for `author-kind:bot`, `released`, `unreleased` and `prereleased` for `ship:`), `fix:` (the FIX column: `merged`, `failing`, `approved`, `open`, `draft`, `closed`, `none`, `unknown`) and `ship:` (`released`: a stable release holds the fix, or a prerelease in a repo that publishes only prereleases; `unreleased`; `prereleased`: only a prerelease does, no stable release yet, and no revert). A value Git Console does not know passes neither a term nor its negation |
| `f` | filter by value: the values of the rows shown, with their counts |
| Esc | clear the filter, then back |
| `p`, `J` `K` | the preview on or off, scroll it |

### The Triage tab (`docs/specs/issues.md` "Triage")

Each key stages a decision at once: the row moves to STAGED with its
writes in words and the cursor goes to the next row. Nothing goes to
GitHub until `w`. With marked rows (Space), a key decides for each.

| Key | Meaning |
| --- | --- |
| `a` | accept: a type and labels from a picker (Space toggles, Enter stages); removes the repo's intake label |
| `l` | labels: add and remove (the issue's labels start checked) |
| `@` | assign: you first, then members who replied in this repo, or type a login |
| `i` | needs info: a saved reply (the config's, then yours on GitHub), your editor, or the repo's "needs info" label only |
| `=` | duplicate of: similar stored issues first, or type a number or `owner/repo#n`; Tab turns the comment "Duplicate of #n." on or off |
| `x` | close as done or as not planned, with an optional reply |
| `c` | comment: a saved reply or your editor |
| `t` | transfer to a repo of the same owner that you triage (sent only after the confirm, which names who can read it there) |
| `!` | spam or slop: hide the reporter's comments as spam or low quality, close as not planned, lock as spam (each a choice) |
| `z` | snooze: 1 day, 3 days, a week, or a date; it comes back early on activity that is not a bot's |
| Space | mark the row |
| `u` | undo the last decision staged here; after a send, stage the inverse of the last sent one |
| `w` | send: every staged issue is read again, then one dialog lists each write; an issue that changed since you decided is held (`k` keeps it, `d` drops it: the one with the cursor, only while it is on the screen). `j`, the arrows, the wheel, PgDn, PgUp and Space scroll (`k` too, when none changed). `y` and `Y` send, once each row was on the screen; `n`, `q`, Esc, Enter and Ctrl-C close; another key does neither |
| Enter | on a staged row: its writes (`d` drops one, `D` all); on a row that may have gone out (a send stopped after a write): its writes, `D` drops it after you checked GitHub; else the issue view (before, the browser) |
| `o`, `y`, `r`, `p`, `J` `K`, Tab, `1`-`9` | as in the other tabs |

## The issue view (`docs/specs/issues.md` "The issue view")

| Key | Meaning |
| --- | --- |
| `j` `k`, PgDn PgUp, `g` `G` | scroll |
| Enter | the fix PR's view; with several closing PRs, a picker first (Enter, `d`, `C` there) |
| `d` `C` `T` | the fix PR's diff, checks, x-ray (a picker with several) |
| `n` `N` | next, previous comment new since your last visit (also a folded run of bot comments that holds new ones) |
| `s` | unfold or fold the sub-issues |
| `b` | all text (every comment, hidden ones and bot comments too), or folded |
| `r` | read the issue from GitHub: its description, comments, events, sub-issues and blockers |
| `o`, `y` `Y` | open in the browser, copy menu, copy the ref |
| `c` `@` `l` `x` `a` `i` `=` `t` `!` `z` | the Triage tab's decisions, on this issue, when the Triage tab lists it: each stages its decision, and its confirm shows at once, for this issue only (other staged decisions stay for the tab's `w`). On another issue they say why they do nothing, and that `o` opens it on GitHub |

## Letters by view

A letter can mean different things in different views. This table lists
each one.

| Key | View | Meaning |
| --- | --- | --- |
| `a` | diff | menu on the thread here (the chosen one, else the first below the sticky rows, in the current hunk first): reply, resolve or unresolve |
| `b` | PR | show all, or folded: every fact whole (the base and what moved it, the path's words and stage times, areas, shared files, the whole Checked block, the head commit, the number of comments) and all text |
| `b` | issue | all text, or folded |
| `b` | checks | every check, or the checks of a group that passed as one row (founder, 2026-12-10). While a check needs a look they start folded; the choice stays while the view is open. Offered when a group has two or more; `/` with a text looks into the folds, so it is not offered then |
| `b` | diff | all thread text, or folded: the text of every thread the diff shows, resolved ones too; again, none of it |
| `B` | PR | base moved: the PRs merged into the base since the PR's merge base, those that touch its files first (`✦`: the same files, not a conflict check; `?`: not sure, a file list is cut). Enter opens the chosen PR, `d` its diff, `/` filters (below), Esc or `q` closes; it opens again on the PR it was on, also after a read sorts it again. A bot is `renovate b`, as in the list. Offered when the Base line lists PRs (`· B`; also from the `:` bar's list of actions) |
| `c` | PR, diff | comment on the PR; in the diff with chosen lines (`J` `K`), on those lines |
| `c` | x-ray | on a version: compare it with another one |
| `i` | PR, landed | goes in the next release (doc 73 rule 7): the issue the PR closes is in go to (`.`). Until then `i` still opens it (the Fixes line, the `closes` tag; a picker with several) and says once a session `i opens the issue until the next release: use .`. The footer no longer offers it; `?` lists it as `the issue it closes (now .)` |
| `i` | Triage tab, issue | needs info |
| `C` | list, PR | checks and their logs |
| `C` | `:next`, landed, activity, search, overlap, path, issues, Triage | the checks of the PR on the row; on an issue row the closing PR it shows |
| `C` | landed, on a landing that did not pass or a commit with no PR number | its workflow runs: `C runs`; the push tip's runs for a commit inside a push |
| `C` | the checks of a merged PR | the runs of the commit it landed as, or of its push's tip: `C after merge`. When they failed, a line above the checks says so and names the workflows |
| `C` | `:ci` | a PR's checks; on a branch its red commit in landed, as Enter |
| `d` | list, PR | diff |
| `D` | PR | the diff since your review, as `d` then `i`; when the head moved since and the reviewed commit is known |
| `d` | `:next`, landed, activity, `:ci`, search, overlap, path, issues, Triage | the diff of the PR on the row; on an issue row the closing PR it shows |
| Ctrl-D | list | hide or show drafts |
| Ctrl-D Ctrl-U | PR | page down, up |
| Ctrl-D Ctrl-U | diff | half page down, up |
| `e` | PR | reply to the chosen thread |
| `e` | diff | 20 more lines around a hunk: the first gap below the sticky rows, in the current hunk first |
| `E` | diff | whole file, or hunks only |
| `f` | list, activity, landed, `:next`, `:ci` | filter by a value of the rows shown, for each field of the view's `/` (the list's `is:`, `ci:`, `review:` and `author-kind:` too). A value that every row has is not offered unless its term is in `/`; state values keep a fixed order. Enter adds or removes its term in `/`. Tab turns the picker around: each term hides its value (`-is:bot`), with the count that stays; a row whose value is not known is in neither count. A term takes the place of its opposite. In activity's By PR a value counts the PRs that have an event with it: the PRs its term keeps. In activity a PR shows its stored title beside its number, and typed text finds it by its title too |
| `f` | diff | deprecated: as Tab, then `/`; Esc in its input goes back to the diff. It leaves a note and goes in the next release |
| `h` `l` `0` | diff, log | scroll sideways |
| `l` `h` | x-ray | unfold, fold. A replaced version starts folded |
| `l` `h` | versions compared | unfold, fold the files only the new base changed |
| `l` `h` | `:next` | show, fold the stale review requests: no activity for 14 days |
| Enter, `l` | checks | job log |
| Enter, `l` | a landing's runs | on a run, open its first failing job's log, and read its jobs first when they are not stored; on a job, open its log |
| `o` | a landing's runs | open the run on GitHub; on a job's row, the job |
| `m` | list, PR | merge, when ready |
| `m` | activity, landed | read older cached data: more rows in a cut window first, then a longer window (1, 7, 14, 30 days), up to 30 days in landed and 90 days in activity, as long as the cache keeps events (past the history syncs read, the feed says `complete only from …`); keep the selection and `/` filter |
| `m` | path | older: twice the window of merged PRs, up to 90 days; what the cache lacks is read from GitHub. The rows shown keep their own window in their heading until the answer comes; at 90 days `m` says it is the longest window |
| `n` `N` | PR, diff | next, previous open thread |
| `n` `N` | issue | next, previous comment new since your last visit |
| Ctrl-N Ctrl-P | PR, diff | next, previous thread, resolved ones too |
| `n` `N` | log | next, previous error; while `/` filters, among the lines it shows |
| `n` `N` | landed | next, previous landing whose CI failed, among the rows shown |
| Tab, `1`-`7` | landed | quick filter: All, Red, Reverts, Direct, Bots, Unreleased (`6`) (with the `/` filter on top); Health (`7`): one row per check of the window, `/` does not apply |
| Tab, `1` `2` | activity | tab: Events, or By PR (one row per PR). Each tab keeps its place: back from By PR, the event you left is chosen. On a tab's first visit the chosen event stays chosen, or its group |
| `O` | list | overlap |
| `O` | diff | file order: path (as GitHub sends the files), largest first, tests last; kept per account |
| `p` | list, landed, activity, `:next`, search, overlap, `:ci`, issues | show or hide the preview: beside the rows from 150 columns, below them from 120 (and 30 rows; where it cannot show, `p` says `no room for the preview here` and keeps the choice); one choice per account for every view with a preview; in search's input, a letter of the query |
| `p` | checks | the PR view; from checks opened in that PR's view, back to it |
| `p` | diff | why this line: a card under the first line below the sticky rows, in the current hunk first. It names the merged PR the line came with, its threads on the file's path, the commit, its release, and the commit the blame is of (the PR's merge base). A removed or context line is asked by its old number; a line the PR adds has no line at the base, and the card says so. The card reads only now, one part at a time, and a second line of the same file does not ask for the blame again. With the card open: Enter opens the PR (blank with none or several), `y` `Y` `o` act on the PR (else the commit), `.` lists the merged PRs that hold the commit; any other key closes it and then does its own work, and Esc, `q` and `p` only close it. Not offered in one commit (`C`), the change since your review (`i`) or a versions diff, where it says why |
| `P` | `:ci` | deprecated: the preview, as `p`. It goes in the next release; `?` lists it, and it says so |
| `J` `K` | list, landed, activity, `:next`, search, overlap, `:ci` | scroll the preview |
| `J` `K` | diff | choose lines: the first press puts a cursor on the first line on screen, then each press adds a line below or above (below, "Lines in the diff") |
| `r` | list, PR, diff, checks, activity, landed, a landing's runs, `:next`, log | sync; in Activity and Landed, also permits one failed preview fetch to retry after a cache read |
| `r` | activity, landed, with a `--repo` that gic does not read | reads this repo now; it stays for 14 days |
| `r` | x-ray | reads the x-ray and the PR's detail from GitHub |
| `r` | issue | reads the issue from GitHub: description, comments, events, sub-issues and blockers |
| `r` | versions compared | compares again from GitHub |
| `r` | line diff of two versions | reads it again |
| `r` | `:ci` | also permits one failed preview fetch to retry after a cache read; sync: `:next`'s searches (your PRs) and the default branches of your world (founder, 2026-11-02) |
| `r` | overlap | sync every section, the one on screen first, each once; a failure ends the round (founder, 2026-11-02) |
| `r` | path | reads the path's facts and new merged PRs from GitHub |
| `r` | doctor | run again |
| `R` | PR | request a review: a list of the PR's past reviewers, marked; then the people who reviewed its files in merged PRs the cache holds (`reviewed 3 of its files`: of its first 100 files, by exact path; most files first, then the latest review, then the login, never by speed); then the others the repo can assign. Its first row says the window of merged PRs it read and how many it left out because they cannot be asked. With no stored merged PRs (the path x-ray stores them) or no stored files for the PR's head, it says who reviewed them is not known. It reads only the cache for this |
| `R` | checks | re-run failed jobs |
| `s` | list | sort |
| `s` | PR | resolve or unresolve the chosen thread |
| `s` | diff | the other layout (split or unified), then back, then by width |
| `t` | PR | thread outline |
| `t` | diff | files pane: from 140 columns it shows beside the diff and `t` hides or shows it (kept per account); from 100 columns `t` opens it beside the diff; below 100 columns `t` shows the tree in place of the diff, with the keys |
| `t` | log | times |
| `T` | PR, and every view whose rows name PRs (list, `:next`, landed, activity, `:ci`, search, overlap, path, issues, Triage) | x-ray of the PR: commits, files, threads. On a row the PR it names; on an issue row the closing PR it shows. A row with no known PR offers none |
| `T` | diff, x-ray, versions compared | path: the file on top, which holds the current hunk (diff), or the file or thread's file under the cursor (x-ray, versions compared): open PRs, merges, owners, files that change with it |
| `{` `}` | diff | previous, next file |
| `{` `}` | path | previous, next section |
| `{` `}` | log, from a landing's runs | previous, next failing job of the run, when more than one failed |
| `u` | diff | next file not viewed on GitHub |
| `U` | diff | next hunk not seen here: one whose lines have not all been on screen |
| `v` | PR, diff | approve; not offered on your own PR, which GitHub lets you not approve: pressed there, it says so. Once GitHub can merge your own PR, the footer offers `m` in its place |
| `V` | diff | mark the file on top Viewed on GitHub and go to the next file not viewed. The mark waits here: the pane shows it in the pending tone and the header says `1 to send`. `V` on a file that waits takes the mark back; on a file viewed on GitHub it takes that mark off. When the diff leaves (Esc, `q`, `-`, a top-level view, the bar), one dialog asks `Mark 2 files Viewed on GitHub?`: `y` sends, `n` `q` Esc Enter keep the marks local, and the next leave asks again. Ctrl-C and `:q` quit and send nothing. While the marks are on their way, `V` in that PR's diff changes none of them. Not offered in commit steps (`C`), in a versions diff, for an older head than the PR's, or in read-only mode. In the change since your review (`i`), only on a file that GitHub listed for this head: the range can hold a file the PR does not have, and there `V` says so |
| `w` | diff | wrap or cut long lines |
| `_` | diff | hide or show changes that only touch whitespace: such hunks fold, such lines are faint (kept per account) |
| `W` | diff | deprecated: as `_`. It goes in the next release; `?` lists it, and it says so |
| `C` | diff | commit steps: one commit of the PR at a time, from the chosen thread's commit or the first; `C` again or Esc: the whole PR. It leaves the change since your review (`i`): one scope at a time |
| `(` `)` | diff, in commit steps | previous, next commit; merges are skipped |
| `W` | PR | ready for review, or draft |
| `x` | PR | close or reopen |
| `X` | PR | request changes; not offered on your own PR, as `v` |
| `y` | doctor | copy the report |
| `z` | diff | show or fold generated files |
| `z` `Z` | `:next` | snooze, in the Snoozed tab wake; the other tab. On an issue row of YOUR ISSUES `z` snoozes the issue |
| `i` | `:next` | since you looked: the files changed from the head of the diff you last opened to the head now |
| `4` | `:next` | the Shipped tab (`docs/specs/follow.md` section 5): my PRs of the window, counted, each in the group of its outcome. It shows with tab 3, once the session sent what is followed; `:shipped --since 7d` opens it on that window (founder, 2026-12-05). There `r` reads the census from GitHub again, Enter finds and opens the row's PR, `o` opens it on GitHub, `d` `C` `T` act on it, `/` filters (`is:`, `repo:`, `org:`, `label:`, `branch:`), and `f` keeps one count's rows (`is:released`, `is:not-seen-in-release`, …). `y`'s menu ends with `shipped as text`: the md of `gic shipped --format md` for the window shown. `z`, `i`, `l` `h` and the preview are of the queue's rows |
| `i` | activity | what changed: on a push or force push to the head branch of a PR Git Console knows (not a landing on main), the versions compare from the head before the push to the head after it; in By PR, from the head before the PR's first push to its branch in the window (the head that push made, when it made the branch) to the head after its last; in a feed read with `--actor`, or with a `--type` that leaves out pushes or force pushes, the range names no push count. On another row it says why; `o` still opens the change on GitHub. Its cell stays blank while another row shown has such a push |
| `i` | diff | since your review: only what changed from the commit of your latest review to the diff's head; with no review, from the head you last opened the diff at. `i` again or Esc: the whole PR. It leaves commit steps (`C`): one scope at a time. Offered only with a review or an earlier look; pressed without, it says why |
| `/` | list, activity, landed, `:next`, `:ci` | filter; on an applied filter, `/` edits it and Esc puts it back, a second Esc clears it. In activity a plain word also finds the PR's stored title |
| `/` | diff | filter to the hunks with a match in code, hunk sections, paths or thread text, with the list's smart case and keys; Esc clears it, and the line on top stays. In the files pane, `/` filters file names |
| `/` | `B` list | filter, as the checks' `/`: one literal text with smart case, read in each PR's number, author, title and shared files. The filter's row at the bottom counts what it hides; the cursor stays on its PR. Esc while you type clears a new filter or puts back the one you refine; after Enter, Esc clears the filter, and a second Esc closes the list |
| `/` | log | show only the lines that hold the text, as the diff's `/` shows only the hunks with a match: one literal text with smart case, matches underlined in the warn tone. A new text puts its first match on top, as in the diff. The row at the bottom counts the lines shown of all; `n` `N` go between the errors shown, and while it hides the error the view went to, the header counts the errors instead of naming one. Esc while you type clears a new filter or puts back the one you refine; after Enter, Esc shows the whole log again with the same line on top, and a second Esc goes back |
| `/` | checks, overlap, path, x-ray | filter, with the list's keys: Esc puts back a filter you refine, then clears it, and the cursor stays on its item. Overlap takes the PR list's fields, and a plain word also finds a file a group shares. Checks, path and x-ray read the line as one literal text with smart case, as the diff's `/`: a check's name, workflow and state; each section's numbers, titles, people and paths; each version, commit, file and thread. A group or section shows with its matches only; the path view says how many rows a section hides. While it filters, the path view and the x-ray show matches in folded parts too, and Enter on a heading, a version or a commit, and `l` `h`, wait until Esc; Esc opens the folds above the chosen row. The x-ray shows a match with the nodes above it and all below it, and counts the commits whose files are not read or whose file list GitHub cut: `/` cannot search those files (Enter reads a commit's files) |
| `/` | search | change the search |
| Tab, `1`-`9` | list, issues, `:next` | tab; the hint names the tabs there are (`tab/1-4`) |
| Tab | diff | give the files pane the keys, and take them back |
| Enter | list filter input | finish a valid filter; keep an invalid query open for correction |
| Enter | most views | open the chosen item |
| Enter | diff | unfold or fold a thread, or show hidden lines: all of a gap of 40 hidden lines or fewer, else 20 |
| Enter | PR | the diff at the chosen thread's line; with no thread, the diff |
| Enter | landed, on a commit with no PR number | its workflow runs: no PR, or a PR that is not known. The hint says `enter CI runs` |
| Enter | landed's Health tab | the check's landings: the All tab with `/repo:R check:NAME`. The hint says `enter its landings`; `o`, `d`, `C`, `/`, `f` and `n`/`N` are not offered on a check |
| Enter | `:next`, on a `≃` line | list the open PRs that close the same issue; Enter there opens one |
| Enter `o` `y` | `:next`, on an issue row of YOUR ISSUES | open the issue view, the issue on GitHub, copy its ref. `d`, `C` and `T` act on the closing PR the row shows; `i` acts on PR rows only |

The x-ray's `c` picker takes the popup keys to move, Enter to compare
and `esc` or `q` to close. `:xray compare <PR> v2 v3` (or two
head oids; the `<PR>` can be left out for the selected one) opens the
PR's x-ray and, when its commits are read, "Versions compared" over it,
as `c` and Enter there do; Back goes to the x-ray.

In "Versions compared", Enter on a file opens the line diff between the
two versions at that file; after a rebase, the PR's own change
at each version as a patch of patches. The diff holds every
file the compare lists open, in its order: `}`/`{` step
between them, `t` hides or shows the files pane, `/` filters, and Esc
goes back to the compare with the cursor on the file the diff showed. There `l` shows and `h` hides
the folded files under the cursor, else the first fold: the files that
only moved with the new base, and the files only the new base changed. That diff takes the diff's
keys, but offers no writes (`v`, `c`, `a`) and no Viewed marks (`u`);
`r` reads it again from the file in view and `o` opens GitHub's compare
of the two versions, at the line on screen.
A patch of patches has no lines around its hunks to show (`e`, `E` are
not offered).

In the diff, the current hunk is the one under the first row below the
sticky file header: its lines have the rail `▌`. Enter, `a`
and `e` act on what is below the sticky rows, so on the current hunk's
thread or gap first. A diff that opens at the first hunk not seen says
so; `g` goes to the top.

### Lines in the diff

`J` or `K` puts a line cursor (`›`) on the first line on screen. While it
is on:

| Key | What it does |
|---|---|
| `j` `k`, arrows | move the cursor; a range ends |
| `J` `K` | choose more or fewer lines, in one file; the header says how many |
| `h` `l` | where the lines show side by side: the old or the new side |
| `c` | comment on the chosen lines: the editor, then the dialog with the file, the lines and their code |
| `p` `o` `y` `a` `e` Enter | act from the cursor's line |
| Esc | the cursor goes, the view stays |

The cursor is always on a line you see: a page, a hunk, a file or a
thread key takes it along. The coloured lines are those the comment
covers. Side by side, a range stays on its side, and passes over a row
with no line there. When `_` or `/` hides one end of a range, one line is
chosen. New commits and another file order (`O`) end the choice. So does a
key that leaves no line on screen. Each says so. The
cursor also works in the change since your review (`i`), on lines that
the PR's diff has too. Commit steps (`C`) and the line diff of two
versions have no cursor: their line numbers are not the PR's. GitHub takes
a comment only on lines of its diff, so lines that `e` added are refused
in words.

In the diff, Tab gives the files pane the keys. The pane's
title goes bold, a `›` cursor shows (ascii `>`), and the header offers
the pane's own keys. A hidden pane shows while it has the keys. Below
100 columns the tree shows in place of the diff, and only while it has
the keys.

| Key | In the files pane |
| --- | --- |
| `j` `k`, arrows | move the cursor; folders are skipped, and the diff does not move |
| `g` `G`, Home End, PgUp PgDn | as in a picker |
| Enter | the diff jumps to the file, and takes the keys back; on the generated group, to its first file |
| `/` | filter the names: the files whose path holds the text, with their folders, in any case; a folded generated file shows too. Letters go to the text, the arrows move, Enter jumps, Esc clears the text and the pane keeps the keys, Tab goes back to the diff |
| `z` | show or fold the generated group |
| `t` | as `t` in the diff; when the pane hides, the diff takes the keys back |
| Tab, Esc, `q` | back to the diff, with the same line on top |

The cursor starts on the row you last moved it to or jumped from in
this PR, by name, else on the file in view. Esc in the filter keeps it
on a row the text chose; with no text or no row it comes back to where
`/` found it. The diff's other keys (`[`, `]`, `n`, `v`, ...) do nothing
in the pane, and say `tab goes back to the diff`.

In the diff, `v` and `c` work as in the PR view. The `a` menu takes
the popup keys to move, Enter to choose and `esc` or `q` to close. It offers
resolve or unresolve only when GitHub lets you.

`d`, `C` and `T` act on the PR of the chosen row. They
open the same diff, checks and x-ray as in the list, on top of the view;
Esc comes back to the same row. On an issue row they act on the closing
PR it shows; with none they say why. Landed, activity and the path view's merged PRs know
the PR by its number: Git Console finds it first, as Enter does. A row with no
known PR (a direct push, an event whose PR is not known, a red branch,
a landed commit in search with no PR, an issue with no fix read, a
heading) does not offer them, except `C` on a landing, which opens its
runs. `C` on a red branch of `:ci` opens its commit in landed, as Enter;
the footer does not show it there. A landed commit in search opens `:landed` with Enter. While you
type or a dialog is open, a PR found late does not open: the header says
so.
In `:next`, on a `≃` line under a row, they act on the row's own PR, as `z` and `o` do.
`:ci` has the lists' keys: Enter opens the PR (it opened
the checks), `C` the checks, `p` the preview (it opened the PR). The
first `p` says so. Where the preview cannot show, `p` says `no room for
the preview here`. For one release `P` is the preview too.

A landing's runs open from landed. Enter and `C` open them on
a commit with no PR number; runs need only the commit's SHA. `C` also
opens them on a landing with a PR that did not pass (failing,
cancelled, running, no runs or not known): its `push` runs
sit on the merge commit, so the PR head's checks do not hold them.
Enter there still opens the PR, and `C` on a passing landing still
opens the PR's checks. On a commit inside a push whose CI is the
tip's, they open the tip's runs (`<tip> runs`, "the push's tip, with
<commit>"). Checks beyond the runs that failed (another CI app, a
commit status) show above them as `OTHER CHECKS ✗
buildkite/bun: 1 failed`. A force push that names a PR opens that PR. `o` opens the
chosen run, or the commit when the runs list does not reach it, and `o`
in the log the job. Enter on a run that passed reads nothing and says
why. `r` syncs.

Merged and closed PRs offer no review keys (`v`, `X`, `W`, `R`, `m`); a
comment and thread writes stay.
