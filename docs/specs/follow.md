# Follow and Shipped

Status: built in part (ADRs 0036 and 0037). Each
build step changes this page to what it built. Built: section 1 (`gic_core::standing`:
the types and `of`; `pr status` gives it as `standing`, and the cache fills
`PrView::standing` in the read of the PR), and the star, cells and words of
section 4 (`components/follow.rs`); the Following tab and the PR view's Path
block; auto-merge: `queue` and `blocked`, from the newest list
or detail read;
section 2's set (`follows`, `Cache::followed`): the session sends
`Update::Followed` from the cache preload at start, when it connects
and at each try to connect again (offline, a standing still moves
with the clock), after each section, world and `:next` sync, when it
shows another process's sync or a hold stops its own, and
after `*` (`Command::Follow`, saved in the follow file first);
what is off track in YOUR MOVE, in the top line and in Landed, and the
alerts from the log (sections 3 and 4);
a followed repo stays in my world (the world sync, also `gic sync`);
section 3's log and its pass (`follow_log`, `Cache::follow_pass`), a job
of the cache's writer after each sync. Its readers: the alerts, `gic next
--following` and the headless loop `gic watch mine`. There is no
`gic changes`: `next --following --after` is the form to poll. Not built:
a tab "Yours" in Landed, and the names of my changes beside a red branch
on the CI board (doc 69, section 7).
Section 5's census read and `gic shipped --json` (slice 3 of
doc 72; no tab yet): the four searches by date window, split over 1,000
rows, stored whole (cache rule 101); counts and rows as
`docs/specs/cli.md` says; `--format md`, `--receipt` and `--public`
(slice 4, part 1). Not built yet: the tab, `gic status --line`, and the
read of only what changed since the last whole read.

## 1. Standing

`core::standing::of(change) -> Standing { stage, track, ci, since_ms,
as_of_ms, old_ms, release, prerelease }`, a pure function of stored facts.
Every view, the JSON, the alerts and the log read it. `release` is the
first stable release that holds a `released` change, or, in a repo that
has only ever published prereleases, its first prerelease;
`prerelease` is the first prerelease that holds it before any
stable one (`name`, `at_ms`: its publish time, `null` for a tag; `only`:
the repo has only ever published prereleases), at `prereleased`, and at
`released` when one came first or when it is the release (`only`). A reason holds what its words need (the number of the revert,
the count of checks, GitHub's reason, the blocker).

`ci` is how CI on the change's commit on the default branch ended. It has
a meaning from `unreleased` on.

| `ci` | Means |
| --- | --- |
| `passed` | each check and run of it passed |
| `failed` | one failed |
| `no_checks` | the host says that the commit has no check and no run |
| `not_known` | not read, not settled when the release came, or its history is gone; never a default for "passed" |

| `stage` | Means |
| --- | --- |
| `draft` | open, a draft |
| `review` | open, not approved or not mergeable yet |
| `queue` | in the merge queue, or auto-merge is on |
| `main_ci` | merged; CI on its commit has not settled |
| `unreleased` | merged, CI settled, no release holds it |
| `prereleased` | a prerelease holds it, and no stable release does yet: a stop on the way, not the end. Never in a repo that has only ever published prereleases: there the prerelease is the end, `released` |
| `landed` | merged, CI settled, and a complete read of the repo's tags found none: it makes no releases (end; a first release later makes it `released`). Words: "landed; this repo makes no releases", short "landed" |
| `released` | a stable release holds it (end). In a repo that has only ever published prereleases, its first prerelease does (founder 2026-12-06): released, marked (pre). `release` is that tag, and `prerelease` names it with `only` |
| `closed` | closed without a merge (end) |
| `merged_elsewhere` | merged into a branch that is not the default (end); only where Landed holds the time of the merge whole (`cache-schema.md`, rule 111), else `main_ci`, `unknown not_landed` |

Some projects land a PR by a push and close it (pytorch/pytorch, curl/curl,
apache/spark). GitHub calls it closed, and so does `state`. Once Landed
links a commit to it (`cache-schema.md`, rule 121), its stages go on as
those of a merged PR, from the time it landed (`journey::landed`). Until
then it is `closed`.

`track`: `on`, `off` with one `why`, or `unknown` with one `why`. One why:
the first that holds, in this order.

| `why` (off) | Stored fact | Words |
| --- | --- | --- |
| `reverted` | the landing's `reverted_by`, by rule 23's placement (`cache-schema.md`), when it names a commit | reverted by #N |
| `main_red_since` | CI of its commit failed, and the branch was green before | main is red since it landed |
| `main_failing` | CI of its commit failed, and the branch was red before, or nothing proves that it was green | its CI on main fails |
| `left_queue` | `Journey::left_queue` | left the queue: <GitHub's reason> |
| `checks_fail` | a failing check on the head | N checks fail |
| `changes_requested` | GitHub's decision | changes requested |
| `conflict` | the last known merge state | conflicts |
| `blocked` | auto-merge on, and a blocker stored | waits: <blocker> |

| `why` (unknown) | Words |
| --- | --- |
| `not_read` | not read yet |
| `not_synced`, `not_landed`, `cut` | as the journey says |
| `hidden` | hidden from this token |
| `release_not_known` | release not known (the stage stays `unreleased`: read it as not known); the placement's reasons: `not_placed`, `revert_reverted`, `revert_undone_not_known`, `revert_release_not_known` |
| `revert_not_known` | released, in a prerelease, or landed in a repo with no releases; whether a commit reverted it later is not known: "released in v1 · revert not known". Also a PR that Landed does not hold, once GitHub named its release (`cache-schema.md`, rule 122) |
| `ci_not_known` | merged, and its CI on main was read and is not known (it can have expired, or its runs were not read whole): "its CI on main is not known" |
| `branch_rewritten` | merged, and a later force push dropped its commit from the default branch: the CI and the release Git Console holds are of a commit the branch lost. Stage `main_ci`; never off, never "not released": "its default branch was rewritten" |

Rules
- A prerelease (founder 2026-11-30 and 2026-12-05) is a stop on
  the way. A release is a prerelease when GitHub flags it, or when its
  tag has, after its version, a known word with an optional number
  (`alpha`, `beta`, `rc`, `pre`, `preview`, `canary`, `nightly`,
  `next`, `dev`, `snapshot`, `insiders`, `experimental`: `-rc.1`,
  `-canary.4`, `-alpha`, `-beta2`), or a PEP 440 letter with a number
  (`b3`, `a1`, `rc1`; `landed::pre_part`). Other parts do not make one:
  ImageMagick's stable releases are `7.1.2-36`, tmux's `3.7a`, and
  `v5.4.0-lts`, `jdk-17.0.9-ga`, `v16.4.0-ee` and `v8.0.0-1` are
  stable too. The release GitHub marks Latest is stable, whatever its
  name (GitHub never marks a prerelease Latest). The flag alone misses
  many: ratatui and tauri name theirs so without the flag, and a repo
  of tags only has no flag. The cache keeps GitHub's flag and Latest
  mark and reads the name rule on top. Only a
  stable release makes a change `released`: the placement, reverts and
  a revert of a revert are read twice by the same rules, among every
  release (the first prerelease) and among the stable ones only
  (`LandedRow::stable`). A repo has only ever published prereleases when
  the last read of its releases came to the end of the list (every page)
  and each release with a version in its name is a prerelease
  (`TagList::only_prereleases`); a list cut by its pages never says so.
  A prerelease, as a release, keeps a later failure on main out of the
  track, and a revert after it leaves the change in it (`off`,
  `reverted`). With the stable release not known, the stage stays
  `prereleased` and the track is `unknown`, `release_not_known`.
- In a repo that has only ever published prereleases (founder
  2026-12-06), the first prerelease is the change's end, and every side
  says so alike: released, marked (pre). The PR's standing is
  `released`, with `release` and `prerelease` that tag (`only`,
  `Standing::pre_release`); the issue's ship is `released` with
  `prerelease: true`; the journey's `release` stage is done there. A repo with one stable release keeps the stop-on-the-way rule.
  JSON in older builds said `prereleased` for this standing.
- The PR's journey reads the same rule: its `release` stage is
  done at the first stable release, or, in a repo that has only ever
  published prereleases, at its first prerelease. A prerelease before
  a stable one is a stop on the way (`Journey::prerelease`,
  `LandedRow::first_prerelease`, the standing's `prerelease`). So the
  stage is done exactly where the standing ends at `released`; at
  `prereleased`, on the way, it is not done. It
  joins the two placements by the rule of an issue's ship
  (`landed::any_ships`), so a PR and the issue it fixes say the
  same: a commit above a prerelease that was not read leaves the stage
  `none`, not `unknown`; a revert before any stable release, where
  whether a prerelease held the change first is not known, is
  `unknown`, not `reverted`. In a repo that has only ever published
  prereleases, the prerelease is the release, and no stop on the way.
- A released change that is reverted later keeps its release:
  `released`, off, `reverted`. A failing check after the release does
  not change it. When that revert was itself reverted, `reverted_by` is
  `"unknown"`: not `off`, but `unknown` (a third commit may have reverted
  the change again).
- Unknown never alerts and never replaces a known end.
- No word says who or what broke main, that a change was not reverted,
  or when something will happen.
- `of` reads the stored facts by the rules that the views read them by:
  the PR's row and its CI as of now (`PrDetailsView::ci`), the detail of
  the row's head (a detail of another head is no fact of this one), the
  journey (`journey::of`), and the landing's tip (`LandedRow::ci_at`,
  `placement`, `red`). Its stage, in order: `closed` (and no landed commit);
  merged, or closed and landed: no landing
  read is `main_ci` and not read, no landed commit is as the journey says
  (`merged_elsewhere`, not synced, not landed), else `released` (a release
  is placed, also when a later revert is not known; in a repo of
  prereleases only, a prerelease), `prereleased` (a prerelease is placed,
  no stable one), `landed`,
  `unreleased` (CI settled: passed, failed, cancelled or no run), else
  `main_ci`; open: `queue` (in it now, by the detail of this head, or
  auto-merge on, by the newest read of this head; not a draft),
  `draft`, else `review`.
- Off, the first that holds: open `left_queue` (detail of this head),
  `checks_fail` (the row's CI failure or error, not of a draft; the count
  from the detail of this head when it holds every check),
  `changes_requested` (GitHub's decision), `conflict` (the newest
  `mergeable`), `blocked` (auto-merge on, and a blocker that needs
  someone to act); merged `reverted` (a stored commit, placed `Reverted` or
  after the release), `main_red_since` (failed, not released, and a red
  workflow turned red here on a main that the stored runs prove green:
  `LandedRow::turned_main_red`, below; no newer run of it passed, also
  not on a re-run),
  `main_failing` (failed, and not green again on each red workflow or
  check: a check outside the push runs is green again where a later
  rollup names it as passed).
  A failure on main of a released change is no `off`: `ci` says it.
- "Main is red since it landed" needs proof of both sides. Red since: from the first failure on, also while this commit's
  run is the newest one. Green before, `RedWorkflow::green_before`: all of
  - each commit on the chain between the last green run of that workflow
    and this one is of this landing (its push, or its group of the merge
    queue). A landing in between whose run runs, was cancelled or was left
    out by a path filter is no proof: `main_failing`;
  - no other workflow of the branch was red then, also one that this
    commit did not run (a red with no run for 7 days is stale), and
    the newest settled rollup then did not fail. No other red of this
    commit is older, or has no green run before it;
  - for another app's check: the rollup of the last green landing names it
    as passed, with each check that failed here. A rollup that passed
    alone does not say that the check ran.
  Without that proof the words are `main_failing`'s, and no alert names
  the change. `main_red` still rings for the branch.
- A red counts only while it is current (review of the
  #905/#907 plan, not a founder decision). A commit's own runs and
  rollup are a fact about it; a red that it only inherits from a streak
  is no fact about it.
  - Its own failure stays `ci: failed`. When that red is no longer
    current, the track is `unknown`, `ci_not_known`, never `on` and
    never off for good. Example: `CI` failed on PR #7's commit on
    11 Nov, then moved to a daily schedule; the newer landings have no
    run of it. After 7 days with no push run while newer landings were
    read, the red is stale: PR #7 says `ci: failed`, `track: unknown`,
    `why: ci_not_known`. Example: CodSpeed failed PR #9's commit,
    and the next landing's rollup passed, but its passed checks do not
    name CodSpeed (or are not read yet). A pass of the rollup does not
    say that CodSpeed ran there: `ci: failed`, `track: unknown`, `why:
    ci_not_known`.
  - A newer commit with no run of a stale workflow takes no red from it:
    its `ci` is its own result. Example: PR #8 landed after PR #7
    with no run of `CI`, and its own runs and rollup passed: `ci:
    passed`, `track: on`. A commit that only inherited "main red" from a
    stale streak would say `ci: not_known` with `ci_unknown: stale`; no
    reader gives a commit such an inherited red today, so `stale` is not
    a value of `ci_unknown` yet.
  - Stale: an Actions workflow whose newest result on the chain
    is red, whose newest run (of any end: one that runs or was cancelled
    counts) landed more than 7 days ago, and a newer landing that both
    runs lists cover has no run of it. 7 days: on three repos
    (2026-11-30) a workflow that runs on every push never went more than
    0.9 days without a run while others ran; path-filtered ones went 1
    to 15 days; Git Console's `CI` and `Audit`, moved to a schedule, 19 days.
    With no newer landing read, the red stays.
  - Not named: a check outside the push runs, whose newer landing
    has a read rollup that does not name it as failed, cancelled or
    passed (the rollup passed, or failed for other checks). The newest
    newer landing that names it decides: failed again keeps it red;
    passed (the rollup's passed checks name it, and each of its checks
    that failed ran there and passed, outside the push runs:
    `rollup_passed`, cache rule 104) is green again: main passed again, and the track is `on`
    with `ci: failed` kept as its own commit's fact, as for an Actions
    workflow that passed on a later commit. A newer rollup not read, or
    whose passed checks are not read, changes nothing. Example (PR 2): CodSpeed failed PR #9's commit, and the next landing's
    rollup lists CodSpeed as passed: `ci: failed`, `track: on`.
- On needs every fact that could be off to be known: for an open PR its
  CI (not of a draft), its review and its `mergeable`, and a detail of
  this head whose queue events are whole and that read whether auto-merge
  is on (not for a draft: GitHub turns it off there). With auto-merge on,
  GitHub's merge state must be known too.
- Auto-merge is read with the list and with the detail of this
  head: `merge::auto_merge` takes the newer read that asked (the
  row's, cache rule 106, or `MergeFacts::auto_merge`), so it ages with
  the list. An on read more than the detail's limit ago (1 hour) claims
  nothing: the author can turn it off with no push: no `queue`
  by auto-merge, no `blocked`, never `on`. An older off still counts,
  with its read's age in `old_ms`, as other old facts do. A followed PR that no list read saw within the hour: the world
  sync reads its detail again (section 2). On, the stage is `queue`, since it was turned on
  (`enabledAt`). `blocked` is the last off reason: auto-merge
  is on, GitHub says blocked, and a stored blocker needs someone to act.
  GitHub's merge state and the blockers come from a detail of this head
  read within the hour: the list can say on while the detail is hours
  old, and its blockers can be gone. With no such
  detail, an on is not known: no `blocked`, never `on`.
  Required checks that run or have not reported yet, here or in a layer
  below, are no blocker of their own: auto-merge waits for them, and the
  track stays on. GitHub's "blocked" with no reason Git Console can read
  (`unexplained`: rules hidden from this token, checks not read whole) is
  not known, never `blocked`. A draft is never `blocked`: GitHub turns
  auto-merge off there. A detail stored by an older build does not know
  auto-merge: not `on`.
- `Standing::via` says how a change is at `queue`: the merge queue or
  auto-merge. The JSON stage is `queue` for both; the words differ: "in
  the merge queue" (short "in queue"), "auto-merge on" (short
  "auto-merge"). A repo with auto-merge can have no merge queue.
- `since_ms`: the first "ready" (else the opening), the newest turn to a
  draft, the queue entry, the merge, a release's publish time. Off: since
  when the off fact holds, where a stored fact says so: the queue removal
  (`left_queue`), the end of the first failing check of the head
  (`checks_fail`), the landing (`main_red_since`), the end of the first
  Actions run of its commit that failed (`main_failing`: only
  when each run ended at its first attempt and no check outside Actions
  failed too, as that one can be the first), the landing of the
  commit that reverts it (`reverted`), the oldest change request that
  stands (`changes_requested`: the queue's own rule, so both say
  the same; reviewers asked again do not count, and a detail older than
  the PR's last update gives none); else none. A view
  never shows the stage's start after the off words.
- An unknown track keeps the stage that its known facts give, and that
  stage is no answer of its own: `unreleased` with `why:
  release_not_known` means that the release is not known, not that no
  release holds it. An unknown never gives an end that the known facts
  do not give.
- `checks_fail` counts from a detail of the head within its limit (1
  hour); that read joins `as_of_ms`. An older detail gives no count.
- A cancelled check, of any workflow or app, is no failure (founder,
  2026-11-30): it never gives `main_failing` or `main_red_since`.
  With only cancelled checks failing GitHub's rollup, `ci` is
  `not_known` and the track stays `on`; a newer run of the check that
  passed counts instead. Where the stored checks cannot tell a
  cancelled check from a failed one, `ci` is `not_known` and the track
  `unknown`, `ci_not_known`. Only a check that failed gives "main CI
  fails".
- `ci_unknown` says why `ci` is `not_known`, once the change merged into
  the default branch: `cancelled` (only cancelled runs or checks),
  `not_settled` (it runs or waits), `expired` (no run, on a commit older
  than the repo keeps CI history), `not_read` (Git Console has not read all of
  its landing, runs, rollup or failed checks). `null` when `ci` is known;
  left out before the merge and with `merged_elsewhere`.
- GitHub's `mergeable` `UNKNOWN` (it still checks for conflicts) is not
  known: no `on`. "No run" on main is settled only when GitHub's rollup
  says that the commit has no check; with the rollup not read, it is
  `main_ci`, `not_read`. Landed commits that no landed sync read (an old
  copy's) are `not_synced`.
- `as_of_ms` is the oldest read among the facts the answer rests on: an
  off reason's own fact and the row, every fact for on (the row, its CI,
  its `mergeable`, the detail). At `queue` the stage and `via` come from
  the detail's queue entry, or from the read that saw auto-merge on, so every answer there rests on that read too, within
  the detail's limit. "Not
  released" and "this repo makes no releases" rest on the last releases
  read that ended well (`landed_sync.tags_success_ms`): a landed
  sync can end well while its releases read fails. A fact is old past
  its limit: a list row (state, CI, review, `mergeable`) 2 x `FOCUSED`;
  the landing, its CI and release 2 x `alert::EVERY`; the releases read
  2 x `alert::EVERY` + `TAGS_EVERY` (a sync reads releases at most every
  15 minutes); the detail 1 hour.
- `old_ms`: a fact is older than its view's stale limit, and this is the
  last standing, as of this time. It is no reason of its own: the track and
  its reason stay, so an off change stays off track, and the words add
  `as of 2h ago`. Old never alerts. `as_of_ms` is when the oldest fact was
  read from the host. `old_ms` is decided when the facts are read;
  `old_after_ms` is when the first fact passes its limit. A view that
  draws later asks `Standing::old_at(now)`, the one rule for both:
  the TUI's cells and words turn old with the clock, also when no new
  read comes.

## 2. What is followed

Auto: PRs stored in `my open PRs`, by `viewer` of the cache: the stored
PRs whose author is the account's login (in any case), open, or merged or
closed in the last 30 days. The 30 days run from the host's end time (the
detail's merge or close, else the landing); a PR whose end only a state
read saw (it stores the state alone) ends by that read's time, on
Git Console's clock. Also mine: a PR no section stored whose landing in
the last 30 days Landed read with its author, the account's login. A
stored PR is its own read: its author decides. Such a row has Landed's
title (`FollowedRow::title`, host text) and its standing from its landing
alone (`standing::of_landing`): CI on main, the release and reverts, aged
from the landing's read; its merge time is not known (no detail), so
`since` is a release's or none. It ends 30 days after it landed. Over the
limit these rows go before my open PRs: with no `since`, they sort after
every row whose `since` is known. Chosen and muted: `<state dir>/follows/<host>-<user id>.json`
(`{"version": 1, "follows": {<key>: {"how": "follow" | "mute",
"at_ms": ...}}}`), 0600, merged per key under a lock, as snoozes. Each
entry is read alone: one this build cannot read, a field more, a field of
the file stay word for word when it changes another entry; a file of a
newer version is read and never written. A mute of a PR that is not mine
is no choice; a key of another host names nothing. `*` decides "mine" by
the same rule: my PR that ended over 30 days ago, or whose end is
not known and that last changed over 30 days ago, is followed by `*`, and
the follow holds. When the cache cannot say whether a PR is mine, `*`
saves nothing and says so; so it does when no stored fact names the
PR's author (not stored, and no landing with its author): such a PR
is neither mine nor another's, and the `*` label names no action. A file that cannot be
read is said in `problem`; my PRs are still followed. Muted rows are read
without a standing and count toward neither the limit nor `held_out`. Keys are `PrId` or `IssueId`. An issue follows
its fix at each read. End: section 1's end stages, or 30 days after the
merge; a row leaves Following when the user has seen its end. At most
500 followed; the oldest ended leave first, and the header says when the
limit holds new ones out. A followed repo stays in my world: the world
sync takes the stored repos of what is followed and has not ended, not
muted (an issue's own repo and its fix's), as it takes the sections'
repos, so each keeps its 14 days (`events::STAY`) from its last day
followed. A repo that is not stored is left out: the sync reads a repo by
its stored name. A followed PR that no section holds has no list read
to refresh its facts, and nor has one whose sections keep
failing: after its other reads the world sync (also `gic sync`) reads
the detail of such PRs again, open, followed and not muted, that no
list read saw within the detail's limit (1 hour), with no detail or one
past that limit. The same read takes a followed open PR that a list read
saw within the hour when the list says auto-merge is on for its head and
no detail of that head is under an hour old: the list keeps it at
`queue`, but whether GitHub holds it (the track: on, or off with a
blocker) comes only from such a detail. So does a followed PR that a
read of its state alone found closed or merged after its detail was
read: only a detail says when it closed, or when it merged into a branch
that is not the default (no landing dates that), and the log tells
`closed` and `merged` only with that time (the Follow soak, 2026-12-11
and 12-19). Ended ones go first, then PRs that
no list read saw, as a list reads none of their facts; then these. In each group,
the least recently read or tried first. A claim on the row
(`follow_read_ms`, cache rule 106) holds for that hour, also when the
read fails, or its batch answers another count of PRs (the log says
so); at most 3 a sync (one batch request) and 60 an hour over
every process (`events::FOLLOW_DETAILS_PER_SYNC`, `_PER_HOUR`; a
batch of three cost 4 points on cli/cli, 2026-12-06, so at most about
80 points an hour). In the background lane, never on the UI
loop; a rate limit or a refused token stops the sync as other reads
do. An issue's fix is not read this way: the world sync reads a followed
issue as below, and the fix PR itself as any PR.

Followed issues: no section reads an issue, and a tab, `:next` or
the issue view reads one only when the user looks. So after its other
reads the world sync (also `gic sync`) reads again the closing PRs of
followed issues, not muted and not ended (`FollowedRow::ended`), that no
read stored within the hour: an issue tab, `:next`'s YOUR ISSUES, the
issue view and this read all store them, and move `fixes_at_ms`. It is
the issue view's own read (`issue_records::read_issue`, one request per
issue, 1 point on cli/cli and astral-sh/uv, 2026-12-08): the issue and
its closing PRs in one transaction, newer by GitHub's `updatedAt` (cache
rule 74). A failed read changes no row. The least recently read or
tried first. A claim on the row (`issues.follow_read_ms`, cache rule
107) holds for the hour, also when the read fails; at most 3 a sync and
20 an hour over every process (`events::FOLLOW_ISSUES_PER_SYNC`,
`_PER_HOUR`: at most 20 points an hour). A stored row that moved to
another repo (`moved_to`) is not read again. In the background lane, never on the UI loop; a
rate limit or a refused token stops the sync as other reads do, and an
organization's denial of one issue skips that issue; a failed store
stops it too. A sync with no followed issue reads nothing. Which issues
have not ended is read on the reader thread, and the claim's IMMEDIATE
transaction asks again for each issue it takes. An open fix PR has not
ended, so its standing is not computed for this.

The caps bound how fresh these reads can be. While the user is here, a
world sync runs every 15 seconds, so at most 20 issues are read an hour.
While the user is away, a sync runs every 15 minutes: at most 12 an hour
(3 a sync); while gone, none. So with N open followed issues that
nothing else reads, each is read about every N/20 hours (N/12 while
away), and at most once an hour. While the user is here and 20 or fewer
are due, each is read about once an hour, and its facts stay within
their 2-hour limit (below). With more, the rows go past the limit in
turn, and each says its age until its next read.

A followed change keeps its rows too: the daily
prune keeps each PR and issue that the change log holds as followed (the
last pass found it, `gone_ms IS NULL`; an issue with no fix read has a
row too), and every PR a still-followed issue's events ever named (its
fix, also one it had before). That is at most twice the limit of 500
changes (rows past the limit that the read cap still reads count as
found), plus those PRs. A kept PR's state is still read after it leaves
its sections, however old its fetch (cache rule 88). A
kept issue that has ended is not read again: its own state and fix
list stay as last read until a tab or opening the issue reads them
again; one that has not ended is read as above.
An issue that comes
back as a row with no fix read (after a pass that did not find it)
keeps no standing of before; the first fix read after such a row is not
a baseline: its facts dated after `began_ms` are news. The log is all
the prune knows of the follow file: a row that no pass has found yet is
pruned as before, 30 days after its last fetch or open (review of the
plan for #867). A pass runs after each sync of the TUI; `gic sync` alone
runs none, so for a user with no TUI the `changes` rows expire 90 days
after their last pass, and their PRs and issues are pruned again.

`Update::Followed(FollowedView)` (`core::followed`) is one whole read of
it. What a field says when it is not known:

| Field | Not known |
| --- | --- |
| `read_at_ms`: when the last whole pass ended | `None`: no pass has ended, so rows can miss. The tab and the header have no count. It is no age: a pass reads nothing from the host |
| `held_out`: how many the limit holds out | `None`, never 0: at 500 rows the header says that the limit can hold out more |
| `problem`: why the last read failed | `None`: it did not fail. With one, the rest is that of the last good read |
| the stored PR or issue of a row | `None`: not in the cache ("title not read"); its author is not known, and no people term of a scope shows it |
| `standing` of a row | `None`: four `?`, "not read yet"; for an issue, that of its fix |

An issue's fix is `issues::fix_of` of its stored closing PRs, with its
`sure` and `others`. `FollowedRow::ended` is the one rule of an end. For a
PR: its stage, or 30 days after its merge or close, which the read sets as
`past_end` (an issue: its fix's), for a chosen row too: it stays in the
view, ended, and its repo leaves my world. The repo of a PR that was
closed stays for one hour: Landed can learn until then that a push landed
it. An issue follows its fix to a
release. A fix that was closed
without a merge, or merged into another branch, fixes nothing: the issue is
then on the way and says so (`fix #7 · closed without a merge`), until it is
closed itself. With no standing it ended when it is closed and no PR can
still close it (`closed as not planned`); with closing PRs that were not
read, only a close as not planned or as a duplicate ends it.

