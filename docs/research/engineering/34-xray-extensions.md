# X-ray extensions: what users, agents and the API support

Date: 2026-10-24. Baseline: `8008556`. Evidence: **H** primary source, docs,
paper or a live API call today; **M** reputable secondary; **L** vendor
claim. Issues: NEX-232 (direction), NEX-233 to NEX-237.

## Question

`:xray pr` (NEX-33) shipped on 2026-10-23: one PR as a tree of commits,
files and review threads. The founder asked how x-ray can become the
best part of ngt: correlations, analytics, views that show how changes
flow through a system and its architecture, for people and for agents.

## Method

Three passes ran in parallel on 2026-10-24:

1. Market and users: vote and reaction counts on GitHub, GitLab and
   Atlassian trackers, HN threads (Algolia API), k9s issues and source,
   product docs, papers.
2. Agents: agent and harness docs, GitHub MCP server issues, 2025–2026
   papers on agent PRs, security write-ups.
3. API feasibility: live calls on public repos only (cli/cli, ratatui,
   microsoft/vscode, kubernetes, rust-lang/rust, nixpkgs, servo, zed,
   vercel/next.js). Cost from `rateLimit(dryRun: true)`, time as the
   median of 3 runs.

Docs 19, 20, 22, 24, 26 and 30 were read first and not repeated.

## 1. What users want

Ranked by evidence. "Fits" means it matches ngt's direction: an
overview of change flow, accuracy first, local-first, no surveillance.

| # | Extension | Evidence | Fits |
|---|---|---|---|
| 1 | **PR versions and interdiff**: one version per push, compare any two, base changes folded | GitHub #3478 "force-pushing during code reviews": 307 votes, opened 2021-03-04, no staff answer; #62568: 27 votes, "the single most painful thing about GitHub right now"; HN "interdiff code review" (2024-09): 278 points; GitLab #24096: 59; Atlassian BSERV-12260: 32. Reviewable, Gerrit, GitLab and Graphite all track versions. **H** | Yes |
| 2 | **Stack map** with review, CI and readiness per layer | GitHub stacked PR feedback #201439 (2026-07-09): 474 comments; the top ask (50 👍) is a link to the whole stack, then CI and approvals per layer. gh-dash #956: 17. **H** | Yes (roadmap P2) |
| 3 | **Owners and recent hands per file**: the CODEOWNERS rule that matched, who wrote and reviewed recent PRs on the path | HN "git who" (2025-03): 252 points; GitHub #24702: no API gives a PR's code owners. Sourcegraph removed *guessed* ownership on 2026-02-25 and kept CODEOWNERS. **H** | Yes, as facts only |
| 4 | **PR journey**: opened → ready → review → approval → queue → merged → CI on main → release, with the waits | Graphite Insights shows these waits only as team aggregates; a GitHub request for "first release that contains a merged PR" was logged and never shipped; Pulumi and the MCP Python SDK run bots for it. **H/M** | Yes |
| 5 | **A path as an object**: open PRs, recent merges, owners, overlaps | GitLab #1817 (notify on path changes, since 2016): 101 upvotes. GitHub has no path watch. **H** | Yes |
| 6 | **Files that usually change with this one** | Zimmermann's ROSE: a right location in the top 3 suggestions 64% of the time (ICSE 2004). CodeScene filters pairs by a minimum count and a maximum change size. **H** | Yes, as counts |
| 7 | **Review-load header**: size, areas, tests touched, owners needed, open threads, overlap, CI | Reviewable and Gerrit counters; pr-size-labeler 400 stars. **H** | Yes (mostly built) |
| 8 | **CI per version, and a "passed on retry" board** | arXiv 2602.02307: 51% of 1,960 Java projects had flaky builds; 67.7% of reruns were flaky. **H** | Yes |
| 9 | **Dependency changes per PR** | GitHub dependency review API. **H** | Yes |
| 10 | **Line → PR**: blame → commit → PR → its threads | k9s #2809 "Reverse Xrays"; GitHub MCP #504 asked for blame. **H** | Yes |
| 11 | **Personal pulse**: my waits, my queue, how long main stays red | The brief keeps pulse personal. | Personal only |
| 12 | Blast radius from a module graph | Nx `affected` needs the workspace config and history. **H** | Partly (needs a clone) |
| 13 | Repo hotspots, truck factor, knowledge maps | git-quick-stats 7.0k stars; hercules and git-of-theseus idle since 2023. **H** | Poor: needs a clone, leans to managers |
| 14 | Per-person counts, leaderboards | See anti-patterns. | No |

