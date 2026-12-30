# Issues

The contract for GitHub issues in ngt (NEX-420). Decided by the founder
on 2026-11-16 from the mockups in
`docs/research/engineering/67-mockups/issues.html`. Evidence:
`docs/research/engineering/67-issues.md`. Identity, cache and sync:
ADR 0034. Status: designed; triage v2 (decide fast, send once) and ADR 0034 accepted by the founder on 2026-11-16. Built: the data layer (NEX-421: the issue ID, the cache tables of schema step 74, the provider's issue reads, the tab sync in core and `[[issues.tabs]]`); the issues view with tabs 1 to 3, the Flow row, the preview, `/`, `f` and the scope, the PR view's Fixes line and Landed's `closes #n` (NEX-422); the CLI and MCP (NEX-425: `ngt issue list|show|status`, the issue writes, the tools `issues`, `issue_show` and `issue_status`; the contract is in `docs/specs/cli.md`). Triage (NEX-424: the tab, decide fast and send once, `ngt issue triage` and the MCP tool `triage_queue`; see "Built (NEX-424)" below). The issue view (NEX-423; see "Built (NEX-423)" below). The `:next` issue lane, issues per release, and issue types and fields (NEX-426; see their sections below "Links in other views").

## Why

Other tools list issues (gh-dash, ghr, octo.nvim). None shows an issue
as one step of the change flow: the PR that fixes it, the merge, CI on
main, and the release that ships it. ngt stores most of that chain
already. The issue view answers three questions at a glance: is
someone fixing it, did the fix merge, and which release ships it.

## Principles

The design principles of `docs/specs/design.md` hold. For issues also:

- **A fact or "not known", never a guess.** A closed issue with no
  closing PR says who closed it and how. It never says "no fix".
- **The fix chain is the row.** Labels and comment counts are in the
  preview and the view, not in the row.
- **Triage is a queue you can empty.** Each decision is one key, staged
  at once, sent through one confirm (see Triage).
- **Host text is data.** Titles, bodies, comments and label names are
  cleaned like PR text, never run, and tagged for agents.

## The issues view

A top-level view (`Component::view_key`), opened with `I` or `:issues`,
like Activity and Landed. It has the list, the shared preview from
120x30, `/` and `f`, the scope (`S`), and the large or small header.
Built (NEX-422):

- `I` is among the last keys of the header's grid and footer, as `S`,
  `Q` and `M`: no view's key gives way to it; `?` and the palette always list it.
  `:issues` is a command of the bar only; the shell says where it runs.
- The tab on screen syncs when the view shows it and its last good read
  is older than a focused poll, on `r`, and on the poll while the view
  is on screen, a poll after its last good read (none once the user is
  gone). When the view opens, the other tabs that are due sync once
  after it, so each tab counts its issues. The tab on screen is the
  user's own read: the GraphQL budget's reserve holds only the other
  tabs and the poll. An ask for the tab that syncs now is met by that
  sync: `r` starts no second read, and a background read the user now
  waits for goes before other background requests. A failed sync keeps
  every row; the banner says why and how old the rows are, and the
  header says the sync failed. A rate limit holds every tab and section
  of the account (`issues::sync_tab`).
- A sync the user waits for (the tab on screen, `r`) shows page by page,
  as a PR section does (NEX-169): a first page of 10 issues, then 25
  each, each page stored and shown while the tab is on screen. A page
  prunes nothing and is no sync: the count stays as it was (`?` before
  the first whole read) until the whole read is stored, and a walk that
  fails keeps the pages it stored. A background read is stored once,
  at its end. The first 3 pages go before other background requests.
- The pane splits where every other view's pane does
  (`preview::place`): below the rows from 120 to 149 columns, beside
  them from 150.
- Enter opens the issue view (NEX-423); `o` opens the issue in the
  browser.

### Tabs

| Tab | Default search | Holds |
| --- | --- | --- |
| 1 Assigned | `is:issue is:open assignee:@me` | issues assigned to me |
| 2 Reported | `is:issue author:@me`, open, or closed in the last 30 days | what I reported, and whether it shipped |
| 3 Mentioned | `is:issue is:open mentions:@me` | where someone asked me |
| 4 Triage | see Triage | issues in repos I can triage that wait on a member |

Each tab shows its count (NEX-405 rules: `?` before the first read, never
0; `(N of M)` in warn after a short read). Tabs 1 to 3 are searches; the
user can replace or add tabs in the config (`[[issues.tabs]]`,
`docs/specs/config.md`). A tab's query that is not an issue search is a
config error.

### The row (Flow)

```
 S FIX       REPO            # TITLE                               UPD
›◦ ✗ #4812  api-gateway  #4788 Sessions drop after token refresh u⋯ 12m
 ✓ ✓ #1212  billing      #1190 Invoice sync fails on a 502 in v3.8.0  2d
```

- **S**, the issue: `◦` open, `✓` closed as done, `-` closed as not
  planned, `=` closed as a duplicate. The ascii set has a letter for each
  (`o`, `+`, `-`, `=`). A closed issue whose reason GitHub did not give
  is `?`.
- **FIX**, the PR GitHub links as closing the issue, with that PR's own
  state, in this order of precedence: `✓` merged, `✗` CI failing,
  `☑` approved, `◉` open, `◦` draft. Several PRs: the first by that
  order, and `+N` after the number. Blank: no PR links the issue. `?`:
  the links were not read. When GitHub links more PRs than ngt stored
  (`fixes_total` above the stored fixes), the view treats which PR
  merged first as uncertain: a PR it did not read can have merged
  before the stored ones.
  Built (NEX-422, `issues::fix_of`): a failing draft is `✗` (CI first);
  a CI or review ngt could not read is never `✗` or `☑`; a PR closed
  without a merge comes last, as `-`; among merged PRs the first merged,
  else GitHub's order. With more PRs than read and none of those read
  merged, the glyph is `?` with the stored PR's number and `+N`: a PR
  not read could come first. With none read at all, `?` and `+N`.
- **Ship tag**, after the title: `in vX` (good) when a stable release
  holds the fix's merge commit; `in vX-rc.1ᵖ` (pending) when only a
  prerelease holds it, and the preview says `in vX-rc.1 (pre-release) ·
  no stable yet` (#927: a prerelease is a stop on the way, as for a PR,
  `follow.md` section 1; it is a prerelease by GitHub's flag or its
  name, `landed::is_prerelease`; the placement is among the stable
  releases, `issues::ship_placement`, by the rule of Landed's stable
  placement; a revert after the prerelease and before a stable release
  leaves the fix in the prerelease, and the revert words decide: the tag
  is muted, with `reverted`, and the preview says `in vX-rc.1
  (pre-release) · reverted by #12`, never "no stable yet"; in a repo
  that has only ever published prereleases, the prerelease is the end,
  as a PR's standing ends there: the tag is good, and the preview says
  `in v0.3.0-beta.2 (pre-release) · this repo publishes only
  prereleases`); `not released` (notable) when the repo
  has stored releases and none holds it yet; nothing when the repo has
  no releases or the chain is not known. Other tags: `not planned`,
  `duplicate`, `moved`, `blocked`, `agent` (the fix PR is a bot's).
  Built (NEX-422, `issues::ship_placed`): the fix of a closed issue is
  the last PR merged up to its close (#1016; before, the first merged: an
  issue opened again and fixed by a later PR then named the release of the
  first, microsoft/vscode#329316). When all merged after the close (a
  backport), and for an open issue, it is the first merged PR. It is
  placed against its repo's releases as Landed places a landed commit
  (`landed::first_release`: its number on the stored first-parent
  chain, its landing's time and when ngt read it). A merge commit Landed
  has not placed (a repo outside my world, or not read so far back),
  and GitHub linking more PRs than read, give no tag: the preview says
  why it is not known. A merge commit that a stored commit of its repo
  reverts (NEX-69) below its release's place is in no release: the tag
  is `reverted` (notable), and the preview says "merged, but its merge
  was reverted". When another merged PR was read, the next one is placed
  instead: for a closed issue back in time, then those merged after the
  close, else by merge time (a fix reverted, then landed again). The first
  release published that holds the fix and no revert of it keeps the
  fix (#662): the
  tags are `in vX` and `reverted`, the preview says `in v1.0 · reverted
  by #12`, also for an issue opened again; another merged PR that no
  commit reverts still goes first. A revert that a later commit reverts
  is not known. So is a revert with a commit after it on the stored
  chain whose message was not read: that commit could revert the revert
  ("its merge was reverted; whether a later commit undid the revert is
  not known"), and no later merged PR is placed instead. A revert off
  the stored chain is not known for the same reason. A release (or `not
  released`) holds only when the message of every commit after the merge
  on the stored chain, up to the release's base (the tip for `not
  released`), was read: else it is not known, since such a commit could
  revert the fix. This is the one placement that Landed, the PR's
  journey, `pr status` and `:xray path` give too (`cache-schema.md`,
  rule 23; #662). An open issue whose fix merged has no ship tag (GitHub
  closes an issue only on a merge into the default branch, or the
  issue was opened again): the preview says "merged, but the issue is
  open". An issue closed as not planned or as a duplicate shows no
  ship tag: the PR that links it did not fix it. Its preview says only
  where that PR is ("the linked PR is in v3.8.0; the issue was closed
  as not planned", muted), and `ship:released`, `ship:unreleased` and
  `ship:prereleased`
  (also `is:released` and `is:unreleased`, as landed says them, #671,
  and `is:prereleased`, as Shipped says it) leave it out. A fix in another repo
  names that repo's release: `in cli/go-gh v2.11.0`, `in go-gh
  v2.11.0` where the REPO column shows no owners; the preview names
  the repo too. The tags lose their brackets only where the
  terminal's tones show them (ADR 0005).
- **UPD**, the age of the last update. Change marks and the new-activity
  mark work as in the PR list (NEX-255, NEX-315).
  Built (NEX-422, `issues::changes`): a sync marks and tints a row new
  to the tab, a newer update, and a fix or ship that moved; a fix whose
  CI failed since, and an issue opened again, are escalations. GitHub's
  issue search gives no "read by viewer", so there is no new-activity
  mark yet.

### The preview

The issue's ref line, then Fix (each PR: number, author, CI, review,
open threads), Ship, Labels, Type, Assign (people and agents), Reply
(the first human member reply and its wait), Blocked, Sub-issues
(`3 of 7 closed`), the update line with the data's age, then the
description. Enter opens the issue view.

Built (NEX-422): the facts come from the row; the description and the
first member reply from one cache read (`Command::IssuePreview`), never
from the host. Fix lists each closing PR read, the one the row shows
first, with its review and CI at the read (open threads are not read by
the tab sync, so they are left out); a PR not read is counted. The CI is
that of the PR's own stored row when that was read at or after the closing
PRs (#714). GitHub's rollup of a closing PR can say passing, or no checks,
while workflows wait for approval, and the tab sync does not read its head.
So "CI passing" and "no checks" come only from that row, with its check
(`cache-schema.md`, rule 26); else the Fix says "CI not checked". With no
PR, Fix says what closed the issue, never "closed by hand" ("closed by
alice, no PR links it", "closed by commit 4f2a91c, and no PR links
it"). Ship words every `Ship` (not merged, merged and not released,
not known and why). Reply shows only when the issue's comments were
read (its detail, NEX-423): the first comment of an owner, member or
collaborator who is a person and not the reporter, `not known` when
older comments were not read. A part with nothing to say leaves no
row; Type shows only when not known (an older GHES). Status (#676) is
the first fact when GitHub names one (see "Issue status" below).

## The issue view

Opened with Enter on a row, `:issue <ref>`, or `#n` in the `:` bar when
`#n` is an issue. One column below 160 columns, two from 160 like the PR
view (facts left; description and conversation right).

Facts, in this order (a part with nothing to say leaves no row):

1. **Title** and the ref line: ref, state and reason, type, reporter,
   opened.
2. **State**: state, reason, who closed it and when, assignees, the age
   of the read.
3. **Fix**: one line per closing PR, with its title, author, and a
   second line with its CI (and why it fails, from the PR view's red-main
   facts), review and open threads. A close with no visible closer:
   "closed by alice, no PR links it". GitHub gives no closer both when
   none closed it and when the token cannot see the PR or commit that
   did, so the view never says "closed by hand" (review of NEX-421). A
   closer that is not known (an access error) says so. A close by a
   commit: "closed by commit
   4f2a91c". A close by a PR that GitHub does not list as closing: that
   PR, marked "closed it".
4. **Ship**: `in v3.8.0, released 2d ago`, or `merged 1d ago, not
   released (3 commits since v5.2.1)`, or `not known` with the reason.
5. **Journey**: opened, first human member reply, triaged (first label
   or assignee by a member), fix PR opened, merged, CI on main, released;
   each with the wait from the stage before. A total "report to release"
   when the chain is whole. Same drawing as the PR's Journey (NEX-385).
6. **Blocked**: the issues that block it, each with its state and fix.
7. **Parent** and **Sub-issues**: the parent with its progress; the
   sub-issues as a folded tree (`s` unfolds), each row with S and FIX.
8. **Labels**, **Type**, **People** (reporter, assignees, agents,
   participants count), **Updated** with the comment count, `+1` count
   and the data's age.

Then the description (markdown as in the PR view, hidden text folded,
hidden characters marked, NEX-161 and NEX-243), and the conversation:
comments with ` · new` since the last visit (NEX-315 rules), the author's
role (`member`, `reporter`, `bot`), minimized comments folded with their
reason, bot comments folded into one line (it says how many of them are
new, and `n` stops on it), and the timeline's events as
faint lines between them (labelled, assigned, PR linked, closed,
reopened, transferred, marked duplicate).

### Keys

| Key | Does |
| --- | --- |
| Enter | open the fix PR (a picker when there are several) |
| `d` / `C` / `T` | the fix PR's diff, checks, x-ray |
| `n` / `N` | next or previous new comment |
| `s` | unfold or fold the sub-issues |
| `b` | all text or folded |
| `c` | comment |
| `@` / `l` | assign, labels |
| `x` | close with a reason, or reopen (as `x` in the PR view) |
| the triage keys | `a`, `i`, `=`, `t`, `!`, `z` work here too, on this issue |
| `o` / `y` | open in the browser, copy the ref |

Writes follow ADR 0019. In the issue view a decision's confirm shows at
once; in the Triage tab decisions are staged (see Triage). Keys go into
`docs/specs/keys.md` when they are built.

### Built (NEX-423)

- **Reads.** The view reads the cache only (`Cache::issue_page`, parsed
  off the UI loop: the body and each comment as markdown). The host read
  is the CLI's `issue show --sync` read (`issue_records::read_issue`),
  then one read of what the issue names (`read_related`: its first 25
  sub-issues, first 10 blockers and its parent, each as an issue row with
  its closing PRs), only when its row names some. It runs on open when
  the cache does not hold the issue or its detail is older than a focused
  poll, on `r`, and each poll while the view is on screen. Every leave
  stops the reads (`IssueLeft`, by the view's target), also a leave
  before the view showed the issue; the visit is saved apart
  (`LeftIssue`), only when the view drew a detail. A failed read
  keeps every stored fact: the Sync line says why and how old the data
  is, the header says the sync failed. A ref the cache does not hold
  (`:issue cli/cli#1`, a Fixes line's `?`) is read by number.
- **Fix and Ship** are the row's: `fix_of` and the stored `ship`
  (`ship_placed`), so the view, the row, the CLI and MCP never disagree.
  The closing PRs' titles come with the tab read (`issue_fixes.title`,
  schema step 79; not read before it: no title). Why a fix's CI fails,
  its open threads and "3 commits since v5.2.1" are not read for issues
  yet: the Fix line says CI failing, the Ship line `merged, not released`.
- **Journey** is `issue_journey::of`, drawn as the PR's (NEX-385):
  first reply is `first_reply` (a member by the association GitHub shows,
  or a person who labelled, assigned or typed the issue, since a hidden
  membership reads as `CONTRIBUTOR`, #1016; only when the read reaches the first
  comment: GitHub's count above the comments held makes it not known);
  triaged is the first label, assignee or type a person who is not the
  reporter set (GitHub lets only people with triage access do that; a
  bot's never counts; only when the events read reach the first). Adding
  the intake label is not triage: it puts the issue in the queue
  (cli/cli's `cliAutomation`, a user account, adds `needs-triage`
  seconds after each report). The label is the Triage tab's (the
  config's, else found among the repo's labels); for a repo whose labels
  were not read, every intake name of rule 4 counts. The fix stages
  follow the PR whose merge decides the ship; CI on the
  default branch is that PR's landing (NEX-50); released is the row's
  ship, with its publish time when the landing was placed in the same
  release. Only a stable release is the release (#927): a fix only in a
  prerelease is not released (`in v2.0.0-rc.1 (pre) · no stable yet`),
  and once a stable release holds it, the prerelease is the stop it
  made (`v2.0.0 +3d · first in v2.0.0-rc.1`). In a repo that has only
  ever published prereleases, the prerelease is the release, at its
  publish time (`v0.3.0-beta.2ᵖ +3d · this repo publishes only
  prereleases`). Reverted after the prerelease, before any stable
  release: `reverted`. An issue closed as not planned or as a duplicate has no fix
  stages; a close no merged fix explains is a stage of its own. A wait
  that counts from a stage other than the one listed just before it
  names that stage: `triaged +5h after opened` when the first reply came
  later, `v3.8.0 +2d after merge` (a release counts from the merge).
- **Not yet:** `#n` in the `:` bar finds cached PRs only; Enter on a
  sub-issue or a blocker (each is a row with S and FIX, not a link).
- **Keys:** `c`, `@`, `l`, `x` and the triage keys act through the
  Triage tab's decisions (NEX-424): only on an issue the Triage tab lists
  (else the key says why, and that `o` opens it on GitHub), staged as
  there, and the confirm opens at
  once with this issue alone: the prepare step reads only this issue
  (`TriagePrepare { only }`), so the dialog and its end name only it.
  Other staged decisions stay staged for the tab's `w`, not read. Each
  read of the issue sends the queue again, so a decision made after it
  keeps the issue's newest update and is not held as changed. There is
  no write path of the view's own.

## Links in other views

- **PR view:** a Fixes line, first in the facts: each issue the PR
  closes, with its state, type, `+1` count and reporter. From the stored
  closing links (`issue_links`, step 54). Enter on it opens the issue.
  Built (NEX-422): from the PR's own stored closing links for its last
  update, which are the whole answer when they hold every link; without
  them, or when the PR closes more issues than they hold, also from
  every stored issue whose closing PRs name it (the issue tabs' reads,
  which can be older than an edit of the PR's body). An issue the cache
  does not hold shows its ref after `?`. The line comes again with each
  new read of the open PR. No stored link, no line: never "closes
  none". Built (NEX-423): `i` opens the issue, a picker when the PR
  closes several. Enter keeps its meaning there (the diff at the chosen
  thread). Since NEX-441 go to (`.`) lists the issue; `i` goes in the
  next release.
- **Landed:** a `closes #n` tag on a landing whose PR closes issues.
  Built (NEX-422): `closes #1190`, `closes cli/go-gh#12` for another
  repo, `closes #1190 +2` for more, from the same stored links. Go to
  (`.`) lists the issues (NEX-441); `i` opens them until the next
  release (a picker with several, NEX-423). Enter opens the PR.
- **Landed releases:** the issues each release fixed, from the same
  links. Built (NEX-426), see "Issues per release" below.
- **`:next`:** an issue lane, YOUR ISSUES: issues assigned to me whose
  fix needs me (my PR's CI failed, a review asked me), and issues where
  someone asked me since my last reply. Built (NEX-426), see "The
  `:next` issue lane" below.

### The `:next` issue lane (NEX-426)

YOUR ISSUES is a lane of `:next`, after WAITING ON ME and before YOUR
MOVE (the mockup). Its rows are issues; every rule reads stored facts
only, and a fact ngt did not read is "not known", never "no".

**Where the rows come from.** Two built-in issue searches, with the
default tabs' queries, so they share the tabs' rows: Assigned
(`is:issue is:open assignee:@me archived:false`) and Mentioned
(`is:issue is:open mentions:@me archived:false`). `:next`'s full sync
(the view on screen, `r`, `ngt next --sync`) reads both, then the
detail of at most 10 mentioned issues whose stored detail is missing or
older than the issue's last update (`next::ISSUE_DETAILS`). The alert
round reads neither. A moved issue is in no lane.

**The fix needs me** (an open issue of the Assigned search). For each
open PR that GitHub links as closing the issue (the stored closing
PRs, `issue_fixes`):

1. `fix_ci_failed`: the PR is mine and its CI failed.
2. `fix_changes_requested`: the PR is mine and a reviewer asked for
   changes.
3. `fix_review_asked`: the PR asks my review, and my review did not
   answer the ask (a WAITING ON ME row with `review_requested`).

"Mine" is the PR's author login, the account's login. For rules 1 and
2 a PR in my PRs' search speaks through its own `:next` row
(`ci_failed_on_mine`, `changes_requested_on_mine`), so the two lanes
never disagree; else the closing PR's review at the tab read counts, and
its CI as the Fix says it. Not known: the closing PRs were not read; GitHub links more PRs
than ngt read and no PR read gives a rule; a PR of mine whose CI or
review was not known at the read and that is not in my PRs' search.
"No PR yet" is no rule: the Assigned tab lists those.

**Someone asked me** (an open issue of the Mentioned search). The words
are the stored detail's: the description (the reporter's, at the
opening) and the stored comments. A word asks me when it is not mine,
GitHub did not hide it (minimized), and its text names `@<my login>`
outside code (a fenced block or an inline code span), with no letter,
digit, `-` or `_` right after the login and none of these or `/`
right before the `@`. My last word is my newest comment, or the
description when I reported the issue. The issue asked me when a word
that asks me comes after my last word; the wait counts from the first
such word. A bot's word counts too, and the row says it is a bot's.
PR rows of `:next` use the same rule (`next::asks`, NEX-372), and its
known limits hold here too (`docs/specs/design.md`, "Known limits of
the rule"): a word counts at the time it was written, so a comment
edited later to add `@me` asks nothing, and `@me` in a quote or an
HTML comment asks me.
The rule is known only when the detail was read at or after the
issue's stored last update, and either my last word is among the
words read, or every comment was read, or a word that asks me is among
them (a word read is newer than any word not read). Else it is not
known. The detail read takes the newest 1,000 comments (10 pages), so
"older comments not read" means an issue of more than 1,000 comments:
there, with no word of mine and no ask among the newest 1,000, the rule
stays not known; another read gives the same answer (a known limit,
review of NEX-426). A word whose author GitHub did not give names no
account: `asked_by` says `null`, the TUI `(unknown)`, never the user
`ghost`.

**The row.** S and FIX as in the issues view, the ref, the title, WHY
(`assigned · your PR #4812 fails CI`, `assigned · changes asked on your
PR #4812`, `assigned · PR #4812 asks your review`, `lena mentioned
you`, `lena and 1 more mentioned you`, `github-actions (bot)
mentioned you`), WHO (the reporter, from 120 columns) and WAIT: since the
first word that asked me or since the row of a closing PR waits on me, the
oldest; `?` when one of them is not known (NEX-441). The lane's order: as
WAIT reads, the oldest first; then by the issue's last update, the oldest
first; ties by the issue's ID. Enter
opens the issue view, `o` the issue on GitHub, `y` copies the ref.

**One row for one piece of work** (NEX-458, founder 2026-12-30). A closing
PR's own row can say an issue's work (`IssueRow::covered`): each closing PR
that needs me has a row in the queue with the same reason, and ngt knows
that no one asked me on the issue. It knows that from the issue's stored
comments, or from the Mentioned search: that search read every match after
the issue's last update and did not give the issue. The issue then has no
row in the TUI or in human output, and no count holds it. The PR's preview
names it (`Fixes #4788 Sessions drop… · assigned to you`, with the repo when
it is not the PR's). A snoozed PR says it too, and so does a stale one in
its fold: the issue does not come in its place. Where a PR's row is not
there, the issue shows again, and counts: the scope leaves the PR out, or
only the issue passes the `/` filter. A PR that the scope leaves out counts
as outside it, also when its issue shows. JSON keeps each `issue` record,
marks such a one `covered: true`, and gives it last, so `--limit` cuts it
first.

**Snooze.** `z` snoozes an issue row in the snooze file of `:next`,
keyed by the issue's ID (`issue:gh:…`), so no PR snooze changes. The
fingerprint is `fix=<codes>|asked=<ms>`: the fix rules that hold, and
the time of the newest word that asks me (`asked=` only when known).
A snooze holds while every fix rule now held was held when snoozed and
no newer word asks me; a row whose asks are not known now compares
the fix rules alone. An issue that leaves the lane drops its snooze
only after both issue searches synced whole, and only when it left
the searches or is known to have no rule: an issue still in a search
that the lane cannot judge now (its comments changed since their read,
its fix not read) keeps its snooze.

**Not known.** The tabs line counts the issues it could not tell, each
once (`1 issue not known (fix or asks)`), and `r` syncs. A failed issue
search fails nothing else: it is stored with its tab, the header's
problem line says `your issues not read: …`, the lane's head says
`last read failed`, and the other search still runs.

### Issues per release (NEX-426)

Landed's release heads among the rows name the issues the release
fixed: `── v2.103.3 · released Mon 26 Oct 20:20 · fixes #1190 #1204 +2
──`. The view reads stored facts only; the landed sync reads the links
(below):

- A release's own commits are the chain commits whose first release
  (`landed::first_release`, by publish order) is it, wherever they sit
  on the chain: a patch release published later can tag an older
  commit, and takes none of the release before.
- The issues are those the PRs of those commits close: the PR's stored
  closing links for its last update (`issue_links`, step 54, from the
  PR view and `:next`; `landed_pr_closes`, step 81, from the landed
  sync), and the stored closing PRs of the issue tabs' reads
  (`issue_fixes`, merged).
- The landed sync reads them (#613): after it maps commits to PRs, it
  reads `closingIssuesReferences` (25 issues a PR) of each landed PR in
  reach whose links are not stored for its last update. PRs whose
  landing a placed release holds go first (a release head names their
  issues), then the PRs of the sync's new landings, then the newest.
  50 PRs a query (1 point and about 0.8 s on cli/cli, 2026-11-18), at
  most 100 a repo per sync; the rest wait for the next syncs. While the
  token's GraphQL budget is under its reserve, the read waits. A failed
  read stores nothing and keeps the links not known; a rate limit holds
  the account as any landed read does. An organization that keeps an
  issue from the token (SAML, OAuth app restrictions) marks only that
  PR's list as more than read, and fails no sync. A PR GitHub has no
  merged PR for (gone, or not merged) is not read again, and keeps its
  release not known. A read that fails for a reason the same query meets
  again (a malformed answer) waits 1 hour, then 6, then stops. A merged
  PR's links are read again only when the stored PR row shows a later
  update: with no PR row, never (a known limit; a merged PR keeps its
  closing links).
- The list is whole only when a release published before it holds the
  stored chain's lowest commit (so commits older than the stored chain
  are not its own; the chain starts at the oldest landing, not at the
  branch's first commit), the stored chain has no gap up to its base,
  every chain commit up to its base that no release published before it
  holds is stored as a landing with a known PR link and a known first
  release, and each PR's closing links are stored for its last update
  with no more issues than read. A push with no PR closes nothing
  through a link. Fixed (#613, live on cli/cli): the rule counted the
  chain from 1 and every commit up to the base, so a pruned chain or a
  missing landing under an older release made every list "not known".
- Only the releases that can head a row of the window are read (a base
  at or above the window's oldest landing), and only their PRs' links:
  Landed shows a window, not every release (review of NEX-426).
- A whole list with issues: `fixes #1190 #1204 +2` (another repo's
  issue with its repo). A list not whole: `fixes #1190, more not
  known`, or `fixes ? not known` with none known. Never "fixes none"
  and never 0: a whole list with no issue says nothing.
- Agents (#614): `ngt landed` prints a `release` record for each
  release head among its printed rows, from the same core read and the
  same placement (`landed::Heads`): `fixes` (each issue as
  `owner/name#n`, or `"unknown"` with none known and the list not
  whole) and `fixes_whole`. `docs/specs/cli.md` has the fields.

### Issue types and fields (NEX-426)

- **Type**: GitHub's `issueType` (every host ngt supports). The row's
  tags end with it (muted), the preview's and the view's ref lines name
  it. Not read: the preview and the view say `Type ? not known`.
- **Fields**: GitHub's issue fields (`issueFieldValues`, the first 20 of
  an issue): text, number, date, single select, and multi select. Read
  on github.com, GHE.com and GitHub Enterprise Server 3.21 and later
  (#614). GHES 3.19 and 3.20 have no issue fields, and 3.21 has no
  multi select: a server's issue reads go by its version, which ngt
  reads once per connection from `GET /meta` (`installed_version`, 1
  REST request, no GraphQL point). 3.21 gets the fields without multi
  select (it has no such field), 3.22 and later all of them. On 3.19
  and 3.20, and on a server whose version ngt cannot read (no `/meta`,
  no version in it, not JSON, a refusal; kept for the connection), the
  fields are not read, and the preview and the view say `Fields ? not
  known` (also for a row stored before schema step 80, until its next
  read). A read of `/meta` that fails in a way that can pass (network,
  HTTP 5xx, a rate limit) fails the issue read that needed it, so it
  stores nothing; for 5 minutes after it the issue reads go without
  fields, then ngt asks again. A host that refuses the fields, and
  nothing else, does not fail the read: ngt reads once more without them,
  says so in the log, and asks for them no more on this connection (item
  3 of #614). Only a refusal that stays counts: the token may not read
  them (`FORBIDDEN`), or the host has no such field (`undefinedField`).
  Any other error on them fails the read, as before. A read that did not
  ask for the fields leaves them not known: the stored ones would show
  under this read's age. Read with none
  set: no line. Each value is host text, cleaned like a title. The
  weekly schema check validates each server read against the GHES
  versions it goes to.
- The preview and the view list each field as `Name value`, ` · `
  between them, in GitHub's order (`Priority P1 · Effort 3 · Start
  2026-11-20`), and `N more` when GitHub has more than ngt read. The
  row's tags show the values of single select fields only, after the
  type (`P1`): they give way first when the title needs the room.

### Issue status (#676)

GitHub's `Issue.status` (a public preview from 2026-11-13, no preview
header): a status that the repo names (`Backlog`, `In review`, `Done`)
in one of GitHub's categories (`backlog`, `planned`, `started`,
`completed`, `not_planned`, `duplicate`; GitHub says that new ones can
come). It is read with the row on github.com and GHE.com, beside the
dependency summary (`issue_status.graphql`). No GitHub Enterprise Server
has it (3.19 to 3.23): a server's reads do not ask, and the status stays
not known there. `null` from GitHub: the issue has none, or its repo has
no issue statuses; ngt says none, never a status it guessed.

- The preview's first fact and the view's line under State: `Status
  In review`, the name as GitHub gives it, host text cleaned like a
  title. No line when GitHub names none, and no line when it is not
  known (a GHES, a row stored before schema step 95 until its next
  read, or a later read of the state alone): on a GHES the line could
  only ever say "not known".
- A category key new to ngt keeps the status by its name; only its
  category is not known, and the log says so once per read (with no
  host text). A status with no name or no category is not known.
- A read that did not ask for the status leaves it not known: the
  stored one would show under this read's age.
- The status is a preview, so GitHub can withdraw or rename it. A host
  that refuses it, and nothing else, does not fail the read: as for the
  issue fields (#614), only a refusal that stays counts (`FORBIDDEN`, or
  `undefinedField`), at the status's place in the query. ngt reads once
  more without the status and without the fields, says so in the log,
  and asks for neither again on this connection. Both are then not known,
  never none.
- `/` takes `status:` (the name, as `type:`): a status not known passes
  neither `status:x` nor `-status:x`.
- `issue show` and `issue status` give `status`, `status_category` and
  why each is `unknown` (`docs/specs/cli.md`).

## Triage

The Triage tab is a queue a maintainer can empty. It answers one
question per issue: does it wait on us? It is built from stored facts:
who spoke last, and when. Evidence: research 67, part 2 (Triage Party,
Linear, Kubernetes, Rust, VS Code, Neovim; three repos measured).

### Which repos

A repo is in the tab when its issues are on and the viewer's
`viewerPermission` is `TRIAGE`, `WRITE`, `MAINTAIN` or `ADMIN`, among
the repos of "my world" and the scope. The config can add or remove
repos (`[issues.triage] repos`). No config is needed on first run. A repo
that limits new issues to collaborators (`issueCreationPolicy`) says so
in the preview.

### Who is who

- **Member:** a comment or action by `OWNER`, `MEMBER` or
  `COLLABORATOR` (`authorAssociation`), or by a login in the repo's
  `maintainers` list in the config. The list exists because a private
  org member can show as `CONTRIBUTOR` or `NONE`.
- **Bot:** `author.__typename` is `Bot`. A bot never counts as a member
  reply, and a label a bot set never counts as triage.
- **Reporter:** the issue's author.

### The queue rule

An open issue waits on us when one of these holds:

1. **New:** no member commented, and no member set a label, type,
   assignee or milestone since it was opened.
2. **Reporter replied:** a member asked for information (the repo's
   "needs info" label, or ngt's local state), and the reporter's comment
   is the last one that is not a bot's.
3. **Question after us:** someone who is not a member wrote after the
   last member comment, and the issue is in the window (default: updated
   in the last 30 days).
4. **Intake label:** it has the repo's intake label (`needs-triage`,
   `triage-needed`, `status: needs triage`; found from the repo's labels,
   or set in the config).
5. **Reopened** by someone who is not a member.

It leaves when a member comments, labels, types, assigns, closes or
transfers it. "No label" is not a rule: templates and bots label most
new issues (research 67: cli/cli has 0 unlabelled among its newest 50
open issues, and 42 with no human member reply).

When the stored comments do not reach back to the last member action
(only the last N are read), the row says `member reply: not known`, and
the issue stays in the queue with that reason. It never says "none".

### Lanes

| Lane | Holds | Order |
| --- | --- | --- |
| REPORTER REPLIED | rule 2 | oldest wait first |
| NEW | rules 1, 4, 5 | oldest wait first |
| QUESTIONS | rule 3 | oldest wait first |
| GITHUB SUGGESTS | issues with pending GitHub agent suggestions (`has:suggestions`) | newest first |
| STAGED | issues with decisions not sent yet | as decided |

Folded below: WAITING ON REPORTER (count, and the days each waits) and
SNOOZED (count; the second tab of the queue, as in `:next`).

### The row

```
 WAIT  REPO           # TITLE                         REPORTER     LAST          WHY
›  3d  billing    #1219 Tax ID missing on PDF invoi⋯  pia-lund     bot 3d        new · first issue
```

- **WAIT:** the time since the reporter's last comment that no member
  answered. Warn from 3 days, alert from 7 (`[issues.triage] warn_days`,
  `alert_days`). This is the response time a maintainer is measured by.
- **LAST:** who spoke last and when: `member`, `reporter`, `bot` or
  `other`.
- **WHY:** the rule, and facts as tags: `first issue` (first-time
  author), `no template`, `hidden chars`, `N links`, `similar #n`. Facts
  only, never a score, and never an issue hidden by them.

### The preview

Who spoke (first member reply and its wait, last member, last reporter;
comments by member, reporter, bot, other), state, type, labels,
assignees, linked PRs, up to three similar issues (marked "similar",
never "duplicate"), GitHub's pending suggestions with their confidence
and reason, the description (folds kept, hidden characters marked) and
the last three comments that are not a bot's. The pane shows at most 40
lines and 200 rows of the description and 8 lines and 40 rows of each
comment, and says when more is not shown. It takes the place of every
view's preview (#735, `docs/specs/design.md`): how old the facts are
stays in its last row below the issues. Another issue shows from its
top. The keys row lists only
what the viewer may do here (`viewerCanLabel`, `viewerCanClose`, and so
on).

### Decide fast, send once

A key decides at once; nothing goes to GitHub until the user sends.

1. **Decide.** Each key below stages a decision on the row. The row moves
   to STAGED with its writes in words (`close as duplicate of #1190 ·
   comment`), and the cursor goes to the next row, never to the top.
   Pickers open at the last choice (the keep-position rule).
2. **Undo.** `u` takes back the last staged decision; Enter on a staged
   row edits it. Staged decisions are kept in the account's cache, so a
   quit loses nothing.
3. **Send.** `w` shows one dialog: every staged write, issue by issue,
   and what else happens. Before it shows, ngt reads each issue again
   (the prepare step of ADR 0019). An issue that changed since the
   decision (a member replied, it closed) is marked "changed since you
   decided" and left out unless the user keeps it. The default is No;
   `y` sends.
4. **Send once, one at a time.** Each write is sent once, never retried.
   A row shows `sending`, then the host's answer. A failure puts the row
   back with the error. A rate-limit error stops the rest, a permission
   error the rest of its repo, and the dialog says which writes were not
   sent.
5. **After.** Each sent decision offers its inverse (reopen, unlock,
   the labels and assignees it changed) as a new staged decision.

In the issue view the same keys stage one decision, and its confirm
shows at once.

### Keys

| Key | Decision | GitHub writes |
| --- | --- | --- |
| `a` | accept: type and labels from a picker; removes the intake label | labels, type |
| `l` | labels | add and remove labels |
| `@` | assign: me first, then people GitHub suggests | assignees |
| `i` | needs info: a saved reply, and the repo's "needs info" label | comment, label |
| `=` | duplicate of: similar issues first, then any number | `closeIssue(DUPLICATE, duplicateIssueId)`, optional comment |
| `x` | close: done or not planned, with an optional saved reply | `closeIssue(stateReason)`, comment |
| `c` | comment: a saved reply or free text in `$EDITOR` | comment |
| `t` | transfer to a repo the viewer can triage | `transferIssue` |
| `!` | spam or slop: minimize as spam or low quality, close as not planned, lock as spam (each a choice) | `minimizeComment`, `closeIssue`, `lockLockable` |
| `z` | snooze: 1 day, 3 days, a week, a date; wakes early on new activity that is not a bot's | none (local) |
| Space | mark the row; a key then decides for every marked row | as the key |
| `u` | undo the last staged decision | none |
| `w` | send the staged decisions | as staged |

Saved replies come from the viewer's GitHub saved replies and from
templates in the config (`{reporter}`, `{repo}`, `{duplicate}`). A
template never takes host text the preview does not show. GitHub's are
read once per account. While a stored rate limit holds, nothing is asked
(#740). The dialog then shows the config's and says why, as after any read
that failed, and its next opening asks again.

### Empty and failure states

- Empty: `Nothing waits on you · 5 repos · synced 2m ago`, never a blank
  list.
- A repo whose read failed keeps its rows with their age, and the header
  names it. A repo not read yet counts `?`.
- A repo that a whole, successful read says is lost (gone for the token,
  no triage permission, archived, issues off), and one the tab looks at
  no more, shows no row at once. Its rows leave only when it stayed so
  for 30 days of syncs and its last good read is that old too (#645,
  rule 7 of `docs/specs/cache-schema.md`): a cut read never gives old
  rows back, so one wrong answer must not lose them. A lost repo is read:
  its permission and labels stay known. The issues are deleted 30 days
  after their last read. Decisions staged on them stay.

### Built (NEX-424)

What the build settled, and where it differs from the text above, with
the evidence:

- **Reads.** The tab reads each repo's own `issues` connection, never a
  search: every open issue, newest update first, at most 100 a repo
  (`triage::REPO_LIMIT`). The read has no window: rules 1, 2, 4 and 5
  have none, and a 30-day window hid every older issue no member ever
  answered while the read said it was complete (review of #610:
  sharkdp/hexyl had 22 open issues, 1 updated in 30 days, 6 with no
  comment at all). When that read is cut, a second walk reads the
  newest 100 open issues with the intake label (cli/cli had 168 open
  `needs-triage` issues, 2026-11-17). A walk is whole only when it gave
  as many issues as GitHub counts and the count did not change between
  its pages (#645): the order is newest update first, so an issue updated
  during the walk moves past the cursor and is in no page, also with the
  same count. A read that is not whole removes no row by itself (review
  of #655): the state read below decides. The empty state and
  `repos[].complete` say that the repo was read in part; with at most 100
  open issues (`repos[].total`) they say that its issues changed during
  the read, never that older ones are not known.
- **Rows a cut read did not return** (#645). Such a row can be closed
  now. After a read that is not whole, the sync reads the state of the
  rows the queue shows that the read did not return, by node ID: `state`,
  `updatedAt` and the repo (`Provider::issue_states`). A closed issue,
  one GitHub has no node for, and one that answers from another repo (it
  moved) leave. An open one with the update its facts are from is
  current. An open one that GitHub updated since says `updated since ngt
  read it`: who spoke last is not known; so does any row whose newest
  update the cache holds is later than its facts' (a detail or a tab read
  of the issue). Any other row (past the bound, a failed read, kept from
  the token by an organization, a part of the answer ngt cannot read)
  says `open? not read again`. Neither shows a wait (`?`) or counts one:
  they come last in their lane (in GITHUB SUGGESTS the rows not read
  again), the tab's count leaves out the rows not read again, and its
  note counts them (`3 not read again`). WAITING ON REPORTER counts its
  unknown ones apart. The preview says `open or closed not known` and
  when it was last read open. The rows show once, after the state read.
  A failed state read changes no row, stops no other batch, and is stored
  as the repo's error: the banner and `repos[].error` say why.
  Bound and cost: at most 200 rows per repo and sync
  (`triage::UNSEEN_MAX`), 100 per request, 1 point and about 1 s each
  (cli/cli, 1,083 open issues, 2026-11-24; a dry run of 100 IDs: cost 1).
  The rows not read for the longest time come first. A cut repo cost 4
  to 8 requests and 8 to 16 points per sync before (2 points per page of
  25); now at most 2 requests and 2 points more. A whole read costs the
  same as before.
  Known limits. With N rows past the walk that the queue shows, every one
  is read within ceil(N/200) syncs, so a closed one leaves by then; with
  more than 200, the rest always say `not read again`: such a repo is
  never whole. A row updated since its facts keeps its old facts until a
  walk returns it again. Rows that wait on nobody are not shown, so no
  state read asks for them: they stay members until a whole read. Those
  no read reached in the 30 days before the repo's last good read leave
  (not one with a decision), but only after a sync that read the state of
  every row the queue shows: no failure, none past the bound, an answer
  for each.
- **A state read holds everywhere** (review of #655). What a state read
  (or a whole read that did not return the issue) said is stored beside
  the row (`issue_state_reads`) until a newer read of the issue. The
  issue view, the tabs, `:next`, `similar`, `issue list`, `show` and
  `status` say "closed" (why, when and by whom is not known) or "open or
  closed not known", with that read's time, never "open". A similar
  issue that its repo's last triage read did not reach is not "open"
  either. A moved or deleted issue and one a whole read did not return
  are "not known": ngt does not guess which.
- **A decision stays on screen when its issue leaves** (review of #655):
  a staged one, and one that may have gone out, keeps its row in its
  lane, with `not open on GitHub now`. The daily prune keeps its issue.
  One whose issue the cache does not hold (after a rebuild) is counted
  (`1 decision not shown: check GitHub`, `decisions_not_shown`).
  Per issue: the newest 10 comments (who, association, kind, when), the
  text of the newest 3, the newest 20 events that can be triage, and
  the pending suggestions. 25 issues with these facts were 157 to 229
  KB, 2 points with `rateLimit` asked and about 3 s, with or without
  the window (cli/cli, astral-sh/uv, 2026-11-17). Cost: a busy repo
  already filled the 100 within 30 days (cli/cli had 140 open issues
  updated in 30 days, astral-sh/uv 123): 4 pages, as before. A quiet
  repo reads up to 4 pages where the window read 1. The repos' facts
  (permission, issues on, labels, types, `issueCreationPolicy`) are one
  `nodes` read per 50 repos. A repo's read fails or succeeds alone.
- **Labels past the first 100** (#645). The repos' read takes the first
  100 labels by name, and looks every name ngt knows up by itself
  (`label(name:)`): 0 points more, and 0.5 to 1.5 s more for 50 repos
  (2026-11-24). It finds microsoft/vscode's `triage-needed` among 747.
  The lookup minds the case, so a repo with more labels than read and no
  known name found has no *known* intake or "needs info" label: ngt
  never says it has none. An issue that carries a known name still waits
  by rule 4 (or counts as asked, rule 2), and `a` removes that label.
  Name the label in the config to make it known.
- **Who is who, for events.** Timeline events carry no
  `authorAssociation`. GitHub lets only people who can triage set a
  label, an assignee, a type or a milestone, so an event by a person
  who is not the reporter counts as a member's. Labels an issue
  template sets show as the reporter's own (live on cli/cli and uv:
  `bug` labelled by the reporter at the opening second), so they never
  count. A member's own issue is not new. The viewer counts as a member
  of a repo it triages.
- **First member reply** is known only when every comment was read:
  the first member among the newest 10 is not the first (review of
  #610: a row said +6d, GitHub's first member reply was +1d). Else the
  preview says "first: not known" with the last member, and the records
  say `member_reply: unknown`.
- **WAIT** counts from the first word no member answered (the opening
  counts), as the mockup's REPORTER REPLIED row shows (5d, the reporter
  last spoke 2h ago); else from a reopen, the intake label's event or
  the suggestion. A row with none of these has no WAIT.
- **GITHUB SUGGESTS** takes an issue with pending suggestions out of
  NEW and QUESTIONS (the mockup); REPORTER REPLIED stays first. GitHub
  gives a rationale, no confidence (introspection, 2026-11-17): the
  preview shows the rationale, never a percentage.
- **Tags.** `first issue` is `first-timer`: GitHub's association
  (`FIRST_TIMER`, `FIRST_TIME_CONTRIBUTOR`) says the author never
  committed there; whether it is their first issue is not read. `no
  template` is not built (a follow-up). `similar #n` and the `=` picker
  come from the cache's search index (titles that share two words or
  more, same repo), not from GitHub's semantic search (a follow-up).
- **`@`** offers you, then members who replied in the repo, then any
  login; GitHub's `suggestedActors` is not read (a follow-up).
- **`!`** hides the reporter's comments: GitHub cannot hide an issue's
  own description (`Minimizable` is comments, reviews and review
  comments only; introspection, 2026-11-17). The picker says so, counts
  the reporter's comments it hides (those read, not hidden yet), and
  says when older comments were not read: the reporter's among them
  stay. A GitHub Enterprise Server
  (3.19 to 3.22) has no `LOW_QUALITY` classifier: there the picker
  offers only spam. The hide is sent after the close and the lock, so a
  refused hide stops only itself.
- **Enter on a staged row** lists its writes: `d` drops one, `D` all.
  It does not reopen the picker.
- **Send.** The prepare step is the write core's (`issue_writes`,
  NEX-425), one context read per issue; a changed issue is read whole
  once more to say what changed. Just before an issue's first write,
  its `updatedAt` is read again (1 point): one that changed while the
  dialog showed is not sent and is staged again (review of #610; the
  CLI's `--confirm` reads again at send time too). A lost answer, a
  rate limit or a refused token stops the rest. A write GitHub refuses
  for want of permission (its `FORBIDDEN`, which it gives per repo), or
  an organization's denial, stops the rest of that repo's issues: they
  are not tried, the dialog says why, and they stay staged; another
  repo's writes still go (review of #610). Another refusal stops only
  its issue. Before an issue's first write its decision is
  claimed in the cache (kind `sending`, matched on its place and time):
  a second ngt on the same cache, or a stale plan, gets nothing, so a
  decision goes out once. A decision of which anything went out leaves
  the stage, also after a lost answer, so ngt never sends it twice; one
  of which nothing went out is staged again, to edit or send again. A
  send that stops between a write and its end (a crash, a quit) leaves
  the claim: the row shows in MAY HAVE GONE OUT · CHECK GITHUB, never as
  staged; no batch takes it, and `k` cannot keep it. Enter lists its
  writes, `D` drops it, and a new decision replaces it. After a send,
  `u` stages the inverse of the last sent decision, also from the dialog,
  which offers it only when its own send left one (#684).
- **The inverse** takes back the steps sent, not the decision: a label or
  an assignee that was there before the send is in no step, and stays. A
  comment, a type (`SetType`) and hidden comments (`Minimize`) are not
  taken back, and whether a reopen drops the duplicate mark is not known:
  the dialog and the undo's confirm name them. A decision that reopens
  (`Reopen`) or transfers has no inverse, and neither has one that only
  comments, sets the type or hides. The issue need not be in the queue
  any more (a close takes it out): the inverse carries the `updatedAt`
  the read after the send gave, so `w` holds it after a change made
  since, and names who closed it or the newest comment after that time,
  never the close it takes back. When that read failed, it carries the one before the
  send, and `w` holds it. `u` again takes the staged inverse back and
  keeps it. One that could not be staged is kept, and the tab says so and
  why while `u` would try it again. The inverses that are not
  staged live in memory only: a new decision drops them, and so does a
  quit. What a staged inverse leaves is stored with it (`leaves` beside
  each of its writes in `writes_json`, #747): the confirm names it while
  the decision still holds one of them, also after a restart.
- **The empty queue** points to the first tab by its name in the config.
- **Local state.** "Needs info" sent from `i` is stored
  (`issue_triage_asked`), so rule 2 holds without the repo's label.

### Agents

MCP `triage_queue` returns the queue with each row's rule and facts;
`issue_show` returns the issue with host text tagged. An agent proposes
decisions through the write plan; a person sends them (`--allow-writes`
and the confirm, as every write). No MCP tool transfers an issue
(founder, review of #603): a transfer moves an issue, and the text a
reader there sees, across an audience boundary, and issue text is
untrusted and can steer an agent. A person runs `ngt issue transfer`
in a shell; adding it to MCP later is additive.

## CLI and MCP

- `ngt issue list [--tab <name>] [--repo <r>]`, `ngt issue show <ref>`,
  `ngt issue status <ref>` (the fix chain), and the writes as `ngt issue
  comment|label|assign|close|reopen <ref>`, each with a plan and
  `--confirm` (bulk: a dry run first).
- MCP: `issues`, `issue_show`, `issue_status`; writes through the
  existing write plan tools, only with `--allow-writes` (NEX-425: the
  kinds `issue_comment`, `issue_label`, `issue_assign`, `issue_close`
  and `issue_reopen` of `pr_write_plan` and `pr_write_send`). `ngt
  issue transfer <ref> <owner/name>` is a write too, in the CLI only;
  its plan says the issue moves.
- Records follow `{meta, items, end}`. Titles, bodies, comments and
  label names are in `meta.untrusted_fields`. A fact ngt does not know is
  `"unknown"` with a reason field, never `null` or a default.
- The fix and the ship of `issue list`, `issue status` and their MCP
  tools come from the code of the view (NEX-425): `fix` is
  `issues::fix_of` (`merged`, `failing`, `approved`, `open`, `draft`,
  `closed`), and `ship` is the ship the cache places for the row
  (`issues::ship_placed`, the same read as the view's). A ship the row
  shows no tag for, because the issue was closed as not planned or as
  a duplicate, is `not_claimed`; `reverted` and `merged_open` are as
  the preview says them; `ship_pr` names the PR whose merge decides,
  so a fix in another repo names that repo, and the record takes that
  repo's trust label too (#621). `docs/specs/cli.md` lists
  every value. A test reads one store through both and compares them
  (`issue_ships_say_what_the_issues_view_says`).

## Tests each part must have

- Snapshots at 80x24 and 200x50 and with the ascii icons for the view,
  the issue view and the triage tab; a painted snapshot for the row's
  colours; a frame-budget test at the list's limit and at a long
  conversation.
- Sync: a failed, partial, 403, 429, timeout and malformed answer leave
  the cache unchanged; a tab prunes only after a complete read.
- The fix chain: fixtures cut from real answers for each close kind
  (linked PR, by hand, by commit, by an unlinked PR) and each ship state.
