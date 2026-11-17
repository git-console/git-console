# 0034. Issues: identity, cache and sync

Date: 2026-11-16
Status: Accepted 2026-11-16 by the founder (NEX-420). Amended
2026-11-16 by NEX-421: see the notes at the end.

## Context
ngt adds GitHub issues (NEX-420, founder 2026-11-16): a top-level view on
`I` with Assigned, Reported, Mentioned and Triage tabs, an issue view, the
fix chain (issue, the PR that closes it, the merge, CI on main, the release),
and triage writes. Until now every object in the cache, the provider trait
and the TUI's actions is a pull request. `Section::new` refuses an
`is:issue` query (doc 16), and only `issue_links` (step 54) stores issue
numbers, as the issues a PR closes.

Facts measured on public repos, 2026-11-16 (`docs/research/engineering/67-issues.md`):
- A search page of 50 issues with labels, assignees, sub-issue and
  dependency summaries and the closing PRs (with their state, review
  decision and CI rollup) costs 2 GraphQL points, about 50 KB, and
  3.3 to 3.7 s (cli/cli, median of 3). Without the closing PRs: 1 point,
  41 KB, 1.9 s.
- Of 50 issues on cli/cli closed as done, 38 have no closing PR and no
  closer: a person closed them. 10 were closed by a linked PR, and 2 had a
  linked PR but a person closed them.
- "No label" does not find untriaged issues. cli/cli's newest 50 open
  issues all have labels (templates and bots add them), but 42 have no
  reply from a human member. On ratatui/ratatui 9 and on astral-sh/uv 34
  of 50 have none.
- Issue and PR numbers share one sequence per repo, so `#123` is either
  one or the other, never both.

## Decision

### Identity
- An issue's ID is `issue:<host>:<repo_db_id>:<number>`, the form of ADR
  0006. Its `ref` is `owner/repo#123`; its `url` is the host's.
- The cache also stores GitHub's node ID (`node_id`), unique per host among
  rows that are not marked moved.
- A transfer to another repo gives the issue a new repo and number. ngt
  never merges two rows by guess. When a read finds that a stored issue now
  lives elsewhere (the old ref redirects, or a row in another repo has the
  same node ID), the old row gets `moved_to` (the new ID) and keeps its
  last data; views show it as "moved to owner/repo#n". Whether the node ID
  survives a transfer is not documented: one transfer in the sandbox repo
  settles it before 1.0, and the rule above holds either way.
- One parser serves the `:` bar, the CLI and MCP (ADR 0006). `issue:` IDs
  and issue URLs are typed. A bare `#123` or `owner/repo#123` resolves from
  the cache first, then from the host (`issueOrPullRequest`), and opens
  what it is.

### Cache
New tables (the schema steps live in `docs/specs/cache-schema.md`):
- `issues`: one row per issue, keyed like `pull_requests` (an integer key
  plus a UNIQUE `(repo_pk, number)`). State and `state_reason`
  (`COMPLETED`, `NOT_PLANNED`, `DUPLICATE`, `REOPENED`), type, author and
  its kind and association, times (UTC ms; host timestamps verbatim for
  watermarks), counts as the host gave them (`NULL` when not read, never
  0), the sub-issue and dependency summaries, `parent` and `duplicate_of`
  as refs, `moved_to`, and the read time of each part.
- `issue_bodies` and `issue_comments`, with FTS like the PR tables.
- `issue_fixes`: the PRs GitHub links as closing the issue, from
  `closedByPullRequestsReferences`, with each PR's state, merge commit,
  review decision and CI rollup at the read, and `more` when GitHub has
  more than ngt read. The close itself (`closer`: a PR, a commit, or a
  person) is stored apart: a linked PR did not always close the issue.
- `issue_members(tab_key, issue_pk)`: tab membership, the twin of
  `section_members`. `sync_state` rows for issue tabs use their own keys.
- Labels, assignees and actors as JSON arrays with CHECKs, as PR rows hold
  theirs.
- A triage table for the user's own decisions: snoozes and staged writes
  (see the triage spec), per account.

Rules that hold for issues as for PRs: a failed, partial or rate-limited
read never changes or removes stored rows; a tab prunes members only after
a complete read; one read is one transaction; the schema rejects rows the
code must never write.

### Sync
- Tabs are GitHub searches (`type: ISSUE_ADVANCED`), as PR sections are
  (ADR 0013), under the shared schedule (ADR 0015), the account's rate
  hold and the shared budget. Pages of 25 that halve on a timeout, as the
  PR search does.
- The list query reads the Flow row's facts in one request, closing PRs
  included (2 points per 50).
- The Triage tab reads only repos where the viewer's permission is
  `TRIAGE` or higher (`viewerPermission`), and reads the last comments
  with their author's kind and association, so "no human member reply"
  comes from stored data.