### Anti-patterns

- **Individual rankings.** DORA's guide (2026-01-05) lists metrics as
  goals and team comparison as pitfalls (**H**). Swarmia says it leaves
  out lines of code, churn and stack ranking (**L**). HN on the GitHub
  Insights launch (2020, 205 points) argued whether metrics "snitch out"
  people (**M**).
- **Guessed ownership and opaque scores.** Sourcegraph removed guessed
  owners (2026). Doc 26 found that LLM effort scores do not publish
  their inputs.
- **One slow x-ray of everything.** k9s #3968: xray is "unimaginably
  slow" on big clusters; the user asks to scope it to one item (**H**).
- **Glyphs nobody explains.** k9s #2737: a user could not read xray's
  output. Ship a legend in `?`.
- **Base noise in compare views** (GitHub #3478, #62568). Fold changes
  that came from the base.
- **Full commit graphs.** git-branchless smartlog shows "only as many
  public commits as needed for context"; jj's default log is short;
  gitui still has no graph. Use trees, hide what is not relevant, and
  let keys move along edges (lazygit #3974).
- **Co-change without thresholds.** Bulk reformat changes swamp the
  results (CodeScene docs).

### Terminal patterns that work (k9s source, H)

- xray: a folding tree with state colours, `/` to filter, Enter to the
  item, actions that depend on the node's kind.
- pulse: a grid of tiles, one per kind (OK vs fault); Tab moves between
  tiles; Enter opens the list.

## 2. What agents need

| # | Capability | Evidence |
|---|---|---|
| 1 | One bounded **agent-context** pack per PR | An agent makes 4–5 calls before it works on a PR. The brief planned `agent-context`. CodeRabbit and Copilot build context from intent, code and past PRs (**L/H**). |
| 2 | **Base drift**: what landed on the base since the merge base, in my files | 20% of same-agent and 42% of cross-agent PR pairs conflicted in a simulated merge (doc 26, **M**); "merge hell" (HN 45489884, 47218318, **M**). |
| 3 | **Is this CI failure mine?** The same job on the base tip, and the pushes between green and red | Each extra failed check lowers merge odds about 15%; 17% of classified rejected agent PRs failed CI (arXiv 2601.15195, **H**). |
| 4 | **History of a path** (merged PRs) | Search over past commits and issues improved localization on SWE-bench (arXiv 2510.01003, ICLR 2026, **H**). |
| 5 | **Why a line is so** (line → PR → discussion) | GitHub MCP #504 (**H**). Commit messages are often incomplete (arXiv 2509.16941, **H**), so the PR carries the reason. |
| 6 | **Overlap with my PR, and declared duplicates** | 23% of classified rejected agent PRs were duplicates (arXiv 2601.15195, **H**). |
| 7 | **A supervisor overview** of my open PRs | 38% of classified rejected agent PRs were abandoned (**H**). GitHub's Agent HQ, Agents tab and Agent tasks API cover Copilot only (**H**). |
| 8 | **`pr show`** with bodies, reviews and comments | The detail is stored, but no command prints it (review 2026-10-24). |

**Format rules** that the evidence supports:

- Claude Code warns above 10,000 tokens of MCP output and caps it at
  25,000 by default (**H**). Default a pack to about 32 KB.
- Small records with readable IDs (`owner/repo#N`, short oids); a
  summary first that ends with the exact next commands, built from IDs,
  never from host text (Anthropic tool-writing guide, **H**).
- `--fields`, cursors for growing lists, snapshots for state. Never cut
  silently: `listed/total`, `truncated`, an `end` record.

**Safety.** Real attacks reached agents through PR and issue text:
Invariant Labs' "toxic agent flow" (2025-05), CamoLeak (CVE-2025-59145,
a hidden comment in a PR description), Clinejection (2026-02, an issue
title led to a malicious npm release). Static spotlighting cut attack
success from over 50% to under 2% (arXiv 2403.14720), but adaptive
attacks beat 12 defences (arXiv 2510.09023). So tags are advice, not
protection; structure protects: read-only by default, plans and
`--confirm`, few capabilities at once (Meta's "Rule of Two", 2025-10).
Put hidden text (HTML comments, `<details>`) behind a count by default,
cap each field, never put host text in headings or next-command lines.

**Provenance** (NEX-80). Copilot coding agent commits name Copilot as
author with an `Agent-Logs-Url` trailer (**H**). Linux 7.0 asked for
`Assisted-by`; about 10% of 7.3 commits carried it, and the Maintainers
Summit (2026-10-08) agreed to drop the rule (LWN 1099594, **H**).
Agents on a user's token look like the user (GitHub MCP #3426, **H**).
Trailers are declarations, not facts. The founder chose host facts only
on 2026-10-24 (NEX-237).

## 3. What the API gives (measured 2026-10-24)

Every GraphQL query below cost 1 point, except one 25-PR review-request
query (3). The cost says nothing about time.

| Candidate | Query | Cost, time | Traps | Verdict |
|---|---|---|---|---|
| Force-push history | `timelineItems(itemTypes:[HEAD_REF_FORCE_PUSHED_EVENT, PULL_REQUEST_COMMIT, …])` with `beforeCommit`/`afterCommit` | 1 pt, 0.75 s per PR; 3.2 s for 25 PRs in a search | Old commits stay readable until a one-time cut per repo (kubernetes about 2023-11-18; rust-lang/rust 2023-09/10; cli/cli none back to 2020). After it: `null` in GraphQL, HTTP 422 from REST `commits/{sha}`. `PULL_REQUEST_COMMIT` sorts by commit date, not push time; `pushedDate` is always `null`; replaced commits are not in the timeline; a normal push to a fork leaves no trace. | Feasible with limits |
| Interdiff | both patch sets against their merge bases | — | `compare before...after` after a rebase showed upstream work (kubernetes#142786: 56 commits, 300 files, the cap). | Feasible with limits |
| CI per commit | `commits(first:100){ commit{ statusCheckRollup{state} } }` | 1 pt, 0.95–1.35 s for 69–121 commits; 2.3–2.5 s with `contexts` | Inside one push only the newest commit has CI: `null` = not run. A superseded commit can stay PENDING for good. | Feasible with limits |
| Review timeline | `timelineItems` with `PULL_REQUEST_REVIEW{ submittedAt state commit{oid} }`, review requests, ready, merged | 1 pt, 0.75 s per PR; 3.5–4.8 s for 25 | `PullRequestReview.commit` is `null` once the commit was collected (28 of 46 in a 2023 kubernetes sample). kubernetes approves through prow labels: "no reviews" is not "not reviewed". | Feasible |
| Path history | `history(path:, first:)` | 1 pt, 2.1 s (cli/cli, 90 days) | With inline `associatedPullRequests`: HTTP 502 at 10.7 s on vscode. | Feasible; no inline PRs |
| Blame | `Commit.blame(path:)` | 1 pt, 1.05–1.65 s (cli/cli file), 2.0 s (2,746-line vscode file) | No line range. 502 on nixpkgs' biggest file even without PRs. A missing path or a directory gives `ranges: []` with no error. | Feasible with limits |
| Merged PRs with files | search + `files(first:100)` | 1 pt, 2.2 s for 50 PRs (cli/cli, 435 files) | — | Feasible |
| CODEOWNERS | `object(expression:"HEAD:.github/CODEOWNERS")` and the two other places, one query | 1 pt | No file→owner API: our matcher (last match wins). Many big repos have none (kubernetes, rust-lang/rust, zed, nixpkgs). `asCodeOwner` exists only on open review requests. | Feasible with limits |
| Release contents | REST `compare/{a}...{b}` with `per_page`/`page` | 1.1 s, 2.7 MB first page; about 0.55 s per further page | The 250-commit cap lifts with paging; files only on page 1 (300 max). `releases(orderBy: CREATED_AT)` is not version order; pick the previous tag by ancestry. | Feasible with limits |
| Deployments | `deployments(first:100, environments:[…])` | 1 pt, 1.4 s (next.js) | Every repo has a `copilot` environment; a deployment is any job that names an environment. `ref: null` on all 45 next.js production deployments. | Low value |
| Dependency changes | REST `dependency-graph/compare/{base}...{head}` | 0.6–0.8 s | HTTP 404 without a token; HTTP 200 `[]` for a SHA that does not exist (looks like "no changes"). GraphQL `dependencyGraphManifests` takes 4.3–5.5 s. | Feasible; check commits exist |
| Force pushes from activity | `/repositories/{id}/activity?activity_type=force_push` | 0.45 s | No PR number (link by ref); base-repo branches only; 100 events covered about 3 hours on cli/cli. | Base repo only |

## 4. Bets and order

1. **PR versions** (NEX-233): the oldest unsolved review pain; all data
   from the API; fits "show unknown, never guess".
2. **Agents: `pr show`, `pr list`, `agent-context`** (NEX-236).
3. **A path as an object** (NEX-234): open PRs, recent merges, owners,
   co-change counts, line → PR.
4. **Journey and base drift** (NEX-235), including "is this failure
   mine?".
5. Later (NEX-232): stack map, release x-ray, "passed on retry" board,
   dependency changes, personal pulse.

Founder decision (2026-10-24): PR versions first, after the review bug
fixes (NEX-228 to NEX-230).

## Evidence gaps

- No vote-counted GitHub discussion for range-diff itself or for flaky
  test detection.
- The exact GraphQL author type of a Copilot review is not verified
  (NEX-237 checks it first).
- The cost of `Commit.blame` on very large files varies: 502 on nixpkgs.

## Sources

Trackers: github.com/orgs/community/discussions/3478, /62568, /8808,
/24702, /201439; github.community/t/…/1964; gitlab.com/gitlab-org/gitlab
issues 1817 and 24096, epic 9183; jira.atlassian.com/browse/BSERV-12260;
github.com/github/github-mcp-server issues 142, 504, 635, 1768, 2229,
3426; derailed/k9s issues 3968, 2809, 2737, 509, 4026; lazygit #3974;
gh-dash #956, #920; gitui #2628, #3003.

HN: items 43404548 (git who), 41505266 (interdiff), 37203108, 23092966,
45489884, 47218318, 48848819.

Docs: docs.reviewable.io/files.html; gerrit-review.googlesource.com
(user review UI); graphite.com/docs/pull-request-versions and /insights;
docs.gitlab.com (MR versions); docs.github.com (dependency review, GraphQL
commits and blame, REST commits, agent tasks, search syntax);
nx.dev/docs/features/ci-features/affected; docs.enterprise.codescene.io
(temporal and change coupling); sourcegraph.com/changelog/7-0-removals-deprecations;
swarmia.com/git-analytics; dora.dev/guides/dora-metrics;
git-branchless smartlog wiki; docs.jj-vcs.dev; code.claude.com/docs/en/mcp;
anthropic.com/engineering/writing-tools-for-agents and
/code-execution-with-mcp; developers.openai.com/codex/guides/autofix-ci;
ai.meta.com/blog/practical-ai-agent-security; github.blog changelog
2026-03-20, 2026-01-26, 2026-06-04, 2026-10-01, 2026-03-05, 2025-02-02.

Papers: arXiv 2601.15195, 2605.22534, 2607.21997, 2510.01003,
2509.16941, 2403.14720, 2510.09023, 2602.02307, 1604.06766; Bird et al.
FSE 2011; Zimmermann et al. ICSE 2004 / TSE 2005.

Security: invariantlabs.ai/blog/mcp-github-vulnerability;
legitsecurity.com/blog/camoleak-critical-github-copilot-vulnerability-leaks-private-source-code;
adnanthekhan.com/posts/clinejection; simonwillison.net/2026/Mar/6/clinejection.

Provenance: lwn.net/Articles/1099594; kernel.org coding-assistants.rst;
docs.fedoraproject.org (AI contribution policy); heise.de/-11279554.
