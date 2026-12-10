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
  wait a random time below 60 s × 2^(n−1), at most 15 min (full jitter). A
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
