# 0037. A history file that outlives the cache

Date: 2026-11-24
Status: Accepted 2026-11-24 by the founder (NEX-440). The schema details
are the plan; the build amends them here.

## Context
"CI here usually takes 12 minutes" needs past landings. The cache keeps
30 days and a rebuild empties it. GitHub does not give all of it back: a
re-run replaces the first attempt's times in our rows, and workflow runs
expire. Measured on synthetic rows: one numeric row per landing is 74
bytes; 50 repos for a year are 13 MB. Daily roll-ups were not smaller,
and they fix the questions in advance.

## Decision
- **First, in the cache:** a run keeps its first attempt's start and end
  when ngt saw them; unknown when ngt first saw a later attempt. Nothing
  overwrites them.
  Built in schema step 98 (`workflow_runs.first_started_ms`,
  `first_ended_ms`, `first_conclusion`; `cache-schema.md` rule 98): the
  conclusion is kept too, so a cancelled or failed first attempt is never
  read as a green one.
- **`history.db`**, one per account, in the state directory (0600, WAL).
  It holds one row per landing (repo ID, time, PR number, author kind, CI
  outcome and its scope, first-attempt times, queue time, attempts,
  release and revert times, gone, the rule's version), red spans, and
  which hours were read. **No titles, logins, branch names or tag names.**
- **Writes:** after a landed sync, and once a day before the cache prunes;
  idempotent upserts keyed on stable IDs. A row stays open for 31 days
  for re-runs, reverts and releases, then it is sealed.
- **Gaps are data.** An hour that was not read is unknown, never zero.
- **Retention:** 400 days. `ngt stats forget` removes the file.
- It migrates forward only. An older ngt that finds a newer file reads
  and writes nothing in it, and says so; it never rebuilds it.
- It has its own connection and thread. Its failure never delays or
  stales a view: the number is "not read".
- Only repos the account can see now are shown. No query crosses
  accounts.
- Numbers from it carry their count, window, source and rule
  (`core::stats::Measure`), and two rules are never compared.

## Alternatives
- Longer retention of raw rows: about 7 MB per repo and year, with titles
  and logins.
- Reading on demand: points, time-outs on busy repos, nothing offline,
  and first attempts still lost.
- Keeping rows in the cache over a rebuild: an older build drops tables
  it does not know.

## Consequences
- A threat-model entry: private repo IDs, PR numbers and times stay on
  disk for 400 days.
- A doctor line, `ngt stats forget`, and a spec page with the rules.
- "Usual" needs some weeks of use. Before that the line is not shown.