The age that the tab says is that of the facts: the oldest `as_of_ms` of
the rows shown that are not old, else "age not known". An old row says its
own age.

An issue's row rests also on the read of its closing PRs (`fixes_at_ms`,
#900): they say which PR its fix is. Until the row ends, its standing is
as old as that read too (`Standing::resting_on`): `as_of_ms` is the older
of the two, and the standing is old once that read is older than
`standing::FIXES_OLD_MS` (2 hours: twice the hour after which the world
sync reads it again, as a list's facts are old after twice its period;
that holds only while 20 or fewer issues are due, see the caps above).
With no fix there is no standing: `FollowedRow::fixes_old_at` says when
that read is old, and the words say its age as old facts do (`no PR
that GitHub links as closing it was read · as of 3h ago`, short `no
linked PR read (3h ago)`). An end stays an end: an ended row says no
age of it. `:next` draws its followed rows from the same rows, so its
cells of an issue are muted then too.

Muted rows are in it, so that a view can wake one. The tab leaves them out.

## 3. Events

Tables and the pass: ADR 0036. `kind`: `opened`, `ready`, `approved`,
`changes_requested`, `checks_failed`, `checks_passed`, `queued`,
`left_queue`, `merged`, `closed`, `main_passed`, `main_failed`,
`reverted`, `prereleased`, `released`. `subject`: the head oid, revert
oid, tip oid, tag, the host's event time, the pass's time (a review
decision), or the kind itself (a merge, a close: once). Alerts:
`main_failed` with `main_red_since`, `left_queue`, `reverted`,
`released` (a stable release only, or the prerelease of a repo of
prereleases only; `prereleased` does not alert), as "Alerts"
below says.

