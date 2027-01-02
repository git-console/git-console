# Notes for agents: crates/github

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/github`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- Every `reqwest` client comes from `client::transport`: no redirects, the
  timeouts, and the ping that finds a dead HTTP/2 connection (#934). A
  timed-out request does not end its connection, so without the ping one
  dead connection fails every later read. `HTTPS_PROXY` and `proxy.py` of
  `docs/research/engineering/78-slow-and-lost-host.md` put a release build
  on a slow, silent, dead or cut host.
- `Paging.pages` caps successful search pages, not timeout retries.
  A cap with a next cursor keeps `complete` and `read_all` false.
- Detail batches have the same fragments and completion reads as a single
  detail. Use `client::asked_too_much` to reduce them, and remember single
  reads after a slow batch. Keep both host variants in `documents`.
- A terminal search cursor does not prove a whole result. Compare the
  host total with visible PRs plus distinct null rows named by access
  error paths. Unknown paths cannot prove a hidden row; error count is
  not a row count. Keep short results incomplete so they cannot prune.
- Recovery coverage joins the HTTP client, section sync and cache in
  `sync_recovery` in `tests/client.rs`. Give each fault its own cache.
  Check FTS5 with `integrity-check` and `rank = 1`; SQLite's ordinary
  integrity check does not compare external-content indexes with rows.
- REST Search items carry no repository ID, only `repository_url`. PR rows need
  the repo's numeric ID from GraphQL. The review queue therefore uses one
  GraphQL `search` (ADR 0013): 25 PRs per page, 1 point each, `graphql`
  bucket (NEX-99).
- GraphQL rate limits arrive as HTTP 200 with `errors`; the wait time is in
  the `x-ratelimit-reset` header. Cursor pages are not one snapshot.
- The test server always sends Content-Length; real GitHub answers are gzip,
  so the chunk-counting body cap is the check that matters in production.
  Test it with a raw `std::net` server that sends a chunked answer
  (`failure_paths` in `crates/github/tests/client.rs`). Timeouts and the
  cap are `Pacing` fields, so tests make them small.
- GraphQL cost counts connection requests / 100, not nodes: nested lists are
  cheap. Measure a query with `rateLimit(dryRun: true) { cost }` before
  worrying about it.
- A PR's label list is whole only when its node count equals
  `labels { totalCount }` and no node is `null` (#931, review of #972).
  `totalCount` counts every label, past `first: 100`; it kept the list
  search at 1 point (dry run, 2026-12-08). A full page of 100 can be
  whole.
- GraphQL reports a missing node as HTTP 200 with `errors[].type ==
  "NOT_FOUND"` and `data.node: null`. The client maps it to `not_found`;
  fixtures must use GitHub's real shape, not only `node: null`.
- GitHub's search `issueCount` can exceed the rows it returns. Claim hidden
  rows only when the list stopped at `LIST_LIMIT`.
- Writes go prepare, confirm, send once (ADR 0019). Mutations use
  `Client::mutate`, which never retries; never send one through `graphql`.
- GitHub's REST compare is three-dot only (`a..b` is 404): after a force
  push it diffs from the merge base and shows old changes as new. Compare
  two commits by walking their trees (`github/src/since.rs`).
- Force-pushed commits have no rolling retention (doc 34, 2026-10-24):
  each repo lost them once, at its own date (kubernetes about 2023-11).
  Then `beforeCommit`, `afterCommit` and `PullRequestReview.commit` read
  `null` and REST `commits/{sha}` answers 422: "unknown", never "no
  change". `PULL_REQUEST_COMMIT` sorts by commit date, not push time;
  `pushedDate` is always `null`; a normal push to a fork leaves no
  trace. Inside one push only the newest commit has CI (`null` = not
  run); a superseded commit can stay PENDING for good.
- `timelineItems(itemTypes: …).totalCount` counts every kind, not the
  kinds asked (57 against 2 force pushes on ratatui#1997): the count of
  the kinds asked is `filteredCount` (NEX-233). Versions are built in
  the cache read (`xray::Versions::derive`), never on the UI loop; only
  push facts set a boundary, and a number only goes to a version whose
  commits are known exactly. `event_sync.complete_since_ms` is the
  start of a whole history only since the prune moves it up to the
  90-day limit; before NEX-233 it stayed older than the kept events.
- `blame` and `history` with inline `associatedPullRequests` answer 502
  on vscode; nixpkgs' biggest file answers 502 even without it. `blame`
  has no line range, and a missing path gives `ranges: []` with no
  error; a folder, a binary file and a submodule answer the same
  (2026-11-25, cli/cli and git/git). REST `commits/{sha}/pulls` answers
  `[]` for a commit of a direct push, and also for some old commits that
  came in a PR (cli/cli `5bc6d22`, 2019): "GitHub links no PR", never
  "pushed directly". An app's login is `dependabot[bot]` in REST and
  `dependabot` in GraphQL: strip it for `type: Bot`. It answers 422 for a commit the repo lacks.
  `dependency-graph/compare` answers 200 `[]` for a SHA that does
  not exist. REST compare pages commits (`per_page`, `page`) past 250;
  files come only on page 1. `releases(orderBy: CREATED_AT)` is not
  version order. Every repo has a `copilot` deployment environment.
- A GraphQL field that is `null` differs from one that is missing (not
  asked for). Keep both apart (`Option<Option<T>>`, see `search::present`);
  missing is unknown, never "none".
- REST calls go through `Client::rest_get` (same token rules, cap and
  retries as GraphQL). Build paths only from checked parts
  (`files::checked_name`, numbers).
- A PR's patches come from REST `pulls/{n}/files` (GraphQL has none);
  research and choices: `docs/research/engineering/18-diff-view-and-highlighting.md`.
- Repository activity: `GET /repositories/{id}/activity` (by database
  ID, survives renames), newest first, `after=` cursor pages; a 304 on
  the ETag costs no rate limit. Use `Client::rest_get_if` for polls.
- CI of a commit: read the Actions runs list (`event=push&branch=`,
  `event=merge_group`), not check suites. Issue and comment workflows add
  dozens of suites to a commit (160 on one cli/cli commit), and a
  100-commit query with suites fails with HTTP 502.
- A 304 is free in rate limit, not in time (NEX-338): GitHub builds the
  whole runs page before it compares the ETag. 100 runs took 2.1 to
  2.9 s, 1 run 0.6 s (bun, uv, 2026-11-11). `exclude_pull_requests=true`
  saves about 21%. The events page's 304 takes about 0.35 s.
- GraphQL `history` cursors hold a space (`<oid> 1`). Send them only as
  query variables.
- A write GitHub refuses as it is is `Error::HostRefused` (`host_refused`,
  exit 12, NEX-196): a mutation's first GraphQL error of type
  `UNPROCESSABLE` (`decode` with `Asked::Mutation`), or HTTP 422 from
  `mutate` or `rest_post_once`. Reads keep `host`. Every refusal in
  `write_sandbox_answers.json` is `UNPROCESSABLE`; a re-run's 403 stays
  `host` (it can be a missing permission).
- Review threads have one permission per direction (NEX-199): a
  resolved thread says `viewerCanResolve: false` and
  `viewerCanUnresolve: true`. Check a thread write with
  `review::thread_refusal`; the CLI and the TUI's prepare both use it.
- GitHub facts from `:landed` (NEX-50): `associatedPullRequests` is the slow
  field (about 4 s for 50 commits); match merged PRs on `mergeCommit.oid`
  first. Merge-queue runs sit on `gh-readonly-queue/<branch>/…` with the
  commit that lands. A query over several repos with history timed out
  (HTTP 502): one repo per query.
- Not every landed PR is `merged` (2027-01-02, rule 121): pytorch, curl,
  spark, openssl, node and php push the commits and close the PR.
  `associatedPullRequests` is then empty. `ClosedEvent.closer` names the
  commit whose message closed it, one commit of a push only; `null` where
  a person closed it. The PR's commits keep their headlines. A message
  holds many numbers: nodejs/node `54be7cd` closes 18 issues, with its
  `PR-URL` between them.
- GitHub notifications need the `repo` or `notifications` scope; fine-grained
  and App tokens cannot read them. Done or saved states are not in the API.
- A private repo on the Free plan answers 403 for branch protection and
  rulesets. Required check names are therefore free to change.
- Releases (NEX-65): the activity feed has no tag events; poll the list.
  Read a merge base from page 2 of the compare (`per_page=1&page=2`):
  page 1 lists the changed files, and either order can be large (up to
  1 MB on a private repo, 835 KB for `tag...tip` on cli/cli); page 2 holds
  the same merge base in 11 to 14 KB. A release cut on its own line and
  merged back is its own merge base, off the first-parent chain: it is
  placed from its newest ancestors (`ancestors`, IDs only) and one
  compare with the next chain commit up.
  A release page of 50 reaches years back: never place what was
  published before the reach, or each old release costs a compare.
  The release rhythm (#879) reads their branch points in one query
  instead, when a stable name is not semver (`points_query`):
  `ref(qualifiedName: "refs/tags/…") { compare(headRef: $head) {
  aheadBy } }`, aliased per tag, with the tip's history count and
  `history(until:)`: 1 point, about 1 s for 7 and 1.6 to 1.8 s for 25
  (2026-12-08). `aheadBy` is the count of the tip's commits the tag
  lacks, so `total − aheadBy` stays the same when the tip moves. A gone
  ref is `null`, with no error. Pass the tip's commit oid as `headRef`:
  a name GitHub cannot resolve gives `"compare": null` with a
  `NOT_FOUND` error at `[…, "compare"]`, which fails the whole query
  (`Client::graphql`), and an oid it does not have gives an error with
  no type ("Something went wrong"). GraphQL's `Comparison` has no merge
  base field.
- `pulls/{n}/files` diffs from the merge base, not from `base.sha` (the
  base tip). The old side of a file is the new text with the hunks undone
  (`diff::sides`, NEX-72). Each file's `sha` is its blob at the head; for
  a removed file it is the old blob.
- GraphQL `Blob.text` stops at about 512 KB and sets `isTruncated`.
  `object(oid:)` gives `{}` for a non-blob and `null` for a missing oid.
- A revert merged with a merge commit names the reverted commit only in
  its merged branch tip, not in the merge's own message (cli/cli#14462).
  The history query asks for both bodies at the same cost.
  `landed::revert_names` takes both as one message. A revert it cannot
  read for sure is `RevertRead::NotKnown`, never `None` (#726), such as an
  abbreviated ID. Fixtures: `history_revert_*.json`.
- A squash of a revert can name only a PR ("Reverts o/r#12"), or have
  only a title: `reverts::settle` asks for the PR's merge commit, or for
  the text of the revert's own PR (cache-schema rule 117). One query takes
  20 of either for 1 point. A PR number that does not exist fails the
  whole query with NOT_FOUND: it is read in halves. `mergeCommit` of a PR
  merged by rebase is the last of its commits only.
  `associatedPullRequests` of a commit can hold PRs that only contain it:
  the one that merged it has it as its `mergeCommit`. What was not
  answered is `RevertRead::NotRead`, which the next sync asks again.
- SAML SSO and OAuth-app restrictions (NEX-63): GraphQL answers HTTP 200
  with a `null` per blocked node and a FORBIDDEN error each
  (`extensions.saml_failure` for SAML). Only `Client::graphql_partial`
  returns such an answer, with its denials; `graphql` makes it an error.
  Keep host text (the org, the SSO link) out of `Error::Auth` messages:
  `log_text` logs the message; put them in the remediation.
  A search with SSO-hidden rows is never complete, but `read_all` says
  it read every page: an unseen member the token can still read has
  left (NEX-140). Read such members through `graphql_partial`; a hidden
  one is unknown, never gone.
- A `rest_get` path refuses only `.` and `..` segments, so a compare's
  `a...b` passes. Keep building paths from checked parts.
- GraphQL `search(type: ISSUE)` returns 0 rows, with no error, for a
  query with `OR` or parentheses; `ISSUE_ADVANCED` returns them (NEX-76).
  `ISSUE_ADVANCED` reads `repo:a repo:b` as both repos and returns 0 rows,
  with no error; `ISSUE` reads either (2027-01-02). `search::advanced`
  groups such terms with `OR`, as gh does. Send a user's query only
  through `search_page_of`.
- From 2026-10-01 GitHub deletes checks, runs and statuses older than the
  repo's retention (default 90 days). No CI data for an old commit is
  "unknown", never "none" (NEX-75). Deleted history looks like no CI,
  never an error (NEX-95): `statusCheckRollup` and `status` are `null`,
  `checkSuites.totalCount` is 0, REST check-runs, check-suites and
  `actions/runs?head_sha=` give `total_count: 0`, and the combined
  `/status` says `pending` with 0 statuses (gic does not read it).
  Before the change, GitHub kept CI for about 400 days; older commits
  already answer like this (cli/cli, kubernetes). On 2026-10-01 at
  11:00 UTC no public repo had lost CI younger than that yet. The
  weekly contract stops checking a fixture's CI shapes once its head's
  history is gone: a `null` hides what is below it.
- A repo's CI retention (`/repos/{o}/{r}/actions/permissions/artifact-and-log-retention`)
  answers only for repos you belong to; a public repo you do not belong
  to answers 403 (NEX-75). Any repo, public too, can set 1 to 90 days,
  so an unread setting counts as 1 day (NEX-104), unless an old run
  proves more: `actions/runs?created=<DAY&per_page=1` answers anyone
  (cache-schema rule 118). Resolve "no checks" through
  `PrDetailsView::ci(now)` and a landed row through `LandedRow::ci_at(now)`,
  never from the stored field alone.
- gh sends usage telemetry for most commands (not `gh auth`). Run gh with
  `GH_TELEMETRY=0`; check with `GH_TELEMETRY=log` (NEX-77).
- A landing's rollup (NEX-333, bun, ruff, uv, 2026-11-11): 100 aliased
  `object(oid:) { ... on Commit { statusCheckRollup { state } } }` cost
  1 point and 0.8 to 2.7 s; the contexts of 5 commits 1 point. A
  cancelled check run makes the rollup FAILURE; a run cancelled before
  a job started adds no check. `contexts(first: 100)` on a history page
  of 100 commits answered HTTP 504 after 11 s. REST `/commits/{sha}/
  status` says "pending" with 0 statuses when a commit has only check
  runs. bun's main was FAILURE on 80 of 100 commits (Buildkite).
  An `object(oid:)` alias for a commit the repo does not hold is
  `null`, with no error (NEX-356): `RollupRead::missing`. A uv commit
  holds 140 contexts in two pages, almost all of the `push` CI.
- GitHub's `statusCheckRollup.state` depends on the query: alone it
  counts only the newest run of each check (the merge box's answer);
  next to `contexts` it counts every run, and a replaced cancelled run
  makes it FAILURE. Ask for contexts through an alias (`ci.graphql`).
  Neither form counts workflows that wait for approval (NEX-89). The
  list query already takes 8-10 s on big repos: check suites in it gave
  HTTP 502; read them in a query of their own.
- GitHub stops a query at 10 s with HTTP 502 or 504, and charges extra
  rate-limit points for an hour after each. The client never sends such a
  query again; ask for less (`client::asked_too_much` also covers
  `RESOURCE_LIMITS_EXCEEDED`, which nested connections such as a run count
  per check suite reach: 20 zephyr PRs did). `reviewDecision`
  and `commits(last:1)` are the slow PR fields (NEX-99). macOS `sed` has
  no `0,/re/`: a script that edits a query silently did nothing once.
- Why a PR waits (NEX-79): `mergeStateStatus` never names the blocker,
  is computed lazily (UNKNOWN first, a value seconds later), stays
  UNKNOWN in a merge queue, and is slow in batches (detail query only).
  A non-member can read `baseRef.refUpdateRule` and `baseRef.rules`
  (required checks, approvals); `branchProtectionRule` is null for them.
  Merge-queue positions start at 1 (servo/servo has a live queue).
- `nodes(ids:)` with one gone ID answers partial data plus a
  `NOT_FOUND` error per missing path. `graphql` and `graphql_partial`
  make the whole batch `not_found`; read such a batch with
  `graphql_nodes`, which names the gone places in one request (#645,
  #661; `github/src/states.rs`). A `RATE_LIMITED` error anywhere in the answer wins over it.
  A walk in update order is not one snapshot: an issue updated during it
  moves past the cursor, with the same `totalCount` (review of #655).
  Never take "not returned" as "not open" from a cut walk. `nodes` answers in the order asked; an issue that moved
  answers from its new repo to the ID its old repo gave it
  (`issue_states_cli.json`).
- `Repository.label(name:)` minds the case ("Needs-Triage" finds no
  `needs-triage`): no answer is no proof that the repo has no such label.
  On busy repos a walk of hundreds of PRs is rarely stable in either sort
  order: PRs open and close during it (NEX-100).
- A new fixture in `crates/github/tests/fixtures` joins the weekly
  contract (`crates/github/src/contract.rs`): add its query and
  variables to `cases()`, or put it in `SKIPPED` with the reason
  (`every_fixture_is_replayed_or_skipped`, NEX-92). GitHub deletes CI
  history after at most 90 days on public repos, and a `null` hides the
  shape below it: the weekly report asks for a fresh fixture when no
  replay compared check runs, statuses or check suites (`MUST_COVER`,
  NEX-130). A fixture cut to a few fields cannot replay the full query:
  the replay reports each live key the fixture lacks. Put it in
  `SKIPPED` and name the full fixture that replays its shape (NEX-383).
  The first review compares a review's login with the PR author's login
  from the same GraphQL answer: both are GraphQL logins.
- A job's log (NEX-31): `GET /actions/jobs/{id}/logs` needs the token
  even on a public repo and answers 302 to a signed Azure blob link
  (10 minutes). Read it only through `Client::job_log`: no token, allowed
  hosts, the link never logged. The blob sends no gzip, honours `Range:
  bytes=a-b` (206, `Content-Range: …/total`) but ignores `bytes=-N`.
  `log_part` believes a part only when its `Content-Range` says it starts
  where it was asked, holds exactly the bytes sent and ends inside a known
  size; a 200 is the whole log, never the tail asked for (#415). A
  log starts with a BOM; a tail read starts mid-line. A check run's
  `databaseId` is the job ID; the step-log endpoint answers 404.
- Native stacks (NEX-39): `PullRequest.stack` and `stackEntry` need no
  preview header; position 1 is next to the base; merged and closed
  layers stay and count in `size`. Adding a PR to a stack does not move
  its `updatedAt`, so stack data goes with the details (fetch-start
  order). Search has no stack qualifier. A layer's own base is the layer
  below; the stack base's rules apply to every layer (NEX-131).
- `PullRequest.isReadByViewer` (NEX-119) follows the notification
  thread: `true` also means "no notification" (every open cli/cli PR,
  never opened). Only `false` says something. Reading a PR does not
  move `updatedAt`, and the detail query does not ask for it: it has
  its own fetch-start time (`read_by_viewer_at_ms`). A field that only
  some fetches ask for needs its own time, not the details' one.
- GraphQL refuses a query that defines a fragment it does not use
  (`useAndDefineFragment`). Keep each fragment in its own `.graphql`
  file; `every_query_uses_each_fragment_it_defines` checks the queries.
- GitHub Enterprise Server (3.19 to 3.22) has no native stacks (NEX-193).
  A host refuses a whole query that names a field it does not have, and
  `@include(if:)` does not help: validation runs first. Queries that
  differ by host are in `Queries` (`github/src/lib.rs`), picked once from
  the host: github.com and `*.ghe.com` ask for stacks, any other host is
  GHES and does not. A stack not asked stays unknown; only the merge
  rule may read `MergeContext::no_stacks`. Each week `scheduled.yml`
  validates every document of `github/src/documents.rs` against the
  github.com, GHE.com and supported GHES schemas from github/docs
  (`scripts/check_graphql_schemas.py`). A new query or a built one goes
  into `documents()`, with the hosts it is for, and its call site into
  `SENT` (`every_call_site_sends_a_listed_document`, NEX-197).
- Check a URL's host by parsing it (`reqwest::Url`), never by prefix:
  in `http://localhost:x@evil.example/` the host is `evil.example`
  (`Client::for_local_test`, NEX-174).
