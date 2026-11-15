# PR journey and base drift (NEX-235)

Date: 2026-11-14. Baseline: `c82885f5`. Evidence: **H** primary source,
code at the baseline, or a live API call today; **M** reputable
secondary; **L** vendor claim. All live calls ran on public repos only
(cli/cli, rust-lang/rust, kubernetes/kubernetes, oven-sh/bun, and
bevyengine/bevy for its merge queue). The founder's cache was read for
row counts only.

## Question

The founder decided on 2026-10-27 (NEX-235 comment): a compact journey
block in the PR view, a "base moved" line (Enter lists them), additive
fields on `pr status` records, and `base_state` per job plus the
green→red push range on `ci failures` records. No separate command or
view. This report says what the cache holds, what must be read and at
what cost, which edge cases change the truth, how other tools show this,
and how to build it in parts.

## Conclusions

1. **Most of the journey is already on screen.** The PR view has a Life
   line (NEX-263: opened, first review, latest change request and
   approval, last commit, merged), a Merge line with the queue entry
   (NEX-79), a Base line with conflicts (NEX-160), a Shared line
   (NEX-173) and a Landed line with CI on the default branch and the
   first release (NEX-51, NEX-65, NEX-333). The journey block should
   grow the Life line into one "Journey" line pair. It should not add a
   second timeline.
2. **The missing stages ride on the detail query for free.** Ready for
   review, draft periods, merge-queue entry and removal, retargets,
   the first approval and who merged: one more `timelineItems` field,
   one `reviews(states: [APPROVED])` field and `mergedBy` in
   `detail.graphql`. Dry-run cost stays 1 point; the median time moved
   by −0.3 to +0.3 s (noise); the answer grows by 0.4 to 1.1 KB.
3. **The Life line has a bug today.** It counts the PR author's own
   review as the first review. A reply to a review thread is a
   `COMMENTED` review by the author. On merged PRs since 2026-10-01, the
   first review was the author's own in 5 of 35 kubernetes PRs, 2 of 13
   rust-lang/rust PRs and 2 of 3 bevy PRs. rust-lang/rust#163731: the
   line would say "first review" almost 10 days before anyone else reviewed.
   Fix this first, as its own issue.
4. **Base drift needs one new request.** REST `compare/{head}...{base}`
   read from page 2 with `per_page=1` gives the merge base and GitHub's
   commit count in 0.65 to 0.69 s and 11 to 30 KB, with no GraphQL
   point. Page 1 is 0.5 to 1.6 MB with patches and caps at 300 files.
   Count PRs and first-parent commits from `main_chain` and
   `landed_commits` (no host call) when the merge base is on the stored
   chain. "K touch your files" needs merged PRs with files: reuse the
   `:xray path` store (`merged_prs`, NEX-234), bounded.
5. **"Is this failure mine?" needs one read of the base tip's jobs.**
   The landed store holds failures by workflow, not by job. A contexts
   read of the base tip costs 1 point and 0.55 to 1.0 s. The match by
   workflow and job name worked on cli/cli and bevy (20 of 20 failed PR
   jobs found on the base tip), but not on rust-lang/rust (0 of 24: PR
   jobs and `auto` jobs have other names) or kubernetes (prow: no check
   on `master` at all). So `not_run` is common and must be its own
   value, never "green".