- The issue view reads the issue's detail (body, comments, timeline
  events for the journey) in one query, with comment pages like the PR
  detail's.
- The release that ships a fix comes from Landed's stored releases and
  the fix's merge commit. With no stored release that contains it, the
  view says "not released" only when the stored chain proves it; else
  "not known".

### Provider
The `Provider` trait gets issue methods beside the PR ones
(`search_issues`, `issue_detail`, `issue_by_number`, the triage writes).
Query text stays inside the GitHub crate (ADR 0026's direction).

## Why
- One ID form for every object keeps the parser, the agents' stored IDs
  and the CLI contract simple. The database ID of the repo and the number
  survive a repo rename and a repo transfer (ADR 0006); only an issue
  transfer moves them, and a marked old row is true, while a guessed merge
  can be wrong.
- Search-based tabs reuse the PR sections' sync, holds and pruning rules,
  which the proptest model test (ADR 0023) already covers.
- Reading the closing PRs with the list keeps the Flow row true on first
  paint for 1 extra point per 50 rows.
- The measured close data shows that "no linked PR" is the usual case for
  a closed issue. Storing the closer apart lets the view say what happened
  ("closed by alice", with no visible closer; see the notes) instead of
  "unknown" or a guess.

## Consequences
- `section_members` stays PR-only; issue tabs have their own tables, and
  doc 16's config rule stays: a PR section with `is:issue` is a config
  error. Issue tabs have their own config key (`docs/specs/config.md`).
- New host text reaches the views, the CLI and MCP: issue titles, bodies,
  comments, label names. They are cleaned like PR text and listed in
  `meta.untrusted_fields`. The threat model gets the new text and the
  new writes.
- The MCP tool list grows; it must stay under the tools/list byte gate.
- GHES: sub-issues, issue types and dependencies need GHES 3.18 or 3.19.
  The GHES schema check (NEX-193) decides per host which fields a query
  asks for, and a field a host lacks is "not known", never empty.

## Amended 2026-11-16 (NEX-421): details found while building

- GHES 3.19 has `issueDependenciesSummary` but not its
  `totalBlockedBy` and `totalBlocking`; GHES 3.20 to 3.22 have both
  (github/docs schemas, `scripts/check_graphql_schemas.py`). The queries
  differ by kind of host, not by GHES version (NEX-193): a GitHub
  Enterprise Server's queries leave the dependency summary out, and it
  stays "not known" there. Sub-issues, issue types, parents, duplicates
  and the closing PRs are valid on every supported host.
- GitHub's issue search answers 0 rows, with no error, for a relative
  date such as `closed:>@today-30d`. The Reported tab needs one: ngt
  sends `@today` and `@today-<n>d` as UTC dates, and the tab's key keeps
  them as written (`docs/specs/config.md`).
- A reopened issue keeps its last close event: a closer is stored only
  for a closed issue.
- The tab sync is built in core (`issues::sync_tab`): the account's
  stored rate limit and the tab's own backoff hold it, a claim on the
  tab's `sync_state` row (`issues:<key>`) shares the slot, and a
  background read waits while the GraphQL budget keeps its tenth (the
  tab on screen is the user's own read and does not wait, NEX-422). When
  the session runs it (timers, presence, the tab on screen) comes with
  the issues view (NEX-420 step 2).
- Transfers on the host (2026-11-16, public repos): GraphQL
  `repository(owner, name) { issue(number) }` for a transferred issue's
  old number answers `NOT_FOUND` (microsoft/vscode#265083, now
  microsoft/vscode-remote-release#11184); REST answers 301 to the new
  issue, and 301 with an empty `Location` when the new repo is one the
  token cannot see. The new issue's node ID holds its repo's database ID
  (`I_` and MessagePack `[0, repo_db_id, issue_db_id]`), so a transfer
  changes it, and the "same node ID" rule above rarely fires. A node ID
  built from the old repo's ID and the issue's database ID answered with
  the new issue under its new ID. Its `TransferredEvent` names the old
  repo (`fromRepository.databaseId`). So ngt marks a row asked for as
  moved only when the answer names a transfer from that row's repo; an
  answer for another issue with no such event is stored as its own row
  (review of NEX-421).
- A close event's `closer` is `null` both when no PR or commit closed
  the issue and when the token cannot see the one that did. ngt stores
  it as "no visible closer" (`no_closer`), with the actor who closed
  it, never as "closed by hand". An access error on the event makes the
  closer not known (review of NEX-421).
- GitHub gave `closedAt` and a `stateReason` for each of 500 closed
  issues (rails/rails, jquery/jquery, cli/cli, microsoft/vscode and the
  oldest on github.com, back to 2009, 2026-11-16), and no `closedAt` for
  100 open ones (`stateReason` null or `REOPENED`). The schema now
  refuses a closed issue with no close time, and the read fails on one.