- Merged-PR `title` and `author` cost no point and no time; `additions`,
  `deletions` and `changedFiles` cost no point but 0.1 to 2 s per page
  of 50 (cli/cli, NEX-162). Time a field with real queries, not only a
  `dryRun`.
- The runs list gives only a run's newest attempt. "Passed on retry"
  needs the failed attempt gic stored before the re-run
  (`workflow_runs.failed_attempt`); never infer it from `run_attempt >
  1` alone (NEX-162).
- Size and conflicts (NEX-160): a dry run of 1 point says nothing about
  time. `additions deletions changedFiles` in the search kept 1 point but
  made a 25-PR page about 0.45 s slower (median of 8). Time 8 interleaved
  runs before and after; 4 runs were within noise once.
- GitHub computes `mergeable` when a query asks for it: the next read
  says MERGEABLE or CONFLICTING. Many open nixpkgs PRs say UNKNOWN. To
  record UNKNOWN, list the IDs without `mergeable`, then read them once.
  A stored `mergeable` holds only for its head (`mergeable_head`).
- GitHub's `actions/runs` list (by branch or event) sometimes answers
  from a copy days or weeks old (NEX-152). Seen live on
  microsoft/vscode on 2026-10-04: newest run 2026-08-17, current again
  seconds later. Lists by `head_sha` were reported current. A run's
  stored state never goes back, and a list older than the stored runs
  changes nothing (`write::old_copy`). Old copies cannot be fetched on
  demand: test with a real list cut for an earlier date range.