6. **The push range comes from stored data where it exists.** Versions
   (NEX-233) give each push's head and rollup state; `check_history`
   gives job results per head that ngt saw. A head with no stored
   result joins the range (LUCI's blamelist, rule 21). Versions are
   rarely stored today (3 PRs in the founder's cache), so `ci failures`
   must read them (1 point per 100 commits).
7. **No ADR is needed** (no new dependency). Two schema steps: one for
   the journey facts in `life_json`, one for a new `pr_base_drift`
   table. The provider protocol gains one capability (merge base).

## 1. What the cache already holds

"Section" means the search sync, which fills every PR row of a section.
"Detail" means the PR detail read (`pr_detail`, rule 13): on open, on
`r`, and by prefetch for the selected row and 5 rows past it
(`crates/tui/src/components/prefetch.rs:9`). In the founder's cache, 209
of 381 PRs have a detail snapshot and 179 have `life_json`.

| Stage | Stored where | Filled by | Status |
|---|---|---|---|
| Opened | `pull_requests.created_at_ms` (`schema.rs:52`) | section | every PR |
| Ready for review | nothing; `is_draft` is the state now | — | **missing** |
| Draft back and forth | nothing | — | **missing** |
| Review requested | `asked_at_ms` (`schema.rs:1490`): my request only, rule 51; review-requested section only | asks read | others' requests **missing** (left out by the founder's stage list) |
| First review | `pr_detail_state.life_json` (`schema.rs:1501`): `reviews(first: 50)` oldest first (`detail.graphql:8`) | detail | stored; **author's own reviews not filtered** (`life.rs:72`) |
| Approval | `life_json` (latest approval, only when total ≤ 50); `latestOpinionatedReviews` in `opinions_json` | detail | latest only; **first approval missing** when more than 50 reviews (bun#36087 holds 272 reviews, 269 by bots) |
| Merge queue entry | `merge_json` (`schema.rs:514`): position, state, estimate now (`detail.graphql:36`) | detail | the state now; **entry time and removals missing** |
| Merged | `life_json.merged`, `merge_oid` (`detail.graphql:7`, `:30`) | detail | stored; **who merged missing** |
| Retarget | `pr_timeline_events` kind `base_change` (`schema.rs:1017`) | versions read (`commits.graphql:21`) | only after `T` x-ray; 3 PRs in the founder's cache |
| CI on main after merge | `landed_commits` + `workflow_runs` + rollup columns (`schema.rs:297`, `:311`; rules 19, 64, 65) | landed sync of world repos | 45 of 47 merged PRs in the founder's cache have a landed row |
| First release | `main_chain`, `release_tags` (`schema.rs:380`, `:388`; rule 20) | landed sync | stored; `PrLanding` (`landed.rs:1098`) already feeds the Landed line |
| Base tip CI per job | `landed_commits.rollup_failed`, `rollup_failed_push`: names **by workflow**; `workflow_runs`: one row per run | landed sync | **job level missing** |
| PR CI per push | `pr_commit_list_commits.ci_state` (rollup per head), `pr_timeline_events.before_ci/after_ci` | versions read | rollup level only; rarely stored |
| PR jobs per head | `check_history` (`schema.rs:1465`, rule 50): finished runs, 30 days, keyed on run ID, with `head_oid` | detail | 13,573 rows on 267 heads in the founder's cache |
| Merge base | nothing (`pr_version_reads.base_oid` is the base tip at the read) | — | **missing** |
| Merged PRs with files | `merged_prs`, `merged_pr_files` (`schema.rs:1404`, rule 48) | `:xray path` only | 0 rows in the founder's cache |
| The PR's own files | `pr_file_lists`, `pr_file_list_files` (`schema.rs:844`, rule 37) | detail / list | 347 lists in the founder's cache |

Counts from the founder's cache (counts only): 9 repos with a landed
sync, 1,833 `main_chain` rows, 2,896 `workflow_runs`; 289 of 334 open
PRs target their repo's default branch, so the stored chain can serve
most drift lines.

## 2. What must be read, and its cost (measured 2026-11-13)

Cost is the `rateLimit { cost }` of the real answer, and the dry run
where noted. Time is the median of 3 runs from this machine.

### Journey events

`timelineItems(first: 100, itemTypes: [READY_FOR_REVIEW_EVENT,
REVIEW_REQUESTED_EVENT, PULL_REQUEST_REVIEW, ADDED_TO_MERGE_QUEUE_EVENT,
REMOVED_FROM_MERGE_QUEUE_EVENT, MERGED_EVENT, BASE_REF_CHANGED_EVENT,
CONVERT_TO_DRAFT_EVENT])` as a query of its own:

| PR | Items | Pages | Cost | Time | Note |
|---|---|---|---|---|---|
| cli/cli#14964 | 6 | 1 | 1 | 0.80 s | first review by a bot |
| cli/cli#14181 | 8 | 1 | 1 | 0.79 s | |
| rust-lang/rust#158734 | 9 | 1 | 1 | 0.84 s | merged by `rust-bors` (Bot) |
| rust-lang/rust#160859 | 26 | 1 | 1 | 0.76 s | |
| kubernetes/kubernetes#137050 | 35 | 1 | 1 | 1.44 s | 0 approving reviews; merged by `kubernetes-prow` (Bot) |
| kubernetes/kubernetes#137981 | 40 | 1 | 1 | 0.98 s | |
| oven-sh/bun#44833 | 96 | 1 | 1 | 0.98 s | 93 of 96 are bot reviews |
| oven-sh/bun#36087 | 274 | 3 | 1 each | 0.89 s, then 0.88 and 0.93 s | 272 reviews, 269 by bots |
| bevyengine/bevy#23491 | 32 | 1 | 1 | 0.89 s | queued, removed with reason `merged` |
| bevyengine/bevy#26356 | 12 | 1 | 1 | 0.76 s | the same |

Reviews make the timeline long. The detail already reads reviews, so the
journey field should leave out `PULL_REQUEST_REVIEW` and
`REVIEW_REQUESTED_EVENT` (the founder's stage list has no "review
requested") and read the first approvals with `reviews(first: 20,
states: [APPROVED])` instead. With those changes the field held 2 to 10
items on the PRs above.

**Riding on the detail query.** The detail query (`detail.rs:39`,
`BY_NUMBER` with `...StackLayers`), with and without the added fields
(`journey: timelineItems(first: 100, itemTypes: [READY_FOR_REVIEW_EVENT,
CONVERT_TO_DRAFT_EVENT, ADDED_TO_MERGE_QUEUE_EVENT,
REMOVED_FROM_MERGE_QUEUE_EVENT, MERGED_EVENT, BASE_REF_CHANGED_EVENT])`,
`firstApproval: reviews(first: 1, states: [APPROVED])`, `mergedBy`):

| PR | Dry run | Cost | Time before → after | Bytes before → after |
|---|---|---|---|---|
| cli/cli#14964 | 1 → 1 | 1 → 1 | 1.30 → 1.62 s | 155,711 → 156,341 |
| kubernetes/kubernetes#137050 | 1 → 1 | 1 → 1 | 9.83 → 9.81 s | 2,302,474 → 2,303,333 |
| oven-sh/bun#36087 | 1 → 1 | 1 → 1 | 4.18 → 3.90 s | 587,957 → 588,352 |
| rust-lang/rust#158734 | 1 → 1 | 1 → 1 | 1.67 → 1.70 s | 134,114 → 134,590 |
| bevyengine/bevy#23491 | 1 → 1 | 1 → 1 | 2.13 → 2.42 s | 388,633 → 389,768 |

Verdict: ride on the detail query. No new request, no new point. (Side
finding: the kubernetes#137050 detail answer is 2.3 MB and takes 9.8 s
without any change; one call of five returned HTTP 502. That is the
threads, not the journey. Worth a separate look.)

**Label approvals** (kubernetes prow): `timelineItems(itemTypes:
[LABELED_EVENT, UNLABELED_EVENT])` costs 1 point, 0.95 to 1.41 s, and
held 40 to 102 events (kubernetes#137050: `lgtm` added and removed 3
times before `approved`). This is a separate read and is not proposed;
see question Q3.

### Merge base and base commits

| Read | Time | Size | Gives | Trap |
|---|---|---|---|---|
| REST `compare/{head}...{base}?per_page=100` (page 1) | 0.68 to 1.20 s | 0.48 to 1.65 MB | merge base, `total_commits`, 100 commits, files (cap 300, with patches) | 4 of 6 PRs hit the 300-file cap |
| REST `compare/{head}...{base}?per_page=1&page=2` | 0.65 to 0.69 s | 11 to 30 KB | merge base, `total_commits`, `ahead_by`, `behind_by`; no files | none found; landed already reads compares from page 2 (rule 20) |
| REST page 2+ with `per_page=100` | 0.59 to 0.73 s each | up to 434 KB | 100 commits more | kubernetes#139657: 952 commits = 10 pages |
| GraphQL `ref(base).compare(headRef: oid)` | 0.62 to 5.67 s, 1 point | small | the PR's commits, not the base's | the wrong direction; `ref(qualifiedName: "refs/pull/N/head")` answers `null` |

`total_commits` counts every commit since the merge base, also the
commits inside merged branches. rust-lang/rust#161950: merge base from
2026-11-12, 197 commits since, but 31 PRs merged. kubernetes#139657:
merge base 2026-10-28, 952 commits, 362 PRs. So "N commits" must count
the first-parent chain, and that comes from `main_chain` (rule 20) when
the merge base is a stored chain row.

### PRs since the merge base that touch my files

| Read | Cost | Time | Result |
|---|---|---|---|
| Search `is:merged base:B merged:>=<merge base time>` with `files(first: 100)` (the `MERGED_FILES` query, `paths.rs:46`) | 1 point per 50 PRs | rust 31 PRs: 2.1 s; bun 10: 1.3 s; kubernetes#137568 7: 1.2 s; kubernetes#139657 362: 6 pages (capped), 21 s | rust#161950: 4 PRs touch its 20 files; bun#38458: 2; kubernetes#137568: 1; kubernetes#139657: 0 in the first 300 |
| Aggregate files of page 1 of the compare | 0 points | 0.7 to 1.2 s | files changed on the base, not by PR; cut at 300 |

`merged_prs` (rule 48) already stores exactly this search, in time
slices, with a window and failure rules. Base drift should fill and
read that store for the PR's repo, bounded (for example 4 pages, 200
PRs), and say "K of the newest 200 PRs; 162 not checked" past the bound.
Only for a base that is the default branch: the store holds no other
branch.

### Base tip jobs ("is this failure mine?")

One GraphQL read of the base tip's `statusCheckRollup.contexts` (the
`CONTEXT` fragment of `rollups.rs:31`, provider `rollup_contexts`,
`provider.rs:595`). Open PRs with failing CI, updated after 2026-11-10:

| Repo | Base tip contexts | Cost, time | Failed PR jobs matched by workflow + job name |
|---|---|---|---|
| cli/cli | 10, all `push` | 1, 0.64 s | 3 of 3 found, all green on the base |
| bevyengine/bevy | 73 (`merge_group` 45, `push` 28), rollup pending | 1, 0.62 s | 17 of 17 found, green |
| oven-sh/bun | a stacked PR: its base is another PR branch, rollup pending | 1, 1.0 s | 3 of 4 found (1 green, 2 pending), 1 not found |
| rust-lang/rust | 93, all `push` | 1, 0.60 s | 0 of 24: PR jobs ("PR - …") are not `auto` jobs |
| kubernetes/kubernetes | 0: no rollup on `master` | 1, 0.55 s | 0 of 7: prow reports to its own dashboard |

A base tip whose run still runs (bun, bevy) needs a rule: see Q5.

### Push range

The versions read (`commits.graphql`, 1 point per 100 commits, NEX-233)
gives each push's head and rollup state. Job results per head come from
`check_history` (only heads whose detail ngt read) or from a contexts
read of the heads it lacks: 5 commits per point (`rollups.rs:24`). A
bound of the last 10 pushes costs at most 2 points.

## 3. Edge cases that change what is true

Each was seen live or in the code. What the block and records must say:

| Case | Seen | What to say |
|---|---|---|
| Author's own review first | kubernetes 5/35, rust 2/13, bevy 2/3 merged PRs; rust#163731 off by almost 10 days | First review = the first non-pending review by anyone other than the author. Fix in Life now. |
| Bot reviews first | cli/cli 13/15, bun 39/40 | Keep the founder's rule (bots count, marked): "first review after 9h (bot) · first person 2d". GitHub's review-stage metrics ignore bots and the author (§5). |
| Approval by labels (prow) | kubernetes#137050: 0 approving reviews, `approved` label by a bot, merged by `kubernetes-prow` | "no GitHub approval" for an open PR; "merged without a GitHub approval" for a merged one. Never "not approved". |
| Approval by command (bors `r+`) | rust#158734: 1 approving review; merged by `rust-bors` (Bot) | Show the GitHub approval if there is one; show who merged with the bot mark. |
| Merge queue | bevy: `AddedToMergeQueueEvent` then `RemovedFromMergeQueueEvent` with reason `merged` on success | A removal with reason `merged` is not a removal. Count only other reasons ("removed 2×: CI failed"). Queue time = last entry → merge. |
| Merged by a bot | rust `rust-bors`, kubernetes `kubernetes-prow` | "merged by rust-bors (bot)", from `mergedBy.__typename`. |
| Draft back and forth | `READY_FOR_REVIEW_EVENT` / `CONVERT_TO_DRAFT_EVENT` | Opened as draft iff the first of these events is "ready". Ready = the first ready event (Graphite, GitHub). Show "back to draft 2×" and the total draft time. A draft now: "draft for 3d". |
| Cut timeline | `filteredCount` > listed | Stages after the cut: "not known". With reviews left out, no PR above had more than 10 items. |
| Retarget | `BASE_REF_CHANGED_EVENT`; stacks (bun's base was a PR branch) | Show "retargeted to X" with its time. Drift is against the current base; for a base that is not the default branch: commits only, "PRs not known". |
| Squash, merge or rebase merge | `mergeCommit` | First release goes by the landed commits of the PR (a rebase lands several: "and N more", as the Landed line does). |
| Releases that are tags only | `landed_sync.tags_source = 'tags'` (rule 20) | Name the tag; no time to release (a tag has no publish time). |
| Release cut on another branch; backports | rule 20 (merge base off the chain); MCP SDK user: fixed on `main`, shipped from `v1.x` (§5) | "unreleased" by ancestry; a backport is not traced: say "by ancestry; backports not traced" in `?` help, not on the line. |
| CI on main that never ran | kubernetes `master` has no checks | "no checks on GitHub" while within the repo's CI retention (rule 25), else "not known". Never "passing". |
| Merged into another branch | Landed line already says "merged into X, not main" | CI on main and release: "not on the default branch". |
| Repo not in the landed sync | `PrLanding.synced` false | "CI on main and release not read: its default branch is not synced". |
| Old merge base (not on the stored chain, > 30 days) | landed holds 30 days | N = GitHub's `total_commits` ("952 commits, merges included"); PRs "not known". |

## 4. "Is this CI failure mine?"

**Match.** A failed PR job is `(workflow name, job name)` for an Actions
run, `(app name, check name)` for another app's check run, and the
context for a commit status. Match it to the base tip's newest context
with the same key. Leave the event out of the key: the PR runs
`pull_request`, the base runs `push` or `merge_group`. A matrix job's
name holds its values ("test (ubuntu, 1.80)"), so it matches only the
same values.

**Values of `base_state`** (founder's list plus one; see Q5):

- `red`: the same job failed on `base_oid` (`FAILURE`, `TIMED_OUT`,
  `STARTUP_FAILURE`, `ERROR`; as rule 65).
- `green`: it passed (`SUCCESS`, `NEUTRAL`; `SKIPPED` is not green).
- `running`: it has not finished on the tip.
- `not_run`: the tip's contexts were read whole and hold no such job
  (rust, kubernetes, a job that only runs on PRs, a renamed job).
- `unknown`: not read, the read failed, the contexts were cut, or the
  tip is older than the CI retention (rule 25).

Each job record gets `base_state`, `base_oid`, `base_read_at_ms`. The
TUI is out of scope by the founder's decision; the checks view could
show it later.

**Push range.** For the failed job, walk the PR's versions newest first.
A head's result is its stored job result (`check_history`, `pr_checks`)
or, failing that, a contexts read. Cancelled, skipped and unread heads
are no result and join the range (rule 21). Fields: `first_red`
(version number, head, pushed at), `last_green` (the same, or `null`:
never green in the versions read), `pushes_between` (count, with heads),
`complete` (every head had a result). If the versions are not stored,
`ci failures` reads them (it always reads GitHub). Force pushes whose
old heads GitHub collected give `head: null`: those join the range
as unknown.

**Base drift joins it.** A `pull_request` run tests the merge of head
and base. A job that was green on version 3 and red on version 4, with
no change to the PR's files but a new base, is a hint, not a verdict.
The record gives the facts (`base_state`, the range, the drift line);
the agent decides.

## 5. How other tools show this

From the research subagent's pass (cited URLs; facts checked with `gh`
where noted).

- **Graphite Insights** times "wait to first review" and "publish to
  merge" from the first ready for review; medians of each user's weekly
  median; merged PRs only; weekends counted
  (graphite.com/docs/insights-stats-definitions). The PR page timeline
  shows comments, versions and reviewer changes; queue events are on a
  separate merge activity page (graphite.com/docs/pr-page-overview).
  Graphite's own guide defines publish-to-merge differently
  (graphite.dev/guides/github-pr-metrics). Lesson: state each boundary.
- **GitHub** has `AddedToMergeQueueEvent` and
  `RemovedFromMergeQueueEvent { reason }`
  (docs.github.com/en/graphql/reference/objects); removal reasons
  include test failures, CI time-out, a user's removal, branch
  protection (docs.github.com …/managing-a-merge-queue). The "first
  release that contains a merged PR" request from 2019 was logged and
  never built (github.com/orgs/community/discussions/21683). A commit
  page lists the tags that hold it. The 2026 usage metrics API has three
  review stages (ready → first review → final review → merge) with
  median and p90, and ignores bots, Copilot and the author
  (github.blog/changelog/2026-09-25-usage-metrics-api-adds-pull-request-review-stages; **M**, not checked by hand).
- **LinearB**: coding (first commit → open), pickup (open or out of
  draft → first non-author comment), review (→ merge), deploy (→
  release). A merge with no comment records review time 0, and weekends
  show cycle time 0 (linearb.helpdocs.io …/how-is-cycle-time-calculated,
  …/exclude-non-working-days). Lesson: unknown is not 0.
- **Swarmia**: in progress (→ first review request), in review (→ final
  approval), to merge (→ merge; queue time counts here), to deploy
  (after the queue). Weekends optional; "time to first human review"
  always skips weekends (help.swarmia.com …/pull-request-cycle-time,
  …/how-do-merge-queues-affect-my-metrics, …/weekends).
- **Sleuth**: lead time per deploy and environment, broken down per PR
  (help.sleuth.io …/change-lead-time).
- **"Released in" bots**: Pulumi: "This PR has been shipped in release
  v6.45.2" (pulumi/pulumi-aws#4290). MCP Python SDK: "This PR is
  included in version v1.23.3" (python-sdk#1750). semantic-release:
  ":tada: This PR is included in version X :tada:"
  (semantic-release/github `get-success-comment.js`). Complaint: a fix
  merged into `main` was in no release, because releases come from
  `v1.x` (python-sdk#2200). Lesson: "merged" is not "released"; go by
  ancestry and say so.
- **`gh pr view --json`** has `createdAt`, `mergedAt`, `closedAt`,
  `isDraft`, `reviewDecision`, `reviewRequests`, `mergeStateStatus`,
  `statusCheckRollup`, `autoMergeRequest`, `mergeCommit`; no timeline,
  queue history or release (gh 2.100.0, checked). **gh-dash** shows
  ages and states, no stage times (gh-dash docs, layout/pr).
- **Reviewable** keeps its own "waiting on" list, falls back to the
  author (docs.reviewable.io/reviews). **Gerrit** has "Included In":
  the branches and tags that hold a change (Gerrit REST
  `get-included-in`); its log says "Change has been successfully
  merged". **Phabricator**: "Closed by commit rP… (authored by …)".
- **Failure on the base too**: GitLab's test report splits "Newly
  failed", "Existing failures" (failed on both) and "Resolved", and
  without target data shows the branch's failures with no comparison;
  it also says "Failed N time(s) in main in the last 14 days"
  (docs.gitlab.com/ci/testing/unit_test_reports). A GitLab issue: the
  panel showed all 3 failures as new (gitlab-org/gitlab#454982).
  Datadog: "New Flaky" and "Known Flaky". No GitHub "also failed on
  base" mark found.

What this means for ngt: one PR's journey (nobody shows it; they show
team medians), boundaries named once, unknown never 0, bots marked,
queue time apart from review time, release by ancestry, and GitLab's
three-way failure split with "no comparison" as its own state.

## 6. Layout options

The PR view draws facts in one column below 160 columns and in a left
column of 72 cells (`FACTS_MAX`, `pr_detail.rs:278`) from 160. So the
block is never wider than about 78 cells: each option below is drawn
at 80 (one column) and at the 72-cell facts column of a 200-column
screen. Glyphs come from `Theme` (`theme.rs`): unicode `◦ ◉ ☑ ✓ ✗ ↻ ? ─`,
ascii `o * a + x c ? -`. No new glyph.

Stage words (all options): **opened**, **ready** (only when it was a
draft), **first review**, **approved**, **queued**, **merged**, **CI on
<branch>**, **<release name>**. A wait is the time since the stage
before; `+2d` reads "2 days after the stage before".

### Option A: the Life line becomes the Journey (recommended)

The track gains marks for ready, queued, CI on the base and release; the
words line becomes the stage chain with waits. Two to three rows, as
Life today. The Landed line stays (it names the commit, failed checks
and reverts).

80 columns, merged PR:

```
 Base    ✓ no conflicts with trunk (as of 2m ago)
         moved 34 commits, 12 PRs since your merge base · 2 touch your files
 ...
 Journey ◦─◦──◉───────────☑─◉─✓──✓──────────✓
         ready +5h · first review +2d (bot +9h) · approved +1d · queued +20m
         · merged +42m · CI on trunk ✓ +18m · v2.102.0 +3d
```

80 columns, open PR, kubernetes style, ascii:

```
 Base    + no conflicts with master (as of 2m ago)
         moved 41 commits since your merge base · PRs not known (base older
         than 30 days)
 Journey o-----*----------------------------------
         first review +1d · no GitHub approval · not queued · open 6d
```

200 columns, 72-cell facts column, open PR in a queue:

```
 Base    ✓ no conflicts with main (as of 1m ago)                         │
         moved 9 commits, 9 PRs since your merge base · 2 touch your     │
         files                                                           │
 Journey ◦─◦────◉──────────────────☑───◉·······                          │
         ready +5h · first review +2d · approved +1d · queued 20m ago    │
         (#3, removed 1×: CI failed)                                     │
```

Unknowns inline: `first review ? not known (more than 50 reviews)`,
`CI on trunk ? not read: default branch not synced`, `release ? not
known`.

Pros: one place for time, no new rows, keeps the founder's NEX-263
track. Cons: the words line wraps to 3 rows when every stage is known.

### Option B: a stage ladder

One row per stage, with when and the wait. Clear, but 8 to 9 rows: at
80x24 it pushes the description below the fold.

```
 Journey stage          when        wait
         ◦ opened       5d ago
         ◦ ready        5d ago      5h
         ◉ first review 3d ago      2d     bot 9h before
         ☑ approved     2d ago      1d
         ◉ queued       3h ago      20m    removed 1×: CI failed
         ✓ merged       3h ago      42m    by alice
         ✓ CI on trunk  2h ago      18m
         ? v2.102.0     not yet     3 commits wait to ship
```

Fits as a fold: one summary row by default, the ladder with `b` (all
text or folded).

### Option C: keep Life, add a Waits line

Life stays as it is (with the author fix). One new "Waits" line under
it holds only the waits; CI on main and release stay on the Landed
line.

```
 Life    ◦──◦─◉──────────────☑─◉─✓
         ◉ first review after 2d  ☑ approved after 3d  ✓ merged after 3d
 Waits   draft 5h · to review 2d · to approval 1d · queue 42m · to CI 18m
         · to release 3d
```

Pros: the smallest change. Cons: two lines say nearly the same thing;
the journey is split over Life, Waits and Landed.

### The base-moved line

In all options it is the second row of the Base fact (conflicts first,
then drift), with its age when older than the conflict read:

```
 Base    ✓ no conflicts with trunk (as of 2m ago)
         moved 34 commits, 12 PRs since your merge base · 2 touch your files
```

States: `moved …` (read), `not moved since your merge base` (0
commits), `? base moved: not read yet`, `? base moved: not known
(<why>)`, `moved 952 commits since your merge base, merges included ·
PRs not known` (merge base off the stored chain).

The list it opens (a popup, as the reviewer picker; newest first,
touching PRs marked and first):

```
 Base moved: trunk since 3f2a91c (4d ago) · 12 PRs · 2 touch your files
 ✦ #4821  2h ago  lena-s   Rework session store            src/session.rs
 ✦ #4809  1d ago  mkoenig  Token cache eviction            src/cache.rs
   #4818  5h ago  ana-p    Bump tokio
   …
 enter open · d diff · esc close
```

The PR view's Enter already opens the diff at the chosen thread
(`keys.md`: "Enter | PR | the diff at the chosen thread's line"). The
list needs its own key: see Q1.

**Recommendation: Option A** with the base-moved row on the Base fact.
It keeps one timeline, adds no rows on a small screen, and shows
unknowns where they are.

## 7. Buildable parts

Order: 0 → a → b, then d, then c. Part 0 is a bug fix and goes first.
(d) helps agents most (**H** evidence: 17% of rejected agent PRs
failed CI, doc 34) and needs no schema step; (c) is the largest.

### Part 0: the Life line counts the author's own review (bug)

- New GitHub request: no. Schema: no. ADR: no.
- Done when: `life::events` skips reviews by the PR's author;
  a test with a fixture cut from rust-lang/rust#163731 (author
  `COMMENTED` first, another reviewer almost 10 days later) fails before the
  fix; the 80x24 and 200x50 Life snapshots read again; CHANGELOG
  "Fixed".

### Part a: journey data and `pr status` fields

- New GitHub request: no. Three fields join `detail.graphql`
  (`journey: timelineItems(...)` without reviews and review requests,
  `approvals: reviews(first: 20, states: [APPROVED])`, `mergedBy {
  login __typename }`); still 1 point.
- Schema: yes, one step. `life_json` gains `ready`, `drafts` (count and
  total ms), `queue` (entries, last entry, removals by reason except
  `merged`), `approvals` (first by a person, first by a bot), `merged_by`
  (login, kind), `retargets`, `timeline_total`; CHECK on their JSON
  types; a snapshot from before the step reads "not read yet" for them.
- `core::journey` (replacing or growing `core::life`) builds the
  stages; CI on the base and release come from `PrLanding`.
- `pr status` gets `journey` (additive): each stage `{at_ms, wait_ms,
  by_kind}` or `"none"` / `"unknown"` / `"not_on_default_branch"`,
  plus `read_at_ms`.
- Done when: fixtures from cli/cli#14181 (draft, ready), bevy#23491
  (queue, removal reason `merged`), kubernetes#137050 (no approval,
  bot merge), bun#36087 (bot reviews), rust#158734 (bors); failure
  paths (partial answer, 403, 429, timeout, malformed JSON) leave the
  stored detail unchanged; golden JSON for `pr status`;
  `schema.json`, `cli.md`, `cache-schema.md` rule, `records.md`,
  CHANGELOG.

### Part b: the journey block in the PR view

- New GitHub request: no. Schema: no.
- Done when: the layout the founder picks; snapshots at 80x24, 200x50
  and ascii for a merged PR, an open PR in a queue, a draft, a
  kubernetes-style PR with unknowns; the PR view frame-budget test
  still passes (the block is O(stages)); `keys.md` unchanged (no key);
  `?` help names the stage boundaries; CHANGELOG.

### Part d: `ci failures`: `base_state` per job and the push range

- New GitHub request: yes, but one the provider has (`rollup_contexts`
  for the base tip: 1 point); the versions read (`pr_commits`, 1 point
  per 100 commits) when not stored; contexts of up to 10 version heads
  that `check_history` lacks (at most 2 points).
- Schema: no. `ci failures` always reads GitHub; nothing new is
  stored beyond what those reads already store.
- Done when: `job` records gain `base_state`
  (`red`/`green`/`running`/`not_run`/`unknown`), `base_oid`,
  `base_read_at_ms` and `push_range` (`last_green`, `first_red`,
  `pushes_between`, `complete`); fixtures from cli/cli (match, green),
  rust-lang/rust (`not_run`), kubernetes (no rollup: `not_run`), a
  running base tip, a collected head; `agent-context`'s CI section
  carries the new fields; golden JSON; `schema.json`, `cli.md`,
  `records.md`, the skill text ("fix only what the PR caused" now has
  a check), CHANGELOG.

### Part c: base drift and its list

Can split into c1 (data + `pr status`) and c2 (TUI line and list).

- New GitHub request: yes. Provider capability `merge_base(repo, head,
  base)`: REST `compare/{head}...{base}?per_page=1&page=2` (0.65 s,
  no GraphQL point). PRs with files: the existing `merged_with_files`
  (`provider.rs:447`), bounded (see Q4).
- Schema: yes. New table `pr_base_drift` (`pr_pk` key, `head_oid`,
  `base_ref`, `base_tip_oid`, `merge_base_oid`, `merge_base_at_ms`,
  `host_commits` (GitHub's count), `fetched_at_ms`, `error`); a read
  for an older head never replaces a newer one; a failed read keeps
  the stored row and sets `error`.
- N and M from `main_chain` and `landed_commits` (merge base on the
  chain); K from `merged_pr_files` joined with `pr_file_list_files`;
  a cut list on either side counts as "may touch" (rule 48). When to
  read: with the detail of an open PR whose head or base tip changed
  (one REST call), never in the list sync.
- `pr status` gets `drift` (additive): `{base, merge_base,
  merge_base_at_ms, commits, commits_kind: "first_parent" | "all",
  prs, prs_touching, touching: [refs], checked_prs, complete,
  read_at_ms}` or `"unknown"`.
- Done when: fixtures cut from rust-lang/rust#161950 (197 commits, 31
  PRs, 4 touching), kubernetes#137568 (28 commits, 7 PRs, 1 touching),
  oven-sh/bun#38458; an old merge base off the chain; a stacked base;
  failure paths leave the cache unchanged; snapshots for the Base row
  and the list at 80x24, 200x50 and ascii; the frame-budget test for
  the list at its limit; `keys.md`, `cli.md`, `schema.json`,
  `cache-schema.md`, threat model (new host text: other PRs' titles in
  the list), CHANGELOG.

## Open questions for the founder

- **Q1. Key for the base-moved list.** Enter in the PR view opens the
  diff at the chosen thread today. Options: (a) `B` "base moved"
  (free in the PR view); (b) make the Base row selectable with `j`/`k`
  so Enter works there (changes how the PR view moves); (c) open it
  from `:` only. Recommendation: (a), with Enter on the row later if
  rows become selectable.
- **Q2. Layout.** Option A (Journey in place of Life), B (ladder, folded
  under `b`), C (Life plus a Waits line). Recommendation: A.
- **Q3. Label approvals (kubernetes prow `lgtm`/`approved`).** (a) Say
  "no GitHub approval" and nothing more; (b) read label events (1 point,
  about 1 s, separate request) and show a label named in a new config
  key `[journey] approval_labels`; (c) hard-code prow's names.
  Recommendation: (a) now; (b) only if users ask. (c) guesses meaning
  from names.
- **Q4. Bound for "K touch your files".** Busy repos merge hundreds of
  PRs a fortnight (kubernetes: 362 in 16 days, 6+ pages, 21 s). (a) The
  newest 200 PRs (4 points), "162 not checked" past it; (b) every PR
  since the merge base, up to 30 days, read in the background; (c) the
  aggregate file list of page 1 of the compare (files, not PRs; cut at
  300). Recommendation: (a).
- **Q5. A base tip whose job still runs.** (a) `running`, an extra
  value; (b) look back up to 5 first-parent commits for the newest
  finished result and name its commit; (c) `unknown`. Recommendation:
  (a) and (b) together: `base_state` from the newest finished run in
  the last 5 base commits, with `base_oid` naming it, and `running`
  only when none finished.
- **Q6. Which first review sets the wait.** (a) The first review by
  anyone but the author, bots marked (as Life now, founder 2026-11-02);
  (b) the first person's review, with the first bot review as a note.
  Recommendation: (b): GitHub's own review stages ignore bots, and bots
  came first on 13 of 15 cli/cli and 39 of 40 bun PRs, which makes (a)
  a measure of the bot.

## Founder decisions (2026-11-14)

Chosen from the mockup in `59-mockups/journey.html`:

- Layout A: the Life line becomes the Journey line.
- First review is the first person's review; an earlier bot review is
  a note. The author's own review never counts (NEX-383).
- `B` opens the base-moved list.
- "K touch your files" reads all PRs merged since the merge base, up
  to 30 days, in the background lane (not the newest-200 bound). The
  line says "N not checked yet" until the read is complete.
- Defaults taken: label approvals show "no GitHub approval"; a running
  base job gives `running` plus the newest finished run in the last 5
  base commits.

Issues: NEX-383 (bug), NEX-384 (data), NEX-385 (Journey line), NEX-386
(`ci failures` base state), NEX-387 (base drift), NEX-388 (slow detail
read found on the way).

## Sources

Live calls: scripts in the session scratchpad, 2026-11-13 and
2026-11-14; GraphQL cost from `rateLimit { cost }` and `rateLimit(dryRun:
true)`. Code at `c82885f5`: `crates/github/src/detail.graphql`,
`commits.graphql`, `rollups.rs`, `paths.rs`, `detail.rs`;
`crates/core/src/life.rs`, `landed.rs`, `cache/schema.rs`,
`provider.rs`, `records.rs`, `xray/versions.rs`;
`crates/tui/src/components/pr_detail.rs`, `prefetch.rs`, `theme.rs`;
`docs/specs/cache-schema.md` rules 13, 19 to 21, 25 to 27, 37, 48, 50
to 52, 64, 65; `docs/specs/cli.md`; `docs/specs/keys.md`; doc 34.
External: graphite.com/docs/insights-stats-definitions,
graphite.com/docs/pr-page-overview, graphite.dev/guides/github-pr-metrics;
docs.github.com (GraphQL objects; managing a merge queue; keeping a PR
in sync; about commits); github.com/orgs/community/discussions/21683;
github.blog/changelog/2026-09-25-usage-metrics-api-adds-pull-request-review-stages;
linearb.helpdocs.io (cycle time; non-working days); help.swarmia.com
(cycle time; merge queues; weekends); help.sleuth.io (change lead time);
github.com/pulumi/pulumi-aws/pull/4290;
github.com/modelcontextprotocol/python-sdk/pull/1750 and /2200;
github.com/semantic-release/github `lib/get-success-comment.js`;
github.com/dlvhdr/gh-dash docs; docs.reviewable.io/reviews;
gerrit-review.googlesource.com REST changes; secure.phabricator.com/D10485;
docs.gitlab.com/ci/testing/unit_test_reports;
gitlab.com/gitlab-org/gitlab/-/issues/454982;
docs.datadoghq.com/tests/flaky_tests; docs.prow.k8s.io plugins.
