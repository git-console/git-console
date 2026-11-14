# Smart fetching: how ngt fetches, what peers do, what comes next

Date: 2026-11-08. Founder request ("smart fetching", prefetch near the
cursor, a stellar first load). Baseline: `565a3118`. This report maps
ngt's fetching, compares it with peer tools and the literature, and
ranks the next changes. The first fix it found shipped as #456: the
preview kept a PR's check names only until the next sync. The first
change it ranks is in this PR: the prefetch now waits until the cursor
rests.

## How ngt fetches today

**First frame.** The first frame comes from the cache, with no network
read: the account, the section on screen (up to 1,000 rows), its
values and the red mains. On a new install there is no cache, so
nothing shows until the account is read and the first search page
answers.

**Sections.**

- Each section is one GraphQL search, sorted by update. The first page
  has 10 rows and is shown as soon as it arrives. Later pages have 25,
  and a page that is too heavy for the host is read again at half
  size.
- Only the section on screen refreshes: every 30 s while the user is
  here, every 10 min while away.
- Every refresh walks every page again. No `updated:>` qualifier is
  used. A 705-PR section took 134 s to walk.

**Details.**

- A PR's detail is one GraphQL query of about 1 point. It holds the
  checks, reviews, threads, merge facts and commits, and is stored as
  one snapshot.
- When a PR is opened, its detail is read in the user lane if it is
  older than 15 s, then again every 15 s while it stays open.

**Prefetch (NEX-94).**

- The list asks for the selected row, the 5 below it and the top 5.
- The session reads, one at a time in the background lane, each of
  those whose detail is missing or older than its row: a newer
  `updatedAt`, or since #456 another head or CI state.
- It stops at 300 reads an hour, and pauses while the user is away.

**Lanes.**

- There are two GitHub lanes, user and background, each with one
  request at a time and at least 250 ms between starts.
- The user lane serves the newest request first. The background lane
  serves the section walk first.
- REST feeds (activity, Actions runs) send ETags, so a 304 is free.
  GraphQL and search have no ETags.

## What peers do

| Tool | First load | Per-PR data | Prefetch | Refresh |
|---|---|---|---|---|
| gh-dash | A spinner, every section in parallel (`first: 20`) | One rich query per cursor move, kept in memory, lost on refetch | None; no debounce, so holding `j` fires one query per row | Every 30 min, `r`/`R`, 5 min staleness on view switch |
| GitHub Issues (web) | IndexedDB, stale-while-revalidate | — | "Preheats" references seen in lists, cache misses only, low priority, rate-limited | Revalidate on view |
| GitHub Desktop | IndexedDB | Visible rows subscribe to CI, max 6 in flight | — | Delta by `sort=updated` to a high-water mark; every 30 min, focused only |
| VS Code PRs | In memory | Overview renders cached, then parallel deferred reads | — | A cheap `LatestUpdates` probe every 60 s, full read only on change |
| octo.nvim | Pages everything first | Full query per selection, no cache | First unviewed diff file, then the rest | Optional `updatedAt` probe |
| Superhuman | Local database | — | Preloads the threads most likely viewed next | Push |
| Linear | Local bootstrap | Load strategies per model | Partial index: never fetch a slice twice | Delta packets after a checkpoint |

Two lessons stand out:

