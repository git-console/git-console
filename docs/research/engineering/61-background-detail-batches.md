# Bounded background PR detail batches

Date: 2026-11-14. Baseline: `c82885f5`. Fourth follow-up approved in
the conversation. The founder waived a Linear issue.

## Evidence

Report 52 proposed small detail batches. The detail fragment warns that
`mergeStateStatus` is slow in large batches. A new public probe therefore
used the exact current detail and stack fragments, including that field,
for three recently updated open PRs in `cli/cli`. It compared three serial
queries with one `nodes(ids:)` query, in alternating order for three rounds.
Each response's IDs matched the request. The probe used `gh api`; its
process and connection costs are in the times. It did not use ngt's pacing.

| Round | Three serial queries, seconds | One batch, seconds | Cost, either mode |
| --- | --- | --- | --- |
| 1 | 3.903 | 2.357 | 3 points |
| 2 | 4.331 | 2.040 | 3 points |
| 3 | 3.900 | 1.859 | 3 points |

This small sample supports a bounded batch. It proves no general host
latency or rate-point saving. The selected PR still reads alone so its
preview need not wait for its neighbours.

## Design

The provider gains an additive read for at most three complete details.
Its default polls single-detail futures in order. GitHub uses the same
fragments as a single detail, for both cloud and server hosts. It still
finishes checks, threads and stack-base reads before returning a row.
A batch is not a partial `PrView` or a list projection.

The cache selects at most three missing or old details in wanted order,
without parsing bodies. The selected row reads alone. Later rows batch.
The session checks stable IDs before storing each complete row in its own
transaction. A missing row can fail while its neighbours succeed. A
request-wide failure stores no result from that request. Neither case
removes good cached rows. The visible preview reads again only when its
own successful result completes, under the existing account guard.

Dwell, cancellation, presence, the shared budget reserve and rate backoff
remain. The hourly limit counts PR starts, not batches. A batch cannot
use the last hourly slot for three PRs. Opening any member cancels its
background batch before the user-lane read starts. A moving cursor drops
a batch when none of its members remains wanted.

A query stopped for cost or time falls back to serial details and remembers
that choice for this connection. A missing or refused node can fail a
whole GraphQL query, so a nonfatal host error can also isolate at most
three single reads. Auth, rate and exhausted network/server failures stop
without that fallback. No dependency, schema, write or new process is added.
Host text remains data. Logs use fixed contexts and sanitized error text.

## Proof and checks

The new session test requires one selected request followed by a three-row
batch and a last single. Limiting it to single reads compiles and fails the
test. Disabling identity validation compiles and fails the provider test.
Removing the remembered fallback compiles and fails the slow-batch test.
Saved sources were restored before the gates.

Provider tests compare a batched row with a single full detail, including
conversation and commit messages. They cover a missing neighbour, wrong
IDs, a short row count, a slow query, an oversized request, an empty batch
and a rate limit with no fallback. Session coverage retains the hourly
limit, budget reserve, dwell, cancellation, preview and open tests, and
adds a missing neighbour with good results kept.

Workspace fmt, Clippy with warnings denied and the full locked workspace
suite pass. All 54 optimized frame checks pass without a changed limit.
An optimized TUI run used a fresh cache and a public `cli/cli` section.
A three-row detail group shared one batch start time. Each stored PR's
identity, state, head, title and body matched a separate GitHub read.
SQLite integrity and foreign-key checks passed. The tmux session was
closed; no screen or host text was printed.

After merging main on 2026-11-14, workspace Clippy and the full locked
suite pass. All 55 optimized frame checks pass with unchanged limits.
Earlier local runs had p99 failures in unchanged render paths; the two
first failures passed alone with p99 below 1.3 ms. A separate checkout and
build of main `59c486e4` also exceeded a frame limit (24.2 ms p99).
The wall-time results varied on both revisions. The final full batch
suite passed; no timing limit or render code was changed for these runs.

A later merge of main `81a1e0f1` also passes workspace Clippy and the
full locked suite. Its local frame run failed 22 of 55 checks at p99,
with machine load about 39 and several concurrent Rust builds. Medians
stayed below 2 ms for those failures. The Activity check also failed
alone. This run cannot establish the wall-time budget. The PR's dedicated
CI speed checks must pass before merge; the local limits remain unchanged.