As built (schema step 100, `follow_log`):
- **The facts** of a change (`follow_log::facts`), from stored reads
  only: `opened` (its creation time), `ready`, `queued`, `left_queue`
  (the detail's journey events, by their times; a removal whose reason is
  `merged` is the merge, no `left_queue`), `checks_failed` and
  `checks_passed` (the row's CI of the head as of now, not of a draft),
  `merged` and `closed` (once, with the host's time: a state read alone
  knows the end and not when, so the log waits for the read that dates
  it), and, by the standing's own rules, `main_passed` and `main_failed`
  (`ci`), `reverted` (off, `reverted`, with the reverting oid),
  `prereleased` (`prerelease`, its tag; also once a stable release holds
  it; not in a repo of prereleases only) and `released` (`release`, a
  stable release only, or the prerelease of a repo of prereleases
  only, at its publish time). An issue's are its fix's, and each event names
  the PR it is about (`pr`). A fact that is not known is none.
- **The review decision** is the whole PR's, not a head's: `approved`
  and `changes_requested` are events when GitHub's decision changes from
  the one the log stored (in `standing_json`), with the pass's time as
  the subject. A push to an approved PR is no new approval; a dismissal
  is no event; a decision that is not known keeps the stored one, and
  the first one known after the baseline (the PR was closed, or its
  review not read) is silent. When an issue's fix moves to another PR,
  what that PR knows with no host time is silent until the log has an
  event about it.
- **The pass** (`write::follow_pass`): one IMMEDIATE transaction on the
  cache's write path, never the reader that serves the views nor the
  session's loop. It reads what is followed with each change's facts, and
  stores each fact that no pass stored: `(key, pr, kind, subject)` is
  unique, so the same facts twice, or two processes at once, store one
  event. A change's first pass is its baseline: its facts are `silent`.
  So is the first pass after one that did not find it (muted,
  unfollowed, or past the read cap of twice the limit, left unread:
  `gone_ms`): what moved while the log did not look is no news. A row
  the limit of 500 holds out after it was read is found: its facts are
  stored. A fact the host dates before the change's log
  began (`began_ms`) is `silent` too. CI on main and a revert have no
  host time of their own in the log. So when the log first learns how a
  change landed (`landing_known` in `standing_json` was false), and it
  landed before the log began, they are silent, unless a stored time says
  that they came later: the end of the commit's Actions runs, or the
  landing of the commit that reverts it (`Found::is_first_look`). When
  the log knew how it landed but not its CI on main, and the commit's
  Actions runs ended before the log began, CI on main is silent too: Git Console
  read late what had ended (the second soak, 2026-12-19). Before
  2026-12-11 they came as news when Git Console first read the repo, hours after
  the fact. A prerelease is told once:
  `prereleased <tag>` after a `released` event of that tag (a log from
  an older build) is silent, and so is `released <tag>` of a repo of
  prereleases only after a `prereleased` event of that tag (the
  repo was not known to publish only prereleases then, from a list cut
  by its pages, or in a log from an older build). A stable release is
  news. A pass stores its events in the
  order of their host times, those with none last; a reader orders by
  `seq`. An unchanged standing is written at most daily (`passed_ms`).
  The session runs the pass where it sends `Followed` (section 2: at
  start, when it connects or tries again, after each sync it runs or
  sees, and after `*`) as a job
  of the cache's writer, after the sync's writes, never in the answers'
  queue: `Followed` is the reader's. With a follow file it cannot read,
  it runs none. Cost: the process that leads the syncs reads what
  is followed and runs a pass after each section sync (30 s) and also
  after each world sync (15 s). That is up to three passes in 30 s, each
  one short IMMEDIATE write transaction on the cache's writer, never on
  the UI loop. A process that does not lead reads and passes at the same
  timers. The `Latest` ticket makes a burst cost one read and one pass,
  and the log's flag allows one pass at a time.
- **Kept:** a change 90 days after its last pass, with its events (a
  pruned fact of a change still followed would come back as news). A
  rebuild drops the log (it is not kept over one): its first pass is a
  silent baseline. `seq` is never reused (AUTOINCREMENT) while the cache
  lives; a rebuild starts it again, so a reader's cursor names the
  log's own ID too (`meta` `change_log_id`, set by the first pass): a
  history resync renews the cache's ID and keeps the log's, and a cursor of another log answers `cursor_gone`.
- **The reader** (`gic next --following`, MCP `next` with `following`): the news after a cursor, or of the last 24 hours,
  oldest first, at most 2000 a page; silent events are left out and the
  cursor goes past them. Each record has the change's standing as the log
  keeps it (with `only_prereleases`, the (pre) mark), `standing_read_ms` (when a pass last found it so: never
  live; `meta.passed_ms` is the last pass) and the command that shows it
  now by the PR's ID. A cursor below events the prune removed with their
  change (`meta` `change_events_gone_seq`) is `cursor_gone`. `--sync` runs
  `:next`'s sync, the world sync with the follows, then a pass; with a
  follow file it cannot read, no pass. So `gic next --following --sync`
  runs a pass as the TUI does after each sync; `gic sync` alone runs
  none. The cursor without `--after` is the log's high-water mark (the
  highest seq ever given, never below the prune's removed mark), so a
  cursor Git Console hands out is never `cursor_gone` at once.
- **The headless loop** (`gic watch mine`, `session::mine`;
  `docs/specs/cli.md`, amendment of ADR 0015 of 2026-12-10) is the same
  reader as a stream, with the syncs that feed it. It starts at the log's
  high-water mark, or at `--after`. It reads the search for my PRs and the
  world sync, each under its claim of the shared schedule. After the
  search it reads the detail of followed PRs whose row is newer than their
  detail (`Cache::follow_details_behind`), one batch of 3 a read, each
  update until GitHub answered for it (a failed read again after 1, 5 and
  30 minutes): `ready`, `queued` and `left_queue` stand only in a detail.
  A PR of someone else that no list reads keeps the hourly detail read of
  the world sync, so its review and CI events can come an hour
  late; its landing, CI on main, revert and release do not. It runs the
  pass after each of its reads, each 15 s beside a long read of my world
  that stored something, and after a read of another Git Console that ran
  none (`gic sync`). With a follow file it cannot read, it runs none.

**Alerts** (founder 2026-11-24; the kinds and the config:
`config.md`, `[alerts]`). The TUI alerts from the log, never from what a
process remembers, so a restart neither repeats an alert nor loses one.
- **Taken once.** The pass after a world sync's end takes the events after
  the last taken one that are not silent and of the four kinds
  (`write::take_log_news`): one IMMEDIATE transaction reads them and
  moves the mark (`meta` `change_log_alerted_seq`). The mark lives in the
  cache with the log: a rebuild drops both, and the first take of a log
  takes nothing. What is followed is read before the take, so a read that
  fails loses nothing. No schema step, and no request to the host. A
  process with none of the four kinds on takes nothing. One that dies
  after it took an event and before it rings loses that alert: never
  twice.
- **Two Git Console windows on one account share the mark, and not what they
  want.** One takes each event and judges it by its own scope, its own `on` and
  whether its own user is there. So an alert can be lost: Git Console A, with
  `scope work`, takes the event of a change outside it and stays quiet, and
  Git Console B, with no scope, never sees it. Following, YOUR MOVE and the top
  line of B show the change all the same.
- **Judged by where it stands now** (`alert::of_log`), on a read of what
  is followed made after the pass: the standing must still say what the
  event said, from facts that are not old: `main_failed` with
  `main_red_since`, `left_queue`, `reverted` off track for that reason;
  `released` at that stage and not reverted since. So a failure on a
  main that was red before, or whose state before is not known, does not
  alert, and unknown and old never do. An event is judged once: one that
  does not alert then does not alert later. The same rules as for the
  other alerts keep it quiet: a muted or snoozed change, one outside the
  scope (its repo, its author, its labels), and a user who is there.
- **Only after a world sync's end**, its own or another process's. A pass
  after a section or `:next` sync stores events and takes none, also one
  that ends in the middle of a world sync.
- **While Git Console was closed.** Until that first end the events collect in
  the log. The take after it gives one alert, which names the first change and
  counts the rest, of what still holds. Never a burst. A user who is at the
  terminal gets none, as ever: Following and YOUR MOVE show it.
- **One alert of a red main.** `main_red` waits for the log's pass after
  the same world sync. When a change that I follow turned that branch
  red, the alert names the change, and the branch gets none of its own.
- **What it cannot see.** Git Console learns that a PR left the merge queue only
  when it reads the PR's details, and while you are away it reads few
  (section 2), so that alert can be late. The log has no events of a PR
  that only Landed knows, so such a change does not alert.

## 4. Where it shows

The star, the four cells (PR, merge, main CI, release) and the words
come from one function at two widths. Places and keys: doc 69, section 7;
`*` follows or mutes, `F` opens the Following tab. Colour is never the
only sign.

| | done | now | off | later | not known | star |
| --- | --- | --- | --- | --- | --- | --- |
| unicode | `✓` | `◉` | `✗` | `◦` | `?` | `✶` |
| ascii | `+` | `*` | `x` | `o` | `?` | `&` |

The cells are the set's own CI glyphs: done is the pass
mark, now the running one, off the failing one, later the expected one, so
a cell never means another thing than the same glyph in the row's C and R
columns. The ascii star is `&`: `*` is CI running in that set. Old facts draw their cells in the muted tone: the words say their
age.

Each is one cell wide, also where a terminal draws East Asian Ambiguous
glyphs wide (the mockup's `●`, `○`, `★` are). The star and its blank take
two cells, so no column moves. In lists the star and the cells show for
followed rows only; in `:next` every row has cells, and the star shows on
followed rows only (see below). An issue that no PR closes has no path:
its star, and blanks for its cells, never four `?`
(`gic_core::followed::has_path`, one rule for every view: a followed
row and a `:next` issue row, `followed::issue_has_path`).

The star shows only what the set says, and only once the set is whole: a
pass ended (`read_at_ms`), the limit held nothing out (`held_out` is 0)
and the follow file was read (no `problem`). Before that a change the set
does not list may be followed, so a list has no cells for the star at all:
no blank says "not followed". A muted PR of mine has none. The PR view
says `✶ following` after its reference, and `(yours)` when it is mine.
Landed finds a landing's PR by its repo name and number: a renamed repo, or
a landing whose PR is not known (`PrLink::Unknown`), shows the blank.
`*` on a row that names its PR so (Activity, landed, a commit in search)
acts on the PR that the whole set holds by that repo and number, muted
too (`Follows::id_of`), and says what it will do by the same rule as
on a stored row. A PR the set does not hold, or one name and number on
two hosts, has no `*` there: its ID is not known, and `*` makes no guess.

The cells stand under the heading `PATH` in every list; the star
has none. In a list a followed row's mark is its star and the four cells of its path
before the title (`✶ ✓◉◦◦`, seven cells with the space after them; one
function, `follow::mark`): the PR list, `:next` (PR and issue rows),
landed, Activity (after the time, also on By PR), search (PR hits by ID,
landed commits by repo and number) and the issues view (an issue by its
ID). In `:next` every row draws the cells of its path, PR rows and
YOUR ISSUES' rows alike (`follow::queue_mark`); the star shows on
followed rows only. A followed row's cells are Following's, as in every
list. Another row's are the queue's standing (`NextRow::standing`,
`IssueRow::standing`): read in the session's `:next` read, on the
cache's reader, never in a frame; by `standing::of` on the facts that
Following reads (`Cache::followed`), from stored facts only, with no
host read. So a row that is not followed stands as it would if it were.
It is read for at most the rows of that read (`LIST_LIMIT` per search).
An open row has one only with a stored detail of its head. With no
stored detail, or only a detail of an older head, it has none: four
`?`, never a guess. Following reads a standing from the row alone
there; `:next` does not. A merged or closed row always has one, as in
Following: a merged one rests on its landing, a closed one on its row, or
on its landing when a push landed it.
An issue stands as its fix, by Following's rule for an issue
(`issues::fix_of`), and the fix by `:next`'s rule for a PR: a fix that
is a row of the queue gives its row's standing (none when its row has
none: it is not read again), and a fix that is not stored stands as
Landed knows it. As in Following, the standing rests
on the read of the issue's closing PRs until the row ends.
`:next` does not read when the fix ended, so it does not tell a fix 30
days past its end apart there. `gic next` reads none. A muted row
has a standing in `:next`, but Following gives a muted change none: a
muted row draws no cells, only its blank. A row that dropped out of its
search (`[not seen …]`) draws its mark in the muted tone, as the rest of
the row. As in every list, the cells show once the set is whole
(`Ctx::follows`): before that no row has them, since a muted row is not
known yet. The Stack line counts layers;
it has no row to mark.

The cells
- The first cell is the PR's own part: its review and its CI. Its name
  is "PR", as a failing check marks it too. The stage's code
  stays `review` in every JSON record; the human output of `gic watch`
  and of the follow log says `PR` (`standing::stage_word`).
- Before the stage: done. At it: now. After it: later.
- Off is at the cell of its reason: PR (`checks_fail`,
  `changes_requested`, `conflict`, `blocked`: not mergeable yet, also with
  auto-merge on), merge (`left_queue`), main CI (`main_red_since`,
  `main_failing`), or where it stands (`reverted`; the release of a
  released change). What comes after it is later; a release that came
  first stays done.
- Past its stage (`unreleased`, `released`), the main CI cell is off where
  its reason marks it (above), and `ci` in every other case, on track, off
  it or not known: done for `passed` and `no_checks`, off for `failed`,
  `?` for `not_known`. The cell says the fact, the words say the track. So a
  released change whose CI failed is `✓✓✗✓` and can be on track: a failing
  check after the release does not change the track (section 1), and a
  `✓` would say that CI passed.
- Not known: `?` from the stage on. With no standing, four `?`: never a
  guess. Old facts keep their cells, in the muted tone; their age is in
  the words. Old is decided when the frame draws (`old_at`).
- `released`: each done, but main CI as `ci` says; not known and with no
  release named, its release is `?`; in a repo of prereleases only, at
  its prerelease. `prereleased`: the release is now (`◉`,
  ascii `*`), as for `unreleased`: a stop on the way. `merged_elsewhere`: two
  done, two later. `closed`: four later.
- An issue that no PR closes has no path: four blanks.

The words are those of section 1; on its path a change says `draft`, `in
review`, `in the merge queue`, `CI on main runs`, `not released`,
`released in <tag>`, `closed without a merge`, `merged into another
branch`. A PR in review that GitHub calls approved says `approved, not
merged yet`, short `approved` (`follow::approval`), and
`approved by bots only`, short `approved by bots`, when every approval is
a bot's. The standing has no stage of its own for it, so the PR view and
Following take it from the PR's stored row, which the standing rests on;
for an issue, from the row of its fix (`FollowedRow::fix_row`), never from
the read of its closing PRs, which is from another time. Whether GitHub
can merge it is in the PR's detail, which Following does not read: it
says `ready to merge` when the queue's last read says so of the same
head, with the queue's time under SINCE (`follow::ReadyPrs`), as long as
the queue's facts are not old. While auto-merge is on, the PR view's
words start with `auto-merge on`, also off the path (`auto-merge on · 1
check fails`). `since` is then left out, and SINCE of a PR that is
approved, but not in the queue as ready, says `?`: the
standing says only when the PR came to review, not when it was approved;
Following's preview says `in review since 3d ago`. Shipped
says the same words, from the stored row of an open PR
(`shipped::Row::open_row`). A
prerelease: `in v4.2.0-rc.1 (pre) · no stable yet`,
short `in rc.1 (pre)` (its pre-release part, else the whole tag); in a
repo of prereleases only, released, marked (pre): `released in
v0.1.0-beta.2 (pre) · this repo publishes only prereleases`, short `in
beta.2 (pre)`. A stable release after one: `released in v4.2.0 ·
first in rc.1, 6d before` (no time where one is not known), short `in
v4.2.0`. A prerelease stays when the rest is not known, as a release
does, and so after a revert: `in v4.2.0-rc.1 (pre) · release not known`,
short `in rc.1 (pre) ?`; `in v4.2.0-rc.1 (pre) · reverted by #4830`. Where the long words do not fit, shorter ones (`left queue`, `2
failing`, `in <tag>`), then cut; the age of old facts (`(2h ago)`) is cut
last. A named release stays when the rest is not known: `released in
v6.14.0 · release not known`, short `in v6.14.0 ?`.

**YOUR MOVE** (founder 2026-11-24). A followed PR that is off track
after its merge (`main_red_since`, `main_failing`, `reverted`) or that
left the merge queue (`left_queue`) is a row of `:next`, tab 1, in YOUR
MOVE (`next::off_track`, the one rule; the TUI and `gic next`). Also a PR
of another author that I chose. A PR that has a row keeps one row, with
one reason more. WHY is the standing's long words. WAIT counts from when
it left its path: the landing (`main_red_since`), the removal from the
queue, the revert's landing, the end of the first failing run
(`main_failing`); `?` where no time is stored. A reverted change leaves YOUR MOVE 7 days after its
revert, as nothing is left to resolve (`next::REVERTED_MS`; founder,
2026-12-11). Following keeps it; one whose revert has no known time stays. Old facts say their age in WAIT. The other off reasons of an open
PR (checks, changes requested, a conflict) have their own reasons there,
for my PRs. Not a row: a muted change, one 30 days past its end, an
issue, and a PR that Git Console has not stored (only Landed knows it):
Following shows those. `z` snoozes it until it is off track for another
reason, or its head, CI or review change. While its CI on main runs
again or was cancelled, or where it stands is not known, the snooze
stays, so a run that
fails again brings no row back. It goes once CI passed. A snooze
taken before it merged
does not hold it. The session derives the queue from what it last sent as
followed, and sends the queue again when a change went off track or back.

**The top line** says `2 off track` beside the red badge
(`FollowedView::off_track`; its room: `design.md`): what is off track, in
the scope, as the Following tab counts it. `2+`, the floor of `gic
status`: the follow file was not read, the limit held some out, or where
some stand is not known. No count while no pass has ended, and none at 0
(`gic status` says `0+`). Once all that it counts is old by Following's
rule (`old_at`), it says how old the newest of it is, `2 off track (2h
ago)`, in the warning tone; where the age has no room, the count goes
with it.

**Landed:** `is:followed` keeps the landings whose PR I follow
(`followed::Refs`), in the view and in `gic landed --filter`. Until the
set is whole, no row is on either side of it, and the CLI says why. The red
line says when the first red landing is one that I follow: `Tests first
failed at #4809 (yours)`, or `(you follow it)`. It says that I follow it,
never that it broke main.

The tabs of `:next`: 1 Queue, 2 Snoozed, 3 Following, 4 Shipped. Digits
are additive: 1 and 2 keep their tabs (the mockup has Following at 2).
Until the session sent what is followed there is no tab 3 and no tab 4
(tabs are numbered by their place), and `3`, `4` and `F` are in no
footer, help or palette.

The Following tab: off track, on the way, arrived; in each the newest
change first, one with no known time last (`?` under SINCE: no
stored fact says when it began). Off needs a fact. An end stays
an end, also when its track is not known. Anything else that is not known
is on the way, and says so. A row that a read put off track is marked until
it is chosen, as the queue's changes (in this session: the marks of another
day need the log's cursor).

The scope applies, people too. What it hides is counted, with what of it is
off track: `2 more followed (2 off track) outside scope @lena`; the header
says it first (`2 outside (2 off), 5 here`) and cuts the rest.

The title keeps 20 cells from 80 columns on; the words take the rest, in
their short form where it must be, and the reference gives its cells before
them. On a wide screen the title column ends at the longest title, so the
path stands beside it, also in Shipped. The preview has the
words in full, since when, and as of when.
Under the Path it says how long the thing the row waits on usually takes,
on a muted row, in the PR view's words (`waits::line`; design.md has the
rules): in review and waiting for one (neither approved nor sent back with
changes requested), how long the repo's merged PRs into its base waited for
a first review; at `main_ci`, when CI on main is usually done; while
`unreleased`, how often the repo releases. The row says nothing: its
cell is too narrow even for the count.

