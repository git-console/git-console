# Change flow and correlation

Date: 2026-09-25. Evidence: **H** primary source, docs, code or an API test
today; **M** reputable secondary; **L** vendor claim.

## Direction (founder, 2026-09-25)

ngt is not a full PR review tool. Line comments and merge are better in
the browser or the app. The focus is a stellar overview of PRs, changes
and commits flowing through the system, and making it trivial to see
what changed, merged, was committed or pushed, when, and how that
correlates with other events. Design it for an agentic future.

## 1. What exists

- **GitHub** spreads the flow over separate pages: the PR dashboard (an
  inbox, no API, no timeline; 2026-07-09), the per-repo Activity view
  (pushes, force pushes, merges; one repo at a time), Pulse, and the
  Agents tab (2026-01-26). **H**
- The home feed became "For You"; the protest thread asks for a
  chronological feed of one's own repos (community #66188: 1,113 upvotes).
  **H**
- **LinearB, Swarmia, Sleuth, Faros, DX, Jellyfish:** team aggregates and
  DORA dashboards for managers; paid and hosted. **M/L**
- **Graphite Insights:** aggregates only. **H**
- **Terminal tools:** tig, lazygit and gitui see local git only; gh-dash
  has lists, no feed. jj's operation log and git-branchless smartlog show
  that a small, trusted, chronological record of one's own world wins.
  **H**

The gap: nobody gives one person a fast, cross-repo, chronological view
that links push, PR, merge, CI and release.

## 2. The agentic angle

- Agent PRs wait 17.6 h for review against 3.4 h (LinearB 2026, 8.1M PRs).
  **M, vendor**
- Agent PRs that do not merge most often fail CI (arXiv 2601.15195). **H**
- A person supervising fast-moving PRs needs: what was pushed today, what
  landed, which CI failed after which push or merge, and what waits on
  them. An agent needs a machine-readable feed with stable IDs and a
  cursor, and correlation queries.
- Founder, 2026-09-25: whether a human or an agent wrote a change does not
  matter any more; any detection would be error-prone. ngt does not mark
  agents.

## 3. What GitHub exposes (tested 2026-09-25)

| Source | Gives | Cost |
|---|---|---|
| REST `GET /repos/{o}/{r}/activity` | push, force_push, pr_merge, merge_queue_merge, branch creation and deletion; before/after SHAs, ref, actor, time, stable ID | ETag (304 free), cursor paging; the only source for the time of a normal push |
| GraphQL PR `timelineItems` | force pushed, merged, deployed, auto-merge, merge queue, review requested, ready for review | per PR; cheap nested |
| GraphQL `Commit` | `associatedPullRequests`, `statusCheckRollup`, `checkSuites`, deployments | 5 repos × 50 commits with PRs, CI and 5 releases: 3 points (dry run); the real query fails with HTTP 502, so query one repo per request (doc 20) |
| Events API | 300 events, 30 days, 30 s–6 h latency | too lossy to trust |
| `Commit.pushedDate` | deprecated | — |
| Webhooks | real time | need admin rights and a public endpoint: not for a local tool |

## 4. Decisions (founder, 2026-09-25)

- Adopt the change-flow roadmap in P0: an event store (NEX-48),
  `:activity` (NEX-49), `:landed` (NEX-50), correlation links (NEX-51).
- Drop line comments and TUI merge (NEX-30, canceled). Merge may return as
  one guarded key if dogfooding asks.
- "My world" is the repos in my sections, plus a config list.
- Keep events for 90 days.
- No agent marking.
- Later (P1): `ngt activity|landed --ndjson` and matching MCP tools before
  `:inbox` and `:pulse`; "what broke main"; a watch mode on the event
  store. Deployments stay later: many teams do not use GitHub Deployments.

## Sources

github.blog changelog 2026-07-09 and 2026-01-26; docs.github.com activity
view and Events API; github.com/orgs/community/discussions/66188;
graphite.com/docs/insights; help.swarmia.com; jj operation log docs;
github.com/HemSoft/gh-x/issues/139; linearb.io 2026 benchmarks report;
arxiv.org/abs/2601.15195; API tests with `gh api` on cli/cli.
