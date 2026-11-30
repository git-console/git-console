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

## As built (NEX-438, slice 6)
- The tables are `changes` (`key`, `began_ms`, `passed_ms`,
  `standing_json`, `gone_ms`) and `change_events` (`seq`, `key`, `pr`,
  `kind`, `subject`, `host_ms`, `seen_ms`, `silent`), schema step 100;
  `docs/specs/follow.md`, section 3.
- An event is a fact (`follow_log::facts`) that no pass stored before,
  not a difference of two standings: the unique key makes one event of
  one fact, whatever process finds it, and needs no compare of old and
  new. The review decision is the one compare (review of #866): it
  belongs to the whole PR, so `approved` and `changes_requested` are
  events when it changes from the stored one. A merge or close is a
  fact once its host time is known.
- "After the follow began" is per stretch the log saw (review of #866):
  a pass marks each change it did not find (`gone_ms`), and the next pass
  that finds it begins its log again with a silent baseline. A mark per
  change, set only when one leaves, and not a last-pass time compared
  with each change's `passed_ms`: that needs a write per change per pass,
  and a pass writes an unchanged standing at most daily.
- The pass is a job of the cache's writer after the sync's writes, never
  in the session's answers: the view of what is followed is the
  reader's. A follow file that cannot be read runs no pass.
- `seq` restarts after a rebuild: a cursor names the log's own ID
  (`meta.change_log_id`, set by the first pass), and one of another log
  answers `cursor_gone`. Not the cache's ID: a history resync renews that
  one and leaves the log as it is (re-review of #866).
- The reader for agents is `ngt next --following` and MCP `next` with
  `following`, not a new tool (doc 69, section 6): the news after a
  cursor, or of the last 24 hours, each with its standing as old as the
  pass that stored it (review of the plan).
- Kept: a change stays 90 days after its last pass, with its events;
  the events of a change still followed are not pruned, or a pruned fact
  would come back as news.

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