`Cache::followed` reads these numbers in its read, never in a frame, and
only from what is stored: it starts no host read (the review wait's
background read starts only from the PR view; when that read is stored,
the session sends what is followed again). It measures each repo once
for all its rows, the review wait once per repo and base. A muted row and
a row whose path ended have none. Too few, not read, not whole, any other
reason it is not known, or another stage: no line, never a guessed number.
The log's pass and `gic status --line` read none.

An issue names its fix (`fix #4812+1 · in the merge queue`; with its repo
when that is another one, `?` before it when another PR can come first);
with none it says what the issues view says (`no PR that GitHub links as
closing it was read`), which is no unknown, or how it was closed. From
a read of its closing PRs older than its limit, the words say that
read's age (section 2).

`d`, `C` and `T` act on the PR, or on the issue's fix; Enter opens the PR
or the issue. `/` and `f`
filter the tab as the others (`is:off`, `is:arrived`, `is:unknown`, people, repos, words
of the title; cli.md has the fields). The tab has its own filter: tabs 1
and 2 share theirs. A row whose standing is not known is on neither side of
`is:off` and `is:arrived`, but one that ended is arrived: an end stays an
end. `is:unknown` finds every row whose track is not known, as many as the
tab's `?` count; one that ended is still arrived. `F` on a change that the filter hides clears the filter. `z` is of
tabs 1 and 2. `F` from a followed row
opens on that row: the issue, else its PR. `F` is a place of its own: Esc
and `-` leave it as `L` and `M`, and `Q` opens the tab that the user chose
last by a digit or Tab.