- `viewerViewedState` is per viewer and per head: show marks only when
  their `head_oid` is the diff's head. gic may not set marks to record a
  fixture (read-only): the VIEWED and DISMISSED cases change values of
  a real answer in the test.
- GitHub hides ("minimizes") comments often: bots minimize their old
  comments (rust-lang/rust, nodejs/node), maintainers mark spam.
  `minimizedReason` comes in either case (`OUTDATED`, `outdated`,
  `spam`): compare without case. A hidden comment keeps its text.
- Activity history (NEX-162, measured 2026-10-05): the `after` cursor
  is base64 of `cursor:v2:` and a time and an event ID, so a stored
  cursor gives the same older page later. `ref=<branch>` gives the same
  events (IDs and fields) as the full list on that ref. 30 days of
  microsoft/vscode: about 107 pages for every ref (60 pages reached 16.9
  days), 17 pages for `main` alone; cli/cli: 3 pages. `time_period=month`
  ends the list at 30 days. gic reads the full list: the activity feed
  shows every ref. Older events get new insertion numbers, so they count
  as new since my last look when in the window.
- File lists (NEX-173): `files(first: 100)` on 50 PRs in `nodes(ids:)`
  costs 1 point. In the section search it cost no time we could measure,
  but the search reads every PR at each sync; a query of its own reads
  only PRs with a new head or base. A list holds for its head and its
  base (a retarget moves the merge base). A cut list never replaces a
  longer one for the same head and base. Areas are stored with the list
  (`areas_json`), so the list reads no files.
