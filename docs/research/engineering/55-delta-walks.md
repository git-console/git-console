# Delta walks for large sections: a design, its accuracy rules, and what is not known yet

Date: 2026-11-11. Issue #461 (NEX-329). Baseline: `b1447745`. This is
the design note the issue asks for before any code. It says what the
full walk gives today, which of that a delta walk would lose, a design
that keeps each loss inside a stated bound, and the decisions the
founder must take first. The walk times are a model from one data
point; the probes under "Measured" checked page time and some of the
design's assumptions on public repos. This is a design checkpoint, not
an implementation or a completion of issue #461/NEX-329.

## Founder decision (2026-11-14)

Keep ADR 0015's current 30-second freshness target. Optimize full reads.
The founder chose this in the conversation. The multi-minute delta
window and the slower size-based refresh proposed below are not approved.
The original design and its decision questions remain as research history.
Any later design must preserve the current freshness rule for off-screen
CI, merge facts, read marks and stack position too. A long host walk or
rate limit can still delay the target, as ADR 0015 already states.

## What a section sync does today

- A section is one GraphQL search, `sort:updated-desc` unless the query
  has its own `sort:` (`Section::search_query`).
- Every sync reads every page: 10 rows first, then 25 a page
  (`FIRST_PAGE`, `search::PAGE_SIZE`). The interval is 30 s while the
  user is here (`schedule::FOCUSED`, ADR 0015).
- Each page is stored as it comes (`record_section_page`). The whole
  result is stored at the end (`record_section_fetch`). Only a
  complete result removes members that it did not see.
- A result is complete when every page was read, the total did not
  change between pages, no PR came twice, the total is at most 1,000,
  and no organization hid a PR (`search_prs_paged`).
- After an incomplete sync, `drop_unseen` reads the state of up to 200
  members the sync did not see (`pr_states`, 100 a query) and removes
  the closed, merged and deleted ones. An open PR that left the search
  stays until a complete walk.

One row holds more than `updatedAt` covers. The search reads all of
these for every PR at every sync (`pr_fields!`):

| Field | Does a change move `updatedAt`? |
|---|---|
| Title, labels, draft, comments, reviews, review decision, head | Yes |
| CI rollup of the head (`statusCheckRollup.state`) | No (ADR 0007) |
| `isReadByViewer` | No (`crates/github/AGENTS.md`, NEX-119) |
| Stack place | No (`crates/github/AGENTS.md`, NEX-39) |
| `mergeable` | Can change without `updatedAt`; the probe observed transitions but did not identify their cause |
| Membership: the PR left the search | The PR moves, but the search no longer returns it |

So the full walk is today the only reader of CI, the read mark, the
stack and `mergeable` for rows that nobody opens. ADR 0015 chose this
on purpose: "One poll per section. No separate CI or review pollers. A
finished CI run is checked within 30 s while focused."

## Where the full walk stops working

The one measurement is NEX-149: a 705-PR section took 134 s to walk.
That is 29 pages, about 4.6 s a page. From that, as a model:

| PRs in the section | Pages | Walk time (model) | Fits in 30 s |
|---|---|---|---|
| 35 | 2 | about 9 s | yes |
| 60 | 3 | about 14 s | yes |
| 135 | 6 | about 28 s | just |
| 300 | 13 | about 60 s | no |
| 705 | 29 | 134 s (measured) | no |

Two things follow.

- Up to about 135 PRs, the walk keeps ADR 0015's promise and a delta
  walk saves little. Most review queues are in this range. I have no
  data on how many real sections are larger: this machine has no ngt
  cache to count from.
- Above that, the promise is already broken. In a 705-PR section,
  every fact is up to 134 s old, also a new review request, and the
  background lane is never free. A delta walk does not make such a
  section less accurate than it is now, if its full walk comes at
  least as often as it can today.

## Measured (2026-11-11, public repos)

Scripts and samples: [`55-delta-walks/`](55-delta-walks/). Each read
is one `gh api graphql` call with the list's own fields, so a time
includes about 0.1 s to start `gh`.

**Search pages**, `is:pr is:open repo:… sort:updated-desc`, pages 1 to
6, 1 point each:

| Repo | First page (10 rows) | Pages of 25 |
|---|---|---|
| NixOS/nixpkgs | 1.9 s | 2.8 to 3.1 s |
| rust-lang/rust | 2.6 s | 2.8 to 4.9 s |
| kubernetes/kubernetes | 2.0 s | 4.2 to 5.9 s |