The PR view's Path block (`PrView::standing`, from the facts of the same
read): the four cells, each with its name, then the words with since when, the
landed commit, the checks that fail on it and a revert the words do not
name, then the stage times of the Journey. It takes the place of the
Journey's track and of the Landed line. With `standing: None` (not known;
no read gives one yet) the Journey and the Landed line stay as they are.
```
 Path    ✓ PR ─ ✓ merge ─ ✗ main CI ─ ◦ release
         main is red since it landed · 14m ago · landed as 0d2a7b3
         · failing: e2e
         first review +1d · approved +3h · merged +10m by lena-s
         · CI on main ✗ +22m · not released yet
```
An open PR shows the cells alone, and the words where they add to Merge,
CI and Review; `b` shows all of it (`design.md`).
Under 38 cells the cells stand alone (doc 69's mockup has the names after
the cells; here the eye need not count). "Not released" is said once, with
how many commits wait since the last release where that is known:
`not released (3 commits since v2.101.4)`. Old facts say so last:
`reverted · 3h ago · as of 2h ago`.

## 5. Shipped

Tab 4 of `:next`, beside Following; `gic shipped [--since 7d|30d|90d]
[--json|--ndjson|--format md|--receipt] [--public]`; `gic status --line`.
Counts in this order: opened, merged, released, reverted, closed, open
(and how many wait on me). Each count keeps its rows. "Not known" and
"not seen in a release" are counts of their own; the counts add up.
`released` means a stable release, or, in a repo that has only
ever published prereleases, its prerelease, marked `(pre)` after the tag
(the group's head, `--format md`); `prereleased` counts a merged
PR that a prerelease holds and no stable release does yet, beside it
(never in a repo of prereleases only); old Landed facts make it "release
not known", as they do "not seen in a release".

`gic status --line` (founder, 2026-12-05): `2 off track · 6+ wait on you ·
4 not released · 3m ago`. Off track is the Following tab's count; wait
on you is `waiting_on_you` and `waiting_on_you_before`; not released is
`not_seen_in_release`, of the stored census whatever its window. From
the cache only. `?` is not known (no census stored; for off track,
nothing followed was read: no change chosen, and `:next`'s search for my
PRs never read), never 0; `+` is a floor (a search not read whole, rows
whose part is not known, the follow file not read, the limit's held-out
changes). The age of the oldest part always ends the line: the oldest
read from the host that a count rests on, old facts too, never the time
of the cache read ("age not known" when there is none). `cli.md` has the
records.

**The read is light, then lazy** (measured 2026-11-25 on a busy account;
the numbers are in doc 72):
- Four searches for my PRs (merged, closed without a merge, created, and
  still open from before the window) by
  date, 100 rows a page, with state, times, branches, merge commit, repo
  and URL only: 1 point and about 1.5 s a page. No reviews and no
  timeline: with them a page of 50 took 10 s and often timed out.
- A window of more than 1,000 rows is split by date until each part is
  under 1,000. Complete only when the rows equal `issueCount` and none
  is hidden; else "900 of 1,016 read".
- The first page shows at once; the rest fills in. A later open reads
  only what changed since the last whole read, less one day.
- Release, revert and main CI come from Landed for repos in my world.
  For another repo they are not known, and the row says why; `*` on it
  brings the repo into my world.
- Stage times (first review, approval, queue) come from the detail when
  it is stored. They are not read for Shipped.

Stored in the cache (it can be read again). Private repos are marked;
`--public` leaves them out, and `--receipt` has counts only.

**The tab** (the founder's mockup `72-mockups/shipped.html`):
tab 4 of `:next`, shown with Following. Under the tabs, the md's counts
with arrows (`41 opened → 29 merged → 24 released · 1 reverted · 3 closed
· 9 open, 6 wait on you`, floors `41+`, `?` for a search not read), then
how much was read: `41 of 41 PRs read · what your token sees` when every
search read every row; else `900 of 1,016 search results read`, since a
PR opened and merged in the window is in two searches, and GitHub's counts
do not say how many PRs that is. Rows hidden from the token are counted.
After the tabs: `last 30 days`; while another window shows, `reading the
last 7 days` while the session reads it, else `last 30 days shown, 7 days
not read`. A request that does not read from GitHub (the tab shown again)
never stops a running read of the same window. The status line says when
the census was read. The rows, each in one group, in this
order: released (one group per repo and release), in a prerelease, not
seen in a release, merged into another branch, merged with its release
not known, open and waits on you, open with the wait not known, open,
closed without a merge, and opened with no outcome read (a search that
did not read every row). A closed PR that a push landed stays with the
closed ones, as in GitHub's search, and its row says where it is. The groups add up to the rows. Each row: PR,
title (of the PR Git Console holds; `title not read` else: the census reads no
titles), the path cells and words of section 4, and SINCE: since when the
change is where its words say, by the rule of Following, so one change
has one time on both tabs. A released one counts from its
release. `?` where no time is stored. The newest of a group is first;
rows with the same time, or with none, go by their merge, close, else
open. Opening the tab sends the stored
census at once; the session reads it from GitHub when none of that
window is stored, on `r`, and on `:shipped --since`. A failed read keeps
what is stored and says why. Not yet: a page at a time, the read of
only what changed, the preview, and the scope (the census is mine
alone).

## 6. Proof

Doc 69, section 9. Each `why` has a row in one table test, run through
every caller. The same facts twice make one event; two processes make
one event; a partial page, 403, 429 and a timeout make none. A 7-day
soak on public repos, every event compared with `gh api`:
`scripts/follow_soak.py run <gic> <dir>`, then `report <dir>`. It follows
PRs in 14 busy repos through `gic watch mine`, asks GitHub by queries of
its own, and also lists what GitHub knows and the log does not.