- `mergeStateStatus` never says DRAFT (deprecated since 2021): a draft
  that no rule blocks reads CLEAN or UNSTABLE (2 and 10 of 16 public
  drafts, 2026-10-08). A merged or closed PR reads UNKNOWN for good:
  never retry "still computing" for a PR that is not open (NEX-180).
- A REST compare's page 2 (`compare/{a}...{b}?per_page=1&page=2`)
  holds `status`, `ahead_by`, `behind_by` and `merge_base_commit` but no
  `files` (only page 1 has them: up to 300 files, 2.7 MB on big repos),
  also when page 2 has no commit. Undocumented: a fixture and the weekly
  contract guard it, and gic falls back to page 1 (NEX-233). A head that
  is its own merge base is in the base (a merged PR): its base is not
  known. github.com's web compare takes two dots (`compare/a..b`), as
  its own force-push links do. The merge base's tree is in the answer
  (`merge_base_commit.commit.tree.sha`). To tell a new base's files from
  a PR's, walk the four trees (each head and its merge base) together:
  a directory where each head holds its merge base's tree is the base's
  alone and needs no read. On ratatui#1997 that gave the PR's 6 files
  and 42 base paths (19 whole directories) with no path lookups. A
  submodule reads as `null` from `object(expression:)`, as an absent
  path does: read tree entries (`type: commit`) instead (#277 review).
- GitHub's compare and commit files give a binary 0 added, 0 removed
  and no `patch` (microsoft/vscode d412f89). That is no count, not "no
  change"; a rename with no change has no patch and 0/0 too.

- The rustls provider is aws-lc-rs; `AWS_LC_SYS_USE_SYSTEM=0` disables system AWS-LC discovery when reproducible static builds are required.

- Review request times (NEX-261, live on cli/cli 2026-11-01):
  `timelineItems(itemTypes: [REVIEW_REQUESTED_EVENT])` costs no points
  in a search page, but a page of 25 took about 1.5 s longer (3.0 s to
  4.5 s): read it apart, by node IDs (`asks.rs`). Its `totalCount`
  counts every timeline item, not only the asked types: use
  `pageInfo.hasPreviousPage` to know of older events. A request to a
  team the token cannot see has `requestedReviewer: null`, in
  `reviewRequests` and in the events.
- The viewer's teams (NEX-273, live 2026-11-02): `viewer {
  organizations(first: 20) { nodes { teams(first: 100, userLogins:
  [$login]) … } } }` costs 1 point for 6 organizations. Its answer is
  the account's own teams: the weekly contract cannot replay it, and
  the fixture has its names cut.

- A run's jobs (NEX-290, live 2026-11-04):
  `/actions/runs/{id}/jobs?filter=latest` gives each job's `id`, the ID
  the log endpoint takes (cli/cli 41720844033). A `startup_failure` run
  answers `{"total_count":0,"jobs":[]}` (microsoft/vscode 39774020435):
  that is an answer, not a failed read. git/git's 47 jobs are 118 KB and
  took GitHub 2.4 to 5.1 s, with `gh api` too: the wait is the host's.
  gic reads `attempts/{n}/jobs` (NEX-304): the jobs of that attempt
  alone, each with `run_attempt` n, also after a re-run of the failed
  jobs (astral-sh/uv 45260941876: 71 jobs in attempt 1 and in 3).

- Merged PR sizes by number (founder report 2026-11-05, cli/cli):
  `pullRequest(number:) { merged additions deletions changedFiles }`,
  50 aliases in one query, costs 1 point and about 1 s. A number that
  is no PR fails the whole query with `NOT_FOUND` (HTTP 200, `data` has
  `null` there): read such a batch in halves. Keep a size only for a
  merged PR: an open PR's size still changes.
  `data` holds the others all the same (live, 2027-01-02): ask with
  `graphql_nodes`, and a missing `p{i}` is `null`. Do this where the
  numbers come from text: a fork's commit messages name its upstream's
  issues, and halves cost two requests for each (#50).

- The PR of a pushed commit (founder report 2026-11-06, cli/cli):
  `object(oid:) { ... on Commit { associatedPullRequests } }` gives
  every PR that holds the commit. In a stack, a commit is in each PR
  above it (5 on cli/cli), so pick the PR whose `headRefName` is the
  pushed branch and that is not cross-repository. A commit of a merged
  PR gives the PR at its final head. A force-pushed-away commit gives
  no PR; an unknown OID gives `null`. 50 aliases cost 1 point and take
  about 1.7 s.
- A commit on the default branch gives only the PR that brought it
  there (NEX-319, live 2026-11-11): a stacked PR merged into the layer
  below names only that layer's PR (cli/cli `0f95a906`: #14951, not
  #14952). Read the branch's PRs then (`pullRequests(headRefName:)`,
  every state, also forks' PRs of that name) with
  `HeadRefForcePushedEvent { beforeCommit afterCommit }`: a PR whose
  head is, or a force push made, the pushed commit is the push's. A
  branch a closed PR left is often the start of a new PR from it: its
  first force push has the old head as `beforeCommit` (uv #22506 and
  #22511). 50 branches cost 6 points and 1.5 to 6 s. A mock that
  matches `headRefName` also answers the commit query: match
  `pullRequests(headRefName`.
- A batch read that halves on each failure must tell a failure of the
  batch's contents from a failure of the host. The client already sends
  a network or HTTP 5xx failure 3 times (`client::retryable`): halving
  after it costs about 2 queries per push, each sent 3 times. Halve only
  on other errors, and cap the failed queries (`landed::push_prs`,
  review of #430). Cap GitHub's own timeouts lower (3): each takes
  about 10 s. Blame a row only when it failed in a query of its own;
  the rows of a failed group, or left when the read gave up, are held
  with no strike (`PushPrs::held`, second review of #430). The cache
  keeps the hold apart from the strikes (`held_until_ms`).
- `associatedPullRequests` costs per commit, and the cost depends on
  the repo (NEX-358, 2026-11-11): on oven-sh/bun about 0.4 s per
  commit (10 in 4.9 s, 25 in 10.2 s or a 502, 50 always a 502), on
  cli/cli 50 in about 2 s. A batch size that suits one repo times out
  in another: `push_prs` halves the repo's size after a timeout, and
  `GitHub::push_batch` keeps it for the session. To find which query
  timed out, send gic's own query text with `gh api graphql --input`.
- A push read asks the branch's PRs first, and the commit lookup only
  for the pushes the branch rule links to no PR (NEX-367, 30 days on
  2026-11-12). The branch query costs about 0.07 s per branch on bun
  (3,325 branches in 243 s), the commit lookup about 0.45 s per commit.
  The branch rule links 181 of 200 cli/cli pushes, but only 4,289 of
  14,663 on bun: a plain push that a later push replaced is no head
  GitHub records, so it still needs the commit lookup. Where both give
  one PR they agree (35 on cli/cli, 2,926 of 2,927 on bun). The one
  difference is a reused branch: `associatedPullRequests` named only
  the open #47554 for the head of the closed #47517, pushed while
  #47517 was open. The commit lookup can omit a closed PR that holds
  the commit.
- The commits each commit query asked are in `push_answers` of
  `tests/client.rs` (`Asked`): a test can assert which pushes reached
  the slow lookup.
- Tests mock GitHub with httpmock (ADR 0032, #419). Keep the `Mock` a
  `mock_async` returns and assert it (`assert_async`,
  `assert_calls_async`): nothing is verified on drop, and a mock that
  `reset_async` deleted cannot be asserted. The first mock created that
  matches answers. An answer several mocks share is an `Answer`
  (`answer(|then| …)` in `tests/client.rs`). There is no request
  history: match what the client sent (`header_missing`,
  `header_exists`, a sentinel mock asserted at 0 calls) or record it in
  a `respond_with` closure.

- A stacked PR's landing (NEX-334, live 2026-11-10): the top of a
  stack merges with the layer below as its base, yet its merge commit
  lands on main (ratatui#2872: base `joshka/canvas-grid-scale`). Over
  30 days that was 23 ruff and 47 uv landings. Link a landed commit to
  the PR merged into the branch, else to the merged PR whose
  `mergeCommit.oid` is the commit (`commit_prs`); never by base alone.

- Blobs by expression (NEX-365, cli/cli and kubernetes, 2026-11-12):
  a query of `object(expression: "<commit>^{tree}:<path>")` aliases
  costs 1 point and about 0.5 s plus about 40 ms per blob: 10 in 0.8
  to 1.0 s, 20 in 1.1 to 1.6 s, 100 in 3.3 to 4.6 s. GitHub sends a
  cut blob's first 512 KB: 20 cut blobs took 2.8 s and were 10 MB of
  text, 30 were 13.6 MB, near the client's 16 MB cap. `blobs_at` sends
  20 (`AT_BATCH`) and halves after a timeout or an answer over the
  cap, as `push_prs` does; `GitHub::blob_batch` keeps the half for the
  repo. An alias missing from the answer fails the read: never read
  it as `null` (a missing file).

- Activity's actor (NEX-376, cli/cli, 2026-11-12): the REST answer's
  `actor.type` is the account's type, and GraphQL's `__typename`
  agrees for the same `databaseId` (Dependabot, GitHub Actions and
  Copilot `Bot`, people `User`). Read it with `search::author_kind`.
  The logins differ: REST says `dependabot[bot]` and `Copilot`,
  GraphQL `dependabot` and `copilot-swe-agent`. Never match a REST
  login with a GraphQL login; compare `databaseId`.
- A PR's `commits` are the head's commits that are not on `baseRefOid`;
  `totalCount` equals REST `compare/{baseRefOid}...{head}` (NEX-239,
  2026-11-13). A new base shortens the list under the same head:
  j178/prek#3014 went from 11 to 10 when its base moved from `main` to
  `hook-impl` with no push, opentargets/platform-webapp#1114 from 22 to
  1. GitHub's native stacks (`AddedToStackEvent`) retarget this way.
  Timeline `PULL_REQUEST_COMMIT` items follow the current list: they do
  not show a commit that left.
- A base change by hand is `BaseRefChangedEvent` (`previousRefName`,
  `currentRefName`, both non-null); GitHub's own retarget when the base
  branch merges is `AutomaticBaseChangeSucceededEvent` (`oldBase`,
  `newBase`; `actor` is who merged), another item type, in every
  supported GHES schema too (NEX-401, NEX-428, live 2026-11-17).
  j178/prek#3014 has four: `main` → `hook-impl` by hand, `hook-impl` →
  `main` automatically, `main` → `repo-url` by hand, `repo-url` →
  `main` automatically. Ask for both types: with the first alone, the
  last row named `repo-url` while the base was `main`. Never chain one
  event's names to the next one's.
- A PR's `baseRefOid` is not the base branch's tip now: it is the base
  at the PR's last update (8 open cli/cli PRs, 2026-11-14, all named
  old `trunk` commits, some from 2025). For the tip now read the
  branch: `ref(qualifiedName: "refs/heads/<base>")` (`rollups::tip_query`,
  NEX-386; 1 point with 4 nested first parents and the first 100
  contexts). kubernetes' `master` has no rollup at all (prow), and
  rust-lang/rust's PR jobs ("PR - …") never run on `main` ("auto - …").
- Actions makes a job's check run only when the job starts: a `needs:`
  job, or a matrix built from another job's output, is missing from a
  commit's contexts while its workflow runs (microsoft/vscode "Code
  OSS", 2026-11-14: 26 jobs while running, 28 when done). A missing job
  is "no such job" only after the commit's CI ended (review of #560).
- A check run's app (NEX-396, live 2026-11-19): key it on
  `checkSuite { app { databaseId } }`; a rename changes `name` and
  `slug`. The PR's checks (`context.graphql`) and the base's rollup
  (`rollups::CONTEXT`) must read the same field, or no key matches.
  GraphQL answers `app: null` for a private app (grafana's own
  "semgrep-cloud-platform/scan"; REST `check-runs/{id}` names app
  3931086): that is no app, never an error. GitHub Actions is app
  15368. The field adds no point to the detail or the tip read. To add
  an app to an old fixture, read it live by check run ID
  (`repos/{o}/{r}/check-runs/{id}`, `.app.id`), and check with GraphQL
  that the app is not private.
- A GHES release can appear in `enterprise-dates.json` before
  github/docs has its schema (GHES 3.23, 2026-11-19: 404).
  `scripts/check_graphql_schemas.py` then skips that version only if
  it is the newest one (#630): a `::warning::` names it, and the
  summary and report say "not checked". The next run after the schema
  appears checks it; a version range such as `server-from-3_22`
  includes it with no change. A 404 for any other host or version, or a
  document that goes only to versions with no schema, still fails.
  The warning opens no issue: read it in the run's annotations.
- `timelineItems(itemTypes: [...])` (NEX-384, live 2026-11-14):
  `totalCount` counts the whole timeline (600 on kubernetes#137050 for
  0 asked events); `filteredCount` counts the asked types. Compare the
  nodes with `filteredCount`. A merge-queue merge logs
  `RemovedFromMergeQueueEvent` with `reason: "merged"` 1 s before the
  merge (bevy#23491): not a removal.
- A push can dismiss an approval (NEX-384 review): GitHub then gives the
  review the state `DISMISSED`, so `reviews(states: [APPROVED])` leaves
  it out; 12 of about 160 merged PRs had one (vscode#348236). Its
  `ReviewDismissedEvent` keeps `previousReviewState` and the review.
  `states: [DISMISSED]` mixes in dismissed change requests.

- REST compare takes a branch name as the first ref, percent-encoded
  (`release%2F1.95...<oid>` works, NEX-387). For `compare/A...B`,
  `base_commit` is A's tip now, `behind_by` the commits A has that B has
  not, `ahead_by` the reverse. A branch or commit GitHub does not have
  is HTTP 404. Page 2 with `per_page=1` holds the same merge base and
  counts without the files (7 to 23 KB).

- A review thread's own `startLine` (NEX-388, live 2026-11-16) is
  slow and stale. GitHub computes it for each outdated thread: 100 on
  kubernetes#137050 took 6 to 9 s, and the detail read failed with
  HTTP 502. On a thread whose lines moved it keeps the old start
  (cli/cli#14952: 219 for a range now at 342 to 344). Read the first
  comment's `startLine`: the start in the current diff, `null` for one
  line. An outdated thread (`line: null`) can still have a start
  (MeshMC#9). To find a slow field, time `reviewThreads(first: 100) {
  nodes { id <field> } }` one field at a time. `diffHunk` is most of
  the bytes (89% on #137050), not the time.

- A review comment's `publishedAt` (NEX-318, live 2026-11-16) is when
  its review was sent; `createdAt` is when it was drafted. Of 103
  comments on 50 merged cli/cli PRs, 3 were sent more than 5 s later
  (cli/cli#14796: 6 min). It is not always the later one: rust-lang/
  rust#166005 and #166011 have it 1 s before `createdAt`, MeshMC#9
  11 min before. A new fixture with threads needs `publishedAt` on
  each comment (`every_fixture_thread_comment_has_its_id_start_line_
  and_sent_time`); for a repo that is gone or private, copy `createdAt`
  and say so in `contract.rs`. To add a field to old fixtures, read it
  by thread ID (`nodes(ids:)`) and insert it after `createdAt` in the
  file's own format.

- Issues (NEX-421, live 2026-11-16, cli/cli and astral-sh/uv): a
  search page of 25 issues with the row's facts, bodies, the first 3
  closing PRs and the last close event costs 1 point (50: 2) and took
  2.3 to 3.9 s; with bodies it is 64 to 230 KB (cli/cli's sub-issue
  parents have long bodies). A detail by number (100 comments, 100
  timeline events) and each older comment page cost 1 point.
  GHES 3.19 has `issueDependenciesSummary` but no `totalBlockedBy` or
  `totalBlocking`: the server queries leave the `IssueDependencies`
  fragment out (`the_server_queries_lack_only_the_dependencies`). Run
  `scripts/check_graphql_schemas.py` on a new query before the PR: it
  also found that the row's `comments { totalCount }` and the detail's
  `comments(last: 100)` conflict in one query (alias one).
  GitHub's issue search answers 0 rows, with no error, for
  `closed:>@today-30d`: gic sends UTC dates (`issues::Tab::search_query`).
  `closedByPullRequestsReferences` lists PRs of other repos too (uv-dev
  for uv#23202). The row reads 3 of them with `orderByState: true`
  ("ordered by state", the schema says no more; valid on github.com,
  GHE.com and GHES 3.19 to 3.22, 2026-11-17), so a closed PR takes no
  place of an open or merged one as often (review of NEX-422). A
  reopened issue keeps its old `CLOSED_EVENT`: a
  closer is read only for a closed issue. `repository.issue(number:)`
  for a PR's number is `NOT_FOUND`, and so is a transferred issue's old
  number (REST redirects; ADR 0034 notes).
- Issue reads go by the GHES version (#614): `IssueQueries`
  (`lib.rs`), picked by `GitHub::issue_queries` from `GET /meta`'s
  `installed_version`, read once per connection. An answer that will
  not change (404, no version, not JSON, 403) is kept as "not known";
  a failure that can pass (network, 5xx, rate limit) fails that issue
  read and waits `META_RETRY` (5 min) before `/meta` is asked again.
  A read without fields stores them not known (`fields: None`, NULL):
  kept, old values showed under the new read's age (review of #796). `SERVER_ISSUES` holds each version range; `documents.rs`
  writes each read as `server-from-3_21-below-3_22.<name>` and
  `scripts/check_graphql_schemas.py` checks it only against those
  versions. 3.19 and 3.20 have no `issueFieldValues`; 3.21 has it
  without `IssueFieldMultiSelectValue` (`issue_fields_3_21.graphql`).
  Other server queries still go by host only: `runAttempt` (3.22 has
  it) could use the same table. A version not known gets the reads
  every supported version answers.
- A refused `issueFieldValues` (#614, item 3): when every error of an
  issue read is on that field (or a denial of a row beside it), `decode`
  gives `FIELDS_REFUSED`; `GitHub::reading_issues` reads once more without
  the fragment, and the connection does not ask again. Only `LASTING`
  refusals count (type `FORBIDDEN`, or `extensions.code` `undefinedField`,
  as github.com answered for other fields on 2026-11-26); a timeout or an
  untyped error on the field fails the read. Read issues only
  through it, or through `search`'s own loop. A refused `Issue.status`
  (#676, a preview) takes the same path: a path in `fragment IssueStatus`,
  or one that ends in `status` (or its `name`, `category`, `key`) in a
  query that asks for it (`asks_status`). The read after it goes without
  the fields and the status; both stay not known. Not seen live. A test that
  starts more than 25 `MockServer`s must drop each one: httpmock's pool
  holds 25, a leaked one never comes back, and the next start waits for
  ever.
- GHES 3.19 to 3.21 have no `WorkflowRun.runAttempt` (NEX-406;
  3.22 has it). The check context has two files: `context.graphql`
  and `context_server.graphql`, which is the same text without
  `runAttempt` (`the_queries_without_stacks_lack_only_the_stack`). A
  check page goes through `Queries::checks_page`. A new field in a
  fragment that GHES reads: run `scripts/check_graphql_schemas.py`
  first; it found this one.

- Closing links of merged PRs (#613, live 2026-11-18, cli/cli):
  `pullRequest(number:) { merged updatedAt closingIssuesReferences(first:
  25) { totalCount nodes { number repository { nameWithOwner } } } }`,
  50 aliases under the repo's node, costs 1 point and about 0.8 s (100
  also cost 1 point in a dry run). A merged PR keeps its closing links
  after the merge. Only 4 of 50 recent cli/cli merged PRs linked an
  issue: most release heads list few issues, and that is true.
  A linked issue can sit in another organization: read the links with
  `graphql_partial` and `Option` nodes, as `links.rs` does (NEX-143);
  plain `graphql` turns one hidden issue into an `Error::Auth` for the
  whole batch.

- A review's text (NEX-372, live 2026-11-18): `PullRequestReview` is
  `Minimizable` (`isMinimized`). A pending review has no `submittedAt`
  and only its writer sees it. `reviews(last: 50)` with `body` added
  to the detail costs no point (1 for one PR, 23 for a batch of 20, 58
  for 50, before and after; dry run on cli/cli). A reply in a thread
  is a review with an empty body.
- A required check's app (#631, live 2026-11-19): a ruleset gives it
  in GraphQL (`RequiredStatusChecksParameters.requiredStatusChecks {
  integrationId }`, `null`: any source; no extra point). Branch
  protection does not: `refUpdateRule` has names only, and
  `Ref.branchProtectionRule` is `null` for a non-admin. REST
  `GET /repos/{o}/{r}/branches/{b}` gives
  `protection.required_status_checks.checks[].app_id` to anyone (one
  core request, about 0.5 s). A commit status has no app anywhere:
  GraphQL `StatusContext.creator` and REST `creator` are the app's bot
  user (its own ID), and a private app answers 404 on `/apps/{slug}`.
  Rulesets bind statuses to apps too: home-assistant/core `ha-bot`
  (app 97978), grafana `policy-bot` (app 3306711).
- `isRequired` (#634, live 2026-11-19) on `CheckRun` and
  `StatusContext` needs `pullRequestId` or `pullRequestNumber`: with
  neither, GitHub answers "A pull request ID or pull request number is
  required" for every context and nulls the nodes. Two nullable
  variables with one given work. The `Context` fragment asks it with
  `@include(if: $required)`: each document that uses the fragment
  declares `$pr: ID, $number: Int, $required: Boolean = …`; the batch
  (`nodes(ids:)`) sets false. A contract replay of a fixture recorded
  without the field passes `"required": false`, or the shapes differ.
- Deprecated IDs (#666, introspection 2026-11-24): `databaseId` is
  deprecated ("does not support 64-bit signed integer identifiers …
  Removal on 2024-07-01 UTC", and it still answers) on
  `PullRequestReviewComment`, `PullRequestReview` and `PullRequest`.
  It is not deprecated on `IssueComment`, `Issue`, `Repository`,
  `CheckRun`, `App`, `User`, `Bot` or `CommitComment`: leave those.
  gic asks a review comment's `fullDatabaseId` (`threads.graphql`): a
  BigInt, which GitHub sends as a string of digits, with the same
  number (159 comments compared live, all above 2^31; some above 2^32).
  github.com, GHE.com and GHES 3.19 to 3.23 have it, so one document
  serves every host. A stored comment keeps its key. A test host or a
  new fixture gives a thread comment `"fullDatabaseId": "<digits>"`;
  a conversation comment (`IssueComment`) keeps `"databaseId": <n>`.
  The weekly schema check finds a field a host lacks, not a deprecated
  one. To list those, walk each written document with graphql-core
  (`TypeInfo`, `TypeInfoVisitor`) and read each field's
  `deprecation_reason`: `main` asked this one field, and after #666 no
  document of 115 asks any.
- A mutation of several fields (NEX-297): `Client::mutate_each` gives each
  aliased field its answer or its error (`errors[].path[0]` is the alias;
  a field that failed is `null`, and the others still ran). A field with
  a value ran, whatever the errors say. An error with no path is for the
  fields without a value; with no type either it does not say what ran:
  a lost answer. So is a write GitHub stopped after 10 s (`TIMED_OUT`,
  `refused_write`). `markFileAsViewed` takes no expected
  head: read `pullRequest { headRefOid }` in the answer.
- The viewer's pending review (#676, live 2026-11-25, cli/cli):
  `reviews(first: 1, states: PENDING)` gives only the viewer's own
  (GitHub shows it to its writer alone), with `id`, `createdAt`,
  `updatedAt` and `comments { totalCount }`. In the detail it adds no
  point (1 before and after, dry run) and no time we could measure.
  gic may not start a review to record one: the fixture has `nodes:
  []`, and the tests change its values. A fixture recorded by another
  account can hold that account's pending review: check it before you
  keep the file.
- API notices (NEX-277): `notices` logs GitHub's `Deprecation`,
  `Sunset` and `Warning` headers (every response, through `send_raw`)
  and GraphQL `extensions.warnings` and `warnings` (through `decode` and
  `decode_each`), each distinct one once a process for each host, at
  most 32. GitHub's ID-migration warning (in every fixture with
  warnings) names a repo's legacy ID in `message` as well as in `data`:
  the IDs of `data` become `<id>`, so they are one notice, and
  `hide_ids` replaces any other token that reads as an ID. Test the
  rules on a `Seen` of the test's own (`Seen::admit`); a test through
  the client reads `LOGGED`, which all tests of the crate share: give
  each notice a token no other test uses.
- `Issue.status` (#676, preview from 2026-11-13, no header) is on
  github.com and GHE.com only; no GHES schema has it (3.19 to 3.23). It
  is in its own fragment, sent beside `IssueDependencies` in the cloud
  reads only. `null` means "none, or the repo has no statuses": the two
  cannot be told apart. `category.key` is a String, and GitHub says new
  keys can come. On 2026-11-26 about half of the recent issues of
  cli/cli, uv and vscode had a status.
- A person reviewed a merged PR (#676, 8 public repos, 2026-11-26):
  `latestReviews` leaves out some people's reviews (cli/cli#15141 lost
  an APPROVED, kyverno/kyverno#18707 a DISMISSED): ask `reviews` with
  `states` (no PENDING) and compare the nodes with `totalCount`. The PR
  author's replies in a thread are reviews too (99 of 300 PRs): leave
  the author out. `last: 10` holds a person more often than `first`
  (bots review first). GitHub counts a nested connection once per
  parent node and rounds the sum / 100 to the nearest point:
  `associatedPullRequests(first: 5)` with `reviews` is 6 connections a
  commit, so 24 commits cost 1 point and 25 cost 2. Check with
  `rateLimit(dryRun: true) { cost }` before you change a page size.
- Fixture names are one flat folder (`tests/fixtures`): `ls` it before
  you write one. A new `branch_tip_cli.json` once overwrote the rollups'
  tip fixture of that name (#908). `Provider::branch_tip` is a base
  branch's rollup tip (`origin`); the default branch's name and tip time
  alone is `Provider::default_tip`. A new call site of `.graphql` needs
  its document in `documents.rs` (both lists), and a new fixture a
  `contract.rs` case.
- A token without "Checks" (#1067, live 2026-12-30): a private repo's
  check runs and check suites are `null` in their lists, each with a
  `FORBIDDEN` error at its path; `totalCount` and the rollup's `state`
  still come. A fine-grained token has no such permission at all. Without
  "Commit statuses" the whole `statusCheckRollup` is `null` with an error:
  never "no checks". To record what a small token gets, run a workflow in a
  private repo with a cut `permissions:` block and send the documents
  (`write_every_document`) with its token; print types, paths and counts
  only. A null node in a list of checks is unknown: count only what is
  there (`checks::waiting`, `rollups`).
- A check's `checkSuite.app` can be refused alone (live 2026-12-31): the
  organization that owns the app (Cursor's Bugbot) has an IP allow list,
  and an Actions token of a repo in an organization got `app: null` with a
  `FORBIDDEN` error. A person's token, and an Actions token of a personal
  repo, got the app. It is no refusal of the PR: `withholds_app` passes
  over it. An organization's IP allow list on its own repos is a denial as
  SAML is (`access::Denied::IpAllowList`).
- A gh token can expire while gic runs (#1020, gh 2.108 from
  2026-12-16). `Client::renewed` asks gh for the new one after a 401 on
  any read, so no caller needs its own code for it. It takes only a
  token of the same user ID and scopes, and asks at most once per
  `Pacing::renew_gap`. A new write function sends `Refused::Says`: a
  write is never sent again. Only a client from `renewed_by` asks.
- A TLS error sits in two `io::Error`s, and `io::Error::source` skips the
  error it wraps: walk it with `client::tls_error`. Check a change here
  live, on Linux too: `cargo zigbuild --release -p git-console --target
  aarch64-unknown-linux-musl` runs on this Mac in 6 minutes, and the
  binary starts in any arm64 container. `debian:stable-slim` has no root
  certificates; `SSL_CERT_FILE` with another certificate gives an
  untrusted one. A unit test alone passed the wrong chain here.
- The activity feed (`/repositories/{id}/activity`) leaves out some
  merges: about 1 in 400 on busy repos (January 2027). The next event's
  `before` is then a commit that no event has as `after`. Never read
  "no event" as "not merged" (rule 119).
- GitHub's search follows no rename (live 2027-01-02): `repo:facebook/rocksdb`
  gives 0 rows and no error since the repo is `meta/rocksdb`, as a name that
  does not exist does. `repository(owner:, name:)` follows one, and
  `/repos/{name}` redirects. `GitHub::search_page_of` asks for the named
  repos beside the rows (`search::with_repos`, alias `named0`): the same
  point, no time more. A new search by name needs a name read now:
  `landed::RepoNow` comes with each read of the default branch.
