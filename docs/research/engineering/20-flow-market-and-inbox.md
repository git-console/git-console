# Market update, `:landed` design and the inbox question

Date: 2026-09-26. For NEX-50, NEX-51, NEX-62, NEX-63 and the `:inbox`
decision. Evidence: **H** primary source, docs or an API test today;
**M** reputable secondary; **L** vendor claim or unchecked.

## 1. Market since 2026-07

- **GitHub** makes the inbox a commodity. **H**
  - The PR dashboard went GA on 2026-07-09. It has no API.
  - The refreshed repo PR page (2026-09-21) has unread markers.
  - The Copilot app has "My Work" (desktop, needs Copilot). Agent Merge
    (VS Code, preview) loops until a PR merges; a user reports a merge
    that skipped checks (vscode #336386).
  - Notifications keep 3 months (2026-04-24).
  - The Actions API now reports "2,500+", not exact counts, for large
    workflow-run queries (2026-09-25). Do not use `total_count`.
  - None of this gives one person a cross-repo, chronological view of
    what landed and whether main stayed green.
- **Terminal rivals** appeared in 2026, with little traction yet: ghr (Rust,
  94 stars; cache, notifications, checks, diff; no timeline, no agent
  interface), watchgh (activity timeline), forgetop (PRs and CI over
  several hosts). gh-dash (12.6k) added ad-hoc sections, and a
  notifications view in 2026-01 (#738). **H**
- **Agent supervisors** (Conductor, Emdash, Claude Squad) show PRs per
  session, not the repo flow after merge. **M**

## 2. Users

- Merges skip people: 61% of 33,596 agent PRs had no recorded review
  (arXiv 2605.02273, **H**); 31% more PRs merge with no review (Faros
  2026, **M**).
- People supervise: 63% rarely or never let agents run alone (Stack
  Overflow pulse, 2026-04, n=1,100, **H**).
- Nobody sees a broken main: dot-agent-deck #1088 stayed red for 52
  minutes while 5 more PRs merged on top; magus has been red since April.
  **H**
- Agents use CLIs with far fewer tokens than MCP tools. A stable NDJSON
  CLI plus an agent skill comes first; MCP can follow as a thin wrapper.
  **M**
- "Local, no telemetry, your token only" sells: 81% worry about data
  privacy with agents. **H**

Conclusion: the core question moved to after the merge: what landed, and
is main still green?

## 3. `:landed` and correlation (tested on public repos)

- **Landing time** is the activity event time (NEX-48), not the commit date.
- **PR of a landed commit:** list merged PRs by base branch, newest
  updated first, until `updatedAt < since`, and match `mergeCommit.oid`
  (1 point). `associatedPullRequests` only for commits still unmatched: it
  is the slow field. **H**
- **History:** `history` walks every ancestor. Walk first parents on the
  client. **H**
- **Correction to doc 19:** "5 repos × 50 commits for 3 points" was a dry
  run. The real query failed with HTTP 502 after about 10 s. Send one
  query per repo, in parallel. **H**
- **CI on main:** per workflow, only `push` and `merge_group` runs. The
  rollup also counts scheduled and `issue_comment` runs, and empty
  `QUEUED` suites. `statusCheckRollup: null` means "no CI", not "passing".
  **H**
- **First release that holds a commit:** one REST compare
  `tag...defaultBranchTip` per new tag gives `merge_base_commit`.
  (Correction, NEX-65: compare `tip...tag` instead. The merge base is the
  same, but the answer lists only the tag's own changes: 10 KB against
  835 KB on cli/cli. A tag whose commit is on the first-parent chain
  needs no compare. The activity feed has no tag events.) A main
  commit at or before it is in the tag. Cache per `(tag, target_oid)`; a
  tag whose target moves is "moving" and its results are dropped. Use the
  tag's commit, never `target_commitish`. Ignore drafts. **H**
- **Hard cases:** a revert leaves the change in the release (show both);
  a cherry-pick is "not contained" by ancestry (say so, do not guess);
  monorepos mix tag families; nightly and canary tags move. **H**
- **Unknown states:** CI pass, fail, running, no CI, unknown. PR #n,
  direct push, unknown. Release: tag, not released yet, no releases,
  unknown. "Not released yet" only after a complete tag refresh.
- **What broke main:** for a red run of workflow W, the suspects are the
  first-parent commits since W's last green run. If W never passed in the
  window, say "red since before" and list no suspects. No blame, no flake
  claims.

## 4. The inbox

- GitHub's notification inbox is mostly noise: on the founder's account,
  2,266 threads, 43% unread, 58% `review_requested`, 27% `subscribed`.
  **H**
- The API cannot read or set done, saved or unread, and it gives CI
  notifications no link (`subject.url` null). GraphQL has no
  notifications. Local archive or snooze would drift from GitHub. **H**
- **Corrections to docs 04 and 16:**
  - The notifications API needs `notifications` **or** `repo` scope.
    `gh`'s default token (with `repo`) works, and `If-Modified-Since`
    gives a free 304. **H**
  - Fine-grained PATs and GitHub App tokens cannot read notifications.
    **H**
  - Notifications are kept 3 months, not a few days. **H**
  - gh-dash has a notifications view since 2026-01. **H**
- GitHub's dashboard, Graphite and Linear's Priority tab all build their
  queue from derived state, not from notification events. **H**
- `PullRequest.isReadByViewer` works inside the existing search at no
  extra cost. That it follows the web's "unread" state is not yet checked.
  **M**

Options:
- (a) Drop `:inbox`.
- (b) A preset "action needed" section plus unread markers. Small; no
  reason per row.
- (c) An inbox from notifications with local done and snooze. Large;
  fails with fine-grained tokens and drifts from GitHub. Not recommended.
- (d) A derived action queue in core: one row per PR with reason codes
  (`review_requested`, `re_review`, `changes_requested_on_mine`,
  `ci_failed_on_mine`, `ready_to_merge`, `unread`), from stored section
  data plus 1–3 searches; snooze until the PR changes; the same rows as
  `ngt next --json`. Recommended.

The founder chose (d) as `:next`; see section 5.

## 5. Decisions (founder, 2026-09-26)

- Order: NEX-60 (done), then NEX-50 `:landed`, NEX-51 correlation links,
  NEX-62 `ngt activity|landed --ndjson` and an agent skill, NEX-47 diff
  highlighting. NEX-63 (doctor names SSO failures; pin the REST API
  version) is medium. NEX-61 (highlighting stage 2) is low.
- Remaining highlighting work is recorded: NEX-47 (word-level changes,
  syntax colour, ADR) and NEX-61 (full-file context, truecolor, a
  colour-blind palette). See doc 18.
- Release means published GitHub Releases; a repo without releases uses
  tags.
- CI on main counts `push` and `merge_group` workflows only.
- Licence: still later (NEX-8).
- The inbox (later the same day): a derived action queue, option (d),
  named `:next`. Snooze only until the PR changes. Issue mentions and
  comments are out of scope. Test `isReadByViewer` before any row says
  "unread" (NEX-64).

## Sources

github.blog changelog 2026-07-09, 2026-09-21, 2026-09-25, 2026-04-24,
2026-01-26; docs.github.com (compare commits, notifications, fine-grained
token permissions, merge queue); arxiv.org/abs/2605.02273;
faros.ai/research/ai-acceleration-whiplash; stackoverflow.blog 2026-05-27;
dora.dev/ai/roi/report; github.com/dlvhdr/gh-dash/pull/738;
github.com/gitify-app/gitify/issues/890 and /1492; github.com/cli/cli/issues/659;
microsoft/vscode#336386; chenyukang/ghr; graphite.com/docs/use-pr-inbox;
linear.app/docs/inbox. API tests with `gh api` on cli/cli, rust-analyzer,
next.js, cargo, ratatui, tokio and the founder's notifications (counts
only).