- **gh-dash's time-based cache.** It added one and then removed it
  (#701, #746), because pressing `r` kept showing stale reviewer state.
  A refresh the user asks for must bypass every cache layer. ngt's
  user-lane fetch already does.
- **Invalidation by update time.** Keying details on the list's
  `updatedAt`, not on a timer, is what GitHub Desktop, Linear and ngt
  do. But a finished check does not move `updatedAt`. ngt only covered
  that since #456.

## What the research says

- **Response-time thresholds.** 0.1 s feels instant (Nielsen), and
  RAIL asks for a response within 100 ms. Below 400 ms, neither side
  waits (Doherty).
- **Intent before fetching.**
  - On the web, a pointer that rests 65 ms on a link is clicked about
    half the time (instant.page).
  - Chrome's speculation rules fetch after 200 ms of hover at moderate
    eagerness, keep at most 2 in flight, and evict the oldest.
  - TanStack Router waits 50 ms.
  - Slack preloads in the direction the user moves.
  - A learned next-item model (Guess.js) is not worth it here. The
    choices are few, and a batched GraphQL read costs about the same
    for 1 or 100 PRs.
- **Waste.** Waste is bounded by a small in-flight cap, cancelling when
  intent ends, idle-time-only work and backing off under pressure.
- **GitHub's rules.**
  - 5,000 GraphQL points an hour; secondary limits of 2,000 points a
    minute and 100 concurrent requests; a 10 s timeout.
  - `nodes(ids:)` takes up to 100 IDs. 100 PRs with checks and reviews
    cost 4 points (probe on public `cli/cli`).
  - REST conditional requests that answer 304 do not count against the
    primary limit. GraphQL and search have no ETags.
  - Search allows 30 requests a minute and 1,000 results.
  - Serial requests are preferred.
  - The rate limit is shared with every other tool on the token, so
    the response headers, not a local count, tell what is left.
- **First run.**
  - Slack's incremental boot brought visible content from about 7 s to
    under 5 s by fetching only what is on screen first.
  - Show partial rows rather than a skeleton; skeletons can feel slower
    (Viget).
  - Measure time to first real row and time to a complete visible
    screen.

## Ranked next changes

1. **The prefetch waits until the cursor rests, follows its direction,
   and drops what it left.** This PR.
   - Before, a held key started a detail read for nearly every row it
     passed: 252 reads for 240 keys on the #412 journey.
   - Those reads used up the hourly budget, kept the background lane
     busy, and the row the cursor stopped on waited behind a read of a
     row long passed.
   - Opening a PR while its prefetch ran read it twice.
2. **Delta section walks.**
   - Results are sorted by update, so a refresh could stop at the last
     update it saw, with a full walk every few minutes for removals and
     CI-only changes. GitHub Desktop syncs this way.
   - It is the largest saving for big sections: a 705-PR section is 28
     pages every 30 s, and the background lane is never idle.
   - It needs its own design and accuracy tests: removals, CI that
     does not move `updatedAt`, and search index lag.
3. **Batched details.**
   - One `nodes(ids:)` query for the visible rows that need a detail,
     not up to 11 one-at-a-time reads.
   - It must keep each query under the 10 s timeout and the node limit
     (gh-dash hit it with 50 PRs, #342). Start with 3 to 5 PRs a query
     and halve on a timeout, as section pages do.
4. **The shared rate limit.** Read `x-ratelimit-remaining`, and pause
   background reads (prefetch, older history) below a reserve, so ngt
   never spends the points other tools on the token need.
5. **Warm the sections not on screen.** On a new cache, sections the
   user has not visited show nothing until visited. Read their first
   page when the background lane is idle.
6. **Overlap the account read with the first page.** At start, the
   `viewer` read and the first search page run one after the other.
   The search needs no account, so its page could be held until the
   cache opens.

Not changed:

- **`:next`'s 30 detail reads.** Merge state and the merge queue change
  without `updatedAt`, so these reads are needed.
- **A predictive model.** See above.

## This change

- **Dwell.** The session records when the wanted rows last changed. A
  prefetch starts only once they have held still for 150 ms
  (`PREFETCH_DWELL`), also after a prefetch ends. A held key moves
  every 30 to 50 ms, so it reads nothing. Rows tapped one by one, about
  200 ms apart, still read.
- **Drop what the cursor left.** When the wanted rows no longer include
  the PR being prefetched, that read is dropped and the new rows read
  next. Its cache write is one transaction, done or not done. A read
  still wanted keeps running.
- **Open drops its own prefetch.** The open's user-lane fetch reads the
  PR, and the next prefetch need not wait for the dropped one.
- **Direction.** After a move up, the 5 rows ahead are the 5 above,
  nearest first. A move down turns back.
- **Tests.**
  - Three session tests: a moving cursor reads nothing and the row it
    stops on reads; a read the cursor left is dropped while one still
    wanted runs on; opening drops its own prefetch.
  - The list's prefetch test now covers moves up and back down.
  - Removing each behaviour fails its test.

## Measurements

### The journey's fake had a bug

The #412 journey's fake GitHub answered every detail at version 0. A
sync bumped some PRs to newer versions, and from then on their stored
details looked older than their rows forever. Prefetch then read the
same rows again until the hourly budget ran out. So every scenario
with syncs read about 300 details, in both builds, here and in reports
49 and 50.

The fake now answers at the PR's current version, as GitHub does. This
is its own commit, under the change, and both builds below run the
fixed journey.

### Detail reads

Per run, 3 runs each:

| Scenario | Baseline `24a3cd4a` | Candidate `094e6c7b` |
|---|---|---|
| idle_held (240 keys held) | 252, 252, 252 | 11, 11, 11 |
| idle_settled | 137, 137, 138 | 11, 11, 11 |
| no_change_held | 277, 277, 278 | 16, 16, 16 |
| one_update_held | 278, 278, 277 | 17, 17, 17 |
| burst_held | 275, 275, 274 | 16, 16, 16 |
| burst_settled | 157, 157, 159 | 16, 16, 16 |
| superseded_burst | 248, 247, 247 | 16, 16, 16 |

What remains are the window around where the cursor started and where
it ended, plus re-reads after syncs changed those rows.

### Timing, under equal CPU load

The first comparison ran on a quiet machine. There the candidate looked
slower: in idle_held, key to selection frame went from a median of 0.5
to 2.4 ms. But drawing the preview costs the same with or without a
stored detail: 0.26 ms both ways, measured in a tight loop. The
candidate does about 25 times less work, so the operating system clocks
the cores down and parks threads between keys.

So the same binaries ran idle_held again, once quiet and once with two
`yes` processes keeping the cores awake
([`quiet-vs-load/`](52-smart-fetching/quiet-vs-load/)). Median, ms:

| idle_held | Key → selection frame | Key → shown |
|---|---|---|
| Quiet, baseline | 0.51 | 3.24 |
| Quiet, candidate | 1.91 | 10.37 |
| Loaded, baseline | 0.43 | 2.80 |
| Loaded, candidate | 0.42 | 2.45 |

Under equal load the candidate is as fast or faster. The quiet result
is the power manager's response to an app that does less work. It is
not worth countering with busy work, which would cost battery. Every
p95 stays far inside the 16 ms budget either way.

The main comparison therefore ran under the same two-process load, for
both builds:

- separate worktrees and target directories, binary hashes recorded;
- 3 alternating runs per build;
- [`tables.md`](52-smart-fetching/tables.md) has every stage.

Key to correct preview, ms, baseline → candidate:

| Scenario | Median | p95 | p99 | Max |
|---|---|---|---|---|
| idle_held | 2.0 → 1.4 | 2.7 → 2.6 | 2.9 → 3.4 | 6.2 → 4.9 |
| idle_settled | 2.1 → 1.5 | 2.8 → 2.6 | 3.0 → 2.7 | 5.2 → 3.1 |
| no_change_held | 2.0 → 1.3 | 3.0 → 2.5 | 5.1 → 2.8 | 9.7 → 6.0 |
| one_update_held | 2.0 → 1.4 | 2.9 → 2.4 | 3.2 → 2.7 | 6.0 → 3.2 |
| burst_held | 2.0 → 1.4 | 2.9 → 2.6 | 3.6 → 3.5 | 6.5 → 6.3 |
| burst_settled | 2.2 → 1.6 | 3.1 → 2.7 | 4.2 → 3.2 | 9.8 → 4.8 |
| superseded_burst | 2.3 → 1.5 | 3.8 → 2.6 | 5.1 → 3.3 | 9.1 → 3.7 |
| **all, pooled** (4,187 / 4,197) | 2.0 → 1.4 | 3.0 → 2.5 | 4.0 → 3.1 | 9.8 → 6.3 |

The preview read (read sent → answer arrived) fell from a median of 0.8
to 0.4 ms and a p95 of 1.8 to 1.5 ms. Fewer prefetch writes and reads
leave the cache's threads free. No scenario showed a stale preview.
Every selection that a later one did not replace was shown.

These absolute numbers are lower than reports 49 and 50's, because the
cores were held awake. Compare builds within one table, not across
reports.

### Method note

Timings from a quiet machine favour the build that does more work.
Future comparisons should run under a fixed background load, or report
both conditions.

Since #466, report 49's `scripts/run_all.sh` does this by default: it
holds 2 spinners during the reps (`NGT_BENCH_LOAD`, `0` for a quiet
run). It records the condition in `condition.txt`, and the load before
each rep in `load.txt`.

## Follow-up: small complete-detail batches

The fourth approved follow-up is implemented in [report 61](61-background-detail-batches.md).
The selected row reads alone; nearby missing details use at most three per
query, with the same fields, bounds and fallback described there.

## Follow-up: first-run section warming

[Report 62](62-first-run-section-warming.md) implements a bounded first
page for two off-screen sections after the visible load. Account lookup
stays before this work, and warm pages claim no full sync.
