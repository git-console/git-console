# Follow and Shipped

Status: plan (NEX-438, NEX-440; ADRs 0036 and 0037). Each build step
changes this page to what it built. Nothing here is built yet.

## 1. Standing

`core::standing::of(change) -> Standing { stage, track, since_ms, as_of_ms }`,
a pure function of stored facts. Every view, the JSON, the alerts and the
log read it.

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
| `not_read`, `old` | not read yet; as of 2h ago |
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
- `old`: a fact older than its view's stale limit; the last standing
  stays, with its age.

## 2. What is followed

Auto: PRs stored in `my open PRs`, by `viewer` of the cache. Chosen and
muted: `<state dir>/follows/<host>-<user id>.json`, 0600, merged per key
under a lock, as snoozes. Keys are `PrId` or `IssueId`. An issue follows
its fix at each read. End: section 1's end stages, or 30 days after the
merge; a row leaves Following when the user has seen its end. At most
500 followed; the oldest ended leave first, and the header says when the
limit holds new ones out. A followed repo stays in my world.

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
`*` follows or mutes, `F` opens the Following tab. Ascii cells: `o` done,
`>` now, `x` off, `.` later, `?` not known. Colour is never the only
sign.

## 5. Shipped

A tab of `:next` beside Following; `ngt shipped [--since 7d|30d|90d]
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
