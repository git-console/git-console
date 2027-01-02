# 0015. One poll per section, shared through the cache

Date: 2026-09-25
Status: Accepted 2026-09-25 by the founder (NEX-15). Replaces the pollers,
the search cap and the lease of 0007.
Amended 2026-09-25 (NEX-40): repeated rate limits wait at least the host's
time and grow with the backoff; other host errors wait at least 60 s; a
bare 429 waits 60 s. See `session::schedule::backoff`.
Amended 2026-09-28 (NEX-96): a process that quits while its sync runs
gives the claim back (compare-and-set on the value it wrote, so another
process's newer claim stays), and quitting waits up to 500 ms for that
after the terminal is back. Before, the next start waited for the claim
to run out: 51 s in a live check, 5 s after the fix. A crash still
leaves the claim to run out. An issue tab's walk (NEX-422) gives its
claim back the same way when the session quits, and when an account
change drops the walk: back on that account within the claim, its tab
syncs at once.
Amended 2026-10-06 (NEX-149): a section or world sync that runs longer
than its claim renews it (compare-and-set, 20 s before it runs out), and
sets it back to its first end when it ends, so the schedule stays as it
was. A 705-PR section took 134 s against a claim of 54 to 60 s, so a
second process walked it again.

Amended 2026-10-27: the founder requested updates within 15 to 30 s and
continued polling while focused without keys. Sections, open PR detail
and world feeds now target 30 s; an open `:next` follows the same cadence.
Feeds show the newest page before the rest of a sync ends. See engineering research 37.

Amended 2026-10-29: the founder requested faster focused updates. Feeds
and open PR detail target 15 s. Sections and `:next` retain 30 s to bound
GraphQL cost. A running feed sync keeps a lease of at least 30 s, longer
than the renewal window; completion restores its 15 s polling deadline.

Amended 2026-12-30 (#1018): an open `:next` read up to 30 of my PRs and 20
others every 30 s, changed or not. That is up to 6,000 GraphQL points an
hour (an estimate from the code) of the token's 5,000. Its searches keep
30 s. A detail is read again when the search shows a newer PR, head or CI
state, while checks run, and after 4 minutes (`next::DETAIL_EVERY`), under
the 5 minutes after which a merge fact is marked old. Its details, and the
CI rollups of what landed, wait while less than a tenth of the token's
budget is left (#459). `r` and `ngt next --sync` read every detail.

Amended 2026-11-25 (#760): a good sync of a section, by any process, that
started after this process's sync failed ends this one's backoff for that
section. The wait of a rate limit stays. After a failure, and while a wait
holds, a process looks at the cache as often as it polls the feeds (15 s
while the user is here, 15 min away) and shows what is stored; it asks the
host only when the section is due. The automatic `:next` round asks with
the section on screen, as before, not with each search's own row: a good
sync of that section ends the wait for the round too. Before, the open TUI showed
old rows and the failure until its own backoff ended (60 s to 15 min)
while the cache held a newer good sync.

Amended 2026-12-10 (NEX-188): the session loop waits for no write of this
schedule. A claim is a write, and one can wait 29 to 47 ms behind a
section's store, 0.5 to 2.3 s behind the daily prune (2026-10-23), and up
to 30 s for another process's write lock; a key waited with it. Now the
claim is the first step of the sync it is for, beside the loop. While it
waits, no sync runs and no view says one does. An `r` pressed meanwhile is
answered by the sync that then starts; when the claim is lost, that `r`
stays and takes the slot. A claim won after the token was refused, a rate
limit began or the account changed is given back, with no request. A rate
limit holds its process from the moment it is met, also while its store
waits. Quitting gives back a claim whose write still waits.

Amended 2026-12-10 (#670, NEX-438): a headless loop on this schedule, `ngt
watch mine`. See "The headless loop" at the end.

Amended 2026-12-31 (#934): the wait after a failed section sync holds the
section, and the reads that repeat by themselves. It no longer holds the
detail of a PR that the user opens or asks for with `r`: that read goes out
at once, as a diff or a job log does. A rate limit still holds them all.
Before, the PR view said "Reading…" until the wait ended (up to 15 min),
while nothing was sent.

Amended 2026-12-31 (#934): after an error of the network the wait no longer
grows. It is a random time from 1 to 60 s, however often the error came.
The growing wait protects a host in trouble, but with no network no request
reaches the host. It only kept old rows: after 15 minutes offline they
stayed for 356 to 446 s more, now 9 to 42 s (report 78). The cost: a
section offline tries about twice a minute, on this computer only. A host
that takes a connection and never answers counts as the network too, and
gets the same tries: about as many as a healthy section makes. An answer
from the host (a rate limit, a 5xx) keeps its growing wait.
Amended 2027-01-02 (#63): a session no longer reads one section at a time.
When the user opens another section, or presses `r` in it, a read that still
runs goes on beside it, at most three of them. Before, a section never read
showed its first row after 73 s, when 455 pull requests of jj-vcs/jj were
read; now after 1.5 s, and the long read takes as long as before. This sends no more requests at the same time: the client's gate decides
that, and the next page of the list on screen goes first (ADR 0008). Each read
keeps its own claim. A section that is not on screen starts no read on its own,
as before. A new token ends the reads beside. The tabs of the issues view do the
same (#70): a tab of 23 issues waited 59.5 s for one of 832.

## Context
ADR 0007 planned four pollers (review queue, pending CI, PR on screen,
review and merge state), a cap of 10 search requests per minute across
processes, and a lease row in SQLite. Three facts changed:
- Since ADR 0013 the review queue is one GraphQL search that already returns
  every PR's CI state and review decision. A 60 s section poll refreshes both.
- GraphQL search counts against the GraphQL budget (5,000 points per hour),
  not the REST search budget (30 per minute). One sync costs about 2 points.
  The search cap guards a limit we no longer use.
- A lease row needs an owner and an expiry, and a laptop that sleeps can keep
  a stale lease. No comparable Rust CLI uses one.
Research: `docs/research/engineering/07-polling.md` and the NEX-15 comments
(GitHub rate-limit docs, terminal focus support, lazygit, gh-dash).

## Decision
- **One poll per section.** No separate CI or review pollers. A finished CI
  run is checked within 30 s while focused, or at once on `r`. Host
  indexing, network time, a long sync or a rate limit can delay it.
- **Presence** (`session::schedule`):

  | User | Interval |
  |---|---|
  | Here: focused, also without keys | 30 s (feeds and open PR detail: 15 s) |
  | Away: terminal unfocused | 10 min (feeds: 15 min) |
  | Gone: 30 min unfocused without activity | none |

  Each section attempt draws jitter once, from 90 to 100 % of the
  interval, so it never extends the 30 s target. Feeds and PR detail use
  15 s. No focus events (tmux sends none by default) counts as focused.
  Watching needs no key presses. Coming back refreshes old data at once,
  including the feeds: only this process's completed claim can move, and
  another process's claim and rate limits still apply.
- **Backoff.** A rate limit waits as long as the host says. Other failures
  wait a random time below 60 s × 2^(n−1), at most 15 min (full jitter);
  after a network error always below 60 s (amended 2026-12-31). A
  missing or refused token stops automatic tries until `r`, which connects
  again. The wait is stored in `sync_state.next_allowed_at_ms`.
- **`r`** syncs at once, at most once per 5 s, never inside a backoff. Presses
  during a sync add one more sync. `r` in a feed follows the same gap for
  the world sync (NEX-183).
- **Shared schedule, no lock.** Before an automatic sync a process claims the
  slot: `next_due_at_ms = now + 27 s`, written only if the old value is in
  the past, in one statement. The loser shows the cache as it is now. `r`
  takes the slot anyway. A crashed holder needs no cleanup: the claim runs
  out. Every process also waits for another's stored backoff, and a start
  within one focused interval of the last attempt (a quick restart) does not sync.
- **No waiting on the network in the loop.** Connecting and syncing run while
  the session keeps serving commands: opening a PR never waits for a sync.
- **One clock per session.** The session takes its clock as a parameter; the
  binary passes the wall clock, tests a clock that follows tokio's paused
  time.

## Why
- One call instead of four; CI and review state come from the same moment as
  the list (ADR 0013).
- lazygit refreshes at once on focus gain and does not pause when unfocused;
  VS Code slows to 5 min when hidden. Slowing down while away saves the
  network; refreshing on return keeps what the user sees fresh.
- The claim needs no expiry tuning and survives crashes and sleep. A rare
  race costs one extra 2-point call; writes are already safe to repeat.

## Consequences
- `sync_state.next_due_at_ms` means "claimed until"; `lease_owner` and
  `lease_until_ms` stay unused.
- The status line says when the next try is during a backoff.
- A process that is gone shows old data until the user is back; it is marked
  stale and syncs at once on return.
- True push delivery would need webhook access and a receiving service.
  A local TUI uses conditional polling and posts stored results at once.

## The headless loop (amendment, 2026-12-10, #670)
Founder decision (doc 69, sections 6 and 9): yes to a loop without a TUI,
as a command that the user starts, with a stated API budget. No daemon, no
MCP tool, no new dependency.

**Why now.** The event log (ADR 0036) says what happened to each followed
change, but only a pass after a sync fills it, and only an open TUI syncs
by itself. An agent that waits for news polled `ngt next --following
--sync`: each call reads every list of `:next` and up to 30 details, also
when a TUI had just read them. One `watch pr` per PR costs about 120 points
an hour each. The loop needs one search a minute for all of them.

**What it may ask.** Two slots, the TUI's own, each under a won claim:
- The search for my PRs (`next::Source::Mine`, the key of the default
  section "My PRs"), then the details of followed PRs whose row is newer
  than their detail: 3 at most a read, each update until GitHub answered
  for it (again after 1, 5 and 30 minutes when it did not), and none while
  less than a tenth of the token's GraphQL budget is left (#459).
- My world (`events::sync_world`), with its own caps on the details of
  followed PRs (60 an hour) and issues (20 an hour).

**Beside a long read** (2026-12-11, the Follow soak): the first read of my
world takes minutes on busy repos, and the loop once printed nothing until
it ended. It now goes on beside that read: each look (15 s) reads my PRs
under their own claim when they are due, runs the log's pass and prints.
A token that the host refuses to that search is read again once the long
read ended: the connect swaps the provider and the cache under it.

**How often.** 60 s after the last read of a slot by any process, while
something moved in the last hour; the start counts as a move. Then 5
minutes. `--interval` only makes it slower. The stored backoff and the
account's rate limit hold it as they hold the TUI. The loop waits for a
time of the wall clock and catches nothing up: after a laptop's sleep each
slot is read once.

**How it shares.** The process that read a slot last goes on. Another one
takes the slot when that read is 15 s overdue, so two loops do not take
turns. An open TUI reads my world every 15 s and the section on screen
every 30 s, so the loop's 60 s never come for them: it reads the log every
15 s. With "My PRs" on screen the loop asks GitHub nothing; with another
section on screen it reads my PRs itself, once a minute. A TUI that is away
reads every 10 to 15 minutes; then the loop reads, and the TUI finds its
slot fresh.

**The budget for 20 changes.** Counted with a fake host and 20 open PRs
of mine in 5 repos (`an_hour_of_twenty_changes_stays_in_its_budget`):

| Request | First hour, no news | A quiet hour |
|---|---|---|
| Search for my PRs (GraphQL) | 60 | 12 |
| Details, 3 PRs a batch (GraphQL) | 7 | 0 |
| Default branch tips (GraphQL) | 5 | 0 |
| Issue links, waiting workflows (GraphQL) | 4 | 2 |
| Activity of 5 repos (REST, 304) | 300 | 60 |

So 76 GraphQL requests in the first hour and 14 in a quiet one. A 304
costs no primary rate limit. **Estimate, not measured live:** about 100
points for that first hour, at 1 point a request and 4 a batch of details
(cli/cli, 2026-12-06). Doc 69 estimated 160 to 250 points and asked for a
live measurement; that is still open.

**The cap.** 1,000 points an hour of 5,000 (`mine::POINTS_CAP`) for my PRs,
their details, and the details of what else is followed. A search reads 25
PRs a page, 1 point each, and the section's own reads after it grow with the
PRs too (approval checks, file lists, issue links). `mine::Budget` counts the
most that one read can ask and searches less often when that is needed:
every 60 s up to 20 open PRs, 140 s with 100, 292 s with 500. My world keeps
its 60 s. `meta.budget` prints the cap and these numbers. A fake host counted
the requests of an hour (`many_open_prs_stay_under_the_cap`): 26 searches
and 296 points with 100 open PRs, 13 searches and 416 points with 520. The
most that they can ask is 975 and 988. Not under the cap: the reads of what
landed, its CI and its releases, which come only when something landed, and
the smaller pages that GitHub asks for when a page takes too long.

**When it stops.** At `--timeout` (8 hours by default, `alert::STOP`), at a
signal, when nobody reads its output, at a token that GitHub refuses twice,
and at an error of the cache. It gives back the claim of a read that was
cut. The end of a pipe shows only in a poll of stdout: a stream with no
news writes nothing for hours. `ngt` takes `rustix` (approved, ADR 0014 and
0016) with its `event` feature for that; on Windows the next record tells.

**Not changed.** The trust boundaries: the same requests, the same cache,
the same token rules, and the host text that `next --following` prints.
