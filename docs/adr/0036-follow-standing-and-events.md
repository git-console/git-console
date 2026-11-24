# 0036. Follow: one standing, a follow file, an event log

Date: 2026-11-24
Status: Accepted 2026-11-24 by the founder (NEX-438). The schema details
are the plan; the build amends them here.

## Context
ngt follows a change from review to release (NEX-438). The facts exist in
the cache, but each view has its own rule for them: two journey engines,
two release placements, four definitions of "changed". Alerts live in
process memory, so a restart forgets or repeats them. Agents have one
watch per PR that ends at the merge.

## Decision
- **One standing.** `core` gives `Standing { stage, track }` for a change:
  the stage (review, merge, CI on main, release) and on, off with a
  reason, or not known with a reason. Views, JSON, alerts and the log
  read it. No view has its own rule. Off needs a stored fact; unknown
  never alerts. ngt never says who or what broke main.
- **What is followed.** My own PRs, by themselves. Any other PR or issue
  that the user chose. A mute for mine. The end: released, closed without
  a merge, or 30 days after the merge. A followed repo stays in my world
  until then.
- **Follow and mute are user state:** one file per account in the state
  directory, merged per key under a lock, as snoozes are. A cache rebuild
  cannot lose them. An issue is stored by its own ID and resolved to its
  fix at each read.
- **The log is derived state, in the cache:** `changes` (one row per
  change, with the last standing) and `change_events` (a sequence number
  that is never reused; unique on change, kind and subject; the host's
  time and the time ngt saw it; IDs, oids and tag names, never titles).
  Kept 90 days.
- **One writer.** After a sync, one IMMEDIATE transaction reads the facts
  of the followed changes, compares them with the stored standing, adds
  events and stores the new standing. A failed, partial or held fetch
  changes no fact, so it makes no event. A crash between sync and pass
  loses nothing: the next pass sees the same difference.
- **New and old.** A fact that becomes known is an event only if the
  host's time is after the follow began. After a rebuild the first pass
  is a silent baseline, and an old cursor answers `cursor_gone`.
- **Readers** keep a cursor: the TUI in a state file with the cache's ID,
  agents in `--after`.
- **The headless loop** (`ngt watch mine`) is a command the user starts.
  It takes the same claims and holds as the TUI, so an open TUI does the
  work. 60 s, 5 minutes after a quiet hour, an end time. It amends ADR
  0015 when it is built, with a measured API budget.

## Alternatives
- An event in each write path: five paths, five chances to miss one.
- The log in a state file or kept over a rebuild: it repeats facts of a
  cache that was cleared on purpose, such as after a scope change.
- GitHub Event Streams: preview, by invitation, one PR per subscription,
  no replay. It can wake the loop later; polling stays the truth.

## Consequences
- A schema step, a threat-model entry (the log's content, the loop), and
  a spec page before the first view.
- An event can come late: the host feed and the poll set the delay. Both
  times are stored.
- A revert made by hand, a cherry-pick and a deployment are not seen, and
  the words never claim they are.
