# Keep short search results incomplete

Date: 2026-11-14. Baseline: `c82885f5`. This is the third of five
follow-ups approved in the conversation. The founder waived a Linear
issue for this work.

## Evidence and cause

The large-section review checked report 55, ADR 0015 and the current
search walk. The host can report more matches than it returns, as
already recorded in `crates/github/AGENTS.md`. The code checked the
terminal cursor, stable totals, duplicate visible PRs and the result
cap. It did not check that the returned rows reached the host total.

A regression through the real client and cache proves the consequence.
The cache starts with members 1 and 2. The host then reports 2 matches
but returns only member 1 and a terminal cursor. Before the fix, the
cache removes member 2. The test compiles, runs and fails with `[1]`
where `[1, 2]` is required.

## Change

A walk can be whole only when visible PRs and explicit hidden rows
reach the reported total. The client retains access-error paths.
The search maps only paths for null entries in its own `search.nodes`
array. Several paths to one entry name one row. Missing or unknown
paths prove no hidden row. Counting errors would not prove row count.

A short result stays incomplete. Good rows can still be stored, and
members the result did not see stay cached. A later whole empty answer
can still remove all section members. The existing secondary lookup
may still remove a closed, merged or gone PR from an open section:
that is an independent host fact, not absence from this short answer.

Existing SSO behavior stays: when the host explicitly names every
missing row, `read_all` can be true while `complete` is false because
access hid rows. An unexplained gap keeps `read_all` false too, so a
hidden-row exception cannot prune by that gap.

The check adds no request, dependency, schema or polling interval.
Normal pages have no denied paths and need no path allocation. Work
is bounded by the existing response cap. Paths remain data inside the
provider; they reach no shell, terminal or agent output.

## Performance decision

Full reads remain necessary for facts that can change without
`updatedAt`: CI, mergeability, the read mark and stack position.
The previous public measurements in report 55 already establish this.
The proposed delta scheme leaves some off-screen facts to a slower
full walk. This change keeps ADR 0015's current freshness target and
adds no such interval. It does not claim a faster large host walk;
those walks can still exceed the target.

The founder confirmed this direction on 2026-11-14: keep the current
freshness target and optimize full reads. The proposed multi-minute
window for off-screen CI and merge facts is not approved. Further full-read
optimizations must preserve the freshness rule and whole-result checks.

## Tests

- A short nonempty result and a short empty result retain missing
  members and carry incomplete status.
- A whole empty result still removes section membership.
- A hidden row with its own access-error path preserves `read_all`.
  A larger unexplained count or a missing path keeps it false.
- Existing duplicate-page, shifting-total, capped and SSO tests cover
  the other completeness conditions.

## Validation

`cargo fmt`, workspace Clippy with warnings denied, and the full locked
workspace suite pass. Both new tests ran. Removing the row-count
condition also makes the access-denial test fail after it compiles.
The saved source was restored before the gates. No data, schema,
request cadence or frame budget was changed.
