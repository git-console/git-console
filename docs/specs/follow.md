# Follow and Shipped

Status: plan (NEX-438, NEX-440; ADRs 0036 and 0037). Each build step
changes this page to what it built. Built: the types of section 1
(`ngt_core::standing`, no `of` yet), and the star, cells and words of
section 4 (`components/follow.rs`); the Following tab, which no view offers
until core sends `Update::Followed`; the PR view's Path block, which waits
for `PrView::standing`.

## 1. Standing

`core::standing::of(change) -> Standing { stage, track, ci, since_ms,
as_of_ms, old_ms, release }`, a pure function of stored facts. Every view, the
JSON, the alerts and the log read it. `release` is the first release that
holds a `released` change; a reason holds what its words need (the number
of the revert, the count of checks, GitHub's reason, the blocker).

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
| `released` | a release holds it (end) |
| `closed` | closed without a merge (end) |
| `merged_elsewhere` | merged into a branch that is not the default (end) |

`track`: `on`, `off` with one `why`, or `unknown` with one `why`. One why:
the first that holds, in this order.

| `why` (off) | Stored fact | Words |
| --- | --- | --- |
| `reverted` | the landing's `reverted_by`, by rule 23's placement (`cache-schema.md`, #662), when it names a commit | reverted by #N |
| `main_red_since` | CI of its commit failed, and the branch was green before | main is red since it landed |
| `main_failing` | CI of its commit failed, the state before is not known | its CI on main fails |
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
| `release_not_known` | release not known; the placement's five reasons: `not_placed`, `revert_not_known`, `revert_reverted`, `revert_undone_not_known`, `revert_release_not_known` |

Rules
- A released change that is reverted later keeps its release:
  `released`, off, `reverted`. A failing check after the release does
  not change it. When that revert was itself reverted, `reverted_by` is
  `"unknown"`: not `off`, but `unknown` (a third commit may have reverted
  the change again).
- Unknown never alerts and never replaces a known end.
- No word says who or what broke main, that a change was not reverted,
  or when something will happen.
- `old_ms`: a fact is older than its view's stale limit, and this is the
  last standing, as of this time. It is no reason of its own: the track and
  its reason stay, so an off change stays off track, and the words add
  `as of 2h ago`. Old never alerts. `as_of_ms` is when the oldest fact was
  read from the host.

## 2. What is followed

Auto: PRs stored in `my open PRs`, by `viewer` of the cache. Chosen and
muted: `<state dir>/follows/<host>-<user id>.json`, 0600, merged per key
under a lock, as snoozes. Keys are `PrId` or `IssueId`. An issue follows
its fix at each read. End: section 1's end stages, or 30 days after the
merge; a row leaves Following when the user has seen its end. At most
500 followed; the oldest ended leave first, and the header says when the
limit holds new ones out. A followed repo stays in my world.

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
PR: its stage. An issue follows its fix to a release. A fix that was closed
without a merge, or merged into another branch, fixes nothing: the issue is
then on the way and says so (`fix #7 · closed without a merge`), until it is
closed itself. With no standing it ended when it is closed and no PR can
still close it (`closed as not planned`); with closing PRs that were not
read, only a close as not planned or as a duplicate ends it.

The age that the tab says is that of the facts: the oldest `as_of_ms` of
the rows shown that are not old, else "age not known". An old row says its
own age.

Muted rows are in it, so that a view can wake one. The tab leaves them out.

## 3. Events

Tables and the pass: ADR 0036. `kind`: `opened`, `ready`, `approved`,
`changes_requested`, `checks_failed`, `checks_passed`, `queued`,
`left_queue`, `merged`, `closed`, `main_passed`, `main_failed`,
`reverted`, `released`. `subject`: the head oid, merge oid, revert oid,
tag, or the host's event time. Alerts on by default: `main_failed` with
`main_red_since`, `left_queue`, `reverted`, `released`.

## 4. Where it shows

The star, the four cells (review, merge, main CI, release) and the words
come from one function at two widths. Places and keys: doc 69, section 7;
`*` follows or mutes, `F` opens the Following tab. Colour is never the
only sign.

| | done | now | off | later | not known | star |
| --- | --- | --- | --- | --- | --- | --- |
| unicode | `✓` | `◉` | `✗` | `◦` | `?` | `✶` |
| ascii | `o` | `>` | `x` | `.` | `?` | `*` |

Each is one cell wide, also where a terminal draws East Asian Ambiguous
glyphs wide (the mockup's `●`, `○`, `★` are). The star and its blank take
two cells, so no column moves. In lists the star and the cells show for
followed rows only; in `:next` each row has cells.

The cells
- Before the stage: done. At it: now. After it: later.
- Off is at the cell of its reason: review (`checks_fail`,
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
  guess. Old facts keep their cells; their age is in the words.
- `released`: each done, but main CI as `ci` says; not known and with no
  release named, its release is `?`. `merged_elsewhere`: two done, two
  later. `closed`: four later.
- An issue that no PR closes has no path: four blanks.

The words are those of section 1; on its path a change says `draft`, `in
review`, `in the merge queue`, `CI on main runs`, `not released`,
`released in <tag>`, `closed without a merge`, `merged into another
branch`. Where the long words do not fit, shorter ones (`left queue`, `2
failing`, `in <tag>`), then cut; the age of old facts (`(2h ago)`) is cut
last. A named release stays when the rest is not known: `released in
v6.14.0 · release not known`, short `in v6.14.0 ?`.

The tabs of `:next`: 1 waiting, 2 snoozed, 3 Following, 4 Shipped. Digits
are additive: 1 and 2 keep their tabs (the mockup has Following at 2).
Until the session sent what is followed there is no tab 3, and `3` and `F`
are in no footer, help or palette.

The Following tab: off track, on the way, arrived; in each the newest
change first, one with no known time last. Off needs a fact. An end stays
an end, also when its track is not known. Anything else that is not known
is on the way, and says so. A row that a read put off track is marked until
it is chosen, as the queue's changes (in this session: the marks of another
day need the log's cursor).

The scope applies, people too. What it hides is counted, with what of it is
off track: `2 more followed (2 off track) outside scope @lena`; the header
says it first (`2 outside (2 off), 5 here`) and cuts the rest.

The title keeps 20 cells from 80 columns on; the words take the rest, in
their short form where it must be, and the reference gives its cells before
them. The preview has the words in full, since when, and as of when.

An issue names its fix (`fix #4812+1 · in the merge queue`; with its repo
when that is another one, `?` before it when another PR can come first);
with none it says what the issues view says (`no PR that GitHub links as
closing it was read`), which is no unknown, or how it was closed.

`d`, `C` and `T` act on the PR, or on the issue's fix; Enter opens the PR
or the issue. `/`, `f` and `z` are of tabs 1 and 2. `F` from a followed row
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
 Path    ✓ review ─ ✓ merge ─ ✗ main CI ─ ◦ release
         main is red since it landed · 14m ago · landed as 0d2a7b3
         · failing: e2e
         first review +1d · approved +3h · merged +10m by lena-s
         · CI on main ✗ +22m · not released yet
```
Under 42 cells the cells stand alone (doc 69's mockup has the names after
the cells; here the eye need not count). "Not released" is said once. Old facts say so last:
`reverted · 3h ago · as of 2h ago`.

## 5. Shipped

Tab 4 of `:next`, beside Following; `ngt shipped [--since 7d|30d|90d]
[--json|--ndjson|--format md|--receipt] [--public]`; `ngt status --line`.
Counts in this order: opened, merged, released, reverted, closed, open
(and how many wait on me). Each count keeps its rows. "Not known" and
"not seen in a release" are counts of their own; the counts add up.

**The read is light, then lazy** (measured 2026-11-25 on a busy account;
the numbers are in doc 72):
- Three searches for my PRs (merged, closed without a merge, created) by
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

## 6. Proof

Doc 69, section 9. Each `why` has a row in one table test, run through
every caller. The same facts twice make one event; two processes make
one event; a partial page, 403, 429 and a timeout make none. A 7-day
soak on public repos, every event compared with `gh api`.