The model's 4.6 s a page is inside this range, at its slow end.

**The same rows by ID** (`nodes(ids:)`, the list's fields), 1 point:
10 rows took 1.2 to 1.4 s, 25 rows 2.4 to 4.1 s. A by-ID read costs
about as much time as a search page of its size.

**Rows with pending CI.** On the first 135 rows, the rollup was
`PENDING` or `EXPECTED` for 7 rows in nixpkgs, 5 in rust and 86 in
kubernetes. A status can stay pending for days (the reason was not
checked), so "pending" does not mean "a run will finish soon". This
breaks part 1 of the CI plan below for such repos; see there.

**A 12-minute poll**, every 20 s, of the first 50 rows of nixpkgs and
kubernetes: the search's order, and the facts of the 50 PRs first
seen, by ID.

- *Index lag.* Of 53 changed PRs, 2 appeared under a row with a newer
  `updatedAt`, 1 and 2 s behind it. A change showed in the search 10
  to 16 s after its `updatedAt` at the median and 35 s at most (the
  poll's 20 s is part of that). So the lag is seconds on a normal day.
  12 minutes say nothing about a bad day at GitHub.
- *CI without `updatedAt`.* In nixpkgs, 8 rollups changed while
  `updatedAt` stayed: 7 from pending to success, and 1 from failure to
  pending, which is a run again on a settled row.
- *`mergeable` without `updatedAt`.* In nixpkgs, `mergeable` went
  between `MERGEABLE` and `UNKNOWN` 588 times while `updatedAt`
  stayed: each push to the base resets it. No PR became `CONFLICTING`
  in the 12 minutes, but the reset shows that the base alone moves
  this field.

## The design

### When a section uses the delta walk

All of these must hold. Otherwise the sync is the full walk of today.

- The query has no `sort:` of its own.
- The last full walk was complete, and it is not older than the full
  walk interval (below).
- The section has more members than a size limit. I propose 135, the
  size where the model says the walk no longer fits in 30 s.
- The sync is automatic. `r`, the first sync after start, the first
  sync after a failure or a rate limit, and a sync after the user was
  away are full walks.

A section over 1,000 results is never complete, so it never qualifies.
It behaves as today.

### The walk

1. Read pages as today, newest update first.
2. Stop after the first page whose last row has an `updatedAt` older
   than the mark minus a margin. The mark is the newest `updatedAt`
   that the sync before this one stored. Both are host times, so the
   local clock plays no part.
3. Store every row read, as today. Never remove a member.

The margin covers search index lag: a PR that changed at time T can
enter the index after a PR that changed later. A rule without a
margin ("stop at the first page with no changed row") would stop
above such a PR and miss it until the next full walk. The size of the
probe saw 2 s out of order and at most 35 s until a change showed.
Start with 2 minutes; the full walk covers a worse day.

A quiet sync is then one page of 10 rows, plus the rows of the last
2 minutes.

### PRs that leave

After the delta is stored, compare the member count with the page's
`issueCount`.

- Equal: no PR left.
- Not equal: read the states of the members the delta did not see
  (`pr_states`, 100 a query, 8 light queries for 705 PRs) and remove
  the closed, merged and deleted ones, as `drop_unseen` does. This is
  the common case, a PR that merged.
- Still not equal: an open PR left the search (a review request was
  removed, a label changed). Do a full walk now.

This check is only exact when the implementation accounts for the
visible count, the count difference from the last complete walk, and
GitHub's hidden rows. `issueCount` can be higher than the rows GitHub
returns (`crates/github/AGENTS.md`), and membership can change while
pages are read. An ambiguous count must keep the cached members and
schedule a full walk; it must not prune by assumption.

`UNSEEN_MAX` is 200 today. The delta needs every unseen member, so
this path reads them all, but only when the counts differ.

### CI and the other facts that do not move `updatedAt`

This is the real cost of the design. Three parts, in order of value:

1. **Rows whose CI still runs.** At each delta sync, read again the
   members whose stored rollup is pending, or whose head has no rollup
   yet, with the list's own fields by ID (`Provider::prs_by_id`, the
   `BY_IDS` query that `doctor --verify` uses). A finished run can then
   show within 30 s for rows selected by the cap, as ADR 0015 says.
   Rows beyond the cap keep the full-walk bound. This is also what an
   alert on a red PR needs: red comes after pending.
   The probe above shows the limit: where a repo keeps a required
   status pending for days, most rows are "pending" and this read
   becomes most of a full walk. So it needs a cap (say 50 rows, the
   most recently updated first), and the rows over the cap fall to
   part 3.
2. **Rows on screen.** The TUI already tells the session which rows it
   wants (the prefetch window). Read those by ID at each delta sync
   too. What the user looks at is then never older than one sync.
3. **Everything else**: a re-run on a settled row, a late status on an
   old head, `mergeable`, the read mark, the stack. These wait for the
   next full walk.

So the bound for part 3 is the full walk interval plus the walk's own
time. I propose 5 minutes. For 705 PRs that is 29 pages every 5
minutes, not 29 pages every 134 s.

Both by-ID reads use the heavy list fields, which is why a search
page is 25 rows. They must use chunks of 25 as well, and halve on a
timeout as pages do.

### What the user sees

A row that only a full walk refreshes must not look as fresh as the
section. Today the section says "synced Ns ago" for the whole list.
With delta walks that line would be true for new activity and false
for the CI of settled rows. The view must say both ages, or the rows
must. This is a wording and layout choice for the founder.

### Stored state

A delta sync must not go through `record_section_fetch` as an
incomplete fetch: that sets `last_complete` to false, and the list
then says the section is not whole. It needs its own record: the time
of the last full walk, the mark, and the count difference. That is new
columns in `sync_state`, which is a schema decision.

## Cost, as an illustrative model

For the 705-PR section, the current 134-second walk would run about 27
times per hour if it stayed continuously focused. A five-minute full
walk interval would run about 12 full walks per hour, or about 348 full
search pages at 29 pages per walk. A quiet delta adds one first-page
read per interval; activity inside the margin adds more pages. The
probe did not measure an activity rate, so the number of delta pages,
by-ID reads, and background-lane utilisation are still unknown.

The useful bound is conditional: new activity is read on the next delta
sync, and a settled row is refreshed on the next full walk. With a
five-minute interval, that is at most about seven minutes including the
134-second full walk. Rows excluded by the pending- or screen-read caps
follow that full-walk bound. These figures are planning inputs, not a
request or latency result; implementation must measure them against a
full-walk baseline.

## Two simpler choices

- **Slow the full walk by size.** Set a section's interval to at least
  twice its last walk time. This is a few lines, with no new accuracy
  rule and no schema change. It frees the lane as much as the delta
  does. It does not make anything fresher: every fact in a 705-PR
  section is then up to about 6 minutes old, also a new review
  request.
- **A probe.** Read the first page, and walk only if its top row
  changed (VS Code does this). It is the delta walk without its
  margin and its CI reads, so it has the delta's losses and misses
  late-indexed PRs.

If large sections turn out to be rare, slowing the walk by size is the
honest small fix and the delta walk is not worth its rules.

## Evidence still missing

**Section sizes.** Member counts per section from real caches (counts
only). If no section in use is above about 135, stop here. The three
public queries measured here contain 1,352 to 12,716 results, so they
are over GitHub's 1,000-result cap and cannot qualify for the proposed
delta walk. They establish page timings, not the threshold's usefulness.
The other four probes this note first listed are done: see "Measured".

## Original decision questions (historical)

1. Is "up to about 7 minutes for a re-run, `mergeable`, the read mark
   and the stack, on rows off screen in a large section" acceptable?
   It amends ADR 0015's 30 s sentence for those sections.
2. The size limit (135) and the full walk interval (5 minutes).
3. New `sync_state` columns for the delta's own state.
4. How the list says the two ages.
5. Or: slow the walk by size now, and keep the delta for when the
   section sizes ask for it.

## Tests the change would need

The issue's list holds. This design adds:

- a late-indexed PR inside the margin is picked up, one outside it at
  the next full walk;
- a count that differs removes a merged PR through the state read, and
  starts a full walk for an open PR that left;
- a section with hidden rows compares against its stored difference;
- a pending row finishes within one sync; a re-run on a settled row
  shows at the next full walk, and the view says the older age until
  then;
- a section with its own `sort:`, a section under the size limit and
  a section over 1,000 results sync as today;
- a failed delta leaves rows, members, the mark and the full walk time
  as they were.

## Follow-up (2026-11-14)

[Report 60](60-short-search-results.md) closes a prerequisite accuracy
gap: a terminal cursor cannot mark a search whole when its rows fail
to reach the host's count. Hidden rows need explicit access-error
paths. The fetch cadence and full walks stay as before. This does not
implement the delta strategy. The founder decision above settles the
freshness direction: keep the current target and optimize full reads.
