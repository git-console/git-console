# Issues

The contract for GitHub issues in ngt (NEX-420). Decided by the founder
on 2026-11-16 from the mockups in
`docs/research/engineering/67-mockups/issues.html`. Evidence:
`docs/research/engineering/67-issues.md`. Identity, cache and sync:
ADR 0034. Status: designed; triage v2 (decide fast, send once) and ADR 0034 accepted by the founder on 2026-11-16. Built: the data layer (NEX-421: the issue ID, the cache tables of schema step 74, the provider's issue reads, the tab sync in core and `[[issues.tabs]]`). No view, CLI command or MCP tool yet.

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
  planned, `=` closed as a duplicate. The ascii set has a letter for each.
- **FIX**, the PR GitHub links as closing the issue, with that PR's own
  state, in this order of precedence: `✓` merged, `✗` CI failing,
  `☑` approved, `◉` open, `◦` draft. Several PRs: the first by that
  order, and `+N` after the number. Blank: no PR links the issue. `?`:
  the links were not read. When GitHub links more PRs than ngt stored
  (`fixes_total` above the stored fixes), the view treats which PR
  merged first as uncertain: a PR it did not read can have merged
  before the stored ones.
- **Ship tag**, after the title: `in vX` (good) when a stored release
  holds the fix's merge commit; `not released` (notable) when the repo
  has stored releases and none holds it yet; nothing when the repo has
  no releases or the chain is not known. Other tags: `not planned`,
  `duplicate`, `moved`, `blocked`, `agent` (the fix PR is a bot's).
- **UPD**, the age of the last update. Change marks and the new-activity
  mark work as in the PR list (NEX-255, NEX-315).

### The preview

The issue's ref line, then Fix (each PR: number, author, CI, review,
open threads), Ship, Labels, Type, Assign (people and agents), Reply
(the first human member reply and its wait), Blocked, Sub-issues
(`3 of 7 closed`), the update line with the data's age, then the
description. Enter opens the issue view.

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
reason, bot comments folded into one line, and the timeline's events as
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

## Links in other views

- **PR view:** a Fixes line, first in the facts: each issue the PR
  closes, with its state, type, `+1` count and reporter. From the stored
  closing links (`issue_links`, step 54). Enter on it opens the issue.
- **Landed:** a `closes #n` tag on a landing whose PR closes issues.
- **Landed releases:** the issues each release fixed, from the same
  links.
- **`:next`:** an issue lane, YOUR ISSUES: issues assigned to me whose
  fix needs me (my PR's CI failed, a review asked me), and issues where
  someone asked me since my last reply.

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
the last three comments that are not a bot's. The keys row lists only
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
   back with the error. A permission or rate-limit error stops the rest,
   and the dialog says which writes were not sent.
5. **After.** Each sent decision offers its inverse (reopen, remove the
   label, unmark the duplicate) as a new staged decision.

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
template never takes host text the preview does not show.

### Empty and failure states

- Empty: `Nothing waits on you · 5 repos · synced 2m ago`, never a blank
  list.
- A repo whose read failed keeps its rows with their age, and the header
  names it. A repo not read yet counts `?`.
- No repo can be triaged: the tab says why (permission) and how to add
  one in the config.

### Agents

MCP `triage_queue` returns the queue with each row's rule and facts;
`issue_show` returns the issue with host text tagged. An agent proposes
decisions through the write plan; a person sends them (`--allow-writes`
and the confirm, as every write).

## CLI and MCP

- `ngt issue list [--tab <name>] [--repo <r>]`, `ngt issue show <ref>`,
  `ngt issue status <ref>` (the fix chain), and the writes as `ngt issue
  comment|label|assign|close|reopen <ref>`, each with a plan and
  `--confirm` (bulk: a dry run first).
- MCP: `issues`, `issue_show`, `issue_status`; writes through the
  existing write plan tools, only with `--allow-writes`.
- Records follow `{meta, items, end}`. Titles, bodies, comments and
  label names are in `meta.untrusted_fields`. A fact ngt does not know is
  `"unknown"` with a reason field, never `null` or a default.

## Tests each part must have

- Snapshots at 80x24 and 200x50 and with the ascii icons for the view,
  the issue view and the triage tab; a painted snapshot for the row's
  colours; a frame-budget test at the list's limit and at a long
  conversation.
- Sync: a failed, partial, 403, 429, timeout and malformed answer leave
  the cache unchanged; a tab prunes only after a complete read.
- The fix chain: fixtures cut from real answers for each close kind
  (linked PR, by hand, by commit, by an unlinked PR) and each ship state.
